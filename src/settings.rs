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

/// SetTimer に渡せる最大値 (USER_TIMER_MAXIMUM)
const USER_TIMER_MAXIMUM: u64 = 0x7FFF_FFFF;
/// これより大きい設定ファイルは読まない
const MAX_CONFIG_BYTES: u64 = 64 * 1024;

impl Settings {
    /// 設定ファイルは書き換えられうるので、範囲外の値を既定値・範囲内に直す
    pub fn sanitize(mut self) -> Self {
        if !INTERVALS.contains(&self.interval_min) {
            self.interval_min = Settings::default().interval_min;
        }
        self.low_battery_threshold = self.low_battery_threshold.clamp(5, 50);
        self
    }
}

/// 更新間隔 (分) を SetTimer のミリ秒に変換する。u32 への切り詰めで 0 にならないよう上限で止める
pub fn timer_ms(interval_min: u32) -> u32 {
    (interval_min.max(1) as u64 * 60_000).min(USER_TIMER_MAXIMUM) as u32
}

fn config_path() -> Option<PathBuf> {
    Some(crate::win::appdata_dir()?.join("BatteryMonitor").join("settings.json"))
}

pub fn load() -> Settings {
    config_path()
        .filter(|p| std::fs::metadata(p).map_or(false, |m| m.len() <= MAX_CONFIG_BYTES))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<Settings>(&t).ok())
        .unwrap_or_default()
        .sanitize()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_ms_never_wraps_to_zero() {
        assert_eq!(timer_ms(5), 300_000);
        assert_eq!(timer_ms(60), 3_600_000);
        // 以前は u32 への切り詰めで 0ms (= 10ms ごとの更新) になっていた値
        for m in [71_583, 134_217_728, u32::MAX] {
            let ms = timer_ms(m);
            assert!(ms >= 60_000 && ms as u64 <= USER_TIMER_MAXIMUM, "{m} -> {ms}");
        }
        assert_eq!(timer_ms(0), 60_000);
    }

    #[test]
    fn sanitize_rejects_out_of_range_values() {
        let s: Settings = serde_json::from_str(
            r#"{"interval_min":134217728,"tray_mode":"Charge","low_battery_threshold":255}"#,
        )
        .unwrap();
        let s = s.sanitize();
        assert_eq!(s.interval_min, Settings::default().interval_min);
        assert_eq!(s.low_battery_threshold, 50);
        assert_eq!(s.tray_mode, TrayMode::Charge);

        for &m in INTERVALS {
            let s = Settings { interval_min: m, ..Default::default() }.sanitize();
            assert_eq!(s.interval_min, m);
        }
    }
}