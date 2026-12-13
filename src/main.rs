// リリースビルドではコンソールウィンドウを出さない
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod battery;
mod icon;
mod settings;
mod state;
mod tray;
mod win;

use std::sync::{Arc, Mutex};

use eframe::egui;

fn main() -> eframe::Result<()> {
    // 実行時の DLL 検索からカレントディレクトリを外す (DLL 差し込み対策の一部)
    win::harden_dll_search();

    // 自動起動時は --tray でウィンドウを出さずにトレイだけで起動する
    let start_hidden = std::env::args().skip(1).any(|a| a == "--tray");

    if !win::acquire_single_instance() {
        tray::signal_existing_instance();
        return Ok(());
    }

    let shared = Arc::new(Mutex::new(state::Shared::new(settings::load())));

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("バッテリーモニター")
            .with_inner_size([480.0, 760.0])
            .with_min_inner_size([400.0, 420.0])
            .with_icon(Arc::new(icon::window_icon(64))),
        ..Default::default()
    };

    eframe::run_native(
        "battery-monitor",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, shared, start_hidden)))),
    )
}
