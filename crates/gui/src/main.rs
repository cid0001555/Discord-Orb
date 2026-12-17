#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod log;
mod theme;

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([840.0, 560.0])
            .with_title("QuestRunner"),
        ..Default::default()
    };

    eframe::run_native(
        "QuestRunner",
        options,
        Box::new(|cc| Ok(Box::new(app::QuestRunnerApp::new(cc)))),
    )
}
