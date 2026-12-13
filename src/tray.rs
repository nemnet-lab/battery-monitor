//! 通知領域 (タスクバー) のアイコン。
//!
//! 専用スレッドで隠しウィンドウとメッセージループを持ち、
//! 定期更新 (SetTimer)、電源状態の変化 (WM_POWERBROADCAST)、
//! 右クリックメニュー、残量低下の通知を処理する。
//! GUI が非表示のときも、このスレッドだけで更新が続く。

use std::cell::{OnceCell, RefCell};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ab_glyph::FontVec;
use eframe::egui;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::battery;
use crate::icon::{self, Rgb};
use crate::settings::{self, interval_label, TrayMode, INTERVALS};
use crate::state::{Shared, SharedRef};
use crate::win::{self, copy_wide, fmt_num, wide};

pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_REFRESH: u32 = WM_APP + 2;
pub const WM_APP_SETTINGS: u32 = WM_APP + 3;
pub const WM_APP_SHOW: u32 = WM_APP + 4;

const TRAY_CLASS: &str = "BatteryMonitorRs.TrayWindow";
const TRAY_UID: u32 = 1;
const TIMER_ID: usize = 1;
/// 間隔制限で先送りした再取得用
const DEFER_TIMER_ID: usize = 2;
/// 要求による再取得の最小間隔
const MIN_REFRESH_GAP: Duration = Duration::from_secs(2);

const ID_SHOW: usize = 1;
const ID_REFRESH: usize = 2;
const ID_EXIT: usize = 9;
const ID_MODE_HEALTH: usize = 20;
const ID_MODE_CHARGE: usize = 21;
const ID_INTERVAL_BASE: usize = 1000;

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

struct Ctx {
    shared: SharedRef,
    egui: egui::Context,
    font: Option<FontVec>,
}

struct Mutable {
    hicon: HICON,
    low_notified: bool,
    last_refresh: Option<Instant>,
    deferred: bool,
}

thread_local! {
    static CTX: OnceCell<Ctx> = const { OnceCell::new() };
    static STATE: RefCell<Mutable> = const {
        RefCell::new(Mutable { hicon: null_mut(), low_notified: false, last_refresh: None, deferred: false })
    };
}

fn with_ctx<R>(f: impl FnOnce(&Ctx) -> R) -> R {
    CTX.with(|c| f(c.get().expect("tray context")))
}

/// トレイスレッドを起動する
pub fn spawn(shared: SharedRef, egui_ctx: egui::Context) {
    std::thread::Builder::new()
        .name("tray".into())
        .spawn(move || unsafe { run(shared, egui_ctx) })
        .expect("failed to spawn tray thread");
}

/// 既に起動しているインスタンスにウィンドウ表示を依頼する
pub fn signal_existing_instance() {
    unsafe {
        let h = FindWindowW(wide(TRAY_CLASS).as_ptr(), null());
        if !h.is_null() {
            PostMessageW(h, WM_APP_SHOW, 0, 0);
        }
    }
}

