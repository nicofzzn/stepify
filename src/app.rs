use crate::audio::{AudioEngine, DeviceInfo};
use crate::dsp::Meters;
use crate::settings::{BandSettings, Settings};
use eframe::egui;

pub struct StepifyApp {
    settings: Settings,
    engine: Option<AudioEngine>,
    error: Option<String>,
    runtime_error: Option<String>,
    status: String,
    capture_devices: Vec<DeviceInfo>,
    render_devices: Vec<DeviceInfo>,
    meters: Meters,
}

impl StepifyApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self {
            settings: Settings::load(),
            engine: None,
            error: None,
            runtime_error: None,
            status: "Stopped".to_owned(),
            capture_devices: Vec::new(),
            render_devices: Vec::new(),
            meters: Meters::default(),
        };
        app.refresh_devices();
        app
    }

    fn refresh_devices(&mut self) {
        match AudioEngine::list_capture_devices() {
            Ok(devices) => self.capture_devices = devices,
            Err(error) => self.error = Some(error),
        }
        match AudioEngine::list_render_devices() {
            Ok(devices) => self.render_devices = devices,
            Err(error) => self.error = Some(error),
        }
    }

    fn start(&mut self) {
        if self.engine.is_some() {
            self.stop();
        }
        match AudioEngine::start(&self.settings) {
            Ok(engine) => {
                self.engine = Some(engine);
                self.status = "Running".to_owned();
                self.error = None;
                self.runtime_error = None;
            }
            Err(error) => {
                self.status = "Failed to start".to_owned();
                self.error = Some(error);
                self.runtime_error = None;
            }
        }
    }

    fn stop(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.stop();
        }
        self.status = "Stopped".to_owned();
        self.runtime_error = None;
    }

    fn apply(&mut self) {
        self.settings.save();
        if let Some(engine) = &self.engine {
            engine.update_settings(&self.settings);
        }
    }

    fn apply_preset(&mut self, preset: Settings) {
        let inputs = self.settings.input_device_id.clone();
        let outputs = self.settings.output_device_id.clone();
        self.settings = preset;
        self.settings.input_device_id = inputs;
        self.settings.output_device_id = outputs;
        self.apply();
    }

    fn ui_device(
        ui: &mut egui::Ui,
        label: &str,
        value: &mut String,
        devices: &[DeviceInfo],
    ) -> bool {
        let mut selected = value.clone();
        let mut device_clicked = false;
        egui::ComboBox::from_label(label)
            .width(320.0)
            .selected_text(if selected.is_empty() {
                "Default device".to_owned()
            } else {
                devices
                    .iter()
                    .find(|device| device.id == selected)
                    .map(|device| device.name.clone())
                    .unwrap_or_else(|| format!("Unknown device: {selected}"))
            })
            .show_ui(ui, |ui| {
                device_clicked |= ui
                    .selectable_value(&mut selected, String::new(), "Default device")
                    .clicked();
                for device in devices {
                    let text = if device.is_default {
                        format!("{} (default)", device.name)
                    } else {
                        device.name.clone()
                    };
                    device_clicked |= ui
                        .selectable_value(&mut selected, device.id.clone(), text)
                        .clicked();
                }
            });

        if device_clicked && selected != *value {
            *value = selected;
            return true;
        }
        false
    }

    fn ui_band(ui: &mut egui::Ui, name: &str, band: &mut BandSettings) -> bool {
        let mut changed = false;
        ui.group(|ui| {
            ui.strong(name);
            changed |= ui
                .add(
                    egui::Slider::new(&mut band.frequency, 20.0..=16_000.0)
                        .logarithmic(true)
                        .text("Hz"),
                )
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut band.q, 0.2..=8.0).text("Q"))
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut band.gain_db, -18.0..=18.0).text("Gain dB"))
                .changed();
        });
        changed
    }
}

impl eframe::App for StepifyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(engine) = &self.engine {
            self.meters = engine.meters();
            self.runtime_error = engine.runtime_error();
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.heading("Stepify");
        ui.label("System-wide loudness equalization and footstep EQ");
        ui.separator();

