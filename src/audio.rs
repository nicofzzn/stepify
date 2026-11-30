//! Audio engine: Windows WASAPI implementation plus a no-op cross-platform stub
//! so the UI and DSP can be compiled/tested on other hosts.

/// A device as shown in the UI. `id` is the WASAPI endpoint id used to reopen
/// the same endpoint later; an empty id means the system default.
#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// Snapshot of the buffering that contributes to audible latency.
#[derive(Clone, Debug, Default)]
pub struct LatencyInfo {
    pub capture_buffer_ms: f32,
    pub render_buffer_ms: f32,
    /// Typical capture + render + small ring-queue delay.
    pub typical_added_ms: f32,
    /// Capture + render + a completely full ring buffer.
    pub worst_case_added_ms: f32,
}

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(not(target_os = "windows"))]
mod stub;

#[cfg(not(target_os = "windows"))]
pub use stub::*;
