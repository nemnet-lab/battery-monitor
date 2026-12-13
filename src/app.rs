//! メインウィンドウ (egui)

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::battery::{BatteryInfo, Snapshot};
use crate::icon::{self, Rgb};
use crate::settings::{self, interval_label, Settings, TrayMode, INTERVALS};
use crate::state::{post_tray, SharedRef};
use crate::tray::{self, WM_APP_REFRESH, WM_APP_SETTINGS};
use crate::win::{self, fmt_num};

pub struct App {
    shared: SharedRef,
    gui_hwnd: isize,
    autostart: bool,
    message: Option<String>,
    selected: usize,
    /// --tray 起動: 最初の描画後にウィンドウを隠す
    hide_on_start: bool,
    started: Instant,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: SharedRef, start_hidden: bool) -> Self {
        setup_fonts(&cc.egui_ctx);
        let gui_hwnd = cc
            .window_handle()
            .ok()
            .and_then(|h| match h.as_raw() {
                RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
                _ => None,
            })
            .unwrap_or(0);
        shared.lock().unwrap().gui_hwnd = gui_hwnd;
        tray::spawn(shared.clone(), cc.egui_ctx.clone());
        Self {
            shared,
            gui_hwnd,
            autostart: settings::autostart_enabled(),
            message: None,
            selected: 0,
            hide_on_start: start_hidden,
            started: Instant::now(),
        }
    }
}

/// 日本語表示のため Windows の日本語フォントを読み込む
fn setup_fonts(ctx: &egui::Context) {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let mut fonts = egui::FontDefinitions::default();
    for name in ["YuGothM.ttc", "meiryo.ttc", "msgothic.ttc"] {
        if let Ok(bytes) = std::fs::read(format!("{dir}\\Fonts\\{name}")) {
            fonts
                .font_data
                .insert("jp".into(), Arc::new(egui::FontData::from_owned(bytes)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().insert(0, "jp".into());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        for (ts, font) in style.text_styles.iter_mut() {
            font.size = match ts {
                egui::TextStyle::Heading => 20.0,
                egui::TextStyle::Small => 11.0,
                _ => 14.0,
            };
        }
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    });
}

fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn or_dash(s: &str) -> String {
    if s.is_empty() {
        "—".into()
    } else {
        s.to_string()
    }
}

fn card(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style())
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(16.0));
            ui.add_space(4.0);
            add(ui);
        });
    ui.add_space(8.0);
}

fn kv_grid(ui: &mut egui::Ui, id: &str, rows: &[(&str, String)]) {
    egui::Grid::new(id)
        .num_columns(2)
        .striped(true)
        .spacing([24.0, 6.0])
        .show(ui, |ui| {
            for (k, v) in rows {
                ui.label(RichText::new(*k).weak());
                ui.label(v);
                ui.end_row();
            }
        });
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe は最初のフレームを描いた後にウィンドウを表示するので、
        // --tray 起動時は表示されたのを見届けてから Win32 で直接隠す
        // (保険として 10 秒経っても表示されなければ諦める)
        if self.hide_on_start {
            if win::is_visible(self.gui_hwnd) {
                win::hide_window(self.gui_hwnd);
                self.hide_on_start = false;
            } else if self.started.elapsed() > Duration::from_secs(10) {
                self.hide_on_start = false;
            } else {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }

        // ×ボタン: 終了せずトレイに格納
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            win::hide_window(self.gui_hwnd);
        }

        let (snapshot, error, mut st, next_update) = {
            let sh = self.shared.lock().unwrap();
            (
                sh.snapshot.clone(),
                sh.error.clone(),
                sh.settings.clone(),
                sh.next_update,
            )
        };
        let before = st.clone();

        egui::TopBottomPanel::bottom("footer").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if let Some(s) = &snapshot {
                    ui.label(RichText::new(format!("最終更新: {}", s.updated_at)).small());
                }
                if let Some(t) = next_update {
                    let left = t.saturating_duration_since(Instant::now()).as_secs();
                    ui.label(
                        RichText::new(format!("次回更新まで {}:{:02}", left / 60, left % 60))
                            .small(),
                    );
                }
            });
            ui.add_space(2.0);
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    if let Some(e) = &error {
                        ui.colored_label(Color32::from_rgb(200, 60, 60), format!("⚠ {e}"));
                        ui.add_space(6.0);
                    }
                    match &snapshot {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("バッテリー情報を読み込んでいます…");
                            });
                        }
                        Some(s) => {
                            charge_card(ui, s);
                            health_card(ui, s);
                            self.info_card(ui, s);
                        }
                    }
                    self.settings_card(ui, &mut st);
                });
        });

        if st != before {
            if let Err(e) = settings::save(&st) {
                self.message = Some(e);
            }
            self.shared.lock().unwrap().settings = st;
            post_tray(&self.shared, WM_APP_SETTINGS);
        }

        // 次回更新までのカウントダウン用 (非表示中は描画されないので負荷はない)
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

