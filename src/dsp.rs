//! Cross-platform DSP chain shared by the Windows audio engine.
//!
//! The chain is split into a static high-pass/EQ section and a dynamic
//! compressor section. The static filters are standard `fundsp` opcodes; the
//! compressor follows the classic feed-forward design with its own smoothing
//! so that IO handling remains trivial (one stereo frame in, one out).

use crate::settings::{SAMPLE_RATE, Settings};
use fundsp::prelude32::*;

/// Smoothed meters shown in the UI. Reads from the UI thread are cosmetic,
/// so plain `f32`s are sufficient.
#[derive(Clone, Default)]
pub struct Meters {
    pub input_peak: f32,
    /// Peak after the high-pass/EQ filters.
    pub filtered_peak: f32,
    /// Peak after compression, before makeup gain.
    pub compressor_peak: f32,
    pub output_peak: f32,
    pub gain_reduction_db: f32,
    pub underruns: u32,
    /// Frames pulled from the capture ring buffer.
    pub input_frames: u64,
    /// Frames written to the render device.
    pub output_frames: u64,
    /// Render frames filled with silence because the ring buffer was empty.
    pub silent_frames: u64,
}

/// Feed-forward compressor with separate attack/release ballistics.
///
/// Gain reduction is derived from a shared stereo detector (the louder
/// channel), so the stereo image does not pump when one side is louder.
struct Compressor {
    threshold: f32,
    ratio: f32,
    attack_coeff: f32,
    release_coeff: f32,
    detector: f32,
    gain: f32,
}

impl Compressor {
    fn from_settings(settings: &Settings) -> Self {
        let c = &settings.compressor;
        let sample_rate = SAMPLE_RATE as f32;
        let attack = c.attack_ms.max(0.1) / 1000.0;
        let release = c.release_ms.max(0.1) / 1000.0;
        Self {
            threshold: db_to_linear(c.threshold_db),
            ratio: c.ratio.max(1.0),
            attack_coeff: (-1.0 / (sample_rate * attack)).exp(),
            release_coeff: (-1.0 / (sample_rate * release)).exp(),
            detector: 0.0,
            gain: 1.0,
        }
    }

    #[inline]
    fn process_stereo(&mut self, left: &mut f32, right: &mut f32) -> f32 {
        let magnitude = left.abs().max(right.abs());
        let coeff = if magnitude > self.detector {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.detector = coeff * self.detector + (1.0 - coeff) * magnitude;

        let over_db = 20.0 * (self.detector / self.threshold).log10();
        let reduction_db = if over_db > 0.0 {
            -over_db * (1.0 - 1.0 / self.ratio)
        } else {
            0.0
        };
        self.gain = db_to_linear(reduction_db);

        *left *= self.gain;
        *right *= self.gain;
        reduction_db
    }
}

#[inline]
fn db_to_linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Transparent below 0.8, then smoothly approaches 1.0. Used as a final
/// safety limiter so the makeup gain cannot clip the sound card.
#[inline]
pub fn soft_clip(sample: f32) -> f32 {
    const KNEE: f32 = 0.8;
    let magnitude = sample.abs();
    if magnitude <= KNEE {
        return sample;
    }
    let compressed = KNEE + (1.0 - KNEE) * (1.0 - (-5.0 * (magnitude - KNEE)).exp());
    sample.signum() * compressed
}

fn build_filters(settings: &Settings) -> Box<dyn AudioUnit> {
    let b = &settings.bands;
    // `fundsp::bell_hz` takes a *linear amplitude gain*, not decibels.
    // Passing 0.0 for a 0 dB band would multiply the signal by zero.
    let gains = [
        db_to_linear(b[0].gain_db),
        db_to_linear(b[1].gain_db),
        db_to_linear(b[2].gain_db),
    ];
    let left = highpass_hz(settings.highpass_hz, 0.707)
        >> bell_hz(b[0].frequency, b[0].q, gains[0])
        >> bell_hz(b[1].frequency, b[1].q, gains[1])
        >> bell_hz(b[2].frequency, b[2].q, gains[2]);
    let right = highpass_hz(settings.highpass_hz, 0.707)
        >> bell_hz(b[0].frequency, b[0].q, gains[0])
        >> bell_hz(b[1].frequency, b[1].q, gains[1])
        >> bell_hz(b[2].frequency, b[2].q, gains[2]);
    // `|` stacks the two mono chains into one stereo node (2 in, 2 out).
    let mut unit: Box<dyn AudioUnit> = Box::new(left | right);
    unit.set_sample_rate(SAMPLE_RATE as f64);
    unit
}

/// The complete real-time processor.
pub struct Processor {
    filters: Box<dyn AudioUnit>,
    compressor: Compressor,
    makeup_gain: f32,
    bypass: bool,
    meters: Meters,
    peak_decay: f32,
}

impl Processor {
    pub fn new(settings: &Settings) -> Self {
        Self {
            filters: build_filters(settings),
            compressor: Compressor::from_settings(settings),
            makeup_gain: db_to_linear(settings.makeup_gain_db),
            bypass: !settings.enabled,
            meters: Meters::default(),
            peak_decay: (-1.0 / (SAMPLE_RATE as f32 * 0.25)).exp(),
        }
    }

