//! 小さな Win32 ヘルパー

use std::ffi::OsString;
use std::mem::zeroed;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, MAX_PATH};
use windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW;
use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemWindowsDirectoryW};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{SHGetFolderPathW, CSIDL_APPDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// DLL 差し込み (DLL planting) 対策 (実行時ロード分)。
///
/// - カレントディレクトリを DLL の検索先から外す
/// - glutin が OpenGL DLL の差し替えに使う環境変数を無効にする
///
/// SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) は使わない。
/// GPU ドライバーの OpenGL ICD (DriverStore 内) が自分のフォルダの依存 DLL を
/// 読めなくなり、描画できなくなるため (AMD で確認)。
/// exe の静的インポート (opengl32.dll など) はこの関数より前に解決されるので、
/// ここでは防げない。MSVC ビルドで /DEPENDENTLOADFLAG を付ける必要がある。
pub fn harden_dll_search() {
    let empty = [0u16];
    unsafe {
        SetDllDirectoryW(empty.as_ptr());
    }
    std::env::remove_var("GLUTIN_WGL_OPENGL_DLL");
}

fn path_from_buf(buf: &[u16]) -> Option<PathBuf> {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    (end > 0).then(|| PathBuf::from(OsString::from_wide(&buf[..end])))
}

/// Windows フォルダ (環境変数 WINDIR は書き換えられるので使わない)
pub fn windows_dir() -> PathBuf {
    let mut buf = [0u16; MAX_PATH as usize];
    let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if n == 0 || n as usize >= buf.len() {
        return PathBuf::from(r"C:\Windows");
    }
    path_from_buf(&buf).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

/// フォントフォルダ
pub fn fonts_dir() -> PathBuf {
    windows_dir().join("Fonts")
}

/// ユーザーの AppData\Roaming (環境変数 APPDATA は書き換えられるので使わない)
pub fn appdata_dir() -> Option<PathBuf> {
    let mut buf = [0u16; MAX_PATH as usize];
    let hr = unsafe {
        SHGetFolderPathW(null_mut(), CSIDL_APPDATA as i32, null_mut(), 0, buf.as_mut_ptr())
    };
    if hr < 0 {
        return None;
    }
    path_from_buf(&buf)
}

/// 固定長の UTF-16 バッファへ (NUL 終端付きで) 切り詰めてコピーする
pub fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for c in s.encode_utf16() {
        if n + 1 >= dst.len() {
            break;
        }
        dst[n] = c;
        n += 1;
    }
    dst[n] = 0;
}

pub fn local_time_string() -> String {
    unsafe {
        let mut t = zeroed();
        GetLocalTime(&mut t);
        format!(
            "{:04}/{:02}/{:02} {:02}:{:02}:{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        )
    }
}

/// 3 桁区切り
pub fn fmt_num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn show_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        let h = hwnd as HWND;
        ShowWindow(h, SW_SHOW);
        if IsIconic(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        SetForegroundWindow(h);
    }
}

pub fn is_visible(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { IsWindowVisible(hwnd as HWND) != 0 }
}

pub fn hide_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    unsafe {
        ShowWindow(hwnd as HWND, SW_HIDE);
    }
}

/// 多重起動防止。既に起動していれば false
pub fn acquire_single_instance() -> bool {
    unsafe {
        let name = wide("Local\\BatteryMonitorRs.SingleInstance");
        let h = CreateMutexW(null(), 0, name.as_ptr());
        // ハンドルはプロセス終了まで保持する (意図的に閉じない)
        !(h.is_null() || GetLastError() == ERROR_ALREADY_EXISTS)
    }
}