fn charge_card(ui: &mut egui::Ui, s: &Snapshot) {
    card(ui, "現在の充電", |ui| {
        let pct = s.charge_percent();
        let color = rgb(icon::charge_rgb(pct.unwrap_or(0.0), s.is_charging()));
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(pct.map_or("—".into(), |p| format!("{p:.0}%")))
                    .size(40.0)
                    .strong()
                    .color(color),
            );
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new(s.status_text()).size(16.0));
                if let Some(t) = s.time_text() {
                    ui.label(t);
                }
            });
        });
        ui.add(egui::ProgressBar::new((pct.unwrap_or(0.0) / 100.0) as f32).fill(color));
        let mut rows = Vec::new();
        if let Some(rem) = s.total_remaining() {
            rows.push((
                "残量",
                format!("{} / {} {}", fmt_num(rem), fmt_num(s.total_full()), s.unit()),
            ));
        }
        if let Some(r) = s.total_rate_mw() {
            let label = if r > 0 { "充電レート" } else { "放電レート" };
            rows.push((label, format!("{:.2} W", r.unsigned_abs() as f64 / 1000.0)));
        }
        if s.system.battery_saver {
            rows.push(("省電力", "バッテリー節約機能 オン".into()));
        }
        if !rows.is_empty() {
            ui.add_space(4.0);
            kv_grid(ui, "charge_grid", &rows);
        }
    });
}

fn health_card(ui: &mut egui::Ui, s: &Snapshot) {
    card(ui, "バッテリーの健全性 (設計容量に対する最大容量)", |ui| {
        let Some(h) = s.health_percent() else {
            ui.label("設計容量を取得できませんでした。");
            return;
        };
        let color = rgb(icon::health_rgb(h));
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{h:.1}%"))
                    .size(40.0)
                    .strong()
                    .color(color),
            );
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new(health_comment(h)).size(16.0));
                ui.label(format!("新品時の容量の {h:.1}% まで充電できます"));
            });
        });
        ui.add(egui::ProgressBar::new((h / 100.0).min(1.0) as f32).fill(color));
        ui.add_space(4.0);
        let unit = s.unit();
        let designed = s.total_designed();
        let full = s.total_full();
        let wear = designed as i64 - full as i64;
        kv_grid(
            ui,
            "health_grid",
            &[
                ("設計容量", format!("{} {unit}", fmt_num(designed))),
                ("現在の最大容量", format!("{} {unit}", fmt_num(full))),
                (
                    "劣化",
                    if wear > 0 {
                        format!(
                            "{:.1}% ( -{} {unit} )",
                            100.0 - h,
                            fmt_num(wear as u64)
                        )
                    } else {
                        "なし".into()
                    },
                ),
                (
                    "充放電サイクル",
                    match s.total_cycles() {
                        0 => "— (未報告)".into(),
                        n => format!("{n} 回"),
                    },
                ),
            ],
        );
    });
}

fn health_comment(h: f64) -> &'static str {
    if h >= 90.0 {
        "良好"
    } else if h >= 80.0 {
        "やや劣化"
    } else if h >= 60.0 {
        "劣化が進んでいます"
    } else {
        "交換を検討してください"
    }
}

