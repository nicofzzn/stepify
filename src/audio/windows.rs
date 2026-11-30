//! Windows WASAPI engine.
//!
//! Capture comes from the virtual cable endpoint (VB-CABLE Output) and render
//! goes to the physical headphones. The app never renders into the cable it
//! captures from, so there is no feedback loop.

use super::{DeviceInfo, LatencyInfo};
use crate::dsp::{Meters, Processor, soft_clip};
use crate::settings::{BufferProfile, SAMPLE_RATE, Settings};
use ringbuf::{HeapCons, HeapProd, HeapRb, traits::*};
use std::sync::mpsc;
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};
use std::thread::{self, JoinHandle};
use wasapi::{DeviceEnumerator, Direction, GUID, SampleType, StreamMode, WasapiError, WaveFormat};

const BYTES_PER_FRAME: usize = 8; // stereo f32
const RING_CAPACITY_FRAMES: usize = 4096; // ~85 ms at 48 kHz
const MAX_RENDER_BLOCK_FRAMES: usize = 512;
const EVENT_TIMEOUT_MS: u32 = 100;

const CAPTURE_SESSION: GUID = GUID::from_u128(0x5f38_1c2e_9a64_4f0b_b1d7_2e6a_9c83_f014);
const RENDER_SESSION: GUID = GUID::from_u128(0x9b21_7d43_6f8e_42a1_8c5d_3f0b_7e2a_9d16);

/// Convert a WASAPI error into the `String` errors the UI consumes.
macro_rules! wasapi {
    ($expression:expr) => {
        $expression.map_err(|error| error.to_string())?
    };
}

#[derive(Clone, Copy)]
struct Frame {
    left: f32,
    right: f32,
}

struct Shared {
    settings: RwLock<Settings>,
    generation: AtomicU64,
    meters: Mutex<Meters>,
    underruns: AtomicU32,
    capture_buffer_frames: AtomicU32,
    render_buffer_frames: AtomicU32,
    runtime_error: RwLock<Option<String>>,
}

impl Shared {
    fn new(settings: Settings) -> Self {
        Self {
            settings: RwLock::new(settings),
            generation: AtomicU64::new(0),
            meters: Mutex::new(Meters::default()),
            underruns: AtomicU32::new(0),
            capture_buffer_frames: AtomicU32::new(0),
            render_buffer_frames: AtomicU32::new(0),
            runtime_error: RwLock::new(None),
        }
    }
}

fn report_runtime_error(shared: &Shared, error: &str) {
    let mut guard = shared
        .runtime_error
        .write()
        .unwrap_or_else(|e| e.into_inner());
    if guard.as_deref() != Some(error) {
        *guard = Some(error.to_owned());
    }
}

pub struct AudioEngine {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl AudioEngine {
    pub fn list_capture_devices() -> Result<Vec<DeviceInfo>, String> {
        enumerate_devices(Direction::Capture)
    }

    pub fn list_render_devices() -> Result<Vec<DeviceInfo>, String> {
        enumerate_devices(Direction::Render)
    }

