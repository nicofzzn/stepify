use crate::audio::{AudioEngine, DeviceInfo, LatencyInfo};
use crate::settings::{BandSettings, BufferProfile, Settings};
use eframe::egui;

pub struct StepifyApp {
    settings: Settings,
    engine: Option<AudioEngine>,
    error: Option<String>,
    runtime_error: Option<String>,
    status: String,
    capture_devices: Vec<DeviceInfo>,
    render_devices: Vec<DeviceInfo>,
    latency: LatencyInfo,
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
            latency: LatencyInfo::default(),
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
        help: &str,
    ) -> bool {
        let mut selected = value.clone();
        let mut device_clicked = false;
        let response = egui::ComboBox::from_label(label)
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
        response.response.on_hover_ui(|ui| {
            ui.set_max_width(280.0);
            ui.label(help);
        });

        if device_clicked && selected != *value {
            *value = selected;
            return true;
        }
        false
    }

    /// Small hover popover with a short explanation of a control.
    fn help(ui: &mut egui::Ui, text: &str) {
        ui.label(egui::RichText::new("(?)").weak())
            .on_hover_ui(|ui| {
                ui.set_max_width(280.0);
                ui.label(text);
            });
    }

    /// Slider plus a hover popover describing how changing it affects audio.
    fn slider_with_help(ui: &mut egui::Ui, slider: egui::Slider<'_>, help: &str) -> bool {
        ui.horizontal(|ui| {
            let changed = ui.add(slider).changed();
            Self::help(ui, help);
            changed
        })
        .inner
    }

    fn ui_buffer_profile(ui: &mut egui::Ui, value: &mut BufferProfile) -> bool {
        let mut index = BufferProfile::ALL
            .iter()
            .position(|profile| profile == value)
            .unwrap_or(1);
        let response = egui::ComboBox::from_label("Buffer profile")
            .selected_text(value.label())
            .show_index(ui, &mut index, BufferProfile::ALL.len(), |i| {
                BufferProfile::ALL[i].label()
            });
        let changed = response.changed();
        response.on_hover_ui(|ui| {
            ui.set_max_width(280.0);
            ui.label(value.help());
        });
        if changed {
            *value = BufferProfile::ALL[index];
            return true;
        }
        false
    }

    fn ui_band(ui: &mut egui::Ui, name: &str, band: &mut BandSettings) -> bool {
        let mut changed = false;
        ui.group(|ui| {
            ui.strong(name);
            changed |= Self::slider_with_help(
                ui,
                egui::Slider::new(&mut band.frequency, 20.0..=16_000.0)
                    .logarithmic(true)
                    .text("Hz"),
                "Center frequency of this EQ band. Footsteps usually live between 1.5–8 kHz: 2.4 kHz for the initial attack, 4.5 kHz for detail, and 7.5 kHz for crispness.",
            );
            changed |= Self::slider_with_help(
                ui,
                egui::Slider::new(&mut band.q, 0.2..=8.0).text("Q"),
                "Width of the boost or cut. Low Q affects a wide range of frequencies; high Q affects a narrow slice. Narrow boosts can sound ringy or unnatural.",
            );
            changed |= Self::slider_with_help(
                ui,
                egui::Slider::new(&mut band.gain_db, -18.0..=18.0).text("Gain dB"),
                "Positive values boost this frequency range, negative values cut it. Around ±6 dB is already a strong change; start small and increase gradually.",
            );
        });
        changed
    }
    fn ui_contents(&mut self, ui: &mut egui::Ui) {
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
                match AudioEngine::play_test_tone(
                    self.settings.output_device_id.clone(),
                    self.settings.buffer_profile,
                ) {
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
            .horizontal(|ui| {
                let changed = ui
                    .checkbox(&mut self.settings.enabled, "Processing enabled")
                    .changed();
                Self::help(
                    ui,
                    "Turns all EQ, compression, and gain on or off. When off, audio passes through unchanged.",
                );
                changed
            })
            .inner;

        let input_changed = Self::ui_device(
            ui,
            "Input (VB-CABLE Output)",
            &mut self.settings.input_device_id,
            &self.capture_devices,
            "Where Stepify listens. Select the recording side of the virtual cable (usually CABLE Output). Leave on Default device to auto-detect it.",
        );
        let output_changed = Self::ui_device(
            ui,
            "Output (headphones)",
            &mut self.settings.output_device_id,
            &self.render_devices,
            "Where the processed sound is sent. Select your physical headphones. Never select CABLE Input here or you will create a feedback loop.",
        );
        let profile_changed = Self::ui_buffer_profile(ui, &mut self.settings.buffer_profile);
        if input_changed || output_changed || profile_changed {
            self.settings.save();
            if self.engine.is_some() {
                // Device ids and buffer duration are only used when streams are
                // opened, so these changes require reopening both streams.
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
        changed |= Self::slider_with_help(
            ui,
            egui::Slider::new(&mut self.settings.highpass_hz, 20.0..=500.0)
                .logarithmic(true)
                .text("High-pass Hz"),
            "Cuts everything below this frequency. Raise it to remove rumble, fan noise, and controller vibration. Too high makes bass and the body of footsteps thin.",
        );
        changed |= Self::slider_with_help(
            ui,
            egui::Slider::new(&mut self.settings.lowpass_hz, 3_000.0..=20_000.0)
                .logarithmic(true)
                .text("Low-pass Hz"),
            "Cuts everything above this frequency. Lower it to dull post-explosion ringing and harsh treble, but it also removes footstep and gunfire detail. 20 kHz is effectively off.",
        );
        changed |= Self::ui_band(ui, "Band 1", &mut self.settings.bands[0]);
        changed |= Self::ui_band(ui, "Band 2", &mut self.settings.bands[1]);
        changed |= Self::ui_band(ui, "Band 3", &mut self.settings.bands[2]);

        ui.separator();
        ui.heading("Loudness equalizer");
        let compressor = &mut self.settings.compressor;
        changed |= Self::slider_with_help(
            ui,
            egui::Slider::new(&mut compressor.threshold_db, -60.0..=0.0).text("Threshold dB"),
            "Level where compression begins. Lower values compress more of the audio; higher values only catch loud peaks.",
        );
        changed |= Self::slider_with_help(
            ui,
            egui::Slider::new(&mut compressor.knee_db, 0.0..=24.0).text("Knee dB"),
            "Softens the start of compression. 0 dB is a hard knee that switches on abruptly; larger values ease in over a wider range, which sounds more natural and avoids pumping.",
        );
        changed |= Self::slider_with_help(
            ui,
            egui::Slider::new(&mut compressor.ratio, 1.0..=12.0).text("Ratio"),
            "How much compression is applied above the threshold. 1:1 is no compression; 4:1 turns every 4 dB over the threshold into 1 dB of output.",
        );
        changed |= Self::slider_with_help(
            ui,
            egui::Slider::new(&mut compressor.attack_ms, 0.5..=100.0).text("Attack ms"),
            "How quickly compression reacts to a loud sound. Short values catch sudden footsteps but can 'pump'; longer values sound smoother.",
        );
        changed |= Self::slider_with_help(
            ui,
            egui::Slider::new(&mut compressor.release_ms, 20.0..=1000.0).text("Release ms"),
            "How quickly compression lets go after a loud sound. Short values can pump; longer values keep quiet details raised for longer.",
        );
        changed |= Self::slider_with_help(
            ui,
            egui::Slider::new(&mut self.settings.makeup_gain_db, -12.0..=24.0).text("Makeup dB"),
            "Gain added after compression to restore overall loudness. More makeup makes quiet parts easier to hear, but also raises room noise and can clip.",
        );

        if changed {
            self.apply();
        }

        ui.separator();
        ui.heading("Latency");
        if self.engine.is_some() {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "Estimated added: ~{:.0} ms",
                    self.latency.typical_added_ms
                ));
                Self::help(
                    ui,
                    "Estimate = capture buffer + render buffer + roughly one processing block of queued audio. It does not include YouTube/network buffering, display desync, or Bluetooth latency.",
                );
            });
            ui.label(format!(
                "Capture buffer {:.1} ms · render buffer {:.1} ms · worst case ~{:.0} ms",
                self.latency.capture_buffer_ms,
                self.latency.render_buffer_ms,
                self.latency.worst_case_added_ms
            ));
        } else {
            ui.label("Start audio to measure the negotiated WASAPI buffers.");
        }

        ui.separator();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            ui.small(format!("v{}", env!("CARGO_PKG_VERSION")));
        });
    }
}

impl eframe::App for StepifyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(engine) = &self.engine {
            self.runtime_error = engine.runtime_error();
            self.latency = engine.latency();
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.ui_contents(ui));
        });
    }
}