fn battery_rows(b: &BatteryInfo) -> Vec<(&'static str, String)> {
    vec![
        ("名前", or_dash(&b.device_name)),
        ("製造元", or_dash(&b.manufacturer)),
        ("シリアル番号", or_dash(&b.serial_number)),
        ("化学組成", b.chemistry_label()),
        (
            "種類",
            if b.rechargeable {
                "充電式".into()
            } else {
                "非充電式".into()
            },
        ),
        (
            "製造日",
            b.manufacture_date
                .map_or("— (未報告)".into(), |(y, m, d)| format!("{y}/{m:02}/{d:02}")),
        ),
        (
            "設計容量",
            format!("{} {}", fmt_num(b.designed_capacity as u64), b.unit()),
        ),
        (
            "最大容量",
            format!("{} {}", fmt_num(b.full_charged_capacity as u64), b.unit()),
        ),
        (
            "健全性",
            b.health_percent().map_or("—".into(), |h| format!("{h:.1}%")),
        ),
        (
            "充放電サイクル",
            match b.cycle_count {
                0 => "— (未報告)".into(),
                n => format!("{n} 回"),
            },
        ),
        (
            "電圧",
            b.voltage_mv
                .map_or("—".into(), |v| format!("{:.2} V", v as f64 / 1000.0)),
        ),
        (
            "温度",
            b.temperature_c
                .map_or("— (未報告)".into(), |t| format!("{t:.1} ℃")),
        ),
        ("固有 ID", or_dash(&b.unique_id)),
    ]
}

impl App {
    fn info_card(&mut self, ui: &mut egui::Ui, s: &Snapshot) {
        card(ui, "バッテリーの基本情報", |ui| {
            if s.batteries.len() > 1 {
                self.selected = self.selected.min(s.batteries.len() - 1);
                egui::ComboBox::from_id_salt("battery_select")
                    .selected_text(format!("バッテリー {}", self.selected + 1))
                    .show_ui(ui, |ui| {
                        for i in 0..s.batteries.len() {
                            ui.selectable_value(
                                &mut self.selected,
                                i,
                                format!("バッテリー {}", i + 1),
                            );
                        }
                    });
                ui.add_space(4.0);
            }
            let b = &s.batteries[self.selected.min(s.batteries.len() - 1)];
            kv_grid(ui, "info_grid", &battery_rows(b));
        });
    }

    fn settings_card(&mut self, ui: &mut egui::Ui, st: &mut Settings) {
        card(ui, "設定", |ui| {
            egui::Grid::new("settings_grid")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    ui.label("更新間隔");
                    egui::ComboBox::from_id_salt("interval")
                        .selected_text(interval_label(st.interval_min))
                        .show_ui(ui, |ui| {
                            for &m in INTERVALS {
                                ui.selectable_value(&mut st.interval_min, m, interval_label(m));
                            }
                        });
                    ui.end_row();

                    ui.label("トレイアイコン");
                    ui.vertical(|ui| {
                        ui.radio_value(&mut st.tray_mode, TrayMode::Health, "最大容量 (健全性 %)");
                        ui.radio_value(&mut st.tray_mode, TrayMode::Charge, "充電残量 (%)");
                    });
                    ui.end_row();

                    ui.label("残量低下の通知");
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut st.low_battery_notify, "");
                        ui.add_enabled(
                            st.low_battery_notify,
                            egui::Slider::new(&mut st.low_battery_threshold, 5..=50)
                                .suffix("% 以下で通知"),
                        );
                    });
                    ui.end_row();

                    ui.label("自動起動");
                    let mut a = self.autostart;
                    if ui
                        .checkbox(&mut a, "Windows の起動時にトレイで起動する")
                        .changed()
                    {
                        match settings::set_autostart(a) {
                            Ok(()) => {
                                self.autostart = a;
                                self.message = None;
                            }
                            Err(e) => self.message = Some(e),
                        }
                    }
                    ui.end_row();
                });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("🔄 今すぐ更新").clicked() {
                    post_tray(&self.shared, WM_APP_REFRESH);
                }
                if ui.button("トレイに格納").clicked() {
                    win::hide_window(self.gui_hwnd);
                }
            });
            if let Some(m) = &self.message {
                ui.colored_label(Color32::from_rgb(200, 60, 60), m);
            }
            ui.label(
                RichText::new(
                    "×で閉じてもトレイに常駐します。終了はトレイアイコンの右クリックメニューから。",
                )
                .small()
                .weak(),
            );
        });
    }
}
