#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Stepify — System Audio Equalizer")
            .with_inner_size([540.0, 720.0])
            .with_min_inner_size([420.0, 520.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Stepify",
        options,
        Box::new(|cc| Ok(Box::new(stepify::app::StepifyApp::new(cc)))),
    )
}
