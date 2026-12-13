//! トレイアイコン / ウィンドウアイコンの描画

use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;

use ab_glyph::{point, Font, FontVec, Glyph, PxScale, Rect, ScaleFont};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, HICON, ICONINFO};

pub type Rgb = [u8; 3];

pub const GRAY: Rgb = [110, 110, 110];
const GREEN: Rgb = [34, 150, 60];
const AMBER: Rgb = [210, 130, 0];
const RED: Rgb = [205, 50, 50];
const BLUE: Rgb = [30, 115, 210];

pub fn health_rgb(h: f64) -> Rgb {
    if h >= 80.0 {
        GREEN
    } else if h >= 60.0 {
        AMBER
    } else {
        RED
    }
}

pub fn charge_rgb(c: f64, charging: bool) -> Rgb {
    if charging {
        BLUE
    } else if c > 50.0 {
        GREEN
    } else if c > 20.0 {
        AMBER
    } else {
        RED
    }
}

/// 数字描画用の太字フォント (Segoe UI Bold など) を Windows のフォントフォルダから読む
pub fn load_font() -> Option<FontVec> {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    ["segoeuib.ttf", "arialbd.ttf", "segoeui.ttf", "arial.ttf"]
        .iter()
        .filter_map(|n| std::fs::read(format!("{dir}\\Fonts\\{n}")).ok())
        .find_map(|b| FontVec::try_from_vec(b).ok())
}

/// 角丸矩形の被覆率 (アンチエイリアス用、0.0..=1.0)
fn rect_cov(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) / 2.0;
    let cy = (y0 + y1) / 2.0;
    let qx = (px - cx).abs() - ((x1 - x0) / 2.0 - r);
    let qy = (py - cy).abs() - ((y1 - y0) / 2.0 - r);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    let d = (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r;
    (0.5 - d).clamp(0.0, 1.0)
}

fn blend(px: &mut [u8], i: usize, color: Rgb, a: f32) {
    if a <= 0.0 {
        return;
    }
    let dst_a = px[i + 3] as f32 / 255.0;
    let out_a = a + dst_a * (1.0 - a);
    for k in 0..3 {
        let d = px[i + k] as f32 * dst_a * (1.0 - a);
        px[i + k] = ((color[k] as f32 * a + d) / out_a).round() as u8;
    }
    px[i + 3] = (out_a * 255.0).round() as u8;
}

/// 色付きの角丸バッジに白い文字 (例: "86") を描いた RGBA を返す
pub fn render_badge(font: Option<&FontVec>, text: &str, bg: Rgb, size: u32) -> Vec<u8> {
    let s = size as usize;
    let w = size as f32;
    let mut px = vec![0u8; s * s * 4];
    let r = (w * 0.22).max(2.0);
    for y in 0..s {
        for x in 0..s {
            let a = rect_cov(x as f32 + 0.5, y as f32 + 0.5, 0.0, 0.0, w, w, r);
            blend(&mut px, (y * s + x) * 4, bg, a);
        }
    }
    if let Some(font) = font {
        draw_text(font, text, &mut px, size);
    }
    px
}

fn layout(font: &FontVec, text: &str, scale: f32) -> Vec<Glyph> {
    let sf = font.as_scaled(PxScale::from(scale));
    let mut caret = 0.0;
    let mut prev = None;
    let mut out = Vec::new();
    for c in text.chars() {
        let id = font.glyph_id(c);
        if let Some(p) = prev {
            caret += sf.kern(p, id);
        }
        out.push(id.with_scale_and_position(scale, point(caret, 0.0)));
        // 小さいアイコンに収めるため字間を少し詰める
        caret += sf.h_advance(id) * 0.92;
        prev = Some(id);
    }
    out
}

fn bounds(font: &FontVec, glyphs: &[Glyph]) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    for g in glyphs {
        if let Some(o) = font.outline_glyph(g.clone()) {
            let b = o.px_bounds();
            acc = Some(match acc {
                None => b,
                Some(a) => Rect {
                    min: point(a.min.x.min(b.min.x), a.min.y.min(b.min.y)),
                    max: point(a.max.x.max(b.max.x), a.max.y.max(b.max.y)),
                },
            });
        }
    }
    acc
}

fn draw_text(font: &FontVec, text: &str, px: &mut [u8], size: u32) {
    let w = size as f32;
    let base = 100.0;
    let Some(b) = bounds(font, &layout(font, text, base)) else {
        return;
    };
    // 幅と高さの両方に収まる最大サイズ
    let k = ((w * 0.92) / b.width()).min((w * 0.68) / b.height());
    let glyphs = layout(font, text, base * k);
    let Some(b) = bounds(font, &glyphs) else {
        return;
    };
    let off_x = ((w - b.width()) / 2.0 - b.min.x).round();
    let off_y = ((w - b.height()) / 2.0 - b.min.y).round();
    let s = size as i32;
    for mut g in glyphs {
        g.position.x += off_x;
        g.position.y += off_y;
        if let Some(o) = font.outline_glyph(g) {
            let pb = o.px_bounds();
            o.draw(|gx, gy, c| {
                let x = pb.min.x as i32 + gx as i32;
                let y = pb.min.y as i32 + gy as i32;
                if (0..s).contains(&x) && (0..s).contains(&y) {
                    blend(px, ((y * s + x) * 4) as usize, [255, 255, 255], c.min(1.0));
                }
            });
        }
    }
}