    /// Play a short 440 Hz tone directly to the selected render device. This
    /// bypasses capture and DSP, so it isolates output-device problems.
    pub fn play_test_tone(output_id: String, profile: BufferProfile) -> Result<(), String> {
        validate_output_device(&output_id)?;
        thread::Builder::new()
            .name("stepify-test-tone".to_owned())
            .spawn(move || {
                let result = (|| -> Result<(), String> {
                    let _ = wasapi::initialize_mta();
                    let stream = open_stream(Direction::Render, &output_id, profile)?;
                    let render = wasapi!(stream.client.get_audiorenderclient());
                    let prefill = wasapi!(stream.client.get_available_space_in_frames()) as usize;
                    if prefill > 0 {
                        let silence = vec![0_u8; prefill * BYTES_PER_FRAME];
                        wasapi!(render.write_to_device(&silence, None));
                    }
                    wasapi!(stream.client.start_stream());

                    let total_frames = SAMPLE_RATE * 2;
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    let mut raw = vec![0_u8; MAX_RENDER_BLOCK_FRAMES * BYTES_PER_FRAME];
                    let mut written = 0_usize;
                    let mut phase = 0.0_f64;

                    while written < total_frames && std::time::Instant::now() < deadline {
                        if !wait_for_event(&stream.event) {
                            continue;
                        }
                        let available =
                            wasapi!(stream.client.get_available_space_in_frames()) as usize;
                        let block = available
                            .min(MAX_RENDER_BLOCK_FRAMES)
                            .min(total_frames - written);
                        if block == 0 {
                            continue;
                        }
                        for index in 0..block {
                            let value = 0.2
                                * (std::f64::consts::TAU * 440.0 * phase / SAMPLE_RATE as f64)
                                    .sin();
                            phase += 1.0;
                            let offset = index * BYTES_PER_FRAME;
                            let sample = value as f32;
                            raw[offset..offset + 4].copy_from_slice(&sample.to_le_bytes());
                            raw[offset + 4..offset + 8].copy_from_slice(&sample.to_le_bytes());
                        }
                        wasapi!(render.write_to_device(&raw[..block * BYTES_PER_FRAME], None));
                        written += block;
                    }

                    let _ = stream.client.stop_stream();
                    if written < total_frames {
                        return Err("Test tone timed out".to_owned());
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    eprintln!("stepify: test tone failed: {error}");
                }
            })
            .map(|_| ())
            .map_err(|error| format!("Failed to start test tone thread: {error}"))
    }

    pub fn start(settings: &Settings) -> Result<Self, String> {
        validate_output_device(&settings.output_device_id)?;
        let shared = Arc::new(Shared::new(settings.clone()));
        let stop = Arc::new(AtomicBool::new(false));
        let ring = HeapRb::<Frame>::new(RING_CAPACITY_FRAMES);
        let (producer, consumer) = ring.split();

        let input_id = settings.input_device_id.clone();
        let output_id = settings.output_device_id.clone();
        let buffer_profile = settings.buffer_profile;

        let (capture_tx, capture_rx) = mpsc::channel();
        let (render_tx, render_rx) = mpsc::channel();

        let capture_stop = stop.clone();
        let capture_shared = shared.clone();
        let capture_thread = thread::Builder::new()
            .name("stepify-capture".to_owned())
            .spawn(move || {
                if let Err(error) = capture_loop(
                    input_id,
                    buffer_profile,
                    producer,
                    capture_tx,
                    &capture_stop,
                    &capture_shared,
                ) {
                    report_runtime_error(&capture_shared, &format!("Capture: {error}"));
                    capture_stop.store(true, Ordering::Relaxed);
                }
            })
            .map_err(|error| format!("Failed to start capture thread: {error}"))?;

        let render_stop = stop.clone();
        let render_shared = shared.clone();
        let render_thread = thread::Builder::new()
            .name("stepify-render".to_owned())
            .spawn(move || {
                if let Err(error) = render_loop(
                    output_id,
                    buffer_profile,
                    consumer,
                    render_tx,
                    &render_stop,
                    &render_shared,
                ) {
                    report_runtime_error(&render_shared, &format!("Render: {error}"));
                    render_stop.store(true, Ordering::Relaxed);
                }
            })
            .map_err(|error| format!("Failed to start render thread: {error}"))?;

        let mut threads = vec![capture_thread, render_thread];
        let capture_ready = match capture_rx.recv() {
            Ok(result) => result,
            Err(_) => {
                stop_threads(&stop, &mut threads);
                return Err("Capture thread stopped before initializing".to_owned());
            }
        };
        let render_ready = match render_rx.recv() {
            Ok(result) => result,
            Err(_) => {
                stop_threads(&stop, &mut threads);
                return Err("Render thread stopped before initializing".to_owned());
            }
        };

        if let Err(error) = capture_ready {
            stop_threads(&stop, &mut threads);
            return Err(format!("Capture stream: {error}"));
        }
        if let Err(error) = render_ready {
            stop_threads(&stop, &mut threads);
            return Err(format!("Render stream: {error}"));
        }

        Ok(Self {
            shared,
            stop,
            threads,
        })
    }

    pub fn update_settings(&self, settings: &Settings) {
        *self
            .shared
            .settings
            .write()
            .unwrap_or_else(|e| e.into_inner()) = settings.clone();
        self.shared.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn meters(&self) -> Meters {
        let mut meters = self
            .shared
            .meters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        meters.underruns = self.shared.underruns.load(Ordering::Relaxed);
        meters
    }

    pub fn runtime_error(&self) -> Option<String> {
        self.shared
            .runtime_error
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Estimate the latency added by Stepify from the negotiated WASAPI
    /// buffers and the ring buffer. DSP itself adds no lookahead.
    pub fn latency(&self) -> LatencyInfo {
        let frames_to_ms = |frames: u32| frames as f32 * 1000.0 / SAMPLE_RATE as f32;
        let capture_buffer_ms =
            frames_to_ms(self.shared.capture_buffer_frames.load(Ordering::Relaxed));
        let render_buffer_ms =
            frames_to_ms(self.shared.render_buffer_frames.load(Ordering::Relaxed));
        let queued_ms = frames_to_ms(MAX_RENDER_BLOCK_FRAMES as u32);
        let ring_ms = frames_to_ms(RING_CAPACITY_FRAMES as u32);
        LatencyInfo {
            capture_buffer_ms,
            render_buffer_ms,
            typical_added_ms: capture_buffer_ms + render_buffer_ms + queued_ms,
            worst_case_added_ms: capture_buffer_ms + render_buffer_ms + ring_ms,
        }
    }

    pub fn stop(&mut self) {
        stop_threads(&self.stop, &mut self.threads);
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn stop_threads(stop: &AtomicBool, threads: &mut Vec<JoinHandle<()>>) {
    stop.store(true, Ordering::Relaxed);
    for handle in threads.drain(..) {
        let _ = handle.join();
    }
}

/// Rendering into the virtual cable would feed the captured signal back into
/// itself. Catch the common misconfiguration before opening any streams.
fn validate_output_device(id: &str) -> Result<(), String> {
    let devices = enumerate_devices(Direction::Render)?;
    let selected = if id.is_empty() {
        devices.iter().find(|device| device.is_default)
    } else {
        devices.iter().find(|device| device.id == id)
    };
    if let Some(device) = selected
        && device.name.to_lowercase().contains("cable input")
    {
        return Err(format!(
            "Output '{}' is the virtual cable input. Select your physical headphones instead.",
            device.name
        ));
    }
    Ok(())
}

/// Device enumeration runs on a short-lived MTA thread so the UI thread is
/// never required to have the right COM apartment.
fn enumerate_devices(direction: Direction) -> Result<Vec<DeviceInfo>, String> {
    let (tx, rx) = mpsc::channel();
    let handle = thread::Builder::new()
        .name("stepify-enum".to_owned())
        .spawn(move || {
            let result = (|| -> Result<Vec<DeviceInfo>, String> {
                let _ = wasapi::initialize_mta();
                let enumerator = wasapi!(DeviceEnumerator::new());
                let default_id = enumerator
                    .get_default_device(direction)
                    .ok()
                    .and_then(|device| device.get_id().ok());
                let collection = wasapi!(enumerator.get_device_collection(direction));
                let mut devices = Vec::new();
                for index in 0..wasapi!(collection.get_nbr_devices()) {
                    let device = wasapi!(collection.get_device_at_index(index));
                    let id = wasapi!(device.get_id());
                    let name = wasapi!(device.get_friendlyname());
                    devices.push(DeviceInfo {
                        is_default: default_id.as_deref() == Some(id.as_str()),
                        id,
                        name,
                    });
                }
                Ok(devices)
            })();
            let _ = tx.send(result);
        })
        .map_err(|error| format!("Failed to start enumeration thread: {error}"))?;

    let _ = handle.join();
    rx.recv()
        .map_err(|_| "Device enumeration produced no result".to_owned())?
}

fn find_cable_output(enumerator: &DeviceEnumerator) -> Option<wasapi::Device> {
    let collection = enumerator.get_device_collection(Direction::Capture).ok()?;
    let count = collection.get_nbr_devices().ok()?;
    for index in 0..count {
        let device = collection.get_device_at_index(index).ok()?;
        let name = device.get_friendlyname().ok()?;
        if name.to_lowercase().contains("cable output") {
            return Some(device);
        }
    }
    None
}

fn resolve_device(
    enumerator: &DeviceEnumerator,
    direction: Direction,
    id: &str,
) -> Result<wasapi::Device, String> {
    if !id.is_empty() {
        return enumerator.get_device(id).map_err(|error| error.to_string());
    }

    // The usual setup routes system audio into "CABLE Input", which appears
    // on the capture side as "CABLE Output". Pick it automatically if it is
    // present, otherwise fall back to the system default capture device.
    if direction == Direction::Capture
        && let Some(device) = find_cable_output(enumerator)
    {
        return Ok(device);
    }

    enumerator
        .get_default_device(direction)
        .map_err(|error| error.to_string())
}

struct Stream {
    client: wasapi::AudioClient,
    event: wasapi::Handle,
    buffer_frames: u32,
}

fn open_stream(direction: Direction, id: &str, profile: BufferProfile) -> Result<Stream, String> {
    let enumerator = wasapi!(DeviceEnumerator::new());
    let device = resolve_device(&enumerator, direction, id)?;
    let mut client = wasapi!(device.get_iaudioclient());
    let (default_period, _) = wasapi!(client.get_device_period());
    let buffer_duration_hns = profile.buffer_duration_hns(default_period);
    let format = WaveFormat::new(32, 32, SampleType::Float, SAMPLE_RATE, 2, None);
    let session = if direction == Direction::Capture {
        CAPTURE_SESSION
    } else {
        RENDER_SESSION
    };
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns,
    };
    wasapi!(client.initialize_client(&format, direction, mode, Some(session)));
    let event = wasapi!(client.set_get_eventhandle());
    let buffer_frames = wasapi!(client.get_buffer_size());
    Ok(Stream {
        client,
        event,
        buffer_frames,
    })
}

type ReadySender = mpsc::Sender<Result<(), String>>;

fn wait_for_event(event: &wasapi::Handle) -> bool {
    match event.wait_for_event(EVENT_TIMEOUT_MS) {
        Ok(()) => true,
        Err(WasapiError::EventTimeout) => false,
        Err(error) => {
            eprintln!("stepify: event wait failed: {error}");
            false
        }
    }
}

fn capture_loop(
    device_id: String,
    buffer_profile: BufferProfile,
    mut producer: HeapProd<Frame>,
    ready: ReadySender,
    stop: &AtomicBool,
    shared: &Shared,
) -> Result<(), String> {
    let _ = wasapi::initialize_mta();
    let setup = open_stream(Direction::Capture, &device_id, buffer_profile);
    let stream = match setup {
        Ok(stream) => stream,
        Err(error) => {
            let _ = ready.send(Err(error.clone()));
            return Err(error);
        }
    };
    shared
        .capture_buffer_frames
        .store(stream.buffer_frames, Ordering::Relaxed);
    let capture = wasapi!(stream.client.get_audiocaptureclient());
    let mut raw = vec![0_u8; stream.buffer_frames as usize * BYTES_PER_FRAME];
    wasapi!(stream.client.start_stream());
    let _ = ready.send(Ok(()));

    while !stop.load(Ordering::Relaxed) {
        if !wait_for_event(&stream.event) {
            continue;
        }
        while let Some(packet) = wasapi!(capture.get_next_packet_size()) {
            if packet == 0 {
                break;
            }
            let (frames, _info) = wasapi!(capture.read_from_device(&mut raw));
            let frames = frames as usize;
            if frames * BYTES_PER_FRAME > raw.len() {
                return Err(format!(
                    "Capture packet of {frames} frames exceeds buffer of {} frames",
                    raw.len() / BYTES_PER_FRAME
                ));
            }
            for index in 0..frames {
                let offset = index * BYTES_PER_FRAME;
                let left = f32::from_le_bytes(raw[offset..offset + 4].try_into().unwrap());
                let right = f32::from_le_bytes(raw[offset + 4..offset + 8].try_into().unwrap());
                let _ = producer.try_push(Frame { left, right });
            }
        }
    }

    let _ = stream.client.stop_stream();
    Ok(())
}

fn render_loop(
    device_id: String,
    buffer_profile: BufferProfile,
    mut consumer: HeapCons<Frame>,
    ready: ReadySender,
    stop: &AtomicBool,
    shared: &Shared,
) -> Result<(), String> {
    let _ = wasapi::initialize_mta();
    let setup = open_stream(Direction::Render, &device_id, buffer_profile);
    let stream = match setup {
        Ok(stream) => stream,
        Err(error) => {
            let _ = ready.send(Err(error.clone()));
            return Err(error);
        }
    };
    shared
        .render_buffer_frames
        .store(stream.buffer_frames, Ordering::Relaxed);
    let render = wasapi!(stream.client.get_audiorenderclient());
    // WASAPI render streams must be primed before they are started, otherwise
    // the device initially plays whatever was in its buffer.
    let prefill = wasapi!(stream.client.get_available_space_in_frames()) as usize;
    if prefill > 0 {
        let silence = vec![0_u8; prefill * BYTES_PER_FRAME];
        wasapi!(render.write_to_device(&silence, None));
    }
    wasapi!(stream.client.start_stream());
    let _ = ready.send(Ok(()));

    let initial_settings = shared
        .settings
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let mut processor = Processor::new(&initial_settings);
    let mut generation = shared.generation.load(Ordering::Relaxed);
    let mut raw = vec![0_u8; MAX_RENDER_BLOCK_FRAMES * BYTES_PER_FRAME];

    while !stop.load(Ordering::Relaxed) {
        if !wait_for_event(&stream.event) {
            continue;
        }
        let available = wasapi!(stream.client.get_available_space_in_frames()) as usize;
        let block = available.min(MAX_RENDER_BLOCK_FRAMES);
        if block == 0 {
            continue;
        }

        let current_generation = shared.generation.load(Ordering::Relaxed);
        if current_generation != generation {
            let settings = shared
                .settings
                .read()
                .unwrap_or_else(|error| error.into_inner())
                .clone();
            processor.update(&settings);
            generation = current_generation;
        }

        let byte_count = block * BYTES_PER_FRAME;
        let mut silent = 0_u32;
        for index in 0..block {
            let offset = index * BYTES_PER_FRAME;
            if let Some(frame) = consumer.try_pop() {
                let mut left = frame.left;
                let mut right = frame.right;
                processor.process_stereo(&mut left, &mut right);
                left = soft_clip(left);
                right = soft_clip(right);
                raw[offset..offset + 4].copy_from_slice(&left.to_le_bytes());
                raw[offset + 4..offset + 8].copy_from_slice(&right.to_le_bytes());
            } else {
                silent += 1;
                raw[offset..offset + 8].fill(0);
            }
        }
        shared.underruns.fetch_add(silent, Ordering::Relaxed);
        wasapi!(render.write_to_device(&raw[..byte_count], None));

        let source = processor.meters();
        let mut meters = shared
            .meters
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        meters.input_peak = source.input_peak;
        meters.output_peak = source.output_peak;
        meters.gain_reduction_db = source.gain_reduction_db;
    }

    let _ = stream.client.stop_stream();
    Ok(())
}