unsafe fn run(shared: SharedRef, egui_ctx: egui::Context) {
    CTX.with(|c| {
        let _ = c.set(Ctx {
            shared: shared.clone(),
            egui: egui_ctx,
            font: icon::load_font(),
        });
    });

    let hinst = GetModuleHandleW(null());
    let class = wide(TRAY_CLASS);
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class.as_ptr(),
    };
    RegisterClassW(&wc);
    // 非表示のトップレベルウィンドウ (WM_POWERBROADCAST / TaskbarCreated を受け取るため)
    let hwnd = CreateWindowExW(
        0,
        class.as_ptr(),
        wide("BatteryMonitor").as_ptr(),
        WS_OVERLAPPED,
        0,
        0,
        0,
        0,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return;
    }
    TASKBAR_CREATED.store(
        RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
        Ordering::Relaxed,
    );
    shared.lock().unwrap().tray_hwnd = hwnd as isize;

    refresh(hwnd);

    let mut msg: MSG = zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_TRAY => {
            match lp as u32 {
                WM_LBUTTONUP => show_gui(),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            return 0;
        }
        WM_APP_REFRESH => {
            request_refresh(hwnd);
            return 0;
        }
        WM_APP_SETTINGS => {
            // 間隔やアイコン表示が変わった: 取り直してタイマーも張り直す
            request_refresh(hwnd);
            return 0;
        }
        WM_APP_SHOW => {
            show_gui();
            return 0;
        }
        WM_TIMER if wp == TIMER_ID => {
            refresh(hwnd);
            return 0;
        }
        WM_TIMER if wp == DEFER_TIMER_ID => {
            KillTimer(hwnd, DEFER_TIMER_ID);
            STATE.with(|s| s.borrow_mut().deferred = false);
            refresh(hwnd);
            return 0;
        }
        WM_POWERBROADCAST => {
            // AC アダプタの抜き差しなどはすぐ反映する
            if wp == PBT_APMPOWERSTATUSCHANGE as usize {
                request_refresh(hwnd);
            }
            return 1;
        }
        _ => {}
    }
    let tc = TASKBAR_CREATED.load(Ordering::Relaxed);
    if tc != 0 && msg == tc {
        // エクスプローラーが再起動した: アイコンを登録し直す
        update_icon(hwnd);
        return 0;
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

/// 再取得の要求 (GUI・メニュー・電源イベント・他プロセスからのメッセージ)。
///
/// トレイウィンドウには同じセッションの任意のプロセスがメッセージを送れるため、
/// 連打されても再取得は MIN_REFRESH_GAP に 1 回までにまとめる。
unsafe fn request_refresh(hwnd: HWND) {
    enum Next {
        Now,
        Later(Duration),
        AlreadyQueued,
    }
    let next = STATE.with(|s| {
        let mut s = s.borrow_mut();
        match s.last_refresh.map(|t| t.elapsed()) {
            Some(e) if e < MIN_REFRESH_GAP => {
                if s.deferred {
                    Next::AlreadyQueued
                } else {
                    s.deferred = true;
                    Next::Later(MIN_REFRESH_GAP - e)
                }
            }
            _ => Next::Now,
        }
    });
    match next {
        Next::Now => refresh(hwnd),
        Next::Later(d) => {
            SetTimer(hwnd, DEFER_TIMER_ID, (d.as_millis() as u32).max(10), None);
        }
        Next::AlreadyQueued => {}
    }
}

/// バッテリー情報を取り直し、アイコン・GUI を更新してタイマーをリセットする
unsafe fn refresh(hwnd: HWND) {
    STATE.with(|s| s.borrow_mut().last_refresh = Some(Instant::now()));
    let result = battery::take_snapshot();
    let interval = with_ctx(|c| {
        let mut sh = c.shared.lock().unwrap();
        match result {
            Ok(s) => {
                sh.snapshot = Some(s);
                sh.error = None;
            }
            Err(e) => sh.error = Some(e),
        }
        let ms = settings::timer_ms(sh.settings.interval_min);
        sh.next_update = Some(Instant::now() + Duration::from_millis(ms as u64));
        ms
    });
    SetTimer(hwnd, TIMER_ID, interval, None);
    update_icon(hwnd);
    check_low_battery(hwnd);
    with_ctx(|c| c.egui.request_repaint());
}

fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid
}

fn icon_size() -> u32 {
    unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.clamp(16, 64) as u32
}

/// アイコンに描く文字・背景色と、ツールチップの文面
fn compose(sh: &Shared) -> (String, Rgb, String) {
    let Some(s) = &sh.snapshot else {
        let tip = match &sh.error {
            Some(e) => format!("バッテリーモニター\n{e}"),
            None => "バッテリーモニター\n読み込み中…".into(),
        };
        return ("?".into(), icon::GRAY, tip);
    };
    let health = s.health_percent();
    let charge = s.charge_percent();
    let charging = s.is_charging();
    let num = |v: f64| format!("{:.0}", v.clamp(0.0, 999.0));

    let (text, bg) = match sh.settings.tray_mode {
        TrayMode::Health => match health {
            Some(h) => (num(h), icon::health_rgb(h)),
            None => ("?".into(), icon::GRAY),
        },
        TrayMode::Charge => match charge {
            Some(c) => (num(c), icon::charge_rgb(c, charging)),
            None => ("?".into(), icon::GRAY),
        },
    };

    let mut tip = String::new();
    if let Some(c) = charge {
        tip += &format!("充電: {c:.0}% ({})\n", s.status_text());
    }
    if let Some(h) = health {
        tip += &format!(
            "最大容量: {h:.1}% ({} / {} {})\n",
            fmt_num(s.total_full()),
            fmt_num(s.total_designed()),
            s.unit()
        );
    }
    tip += &format!("更新: {}", s.updated_at.get(11..).unwrap_or(&s.updated_at));
    (text, bg, tip)
}

unsafe fn update_icon(hwnd: HWND) {
    let (tip, rgba, size) = with_ctx(|c| {
        let (text, bg, tip) = compose(&c.shared.lock().unwrap());
        let size = icon_size();
        let rgba = icon::render_badge(c.font.as_ref(), &text, bg, size);
        (tip, rgba, size)
    });
    let hicon = icon::create_hicon(&rgba, size);

    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
    nid.uCallbackMessage = WM_APP_TRAY;
    nid.hIcon = hicon;
    copy_wide(&mut nid.szTip, &tip);
    if Shell_NotifyIconW(NIM_MODIFY, &nid) == 0 {
        // 未登録 (起動直後・エクスプローラー再起動後)
        Shell_NotifyIconW(NIM_ADD, &nid);
    }

    let old = STATE.with(|s| std::mem::replace(&mut s.borrow_mut().hicon, hicon));
    if !old.is_null() {
        DestroyIcon(old);
    }
}

