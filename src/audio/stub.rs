use super::LatencyInfo;
use crate::dsp::Meters;
use crate::settings::{BufferProfile, Settings};

pub struct AudioEngine;

impl AudioEngine {
    pub fn list_capture_devices() -> Result<Vec<super::DeviceInfo>, String> {
        Ok(Vec::new())
    }

    pub fn list_render_devices() -> Result<Vec<super::DeviceInfo>, String> {
        Ok(Vec::new())
    }

    pub fn start(_settings: &Settings) -> Result<Self, String> {
        Err("WASAPI audio is only available on Windows".to_owned())
    }

    pub fn play_test_tone(_output_id: String, _profile: BufferProfile) -> Result<(), String> {
        Err("WASAPI audio is only available on Windows".to_owned())
    }

    pub fn update_settings(&self, _settings: &Settings) {}

    pub fn meters(&self) -> Meters {
        Meters::default()
    }

    pub fn runtime_error(&self) -> Option<String> {
        None
    }

    pub fn latency(&self) -> LatencyInfo {
        LatencyInfo::default()
    }

    pub fn stop(&mut self) {}
}