/// ウィンドウ用のバッテリー形アイコン
pub fn window_icon(size: u32) -> eframe::egui::IconData {
    let s = size as usize;
    let w = size as f32;
    let mut px = vec![0u8; s * s * 4];
    let (x0, y0, x1, y1) = (w * 0.06, w * 0.24, w * 0.84, w * 0.76);
    let t = w * 0.07;
    let fill_to = x0 + t * 1.6 + (x1 - x0 - t * 3.2) * 0.75;
    for y in 0..s {
        for x in 0..s {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let i = (y * s + x) * 4;
            let outer = rect_cov(fx, fy, x0, y0, x1, y1, w * 0.1);
            let inner = rect_cov(fx, fy, x0 + t, y0 + t, x1 - t, y1 - t, w * 0.04);
            blend(&mut px, i, [70, 70, 70], (outer - inner).max(0.0));
            let nub = rect_cov(fx, fy, x1 - 1.0, w * 0.38, w * 0.95, w * 0.62, w * 0.03);
            blend(&mut px, i, [70, 70, 70], nub);
            let level = rect_cov(
                fx,
                fy,
                x0 + t * 1.6,
                y0 + t * 1.6,
                fill_to,
                y1 - t * 1.6,
                w * 0.02,
            );
            blend(&mut px, i, GREEN, level);
        }
    }
    eframe::egui::IconData {
        rgba: px,
        width: size,
        height: size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 各サイズでバッジが描けること。ICON_DUMP にパスを指定すると、
    /// 拡大した見本を 24bit BMP で書き出す (目視確認用)。
    #[test]
    fn badge_renders() {
        let font = load_font();
        assert!(font.is_some(), "フォントが読めません");
        let samples = [("81", health_rgb(81.0)), ("100", charge_rgb(100.0, true)), ("7", charge_rgb(7.0, false)), ("?", GRAY)];
        let sizes = [16u32, 20, 24, 32];
        let zoom = 8usize;
        let cell = 32 * zoom + 8;
        let (w, h) = (cell * samples.len(), cell * sizes.len());
        let mut img = vec![[60u8, 60, 60]; w * h]; // 濃いグレー (ダークなタスクバー相当)
        for (si, &size) in sizes.iter().enumerate() {
            for (ti, (text, bg)) in samples.iter().enumerate() {
                let px = render_badge(font.as_ref(), text, *bg, size);
                assert!(px.chunks(4).any(|p| p[3] > 0));
                for y in 0..size as usize * zoom {
                    for x in 0..size as usize * zoom {
                        let i = ((y / zoom) * size as usize + x / zoom) * 4;
                        let a = px[i + 3] as f32 / 255.0;
                        let o = &mut img[(si * cell + y) * w + ti * cell + x];
                        for k in 0..3 {
                            o[k] = (px[i + k] as f32 * a + o[k] as f32 * (1.0 - a)) as u8;
                        }
                    }
                }
            }
        }
        if let Ok(path) = std::env::var("ICON_DUMP") {
            let row = (w * 3).div_ceil(4) * 4;
            let mut f = Vec::new();
            let size = 54 + row * h;
            f.extend_from_slice(b"BM");
            f.extend_from_slice(&(size as u32).to_le_bytes());
            f.extend_from_slice(&[0; 4]);
            f.extend_from_slice(&54u32.to_le_bytes());
            f.extend_from_slice(&40u32.to_le_bytes());
            f.extend_from_slice(&(w as i32).to_le_bytes());
            f.extend_from_slice(&(-(h as i32)).to_le_bytes());
            f.extend_from_slice(&1u16.to_le_bytes());
            f.extend_from_slice(&24u16.to_le_bytes());
            f.extend_from_slice(&[0; 24]);
            for y in 0..h {
                for x in 0..w {
                    let p = img[y * w + x];
                    f.extend_from_slice(&[p[2], p[1], p[0]]);
                }
                f.resize(f.len() + row - w * 3, 0);
            }
            std::fs::write(path, f).unwrap();
        }
    }
}

/// RGBA から HICON を作る。不要になったら DestroyIcon すること
pub unsafe fn create_hicon(rgba: &[u8], size: u32) -> HICON {
    let mut bmi: BITMAPINFO = zeroed();
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = size as i32;
    bmi.bmiHeader.biHeight = -(size as i32); // トップダウン
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let mut bits: *mut c_void = null_mut();
    let hdc = GetDC(null_mut());
    let color = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    ReleaseDC(null_mut(), hdc);
    if color.is_null() || bits.is_null() {
        return null_mut();
    }
    let n = (size * size) as usize;
    let dst = std::slice::from_raw_parts_mut(bits as *mut u8, n * 4);
    for i in 0..n {
        dst[i * 4] = rgba[i * 4 + 2];
        dst[i * 4 + 1] = rgba[i * 4 + 1];
        dst[i * 4 + 2] = rgba[i * 4];
        dst[i * 4 + 3] = rgba[i * 4 + 3];
    }
    let mask_bits = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
    let mask = CreateBitmap(size as i32, size as i32, 1, 1, mask_bits.as_ptr() as *const c_void);

    let ii = ICONINFO {
        fIcon: 1,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    let icon = CreateIconIndirect(&ii);
    DeleteObject(color);
    DeleteObject(mask);
    icon
}