unsafe fn check_low_battery(hwnd: HWND) {
    let (enabled, threshold, low, pct) = with_ctx(|c| {
        let sh = c.shared.lock().unwrap();
        let st = &sh.settings;
        match &sh.snapshot {
            Some(s) => {
                let pct = s.charge_percent();
                let low = !s.ac_online()
                    && pct.map_or(false, |p| p <= st.low_battery_threshold as f64);
                (st.low_battery_notify, st.low_battery_threshold, low, pct)
            }
            None => (false, 0, false, None),
        }
    });

    let should_notify = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !low {
            s.low_notified = false;
            false
        } else if enabled && !s.low_notified {
            s.low_notified = true;
            true
        } else {
            false
        }
    });
    if !should_notify {
        return;
    }

    let mut nid = base_nid(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_WARNING;
    copy_wide(&mut nid.szInfoTitle, "バッテリー残量が少なくなっています");
    copy_wide(
        &mut nid.szInfo,
        &format!(
            "残り {:.0}% です (通知のしきい値: {threshold}%)。\n電源に接続してください。",
            pct.unwrap_or(0.0)
        ),
    );
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

fn show_gui() {
    let hwnd = with_ctx(|c| {
        c.egui.request_repaint();
        c.shared.lock().unwrap().gui_hwnd
    });
    win::show_window(hwnd);
}

unsafe fn append(menu: HMENU, flags: u32, id: usize, text: &str) {
    let w = wide(text);
    AppendMenuW(menu, flags, id, w.as_ptr());
}

unsafe fn show_menu(hwnd: HWND) {
    let settings = with_ctx(|c| c.shared.lock().unwrap().settings.clone());
    let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };

    let menu = CreatePopupMenu();
    append(menu, MF_STRING, ID_SHOW, "ウィンドウを表示");
    append(menu, MF_STRING, ID_REFRESH, "今すぐ更新");
    AppendMenuW(menu, MF_SEPARATOR, 0, null());

    let intervals = CreatePopupMenu();
    for &m in INTERVALS {
        append(
            intervals,
            MF_STRING | check(settings.interval_min == m),
            ID_INTERVAL_BASE + m as usize,
            &interval_label(m),
        );
    }
    append(menu, MF_POPUP, intervals as usize, "更新間隔");

    let modes = CreatePopupMenu();
    append(
        modes,
        MF_STRING | check(settings.tray_mode == TrayMode::Health),
        ID_MODE_HEALTH,
        "最大容量 (健全性 %)",
    );
    append(
        modes,
        MF_STRING | check(settings.tray_mode == TrayMode::Charge),
        ID_MODE_CHARGE,
        "充電残量 (%)",
    );
    append(menu, MF_POPUP, modes as usize, "アイコンの表示内容");

    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    append(menu, MF_STRING, ID_EXIT, "終了");
    SetMenuDefaultItem(menu, ID_SHOW as u32, 0);

    let mut pt: POINT = zeroed();
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    ) as usize;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu); // サブメニューも破棄される

    match cmd {
        0 => {}
        ID_SHOW => show_gui(),
        ID_REFRESH => request_refresh(hwnd),
        ID_EXIT => exit_app(hwnd),
        ID_MODE_HEALTH | ID_MODE_CHARGE => {
            let mode = if cmd == ID_MODE_HEALTH {
                TrayMode::Health
            } else {
                TrayMode::Charge
            };
            change_settings(|s| s.tray_mode = mode);
            update_icon(hwnd);
        }
        c if c > ID_INTERVAL_BASE && INTERVALS.contains(&((c - ID_INTERVAL_BASE) as u32)) => {
            let m = (c - ID_INTERVAL_BASE) as u32;
            change_settings(|s| s.interval_min = m);
            request_refresh(hwnd);
        }
        _ => {}
    }
}

fn change_settings(f: impl FnOnce(&mut settings::Settings)) {
    with_ctx(|c| {
        let mut sh = c.shared.lock().unwrap();
        f(&mut sh.settings);
        let _ = settings::save(&sh.settings);
        c.egui.request_repaint();
    });
}

unsafe fn exit_app(hwnd: HWND) {
    let nid = base_nid(hwnd);
    Shell_NotifyIconW(NIM_DELETE, &nid);
    with_ctx(|c| {
        let _ = settings::save(&c.shared.lock().unwrap().settings);
    });
    std::process::exit(0);
}