        ui.horizontal(|ui| {
            if ui.button("Start audio").clicked() {
                self.start();
            }
            if ui.button("Stop audio").clicked() {
                self.stop();
            }
            if ui.button("Refresh devices").clicked() {
                self.refresh_devices();
            }
            if ui.button("Play test tone").clicked() {
                self.stop();
                match AudioEngine::play_test_tone(self.settings.output_device_id.clone()) {
                    Ok(()) => self.status = "Playing 2-second test tone".to_owned(),
                    Err(error) => {
                        self.status = "Test tone failed".to_owned();
                        self.error = Some(error);
                    }
                }
            }
            ui.label(&self.status);
        });

        if let Some(error) = &self.error {
            ui.colored_label(egui::Color32::RED, error);
        }
        if let Some(error) = &self.runtime_error {
            ui.colored_label(egui::Color32::RED, format!("Audio thread error: {error}"));
        }

        ui.separator();
        let mut changed = ui
            .checkbox(&mut self.settings.enabled, "Processing enabled")
            .changed();

        let input_changed = Self::ui_device(
            ui,
            "Input (VB-CABLE Output)",
            &mut self.settings.input_device_id,
            &self.capture_devices,
        );
        let output_changed = Self::ui_device(
            ui,
            "Output (headphones)",
            &mut self.settings.output_device_id,
            &self.render_devices,
        );
        if input_changed || output_changed {
            self.settings.save();
            if self.engine.is_some() {
                // Device ids are only used when streams are opened, so a device
                // change requires reopening both streams.
                self.start();
            }
        }

        ui.separator();
        ui.heading("Presets");
        ui.horizontal(|ui| {
            if ui.button("Flat").clicked() {
                self.apply_preset(Settings::preset_flat());
            }
            if ui.button("Loudness equalizer").clicked() {
                self.apply_preset(Settings::preset_loudness());
            }
            if ui.button("Footsteps").clicked() {
                self.apply_preset(Settings::preset_footsteps());
            }
        });

        ui.separator();
        ui.heading("Filters");
        changed |= ui
            .add(
                egui::Slider::new(&mut self.settings.highpass_hz, 20.0..=500.0)
                    .logarithmic(true)
                    .text("High-pass Hz"),
            )
            .changed();
        changed |= Self::ui_band(ui, "Band 1", &mut self.settings.bands[0]);
        changed |= Self::ui_band(ui, "Band 2", &mut self.settings.bands[1]);
        changed |= Self::ui_band(ui, "Band 3", &mut self.settings.bands[2]);

        ui.separator();
        ui.heading("Loudness equalizer");
        let compressor = &mut self.settings.compressor;
        changed |= ui
            .add(egui::Slider::new(&mut compressor.threshold_db, -60.0..=0.0).text("Threshold dB"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut compressor.ratio, 1.0..=12.0).text("Ratio"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut compressor.attack_ms, 0.5..=100.0).text("Attack ms"))
            .changed();
        changed |= ui
            .add(egui::Slider::new(&mut compressor.release_ms, 20.0..=1000.0).text("Release ms"))
            .changed();
        changed |= ui
            .add(
                egui::Slider::new(&mut self.settings.makeup_gain_db, -12.0..=24.0)
                    .text("Makeup dB"),
            )
            .changed();

        if changed {
            self.apply();
        }

        ui.separator();
        ui.heading("Meters");
        let dbfs = |peak: f32| 20.0 * peak.max(1e-6).log10();
        ui.label(format!("Input: {:.1} dBFS", dbfs(self.meters.input_peak)));
        ui.label(format!(
            "After filters: {:.1} dBFS",
            dbfs(self.meters.filtered_peak)
        ));
        ui.label(format!(
            "After compressor: {:.1} dBFS",
            dbfs(self.meters.compressor_peak)
        ));
        ui.label(format!("Output: {:.1} dBFS", dbfs(self.meters.output_peak)));
        ui.label(format!(
            "Gain reduction: {:.1} dB",
            self.meters.gain_reduction_db
        ));
        ui.label(format!("Buffer underruns: {}", self.meters.underruns));
        ui.label(format!(
            "Frames processed: {} in / {} out ({} silent)",
            self.meters.input_frames, self.meters.output_frames, self.meters.silent_frames
        ));
    }
}
