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
    pub output_peak: f32,
    pub gain_reduction_db: f32,
    pub underruns: u32,
}

/// Feed-forward compressor with separate attack/release ballistics.
///
/// Gain reduction is derived from a shared stereo detector (the louder
/// channel), so the stereo image does not pump when one side is louder.
struct Compressor {
    threshold_db: f32,
    knee_db: f32,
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
            threshold_db: c.threshold_db,
            knee_db: c.knee_db.max(0.0),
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

        let level_db = 20.0 * self.detector.max(1e-9).log10();
        let reduction_db = gain_reduction_db(level_db, self.threshold_db, self.knee_db, self.ratio);
        self.gain = db_to_linear(reduction_db);

        *left *= self.gain;
        *right *= self.gain;
        reduction_db
    }
}

/// Gain reduction in dB for a given input level, using a soft knee.
///
/// Below `threshold - knee/2` nothing happens. Above `threshold + knee/2` the
/// normal ratio applies. In between, a quadratic curve blends smoothly into
/// the ratio line. A knee of zero gives the classic hard-knee response.
#[inline]
fn gain_reduction_db(level_db: f32, threshold_db: f32, knee_db: f32, ratio: f32) -> f32 {
    let slope = 1.0 - 1.0 / ratio.max(1.0);
    let over_db = level_db - threshold_db;
    if knee_db <= 0.0 {
        return if over_db > 0.0 { -over_db * slope } else { 0.0 };
    }
    let half = knee_db * 0.5;
    if over_db <= -half {
        0.0
    } else if over_db >= half {
        -over_db * slope
    } else {
        let x = over_db + half;
        -slope * x * x / (2.0 * knee_db)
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
        >> bell_hz(b[2].frequency, b[2].q, gains[2])
        // Two cascaded 12 dB/oct sections give a steeper 24 dB/oct roll-off,
        // which removes post-explosion treble without reaching as far down into
        // the footstep range. Placed after the bells so they cannot re-add it.
        >> lowpass_hz(settings.lowpass_hz, 0.707)
        >> lowpass_hz(settings.lowpass_hz, 0.707);
    let right = highpass_hz(settings.highpass_hz, 0.707)
        >> bell_hz(b[0].frequency, b[0].q, gains[0])
        >> bell_hz(b[1].frequency, b[1].q, gains[1])
        >> bell_hz(b[2].frequency, b[2].q, gains[2])
        >> lowpass_hz(settings.lowpass_hz, 0.707)
        >> lowpass_hz(settings.lowpass_hz, 0.707);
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
            self.meters.output_peak = self.meters.input_peak;
            self.meters.gain_reduction_db = 0.0;
            return;
        }

        let input = [*left, *right];
        let mut filtered = [0.0_f32, 0.0_f32];
        self.filters.tick(&input, &mut filtered);

        let (mut filtered_left, mut filtered_right) = (filtered[0], filtered[1]);
        let reduction_db = self
            .compressor
            .process_stereo(&mut filtered_left, &mut filtered_right);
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
    fn soft_knee_blends_between_thresholds() {
        let threshold = -30.0;
        let knee = 6.0;
        let ratio = 4.0;
        let slope = 1.0 - 1.0 / ratio;

        // Outside the knee the response matches the hard-knee line.
        assert_eq!(gain_reduction_db(-40.0, threshold, knee, ratio), 0.0);
        let above = threshold + knee * 0.5 + 4.0;
        assert!(
            (gain_reduction_db(above, threshold, knee, ratio) + (above - threshold) * slope).abs()
                < 1e-5
        );

        // Inside the knee the curve is quadratic and continuous with the edges.
        let low_edge = threshold - knee * 0.5;
        let high_edge = threshold + knee * 0.5;
        assert!(gain_reduction_db(low_edge, threshold, knee, ratio).abs() < 1e-5);
        assert!(
            (gain_reduction_db(high_edge, threshold, knee, ratio) + knee * 0.5 * slope).abs()
                < 1e-5
        );
        let centre = gain_reduction_db(threshold, threshold, knee, ratio);
        assert!((centre + slope * knee / 8.0).abs() < 1e-5);

        // Reduction never decreases as the input gets louder.
        let mut previous = 0.0;
        for step in -50..=0 {
            let reduction = gain_reduction_db(step as f32, threshold, knee, ratio);
            assert!(reduction <= previous + 1e-6);
            assert!(reduction <= 0.0);
            previous = reduction;
        }
    }

    #[test]
    fn zero_knee_is_a_hard_knee() {
        let threshold = -24.0;
        let ratio = 8.0;
        let slope = 1.0 - 1.0 / ratio;
        assert_eq!(gain_reduction_db(threshold, threshold, 0.0, ratio), 0.0);
        assert!((gain_reduction_db(threshold + 1.0, threshold, 0.0, ratio) + slope).abs() < 1e-5);
        assert_eq!(
            gain_reduction_db(threshold - 1.0, threshold, 0.0, ratio),
            0.0
        );
    }

    #[test]
    fn lowpass_attenuates_highs() {
        fn sine_peak(settings: &Settings, frequency: f32) -> f32 {
            let mut processor = Processor::new(settings);
            let mut peak = 0.0_f32;
            for sample in 0..SAMPLE_RATE / 5 {
                let phase =
                    2.0 * std::f32::consts::PI * frequency * sample as f32 / SAMPLE_RATE as f32;
                let value = 0.25 * phase.sin();
                let (mut left, mut right) = (value, value);
                processor.process_stereo(&mut left, &mut right);
                if sample > SAMPLE_RATE / 20 {
                    peak = peak.max(left.abs()).max(right.abs());
                }
            }
            peak
        }

        let mut settings = Settings::preset_flat();
        settings.lowpass_hz = 4_000.0;
        let low = sine_peak(&settings, 1_000.0);
        let high = sine_peak(&settings, 12_000.0);
        assert!(low > 0.2, "1 kHz sine was attenuated to {low}");
        assert!(
            high < low * 0.1,
            "12 kHz sine ({high}) was not attenuated relative to 1 kHz ({low})"
        );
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
