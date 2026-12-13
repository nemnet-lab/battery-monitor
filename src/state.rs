//! GUI スレッドとトレイスレッドで共有する状態

use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::battery::Snapshot;
use crate::settings::Settings;

pub struct Shared {
    pub snapshot: Option<Snapshot>,
    pub error: Option<String>,
    pub settings: Settings,
    pub next_update: Option<Instant>,
    /// トレイ用の隠しウィンドウ
    pub tray_hwnd: isize,
    /// eframe のメインウィンドウ
    pub gui_hwnd: isize,
}

pub type SharedRef = Arc<Mutex<Shared>>;

impl Shared {
    pub fn new(settings: Settings) -> Self {
        Self {
            snapshot: None,
            error: None,
            settings,
            next_update: None,
            tray_hwnd: 0,
            gui_hwnd: 0,
        }
    }
}

/// トレイスレッドへメッセージを送る (WM_APP_*)
pub fn post_tray(shared: &SharedRef, msg: u32) {
    let h = shared.lock().unwrap().tray_hwnd;
    if h != 0 {
        unsafe {
            PostMessageW(h as HWND, msg, 0, 0);
        }
    }
}
