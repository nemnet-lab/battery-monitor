//! 設定の保存 (%APPDATA%\BatteryMonitor\settings.json) と自動起動 (HKCU\...\Run)

use std::path::PathBuf;
use std::ptr::{null, null_mut};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

use crate::win::wide;

/// 選択できる更新間隔 (分)
pub const INTERVALS: &[u32] = &[1, 3, 5, 10, 15, 30, 60];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum TrayMode {
    /// 設計容量に対する最大容量 (健全性 %)
    Health,
    /// 現在の充電率 (%)
    Charge,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub interval_min: u32,
    pub tray_mode: TrayMode,
    pub low_battery_notify: bool,
    pub low_battery_threshold: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval_min: 5,
            tray_mode: TrayMode::Health,
            low_battery_notify: true,
            low_battery_threshold: 20,
        }
    }
}

pub fn interval_label(min: u32) -> String {
    if min >= 60 && min % 60 == 0 {
        format!("{} 時間", min / 60)
    } else {
        format!("{min} 分")
    }
}

fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("BatteryMonitor").join("settings.json"))
}

pub fn load() -> Settings {
    let mut s: Settings = config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if s.interval_min == 0 {
        s.interval_min = Settings::default().interval_min;
    }
    s.low_battery_threshold = s.low_battery_threshold.clamp(5, 50);
    s
}

pub fn save(s: &Settings) -> Result<(), String> {
    let path = config_path().ok_or("APPDATA が見つかりません")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("設定フォルダを作成できません: {e}"))?;
    }
    let json = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&path, json).map_err(|e| format!("設定を保存できません: {e}"))
}

// ---- 自動起動 ----

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "BatteryMonitorRs";

unsafe fn open_run_key(access: u32) -> Result<HKEY, u32> {
    let mut h: HKEY = null_mut();
    let r = RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, access, &mut h);
    if r == 0 {
        Ok(h)
    } else {
        Err(r)
    }
}

pub fn autostart_enabled() -> bool {
    unsafe {
        let Ok(h) = open_run_key(KEY_QUERY_VALUE) else {
            return false;
        };
        let r = RegQueryValueExW(
            h,
            wide(RUN_VALUE).as_ptr(),
            null(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        RegCloseKey(h);
        r == 0
    }
}

pub fn set_autostart(enable: bool) -> Result<(), String> {
    unsafe {
        let h = open_run_key(KEY_SET_VALUE)
            .map_err(|e| format!("レジストリを開けません (エラー {e})"))?;
        let r = if enable {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let cmd = wide(&format!("\"{}\" --tray", exe.display()));
            RegSetValueExW(
                h,
                wide(RUN_VALUE).as_ptr(),
                0,
                REG_SZ,
                cmd.as_ptr() as *const u8,
                (cmd.len() * 2) as u32,
            )
        } else {
            match RegDeleteValueW(h, wide(RUN_VALUE).as_ptr()) {
                2 => 0, // ERROR_FILE_NOT_FOUND: もともと無い
                r => r,
            }
        };
        RegCloseKey(h);
        if r == 0 {
            Ok(())
        } else {
            Err(format!("自動起動の設定に失敗しました (エラー {r})"))
        }
    }
}