    /// Rebuild filters/compressor from a new settings snapshot. Called from
    /// the render thread whenever the user changes a control.
    pub fn update(&mut self, settings: &Settings) {
        self.bypass = !settings.enabled;
        self.makeup_gain = db_to_linear(settings.makeup_gain_db);
        self.compressor = Compressor::from_settings(settings);
        self.filters = build_filters(settings);
    }

    /// Process one stereo frame in-place.
    #[inline]
    pub fn process_stereo(&mut self, left: &mut f32, right: &mut f32) {
        let input_peak = left.abs().max(right.abs());
        self.meters.input_peak =
            self.meters.input_peak * self.peak_decay + input_peak * (1.0 - self.peak_decay);

        if self.bypass {
            self.meters.filtered_peak = self.meters.input_peak;
            self.meters.compressor_peak = self.meters.input_peak;
            self.meters.output_peak = self.meters.input_peak;
            self.meters.gain_reduction_db = 0.0;
            return;
        }

        let input = [*left, *right];
        let mut filtered = [0.0_f32, 0.0_f32];
        self.filters.tick(&input, &mut filtered);

        let (mut filtered_left, mut filtered_right) = (filtered[0], filtered[1]);
        let filter_peak = filtered_left.abs().max(filtered_right.abs());
        self.meters.filtered_peak =
            self.meters.filtered_peak * self.peak_decay + filter_peak * (1.0 - self.peak_decay);

        let reduction_db = self
            .compressor
            .process_stereo(&mut filtered_left, &mut filtered_right);
        let compressor_peak = filtered_left.abs().max(filtered_right.abs());
        self.meters.compressor_peak = self.meters.compressor_peak * self.peak_decay
            + compressor_peak * (1.0 - self.peak_decay);

        *left = filtered_left * self.makeup_gain;
        *right = filtered_right * self.makeup_gain;

        self.meters.gain_reduction_db = reduction_db;
        let output_peak = left.abs().max(right.abs());
        self.meters.output_peak =
            self.meters.output_peak * self.peak_decay + output_peak * (1.0 - self.peak_decay);
    }

    pub fn meters(&self) -> &Meters {
        &self.meters
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bypass_is_transparent() {
        let mut settings = Settings::preset_footsteps();
        settings.enabled = false;
        let mut processor = Processor::new(&settings);
        let (mut left, mut right) = (0.25_f32, -0.125_f32);
        processor.process_stereo(&mut left, &mut right);
        assert!((left - 0.25).abs() < 1e-6);
        assert!((right + 0.125).abs() < 1e-6);
    }

    #[test]
    fn processing_finishes_for_a_second_of_audio() {
        let mut processor = Processor::new(&Settings::preset_footsteps());
        for _ in 0..SAMPLE_RATE {
            let (mut left, mut right) = (0.01_f32, -0.01_f32);
            processor.process_stereo(&mut left, &mut right);
            assert!(left.is_finite() && right.is_finite());
        }
    }

    #[test]
    fn pass_a_1khz_sine_wave() {
        let mut processor = Processor::new(&Settings::preset_footsteps());
        let mut peak = 0.0_f32;
        for sample in 0..SAMPLE_RATE / 10 {
            let phase = 2.0 * std::f32::consts::PI * 1000.0 * sample as f32 / SAMPLE_RATE as f32;
            let value = 0.1 * phase.sin();
            let (mut left, mut right) = (value, value);
            processor.process_stereo(&mut left, &mut right);
            peak = peak.max(left.abs()).max(right.abs());
        }
        assert!(peak > 0.01, "1 kHz sine was attenuated to {peak}");
        assert!(
            processor.meters().output_peak > 0.01,
            "output meter stayed at {}",
            processor.meters().output_peak
        );
    }

    #[test]
    fn flat_preset_passes_audio() {
        let mut processor = Processor::new(&Settings::preset_flat());
        let mut peak = 0.0_f32;
        for sample in 0..SAMPLE_RATE / 10 {
            let phase = 2.0 * std::f32::consts::PI * 1000.0 * sample as f32 / SAMPLE_RATE as f32;
            let value = 0.1 * phase.sin();
            let (mut left, mut right) = (value, value);
            processor.process_stereo(&mut left, &mut right);
            peak = peak.max(left.abs()).max(right.abs());
        }
        assert!(peak > 0.08, "flat preset attenuated the signal to {peak}");
    }

    #[test]
    fn soft_clip_is_transparent_and_bounded() {
        assert_eq!(soft_clip(0.25), 0.25);
        assert!((0.0..=1.0).contains(&soft_clip(4.0)));
        assert!((-1.0..=0.0).contains(&soft_clip(-4.0)));
    }

    #[test]
    fn update_applies_a_new_preset() {
        let mut processor = Processor::new(&Settings::preset_footsteps());
        processor.update(&Settings::preset_loudness());
        let (mut left, mut right) = (0.1_f32, 0.1_f32);
        processor.process_stereo(&mut left, &mut right);
        assert!(left.is_finite() && right.is_finite());
        let _ = processor.meters();
    }
}
