use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SAMPLE_RATE: usize = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BandSettings {
    pub frequency: f32,
    pub q: f32,
    pub gain_db: f32,
}

/// WASAPI buffering trade-off. Lower buffer means lower latency but a higher
/// chance of dropouts if the machine is busy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BufferProfile {
    LowLatency,
    #[default]
    Normal,
    Stable,
}

impl BufferProfile {
    pub const ALL: [Self; 3] = [Self::LowLatency, Self::Normal, Self::Stable];

    pub fn label(self) -> &'static str {
        match self {
            Self::LowLatency => "Low latency",
            Self::Normal => "Normal",
            Self::Stable => "Stable",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::LowLatency => {
                "Smallest WASAPI buffer (~3–10 ms). Lowest delay, but more likely to glitch if the PC is busy."
            }
            Self::Normal => {
                "Balanced WASAPI buffer (~10–50 ms). Recommended for video and casual use."
            }
            Self::Stable => {
                "Largest WASAPI buffer (~30–100 ms). Most resistant to dropouts, but adds noticeable delay."
            }
        }
    }

    /// Convert the device's default period (in 100 ns units) into the buffer
    /// duration requested from WASAPI.
    pub fn buffer_duration_hns(self, default_period: i64) -> i64 {
        match self {
            Self::LowLatency => default_period.clamp(30_000, 100_000),
            Self::Normal => default_period.saturating_mul(2).clamp(100_000, 500_000),
            Self::Stable => default_period.saturating_mul(4).clamp(300_000, 1_000_000),
        }
    }
}

fn default_knee_db() -> f32 {
    6.0
}

fn default_lowpass_hz() -> f32 {
    20_000.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompressorSettings {
    /// Level above which gain reduction starts, in dBFS.
    pub threshold_db: f32,
    /// Width of the soft transition around the threshold, in dB. Zero is a
    /// hard knee; larger values ease compression in gradually.
    #[serde(default = "default_knee_db")]
    pub knee_db: f32,
    /// 1.0 disables compression, 4.0 is already strong.
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// WASAPI endpoint id of the capture device (VB-CABLE Output).
    pub input_device_id: String,
    /// WASAPI endpoint id of the playback device (your headphones).
    pub output_device_id: String,
    pub enabled: bool,
    pub highpass_hz: f32,
    /// Cut everything above this frequency. 20 kHz is effectively off.
    /// Defaults to 20 kHz for older settings files.
    #[serde(default = "default_lowpass_hz")]
    pub lowpass_hz: f32,
    pub bands: [BandSettings; 3],
    pub compressor: CompressorSettings,
    /// Gain applied after compression, in dB.
    pub makeup_gain_db: f32,
    /// Buffer size trade-off. Defaults to Normal for older settings files.
    #[serde(default)]
    pub buffer_profile: BufferProfile,
}

impl Default for Settings {
    fn default() -> Self {
        Self::preset_footsteps()
    }
}

impl Settings {
    pub fn preset_flat() -> Self {
        Self {
            input_device_id: String::new(),
            output_device_id: String::new(),
            enabled: true,
            highpass_hz: 40.0,
            lowpass_hz: 20_000.0,
            bands: [
                BandSettings {
                    frequency: 3000.0,
                    q: 1.0,
                    gain_db: 0.0,
                },
                BandSettings {
                    frequency: 5000.0,
                    q: 1.0,
                    gain_db: 0.0,
                },
                BandSettings {
                    frequency: 8000.0,
                    q: 1.0,
                    gain_db: 0.0,
                },
            ],
            compressor: CompressorSettings {
                threshold_db: 0.0,
                knee_db: 0.0,
                ratio: 1.0,
                attack_ms: 5.0,
                release_ms: 150.0,
            },
            makeup_gain_db: 0.0,
            buffer_profile: BufferProfile::Normal,
        }
    }

    /// Emulates Windows "Loudness Equalization": gentle broadband compression
    /// with makeup gain, plus a small high-frequency lift.
    pub fn preset_loudness() -> Self {
        Self {
            highpass_hz: 60.0,
            bands: [
                BandSettings {
                    frequency: 2500.0,
                    q: 0.8,
                    gain_db: 1.5,
                },
                BandSettings {
                    frequency: 5000.0,
                    q: 0.8,
                    gain_db: 2.0,
                },
                BandSettings {
                    frequency: 9000.0,
                    q: 0.7,
                    gain_db: 2.0,
                },
            ],
            compressor: CompressorSettings {
                threshold_db: -24.0,
                knee_db: 9.0,
                ratio: 3.0,
                attack_ms: 5.0,
                release_ms: 180.0,
            },
            makeup_gain_db: 6.0,
            ..Self::preset_flat()
        }
    }

    /// Footstep-focused preset: attenuate rumble, boost the 1.5-8 kHz range,
    /// and compress hard so quiet details are brought up.
    pub fn preset_footsteps() -> Self {
        Self {
            highpass_hz: 140.0,
            bands: [
                BandSettings {
                    frequency: 2400.0,
                    q: 1.1,
                    gain_db: 7.0,
                },
                BandSettings {
                    frequency: 4500.0,
                    q: 1.3,
                    gain_db: 6.0,
                },
                BandSettings {
                    frequency: 7500.0,
                    q: 1.0,
                    gain_db: 4.0,
                },
            ],
            compressor: CompressorSettings {
                threshold_db: -30.0,
                knee_db: 6.0,
                ratio: 4.0,
                attack_ms: 3.0,
                release_ms: 120.0,
            },
            makeup_gain_db: 5.0,
            ..Self::preset_flat()
        }
    }

    pub fn config_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("stepify").join("settings.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_distinct() {
        assert!(Settings::preset_flat() != Settings::preset_footsteps());
        assert!(Settings::preset_loudness() != Settings::preset_footsteps());
    }

    #[test]
    fn lowpass_is_off_by_default() {
        assert_eq!(Settings::preset_flat().lowpass_hz, 20_000.0);
        assert_eq!(Settings::preset_loudness().lowpass_hz, 20_000.0);
        assert_eq!(Settings::preset_footsteps().lowpass_hz, 20_000.0);
    }

    #[test]
    fn buffer_profiles_change_buffer_duration() {
        let default_period = 100_000;
        assert_eq!(
            BufferProfile::LowLatency.buffer_duration_hns(default_period),
            100_000
        );
        assert_eq!(
            BufferProfile::Normal.buffer_duration_hns(default_period),
            200_000
        );
        assert_eq!(
            BufferProfile::Stable.buffer_duration_hns(default_period),
            400_000
        );
    }
}
