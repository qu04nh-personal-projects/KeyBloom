//! Cửa sổ Cài đặt phong cách Dark macOS (sidebar + grouped cards + pill toggles + segmented controls).

use crate::actions;
use crate::config::{self, Config, HotkeyEntry, RemapEntry};
use crate::hook;
use crate::island::{self, ToastKind};
use crate::keys::{combo_to_string, parse_combo, parse_key, vk_to_name};
use std::cell::RefCell;
use std::sync::Once;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS_NAME: PCWSTR = w!("KeyboardManagerSettingsDark");

const ID_EDIT_FROM: i32 = 201;
const ID_EDIT_TO: i32 = 202;
const ID_EDIT_KEYS: i32 = 301;
const ID_EDIT_CMD: i32 = 302;

const WM_CAP_FROM: u32 = WM_APP + 20;
const WM_CAP_TO: u32 = WM_APP + 21;
const WM_CAP_COMBO: u32 = WM_APP + 22;

const ACTION_KEYS: [&str; 5] = [
    "toggle_taskbar",
    "toggle_autohide",
    "reload",
    "quit",
    "run:",
];
const ACTION_SHORT_LABELS: [&str; 5] = ["Hide", "Auto-hide", "Reload", "Quit", "Run"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Remaps,
    Shortcuts,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureTarget {
    From,
    To,
    Combo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitAction {
    Close,
    Tab(Tab),
    ToggleEnabled,
    ToggleAutostart,
    ToggleTypeEffect,
    ToggleWaveEffect,
    TaskbarMode(u8),
    ReloadConfig,
    OpenConfigFile,
    SelectRemap(usize),
    DeleteRemap(usize),
    CaptureFrom,
    CaptureTo,
    SaveRemap,
    SelectHotkey(usize),
    DeleteHotkey(usize),
    CaptureCombo,
    SetHotkeyAction(usize),
    SaveHotkey,
    QuitApp,
}

#[derive(Clone)]
struct HitRegion {
    rect: RECT,
    action: HitAction,
}

struct EditBoxes {
    from: HWND,
    to: HWND,
    keys: HWND,
    cmd: HWND,
    dark_brush: HBRUSH,
    font: HFONT,
}

struct UiState {
    hwnd: HWND,
    dpi: i32,
    width: i32,
    height: i32,
    tab: Tab,
    remaps: Vec<RemapEntry>,
    hotkeys: Vec<HotkeyEntry>,
    selected_action_idx: usize,
    remap_scroll: usize,
    hotkey_scroll: usize,
    capturing: Option<CaptureTarget>,
    hover_idx: Option<usize>,
    hits: Vec<HitRegion>,
    status_note: Option<(String, bool)>,
    edits: EditBoxes,
}

thread_local! {
    static UI: RefCell<Option<UiState>> = const { RefCell::new(None) };
}

static REGISTER_ONCE: Once = Once::new();

#[inline]
fn scale(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn make_font(dpi: i32, pt: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -scale(pt, dpi),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            ANTIALIASED_QUALITY.0 as u32,
            DEFAULT_PITCH.0 as u32,
            w!("Segoe UI"),
        )
    }
}

fn get_edit_text(edit: HWND) -> String {
    if edit.0.is_null() {
        return String::new();
    }
    unsafe {
        let len = GetWindowTextLengthW(edit);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(edit, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize]).trim().to_string()
    }
}

fn set_edit_text(edit: HWND, text: &str) {
    if edit.0.is_null() {
        return;
    }
    let w = to_wide(text);
    unsafe {
        let _ = SetWindowTextW(edit, PCWSTR(w.as_ptr()));
    }
}

#[inline]
fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (255u32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

#[inline]
fn blend_px(dst: u32, r: u8, g: u8, b: u8, a: u8) -> u32 {
    if a == 0 {
        return dst;
    }
    if a == 255 {
        return rgb(r, g, b);
    }
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;
    let sa = a as u32;
    let inv = 255 - sa;
    let or = (r as u32 * sa + dr * inv + 127) / 255;
    let og = (g as u32 * sa + dg * inv + 127) / 255;
    let ob = (b as u32 * sa + db * inv + 127) / 255;
    (255u32 << 24) | (or << 16) | (og << 8) | ob
}

#[inline]
fn rr_sdf(px: f32, py: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5;
    let hy = (y1 - y0) * 0.5;
    let r = r.min(hx).min(hy);
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn fill_rr(
    pixels: &mut [u32],
    w: i32,
    h: i32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    r: f32,
    fill: (u8, u8, u8, u8),
    border: Option<(u8, u8, u8, u8)>,
) {
    let min_x = (x0 - 2).max(0);
    let max_x = (x1 + 2).min(w);
    let min_y = (y0 - 2).max(0);
    let max_y = (y1 + 2).min(h);
    let fx0 = x0 as f32;
    let fy0 = y0 as f32;
    let fx1 = x1 as f32;
    let fy1 = y1 as f32;

    for y in min_y..max_y {
        let py = y as f32 + 0.5;
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let d = rr_sdf(px, py, fx0, fy0, fx1, fy1, r);
            if d < 0.75 {
                let cov = (0.75 - d).clamp(0.0, 1.0);
                let idx = (y * w + x) as usize;
                let fa = (cov * fill.3 as f32) as u8;
                let mut c = blend_px(pixels[idx], fill.0, fill.1, fill.2, fa);
                if let Some((br, bg, bb, ba)) = border {
                    if d > -1.35 {
                        let bc = (1.0 - ((d + 0.35).abs() / 0.85)).clamp(0.0, 1.0);
                        c = blend_px(c, br, bg, bb, (bc * cov * ba as f32) as u8);
                    }
                }
                pixels[idx] = c;
            }
        }
    }
}

fn fill_circle(
    pixels: &mut [u32],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    r: f32,
    color: (u8, u8, u8, u8),
) {
    let min_x = (cx - r - 2.0).floor().max(0.0) as i32;
    let max_x = (cx + r + 2.0).ceil().min(w as f32) as i32;
    let min_y = (cy - r - 2.0).floor().max(0.0) as i32;
    let max_y = (cy + r + 2.0).ceil().min(h as f32) as i32;
    for y in min_y..max_y {
        let py = y as f32 + 0.5;
        for x in min_x..max_x {
            let px = x as f32 + 0.5;
            let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            if dist < r + 0.75 {
                let cov = (r + 0.75 - dist).clamp(0.0, 1.0);
                let idx = (y * w + x) as usize;
                pixels[idx] = blend_px(pixels[idx], color.0, color.1, color.2, (cov * color.3 as f32) as u8);
            }
        }
    }
}

fn draw_toggle(pixels: &mut [u32], w: i32, h: i32, x: i32, y: i32, dpi: i32, on: bool, hover: bool) -> RECT {
    let tw = scale(42, dpi);
    let th = scale(24, dpi);
    let track = if on {
        if hover { (56, 224, 108, 255) } else { (48, 209, 88, 255) }
    } else if hover {
        (72, 75, 86, 255)
    } else {
        (58, 60, 68, 255)
    };
    fill_rr(pixels, w, h, x, y, x + tw, y + th, th as f32 * 0.5, track, None);

    let knob_r = scale(9, dpi) as f32;
    let knob_cx = if on {
        (x + tw - scale(12, dpi)) as f32
    } else {
        (x + scale(12, dpi)) as f32
    };
    let knob_cy = y as f32 + th as f32 * 0.5;
    fill_circle(pixels, w, h, knob_cx, knob_cy + 1.0, knob_r + 0.5, (0, 0, 0, 48));
    fill_circle(pixels, w, h, knob_cx, knob_cy, knob_r, (255, 255, 255, 255));

    RECT { left: x, top: y, right: x + tw, bottom: y + th }
}

fn draw_sidebar_badge(pixels: &mut [u32], w: i32, h: i32, x: i32, y: i32, dpi: i32, tab: Tab) {
    let sz = scale(24, dpi);
    let r = scale(6, dpi) as f32;
    let color = match tab {
        Tab::General => (110, 114, 125, 255),
        Tab::Remaps => (34, 197, 94, 255),
        Tab::Shortcuts => (59, 130, 246, 255),
        Tab::About => (108, 112, 122, 255),
    };
    fill_rr(pixels, w, h, x, y, x + sz, y + sz, r, color, None);

    let cx = x as f32 + sz as f32 * 0.5;
    let cy = y as f32 + sz as f32 * 0.5;
    let s = sz as f32 / 24.0;
    match tab {
        Tab::General => {
            // Vòng bánh răng đơn giản
            fill_circle(pixels, w, h, cx, cy, 5.4 * s, (255, 255, 255, 235));
            fill_circle(pixels, w, h, cx, cy, 2.4 * s, (color.0, color.1, color.2, 255));
        }
        Tab::Remaps => {
            // Hai thanh mũi tên đối xứng
            let x0 = (cx - 5.5 * s) as i32;
            let x1 = (cx + 5.5 * s) as i32;
            let y1a = (cy - 3.2 * s) as i32;
            let y2a = (cy + 1.5 * s) as i32;
            let th = scale(2, dpi).max(2);
            fill_rr(pixels, w, h, x0, y1a, x1, y1a + th, 1.0, (255, 255, 255, 240), None);
            fill_rr(pixels, w, h, x0, y2a, x1, y2a + th, 1.0, (255, 255, 255, 240), None);
        }
        Tab::Shortcuts => {
            // Bàn phím nhỏ 2 hàng
            let x0 = (cx - 6.0 * s) as i32;
            let x1 = (cx + 6.0 * s) as i32;
            let y0 = (cy - 4.2 * s) as i32;
            let y1 = (cy + 4.2 * s) as i32;
            fill_rr(pixels, w, h, x0, y0, x1, y1, 2.0 * s, (255, 255, 255, 235), None);
            fill_rr(
                pixels,
                w,
                h,
                (cx - 3.5 * s) as i32,
                (cy + 1.0 * s) as i32,
                (cx + 3.5 * s) as i32,
                (cy + 2.8 * s) as i32,
                1.0,
                (color.0, color.1, color.2, 255),
                None,
            );
        }
        Tab::About => {
            // Chấm và thân chữ "i"
            fill_circle(pixels, w, h, cx, cy - 4.2 * s, 1.4 * s, (255, 255, 255, 245));
            fill_rr(
                pixels,
                w,
                h,
                (cx - 1.3 * s) as i32,
                (cy - 1.4 * s) as i32,
                (cx + 1.3 * s) as i32,
                (cy + 5.6 * s) as i32,
                1.2,
                (255, 255, 255, 245),
                None,
            );
        }
    }
}

struct TextCmd {
    rect: RECT,
    text: String,
    pt: i32,
    weight: i32,
    color: (u8, u8, u8),
    flags: u32,
}

fn render_texts(
    screen_dc: HDC,
    pixels: &mut [u32],
    w: i32,
    h: i32,
    dpi: i32,
    cmds: &[TextCmd],
) {
    unsafe {
        let dc_text = CreateCompatibleDC(screen_dc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0) else {
            let _ = DeleteDC(dc_text);
            return;
        };
        let old_bmp = SelectObject(dc_text, bmp);
        let len = (w * h) as usize;
        let tbuf = std::slice::from_raw_parts_mut(ptr as *mut u32, len);

        SetBkMode(dc_text, TRANSPARENT);
        SetTextColor(dc_text, COLORREF(0x00FF_FFFF));

        let f_12 = make_font(dpi, 12, FW_NORMAL.0 as i32);
        let f_13 = make_font(dpi, 13, FW_NORMAL.0 as i32);
        let f_13_semi = make_font(dpi, 13, FW_SEMIBOLD.0 as i32);
        let f_14 = make_font(dpi, 14, FW_NORMAL.0 as i32);
        let f_14_semi = make_font(dpi, 14, FW_SEMIBOLD.0 as i32);
        let f_22_bold = make_font(dpi, 22, FW_BOLD.0 as i32);

        for cmd in cmds {
            if cmd.text.is_empty() {
                continue;
            }
            let min_x = cmd.rect.left.max(0);
            let max_x = cmd.rect.right.min(w);
            let min_y = cmd.rect.top.max(0);
            let max_y = cmd.rect.bottom.min(h);
            if min_x >= max_x || min_y >= max_y {
                continue;
            }
            for y in min_y..max_y {
                let row = (y * w) as usize;
                tbuf[row + min_x as usize..row + max_x as usize].fill(0);
            }

            let font = match (cmd.pt, cmd.weight >= FW_BOLD.0 as i32, cmd.weight >= FW_SEMIBOLD.0 as i32) {
                (22, true, _) => f_22_bold,
                (12, _, _) => f_12,
                (13, _, true) => f_13_semi,
                (13, _, false) => f_13,
                (_, _, true) => f_14_semi,
                _ => f_14,
            };
            let old_f = SelectObject(dc_text, font);
            let mut rc = cmd.rect;
            let mut wide: Vec<u16> = cmd.text.encode_utf16().collect();
            DrawTextW(dc_text, &mut wide, &mut rc, DRAW_TEXT_FORMAT(cmd.flags | DT_NOPREFIX.0));
            let _ = SelectObject(dc_text, old_f);

            let (cr, cg, cb) = cmd.color;
            for y in min_y..max_y {
                let row = (y * w) as usize;
                for x in min_x..max_x {
                    let tp = tbuf[row + x as usize];
                    if (tp & 0x00FF_FFFF) != 0 {
                        let r = ((tp >> 16) & 0xFF) as u32;
                        let g = ((tp >> 8) & 0xFF) as u32;
                        let b = (tp & 0xFF) as u32;
                        let a = ((r * 77 + g * 150 + b * 29) >> 8).min(255) as u8;
                        pixels[row + x as usize] = blend_px(pixels[row + x as usize], cr, cg, cb, a);
                    }
                }
            }
        }

        let _ = DeleteObject(f_12);
        let _ = DeleteObject(f_13);
        let _ = DeleteObject(f_13_semi);
        let _ = DeleteObject(f_14);
        let _ = DeleteObject(f_14_semi);
        let _ = DeleteObject(f_22_bold);
        let _ = SelectObject(dc_text, old_bmp);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(dc_text);
    }
}

fn layout_edit_boxes(st: &UiState) {
    let s = |v: i32| scale(v, st.dpi);
    let side_w = s(224);
    let cx = side_w + s(28);
    let cw = st.width - cx - s(28);

    unsafe {
        let show_remap = st.tab == Tab::Remaps;
        let show_hotkey = st.tab == Tab::Shortcuts;
        let show_cmd = show_hotkey && st.selected_action_idx == 4;

        let _ = ShowWindow(st.edits.from, if show_remap { SW_SHOW } else { SW_HIDE });
        let _ = ShowWindow(st.edits.to, if show_remap { SW_SHOW } else { SW_HIDE });
        let _ = ShowWindow(st.edits.keys, if show_hotkey { SW_SHOW } else { SW_HIDE });
        let _ = ShowWindow(st.edits.cmd, if show_cmd { SW_SHOW } else { SW_HIDE });

        if show_remap {
            let card_y = s(362);
            let _ = MoveWindow(st.edits.from, cx + s(70), card_y + s(16), s(142), s(22), true);
            let _ = MoveWindow(st.edits.to, cx + s(70), card_y + s(60), s(142), s(22), true);
        }
        if show_hotkey {
            let card_y = s(344);
            let _ = MoveWindow(st.edits.keys, cx + s(70), card_y + s(16), s(162), s(22), true);
            if show_cmd {
                let _ = MoveWindow(st.edits.cmd, cx + s(86), card_y + s(104), cw - s(106), s(22), true);
            }
        }
    }
}

fn action_desc_en(action: &str) -> String {
    let trimmed = action.trim();
    if let Some(cmd) = trimmed.strip_prefix("run:") {
        return format!("Run: {}", cmd.trim());
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "toggle_taskbar" => "Hide / Show Taskbar".to_string(),
        "toggle_autohide" => "Toggle Taskbar Auto-hide".to_string(),
        "toggle_tray" => "Hide / Show System Tray".to_string(),
        "reload" => "Reload Configuration".to_string(),
        "quit" => "Quit KeyBloom".to_string(),
        _ => trimmed.to_string(),
    }
}

fn split_action_idx(action: &str) -> (usize, String) {
    let trimmed = action.trim();
    if let Some(cmd) = trimmed.strip_prefix("run:") {
        return (4, cmd.trim().to_string());
    }
    let idx = match trimmed.to_ascii_lowercase().as_str() {
        "toggle_taskbar" => 0,
        "toggle_autohide" => 1,
        "reload" => 2,
        "quit" => 3,
        _ => 0,
    };
    (idx, String::new())
}

fn paint_window(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(hwnd, &mut ps) };

    UI.with(|cell| {
        let mut opt = cell.borrow_mut();
        let Some(st) = opt.as_mut() else { return };

        let w = st.width;
        let h = st.height;
        let dpi = st.dpi;
        let s = |v: i32| scale(v, dpi);
        let side_w = s(224);

        st.hits.clear();
        let mut texts: Vec<TextCmd> = Vec::new();
        let hover = st.hover_idx;

        let mut push_hit = |rect: RECT, action: HitAction| -> bool {
            let idx = st.hits.len();
            st.hits.push(HitRegion { rect, action });
            hover == Some(idx)
        };

        unsafe {
            let mem_dc = CreateCompatibleDC(hdc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0) else {
                let _ = DeleteDC(mem_dc);
                return;
            };
            let old_bmp = SelectObject(mem_dc, bmp);
            let pixels = std::slice::from_raw_parts_mut(ptr as *mut u32, (w * h) as usize);

            // 1) Nền 2 cột macOS dark + vạch chia dọc
            let side_bg = rgb(18, 19, 22);
            let main_bg = rgb(27, 28, 32);
            let div_col = rgb(40, 42, 48);
            for y in 0..h {
                let row = (y * w) as usize;
                pixels[row..row + side_w as usize].fill(side_bg);
                pixels[row + side_w as usize] = div_col;
                pixels[row + side_w as usize + 1..row + w as usize].fill(main_bg);
            }

            // 2) Nút đóng đỏ góc trên trái
            let close_cx = s(24) as f32;
            let close_cy = s(24) as f32;
            let close_r = s(7) as f32;
            let close_rect = RECT {
                left: s(12),
                top: s(12),
                right: s(36),
                bottom: s(36),
            };
            let close_hov = push_hit(close_rect, HitAction::Close);
            fill_circle(
                pixels,
                w,
                h,
                close_cx,
                close_cy,
                close_r,
                if close_hov { (255, 110, 102, 255) } else { (255, 95, 87, 255) },
            );
            if close_hov {
                // Vẽ dấu × bằng SDF căn đúng tâm (close_cx, close_cy) thay vì DrawTextW bị lệch baseline
                let arm = s(3) as f32;
                let half_t = 0.72 * (dpi as f32 / 96.0);
                let x0 = ((close_cx - close_r).floor() as i32).max(0);
                let y0 = ((close_cy - close_r).floor() as i32).max(0);
                let x1 = ((close_cx + close_r).ceil() as i32).min(w - 1);
                let y1 = ((close_cy + close_r).ceil() as i32).min(h - 1);
                for py_i in y0..=y1 {
                    let dy = py_i as f32 + 0.5 - close_cy;
                    let row = (py_i * w) as usize;
                    for px_i in x0..=x1 {
                        let dx = px_i as f32 + 0.5 - close_cx;
                        let u = (dx + dy) * std::f32::consts::FRAC_1_SQRT_2;
                        let v = (-dx + dy) * std::f32::consts::FRAC_1_SQRT_2;
                        let d1 = (u.abs() - half_t).max(v.abs() - arm);
                        let d2 = (v.abs() - half_t).max(u.abs() - arm);
                        let d = d1.min(d2);
                        if d < 0.75 {
                            let cov = (0.75 - d).clamp(0.0, 1.0);
                            let idx = row + px_i as usize;
                            pixels[idx] = blend_px(pixels[idx], 68, 12, 10, (cov * 235.0) as u8);
                        }
                    }
                }
            }

            // 3) Sidebar items
            let nav_items: [(Tab, &str, i32); 4] = [
                (Tab::General, "General", s(58)),
                (Tab::Remaps, "Key Remaps", s(98)),
                (Tab::Shortcuts, "Shortcuts", s(138)),
                (Tab::About, "About", h - s(54)),
            ];
            for (tab, label, y) in nav_items {
                let row_rc = RECT {
                    left: s(12),
                    top: y,
                    right: side_w - s(12),
                    bottom: y + s(36),
                };
                let hov = push_hit(row_rc, HitAction::Tab(tab));
                let active = st.tab == tab;
                if active || hov {
                    let bg = if active { (44, 46, 53, 255) } else { (30, 32, 37, 255) };
                    fill_rr(
                        pixels,
                        w,
                        h,
                        row_rc.left,
                        row_rc.top,
                        row_rc.right,
                        row_rc.bottom,
                        s(8) as f32,
                        bg,
                        None,
                    );
                }
                draw_sidebar_badge(pixels, w, h, row_rc.left + s(8), row_rc.top + s(6), dpi, tab);
                texts.push(TextCmd {
                    rect: RECT {
                        left: row_rc.left + s(42),
                        top: row_rc.top,
                        right: row_rc.right - s(8),
                        bottom: row_rc.bottom,
                    },
                    text: label.to_string(),
                    pt: 14,
                    weight: if active { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
                    color: if active { (245, 246, 248) } else { (214, 217, 224) },
                    flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                });
            }

            // 4) Nội dung bên phải
            let cx = side_w + s(28);
            let cw = w - cx - s(28);

            let page_title = match st.tab {
                Tab::General => "General",
                Tab::Remaps => "Key Remaps",
                Tab::Shortcuts => "Shortcuts",
                Tab::About => "About",
            };
            texts.push(TextCmd {
                rect: RECT { left: cx, top: s(22), right: cx + cw, bottom: s(56) },
                text: page_title.to_string(),
                pt: 22,
                weight: FW_BOLD.0 as i32,
                color: (246, 247, 250),
                flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
            });

            let draw_card = |pixels: &mut [u32], y: i32, card_h: i32, dividers: &[i32]| {
                fill_rr(
                    pixels,
                    w,
                    h,
                    cx,
                    y,
                    cx + cw,
                    y + card_h,
                    s(10) as f32,
                    (36, 37, 42, 255),
                    Some((48, 50, 58, 255)),
                );
                for &dy in dividers {
                    let ly = y + dy;
                    if ly > 0 && ly < h {
                        let row = (ly * w) as usize;
                        pixels[row + (cx + s(16)) as usize..row + (cx + cw - s(16)) as usize]
                            .fill(rgb(47, 49, 56));
                    }
                }
            };

            let draw_pill_btn = |pixels: &mut [u32],
                                 texts: &mut Vec<TextCmd>,
                                 rc: RECT,
                                 label: &str,
                                 primary: bool,
                                 danger: bool,
                                 hov: bool| {
                let bg = if primary {
                    if hov { (52, 216, 100, 255) } else { (34, 197, 94, 255) }
                } else if danger {
                    if hov { (239, 68, 68, 255) } else { (185, 45, 50, 255) }
                } else if hov {
                    (66, 70, 80, 255)
                } else {
                    (50, 52, 60, 255)
                };
                fill_rr(pixels, w, h, rc.left, rc.top, rc.right, rc.bottom, s(7) as f32, bg, None);
                texts.push(TextCmd {
                    rect: rc,
                    text: label.to_string(),
                    pt: 13,
                    weight: if primary { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
                    color: if primary { (10, 20, 14) } else { (240, 242, 246) },
                    flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                });
            };

            match st.tab {
                Tab::General => {
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(74), right: cx + cw, bottom: s(94) },
                        text: "Behavior".to_string(),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let c1_y = s(98);
                    draw_card(pixels, c1_y, s(192), &[s(48), s(96), s(144)]);
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: c1_y, right: cx + cw - s(80), bottom: c1_y + s(48) },
                        text: "Enable KeyBloom".to_string(),
                        pt: 14,
                        weight: FW_NORMAL.0 as i32,
                        color: (240, 242, 246),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let t_en_rc = RECT {
                        left: cx + cw - s(58),
                        top: c1_y + s(12),
                        right: cx + cw - s(16),
                        bottom: c1_y + s(36),
                    };
                    let hov_en = push_hit(t_en_rc, HitAction::ToggleEnabled);
                    draw_toggle(pixels, w, h, t_en_rc.left, t_en_rc.top, dpi, !hook::is_paused(), hov_en);

                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: c1_y + s(48), right: cx + cw - s(80), bottom: c1_y + s(96) },
                        text: "Launch at Windows startup".to_string(),
                        pt: 14,
                        weight: FW_NORMAL.0 as i32,
                        color: (240, 242, 246),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let t_as_rc = RECT {
                        left: cx + cw - s(58),
                        top: c1_y + s(60),
                        right: cx + cw - s(16),
                        bottom: c1_y + s(84),
                    };
                    let hov_as = push_hit(t_as_rc, HitAction::ToggleAutostart);
                    draw_toggle(
                        pixels,
                        w,
                        h,
                        t_as_rc.left,
                        t_as_rc.top,
                        dpi,
                        actions::is_autostart_enabled(),
                        hov_as,
                    );

                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: c1_y + s(96), right: cx + cw - s(80), bottom: c1_y + s(144) },
                        text: "Type Garden effect (Christmas Pink)".to_string(),
                        pt: 14,
                        weight: FW_NORMAL.0 as i32,
                        color: (240, 242, 246),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let t_tg_rc = RECT {
                        left: cx + cw - s(58),
                        top: c1_y + s(108),
                        right: cx + cw - s(16),
                        bottom: c1_y + s(132),
                    };
                    let hov_tg = push_hit(t_tg_rc, HitAction::ToggleTypeEffect);
                    draw_toggle(
                        pixels,
                        w,
                        h,
                        t_tg_rc.left,
                        t_tg_rc.top,
                        dpi,
                        crate::type_garden::is_enabled(),
                        hov_tg,
                    );

                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: c1_y + s(144), right: cx + cw - s(80), bottom: c1_y + s(192) },
                        text: "Search wave turbulence around text".to_string(),
                        pt: 14,
                        weight: FW_NORMAL.0 as i32,
                        color: (240, 242, 246),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let t_wv_rc = RECT {
                        left: cx + cw - s(58),
                        top: c1_y + s(156),
                        right: cx + cw - s(16),
                        bottom: c1_y + s(180),
                    };
                    let hov_wv = push_hit(t_wv_rc, HitAction::ToggleWaveEffect);
                    draw_toggle(
                        pixels,
                        w,
                        h,
                        t_wv_rc.left,
                        t_wv_rc.top,
                        dpi,
                        crate::type_garden::is_wave_enabled(),
                        hov_wv,
                    );

                    // Taskbar Mode segmented card
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(308), right: cx + cw, bottom: s(328) },
                        text: "Taskbar".to_string(),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let c2_y = s(332);
                    draw_card(pixels, c2_y, s(52), &[]);
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: c2_y, right: cx + s(180), bottom: c2_y + s(52) },
                        text: "Taskbar mode".to_string(),
                        pt: 14,
                        weight: FW_NORMAL.0 as i32,
                        color: (240, 242, 246),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });

                    let seg_w = s(240);
                    let seg_x = cx + cw - seg_w - s(14);
                    let seg_y = c2_y + s(11);
                    let seg_h = s(30);
                    fill_rr(
                        pixels,
                        w,
                        h,
                        seg_x,
                        seg_y,
                        seg_x + seg_w,
                        seg_y + seg_h,
                        s(7) as f32,
                        (44, 46, 53, 255),
                        None,
                    );
                    let cur_mode = if actions::is_taskbar_hidden() {
                        2
                    } else if actions::is_autohide_enabled() {
                        1
                    } else {
                        0
                    };
                    let mode_labels = ["Normal", "Auto-hide", "Hidden"];
                    let each_w = seg_w / 3;
                    for (i, lbl) in mode_labels.iter().enumerate() {
                        let rc = RECT {
                            left: seg_x + (i as i32) * each_w + s(2),
                            top: seg_y + s(2),
                            right: seg_x + ((i as i32) + 1) * each_w - s(2),
                            bottom: seg_y + seg_h - s(2),
                        };
                        let hov = push_hit(rc, HitAction::TaskbarMode(i as u8));
                        let active = cur_mode == i;
                        if active || hov {
                            fill_rr(
                                pixels,
                                w,
                                h,
                                rc.left,
                                rc.top,
                                rc.right,
                                rc.bottom,
                                s(5) as f32,
                                if active { (88, 92, 102, 255) } else { (60, 63, 72, 255) },
                                None,
                            );
                        }
                        texts.push(TextCmd {
                            rect: rc,
                            text: (*lbl).to_string(),
                            pt: 13,
                            weight: if active { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
                            color: if active { (250, 251, 253) } else { (172, 176, 186) },
                            flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                    }

                    // Config card
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(402), right: cx + cw, bottom: s(422) },
                        text: "Configuration".to_string(),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let c3_y = s(426);
                    draw_card(pixels, c3_y, s(96), &[s(48)]);
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: c3_y, right: cx + cw - s(120), bottom: c3_y + s(48) },
                        text: "Reload config.toml".to_string(),
                        pt: 14,
                        weight: FW_NORMAL.0 as i32,
                        color: (240, 242, 246),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let rld_rc = RECT {
                        left: cx + cw - s(106),
                        top: c3_y + s(10),
                        right: cx + cw - s(14),
                        bottom: c3_y + s(38),
                    };
                    let hov_rld = push_hit(rld_rc, HitAction::ReloadConfig);
                    draw_pill_btn(pixels, &mut texts, rld_rc, "Reload", false, false, hov_rld);

                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: c3_y + s(48), right: cx + cw - s(120), bottom: c3_y + s(96) },
                        text: "Open config file in editor".to_string(),
                        pt: 14,
                        weight: FW_NORMAL.0 as i32,
                        color: (240, 242, 246),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let opn_rc = RECT {
                        left: cx + cw - s(106),
                        top: c3_y + s(58),
                        right: cx + cw - s(14),
                        bottom: c3_y + s(86),
                    };
                    let hov_opn = push_hit(opn_rc, HitAction::OpenConfigFile);
                    draw_pill_btn(pixels, &mut texts, opn_rc, "Open file", false, false, hov_opn);
                }
                Tab::Remaps => {
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(70), right: cx + cw, bottom: s(88) },
                        text: format!("Active Remappings ({})", st.remaps.len()),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });

                    let list_y = s(92);
                    let row_h = s(44);
                    let visible = 5usize;
                    let list_h = row_h * visible as i32;
                    let max_scroll = st.remaps.len().saturating_sub(visible);
                    if st.remap_scroll > max_scroll {
                        st.remap_scroll = max_scroll;
                    }
                    let divs: Vec<i32> = (1..visible).map(|i| row_h * i as i32).collect();
                    draw_card(pixels, list_y, list_h, &divs);

                    if st.remaps.is_empty() {
                        texts.push(TextCmd {
                            rect: RECT { left: cx, top: list_y, right: cx + cw, bottom: list_y + list_h },
                            text: "No remappings configured yet".to_string(),
                            pt: 13,
                            weight: FW_NORMAL.0 as i32,
                            color: (132, 136, 146),
                            flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                    } else {
                        for slot in 0..visible {
                            let idx = st.remap_scroll + slot;
                            let Some(r) = st.remaps.get(idx) else { break };
                            let ry = list_y + (slot as i32) * row_h;
                            let row_rc = RECT {
                                left: cx + s(4),
                                top: ry + s(2),
                                right: cx + cw - s(46),
                                bottom: ry + row_h - s(2),
                            };
                            if push_hit(row_rc, HitAction::SelectRemap(idx)) {
                                fill_rr(
                                    pixels,
                                    w,
                                    h,
                                    row_rc.left,
                                    row_rc.top,
                                    row_rc.right,
                                    row_rc.bottom,
                                    s(6) as f32,
                                    (44, 46, 54, 255),
                                    None,
                                );
                            }
                            // Key pill badges
                            let pill1 = RECT {
                                left: cx + s(16),
                                top: ry + s(9),
                                right: cx + s(130),
                                bottom: ry + s(35),
                            };
                            fill_rr(pixels, w, h, pill1.left, pill1.top, pill1.right, pill1.bottom, s(6) as f32, (48, 51, 60, 255), None);
                            texts.push(TextCmd {
                                rect: pill1,
                                text: r.from.clone(),
                                pt: 13,
                                weight: FW_SEMIBOLD.0 as i32,
                                color: (242, 244, 248),
                                flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                            });
                            texts.push(TextCmd {
                                rect: RECT { left: cx + s(134), top: ry, right: cx + s(162), bottom: ry + row_h },
                                text: "→".to_string(),
                                pt: 14,
                                weight: FW_NORMAL.0 as i32,
                                color: (138, 142, 154),
                                flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                            });
                            let pill2 = RECT {
                                left: cx + s(166),
                                top: ry + s(9),
                                right: cx + s(280),
                                bottom: ry + s(35),
                            };
                            fill_rr(pixels, w, h, pill2.left, pill2.top, pill2.right, pill2.bottom, s(6) as f32, (34, 62, 48, 255), None);
                            texts.push(TextCmd {
                                rect: pill2,
                                text: r.to.clone(),
                                pt: 13,
                                weight: FW_SEMIBOLD.0 as i32,
                                color: (134, 239, 172),
                                flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                            });

                            let del_rc = RECT {
                                left: cx + cw - s(40),
                                top: ry + s(9),
                                right: cx + cw - s(14),
                                bottom: ry + s(35),
                            };
                            let del_hov = push_hit(del_rc, HitAction::DeleteRemap(idx));
                            if del_hov {
                                fill_rr(pixels, w, h, del_rc.left, del_rc.top, del_rc.right, del_rc.bottom, s(6) as f32, (95, 38, 42, 255), None);
                            }
                            texts.push(TextCmd {
                                rect: del_rc,
                                text: "×".to_string(),
                                pt: 14,
                                weight: FW_BOLD.0 as i32,
                                color: if del_hov { (252, 165, 165) } else { (140, 144, 154) },
                                flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                            });
                        }
                    }

                    // Editor card
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(336), right: cx + cw, bottom: s(356) },
                        text: "Add or Update".to_string(),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let ed_y = s(362);
                    draw_card(pixels, ed_y, s(142), &[s(46), s(92)]);

                    // Row 1: From
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: ed_y, right: cx + s(68), bottom: ed_y + s(46) },
                        text: "From".to_string(),
                        pt: 13,
                        weight: FW_NORMAL.0 as i32,
                        color: (200, 204, 214),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    fill_rr(pixels, w, h, cx + s(64), ed_y + s(10), cx + s(218), ed_y + s(38), s(6) as f32, (24, 25, 29, 255), Some((54, 56, 66, 255)));
                    let cap_from_rc = RECT { left: cx + s(228), top: ed_y + s(10), right: cx + s(324), bottom: ed_y + s(38) };
                    let hov_cf = push_hit(cap_from_rc, HitAction::CaptureFrom);
                    let cap_from_lbl = if st.capturing == Some(CaptureTarget::From) { "Press key..." } else { "Capture" };
                    draw_pill_btn(pixels, &mut texts, cap_from_rc, cap_from_lbl, false, false, hov_cf);

                    // Row 2: To
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: ed_y + s(46), right: cx + s(68), bottom: ed_y + s(92) },
                        text: "To".to_string(),
                        pt: 13,
                        weight: FW_NORMAL.0 as i32,
                        color: (200, 204, 214),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    fill_rr(pixels, w, h, cx + s(64), ed_y + s(54), cx + s(218), ed_y + s(82), s(6) as f32, (24, 25, 29, 255), Some((54, 56, 66, 255)));
                    let cap_to_rc = RECT { left: cx + s(228), top: ed_y + s(54), right: cx + s(324), bottom: ed_y + s(82) };
                    let hov_ct = push_hit(cap_to_rc, HitAction::CaptureTo);
                    let cap_to_lbl = if st.capturing == Some(CaptureTarget::To) { "Press key..." } else { "Capture" };
                    draw_pill_btn(pixels, &mut texts, cap_to_rc, cap_to_lbl, false, false, hov_ct);

                    // Row 3: Status note + Save & Apply
                    if let Some((msg, is_err)) = &st.status_note {
                        texts.push(TextCmd {
                            rect: RECT { left: cx + s(16), top: ed_y + s(92), right: cx + cw - s(140), bottom: ed_y + s(142) },
                            text: msg.clone(),
                            pt: 12,
                            weight: FW_NORMAL.0 as i32,
                            color: if *is_err { (248, 113, 113) } else { (134, 239, 172) },
                            flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0 | DT_END_ELLIPSIS.0,
                        });
                    }
                    let save_rc = RECT { left: cx + cw - s(134), top: ed_y + s(103), right: cx + cw - s(14), bottom: ed_y + s(133) };
                    let hov_sv = push_hit(save_rc, HitAction::SaveRemap);
                    draw_pill_btn(pixels, &mut texts, save_rc, "Save & Apply", true, false, hov_sv);
                }
                Tab::Shortcuts => {
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(70), right: cx + cw, bottom: s(88) },
                        text: format!("Active Shortcuts ({})", st.hotkeys.len()),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });

                    let list_y = s(92);
                    let row_h = s(44);
                    let visible = 5usize;
                    let list_h = row_h * visible as i32;
                    let max_scroll = st.hotkeys.len().saturating_sub(visible);
                    if st.hotkey_scroll > max_scroll {
                        st.hotkey_scroll = max_scroll;
                    }
                    let divs: Vec<i32> = (1..visible).map(|i| row_h * i as i32).collect();
                    draw_card(pixels, list_y, list_h, &divs);

                    for slot in 0..visible {
                        let idx = st.hotkey_scroll + slot;
                        let Some(hk) = st.hotkeys.get(idx) else { break };
                        let ry = list_y + (slot as i32) * row_h;
                        let row_rc = RECT {
                            left: cx + s(4),
                            top: ry + s(2),
                            right: cx + cw - s(46),
                            bottom: ry + row_h - s(2),
                        };
                        if push_hit(row_rc, HitAction::SelectHotkey(idx)) {
                            fill_rr(pixels, w, h, row_rc.left, row_rc.top, row_rc.right, row_rc.bottom, s(6) as f32, (44, 46, 54, 255), None);
                        }

                        let kpill = RECT {
                            left: cx + s(16),
                            top: ry + s(9),
                            right: cx + s(154),
                            bottom: ry + s(35),
                        };
                        fill_rr(pixels, w, h, kpill.left, kpill.top, kpill.right, kpill.bottom, s(6) as f32, (42, 54, 78, 255), None);
                        texts.push(TextCmd {
                            rect: kpill,
                            text: hk.keys.clone(),
                            pt: 13,
                            weight: FW_SEMIBOLD.0 as i32,
                            color: (147, 197, 253),
                            flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                        texts.push(TextCmd {
                            rect: RECT { left: cx + s(166), top: ry, right: cx + cw - s(50), bottom: ry + row_h },
                            text: action_desc_en(&hk.action),
                            pt: 13,
                            weight: FW_NORMAL.0 as i32,
                            color: (224, 227, 234),
                            flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0 | DT_END_ELLIPSIS.0,
                        });

                        let del_rc = RECT {
                            left: cx + cw - s(40),
                            top: ry + s(9),
                            right: cx + cw - s(14),
                            bottom: ry + s(35),
                        };
                        let del_hov = push_hit(del_rc, HitAction::DeleteHotkey(idx));
                        if del_hov {
                            fill_rr(pixels, w, h, del_rc.left, del_rc.top, del_rc.right, del_rc.bottom, s(6) as f32, (95, 38, 42, 255), None);
                        }
                        texts.push(TextCmd {
                            rect: del_rc,
                            text: "×".to_string(),
                            pt: 14,
                            weight: FW_BOLD.0 as i32,
                            color: if del_hov { (252, 165, 165) } else { (140, 144, 154) },
                            flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                    }

                    // Editor card
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(320), right: cx + cw, bottom: s(340) },
                        text: "Add or Update".to_string(),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let ed_y = s(344);
                    let show_cmd = st.selected_action_idx == 4;
                    let card_h = if show_cmd { s(184) } else { s(140) };
                    let divs = if show_cmd { vec![s(46), s(92), s(138)] } else { vec![s(46), s(92)] };
                    draw_card(pixels, ed_y, card_h, &divs);

                    // Row 1: Keys + Record
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: ed_y, right: cx + s(66), bottom: ed_y + s(46) },
                        text: "Keys".to_string(),
                        pt: 13,
                        weight: FW_NORMAL.0 as i32,
                        color: (200, 204, 214),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    fill_rr(pixels, w, h, cx + s(64), ed_y + s(10), cx + s(238), ed_y + s(38), s(6) as f32, (24, 25, 29, 255), Some((54, 56, 66, 255)));
                    let rec_rc = RECT { left: cx + s(248), top: ed_y + s(10), right: cx + s(352), bottom: ed_y + s(38) };
                    let hov_rec = push_hit(rec_rc, HitAction::CaptureCombo);
                    let rec_lbl = if st.capturing == Some(CaptureTarget::Combo) { "Press combo..." } else { "Record" };
                    draw_pill_btn(pixels, &mut texts, rec_rc, rec_lbl, false, false, hov_rec);

                    // Row 2: Action segmented control
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(16), top: ed_y + s(46), right: cx + s(68), bottom: ed_y + s(92) },
                        text: "Action".to_string(),
                        pt: 13,
                        weight: FW_NORMAL.0 as i32,
                        color: (200, 204, 214),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let seg_x = cx + s(68);
                    let seg_w = cw - s(82);
                    let seg_y = ed_y + s(55);
                    let seg_h = s(28);
                    fill_rr(pixels, w, h, seg_x, seg_y, seg_x + seg_w, seg_y + seg_h, s(7) as f32, (44, 46, 53, 255), None);
                    let each_w = seg_w / 5;
                    for (i, lbl) in ACTION_SHORT_LABELS.iter().enumerate() {
                        let rc = RECT {
                            left: seg_x + (i as i32) * each_w + s(2),
                            top: seg_y + s(2),
                            right: seg_x + ((i as i32) + 1) * each_w - s(2),
                            bottom: seg_y + seg_h - s(2),
                        };
                        let hov = push_hit(rc, HitAction::SetHotkeyAction(i));
                        let active = st.selected_action_idx == i;
                        if active || hov {
                            fill_rr(
                                pixels,
                                w,
                                h,
                                rc.left,
                                rc.top,
                                rc.right,
                                rc.bottom,
                                s(5) as f32,
                                if active { (88, 92, 102, 255) } else { (60, 63, 72, 255) },
                                None,
                            );
                        }
                        texts.push(TextCmd {
                            rect: rc,
                            text: (*lbl).to_string(),
                            pt: 12,
                            weight: if active { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
                            color: if active { (250, 251, 253) } else { (172, 176, 186) },
                            flags: DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                    }

                    // Row 3: Command (when Run selected)
                    if show_cmd {
                        texts.push(TextCmd {
                            rect: RECT { left: cx + s(16), top: ed_y + s(92), right: cx + s(82), bottom: ed_y + s(138) },
                            text: "Command".to_string(),
                            pt: 13,
                            weight: FW_NORMAL.0 as i32,
                            color: (200, 204, 214),
                            flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                        fill_rr(pixels, w, h, cx + s(80), ed_y + s(100), cx + cw - s(14), ed_y + s(128), s(6) as f32, (24, 25, 29, 255), Some((54, 56, 66, 255)));
                    }

                    // Bottom Save row
                    let footer_y = ed_y + if show_cmd { s(138) } else { s(92) };
                    if let Some((msg, is_err)) = &st.status_note {
                        texts.push(TextCmd {
                            rect: RECT { left: cx + s(16), top: footer_y, right: cx + cw - s(140), bottom: footer_y + s(46) },
                            text: msg.clone(),
                            pt: 12,
                            weight: FW_NORMAL.0 as i32,
                            color: if *is_err { (248, 113, 113) } else { (134, 239, 172) },
                            flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0 | DT_END_ELLIPSIS.0,
                        });
                    }
                    let save_rc = RECT { left: cx + cw - s(134), top: footer_y + s(8), right: cx + cw - s(14), bottom: footer_y + s(38) };
                    let hov_sv = push_hit(save_rc, HitAction::SaveHotkey);
                    draw_pill_btn(pixels, &mut texts, save_rc, "Save & Apply", true, false, hov_sv);
                }
                Tab::About => {
                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(74), right: cx + cw, bottom: s(94) },
                        text: "Application".to_string(),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let c1_y = s(98);
                    draw_card(pixels, c1_y, s(192), &[s(48), s(96), s(144)]);
                    let rows: [(&str, String); 3] = [
                        ("Version", "0.1.0".to_string()),
                        ("Active rules", format!("{} remaps • {} shortcuts", st.remaps.len(), st.hotkeys.len())),
                        ("Config file", config::config_path().display().to_string()),
                    ];
                    for (i, (k, v)) in rows.iter().enumerate() {
                        let ry = c1_y + (i as i32) * s(48);
                        texts.push(TextCmd {
                            rect: RECT { left: cx + s(16), top: ry, right: cx + s(120), bottom: ry + s(48) },
                            text: (*k).to_string(),
                            pt: 14,
                            weight: FW_NORMAL.0 as i32,
                            color: (240, 242, 246),
                            flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                        texts.push(TextCmd {
                            rect: RECT { left: cx + s(124), top: ry, right: cx + cw - s(16), bottom: ry + s(48) },
                            text: v.clone(),
                            pt: 13,
                            weight: FW_NORMAL.0 as i32,
                            color: (156, 160, 170),
                            flags: DT_RIGHT.0 | DT_VCENTER.0 | DT_SINGLELINE.0 | DT_END_ELLIPSIS.0,
                        });
                    }

                    texts.push(TextCmd {
                        rect: RECT { left: cx + s(4), top: s(260), right: cx + cw, bottom: s(280) },
                        text: "Quick Reference".to_string(),
                        pt: 12,
                        weight: FW_NORMAL.0 as i32,
                        color: (142, 146, 156),
                        flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                    });
                    let c2_y = s(284);
                    draw_card(pixels, c2_y, s(144), &[s(48), s(96)]);
                    let refs = [
                        ("Ctrl + Alt + T", "Hide / Show Taskbar"),
                        ("Ctrl + Alt + H", "Toggle Taskbar Auto-hide"),
                        ("Ctrl + Alt + R / Q", "Reload config / Quit app"),
                    ];
                    for (i, (k, v)) in refs.iter().enumerate() {
                        let ry = c2_y + (i as i32) * s(48);
                        texts.push(TextCmd {
                            rect: RECT { left: cx + s(16), top: ry, right: cx + s(170), bottom: ry + s(48) },
                            text: (*k).to_string(),
                            pt: 13,
                            weight: FW_SEMIBOLD.0 as i32,
                            color: (147, 197, 253),
                            flags: DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                        texts.push(TextCmd {
                            rect: RECT { left: cx + s(170), top: ry, right: cx + cw - s(16), bottom: ry + s(48) },
                            text: (*v).to_string(),
                            pt: 13,
                            weight: FW_NORMAL.0 as i32,
                            color: (206, 210, 218),
                            flags: DT_RIGHT.0 | DT_VCENTER.0 | DT_SINGLELINE.0,
                        });
                    }

                    let quit_rc = RECT { left: cx + cw - s(168), top: h - s(54), right: cx + cw, bottom: h - s(22) };
                    let hov_q = push_hit(quit_rc, HitAction::QuitApp);
                    draw_pill_btn(pixels, &mut texts, quit_rc, "Quit KeyBloom", false, true, hov_q);
                }
            }

            render_texts(hdc, pixels, w, h, dpi, &texts);
            let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);

            let _ = SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mem_dc);
        }
    });

    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn persist_and_apply(remaps: &[RemapEntry], hotkeys: &[HotkeyEntry]) -> Result<(), String> {
    let cfg = config::save(remaps, hotkeys)?;
    hook::set_config(cfg);
    island::show_toast(ToastKind::Success, "Configuration saved & applied");
    Ok(())
}

fn handle_hit(hwnd: HWND, action: HitAction) {
    match action {
        HitAction::Close => {
            hook::stop_capture();
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.capturing = None;
                }
            });
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        HitAction::Tab(tab) => {
            hook::stop_capture();
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.tab = tab;
                    st.capturing = None;
                    st.status_note = None;
                    st.hover_idx = None;
                    layout_edit_boxes(st);
                }
            });
            invalidate(hwnd);
        }
        HitAction::ToggleEnabled => {
            let next = !hook::is_paused();
            hook::set_paused(next);
            crate::tray::refresh_icon_and_tip();
            island::show_toast(
                if next { ToastKind::Warning } else { ToastKind::Success },
                if next { "Hotkeys paused" } else { "Hotkeys resumed" },
            );
            invalidate(hwnd);
        }
        HitAction::ToggleAutostart => {
            let next = !actions::is_autostart_enabled();
            if let Err(e) = actions::set_autostart(next) {
                island::show_toast(ToastKind::Error, &e);
            } else {
                island::show_toast(
                    ToastKind::Info,
                    if next { "Startup with Windows enabled" } else { "Startup with Windows disabled" },
                );
            }
            invalidate(hwnd);
        }
        HitAction::ToggleTypeEffect => {
            let next = !crate::type_garden::is_enabled();
            crate::type_garden::set_enabled(next);
            let pair = UI.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|st| (st.remaps.clone(), st.hotkeys.clone()))
            });
            if let Some((remaps, hotkeys)) = pair {
                if let Ok(cfg) = config::save_with_effects(next, crate::type_garden::is_wave_enabled(), &remaps, &hotkeys) {
                    hook::set_config(cfg);
                }
            }
            island::show_toast(
                ToastKind::Info,
                if next {
                    "Type Garden effect enabled"
                } else {
                    "Type Garden effect disabled"
                },
            );
            invalidate(hwnd);
        }
        HitAction::ToggleWaveEffect => {
            let next = !crate::type_garden::is_wave_enabled();
            crate::type_garden::set_wave_enabled(next);
            let pair = UI.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|st| (st.remaps.clone(), st.hotkeys.clone()))
            });
            if let Some((remaps, hotkeys)) = pair {
                if let Ok(cfg) = config::save_with_effects(crate::type_garden::is_enabled(), next, &remaps, &hotkeys) {
                    hook::set_config(cfg);
                }
            }
            island::show_toast(
                ToastKind::Info,
                if next {
                    "Search wave turbulence enabled"
                } else {
                    "Search wave turbulence disabled"
                },
            );
            invalidate(hwnd);
        }
        HitAction::TaskbarMode(mode) => {
            match mode {
                0 => {
                    actions::restore_taskbar();
                    island::show_toast(ToastKind::Success, "Taskbar shown");
                }
                1 => {
                    let on = actions::toggle_autohide();
                    if !on {
                        let _ = actions::toggle_autohide();
                    }
                    island::show_toast(ToastKind::Info, "Taskbar auto-hide enabled");
                }
                2 => {
                    if !actions::is_taskbar_hidden() {
                        actions::toggle_taskbar();
                    }
                    island::show_toast(ToastKind::Warning, "Taskbar hidden");
                }
                _ => {}
            }
            invalidate(hwnd);
        }
        HitAction::ReloadConfig => match config::load() {
            Ok(cfg) => {
                hook::set_config(cfg.clone());
                sync_from_config(&cfg);
                island::show_toast(ToastKind::Success, "Config reloaded");
            }
            Err(e) => island::show_toast(ToastKind::Error, &format!("Config error: {e}")),
        },
        HitAction::OpenConfigFile => actions::open_config_file(),
        HitAction::SelectRemap(idx) => {
            UI.with(|c| {
                if let Some(st) = c.borrow().as_ref() {
                    if let Some(r) = st.remaps.get(idx) {
                        set_edit_text(st.edits.from, &r.from);
                        set_edit_text(st.edits.to, &r.to);
                    }
                }
            });
        }
        HitAction::DeleteRemap(idx) => {
            let res = UI.with(|c| {
                let mut opt = c.borrow_mut();
                let st = opt.as_mut()?;
                if idx >= st.remaps.len() {
                    return None;
                }
                let removed = st.remaps.remove(idx);
                if let Err(e) = persist_and_apply(&st.remaps, &st.hotkeys) {
                    st.remaps.insert(idx, removed);
                    st.status_note = Some((e, true));
                } else {
                    st.status_note = Some(("Remap removed".to_string(), false));
                }
                Some(())
            });
            if res.is_some() {
                invalidate(hwnd);
            }
        }
        HitAction::CaptureFrom => {
            let toggle_off = UI.with(|c| c.borrow().as_ref().and_then(|s| s.capturing) == Some(CaptureTarget::From));
            hook::stop_capture();
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.capturing = if toggle_off { None } else { Some(CaptureTarget::From) };
                }
            });
            if !toggle_off {
                hook::start_capture(hwnd, WM_CAP_FROM, false);
            }
            invalidate(hwnd);
        }
        HitAction::CaptureTo => {
            let toggle_off = UI.with(|c| c.borrow().as_ref().and_then(|s| s.capturing) == Some(CaptureTarget::To));
            hook::stop_capture();
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.capturing = if toggle_off { None } else { Some(CaptureTarget::To) };
                }
            });
            if !toggle_off {
                hook::start_capture(hwnd, WM_CAP_TO, false);
            }
            invalidate(hwnd);
        }
        HitAction::SaveRemap => {
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    let from_s = get_edit_text(st.edits.from);
                    let to_s = get_edit_text(st.edits.to);
                    let Some(from_vk) = parse_key(&from_s) else {
                        st.status_note = Some((format!("Invalid key '{from_s}'"), true));
                        return;
                    };
                    if parse_key(&to_s).is_none() {
                        st.status_note = Some((format!("Invalid key '{to_s}'"), true));
                        return;
                    }
                    let backup = st.remaps.clone();
                    if let Some(ex) = st.remaps.iter_mut().find(|r| parse_key(&r.from) == Some(from_vk)) {
                        ex.from = from_s;
                        ex.to = to_s;
                    } else {
                        st.remaps.push(RemapEntry { from: from_s, to: to_s });
                    }
                    match persist_and_apply(&st.remaps, &st.hotkeys) {
                        Ok(()) => st.status_note = Some(("Saved & applied".to_string(), false)),
                        Err(e) => {
                            st.remaps = backup;
                            st.status_note = Some((e, true));
                        }
                    }
                }
            });
            invalidate(hwnd);
        }
        HitAction::SelectHotkey(idx) => {
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if let Some(hk) = st.hotkeys.get(idx).cloned() {
                        set_edit_text(st.edits.keys, &hk.keys);
                        let (aidx, cmd) = split_action_idx(&hk.action);
                        st.selected_action_idx = aidx;
                        set_edit_text(st.edits.cmd, &cmd);
                        layout_edit_boxes(st);
                    }
                }
            });
            invalidate(hwnd);
        }
        HitAction::DeleteHotkey(idx) => {
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if idx < st.hotkeys.len() {
                        let removed = st.hotkeys.remove(idx);
                        if let Err(e) = persist_and_apply(&st.remaps, &st.hotkeys) {
                            st.hotkeys.insert(idx, removed);
                            st.status_note = Some((e, true));
                        } else {
                            st.status_note = Some(("Shortcut removed".to_string(), false));
                        }
                    }
                }
            });
            invalidate(hwnd);
        }
        HitAction::CaptureCombo => {
            let toggle_off = UI.with(|c| c.borrow().as_ref().and_then(|s| s.capturing) == Some(CaptureTarget::Combo));
            hook::stop_capture();
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.capturing = if toggle_off { None } else { Some(CaptureTarget::Combo) };
                }
            });
            if !toggle_off {
                hook::start_capture(hwnd, WM_CAP_COMBO, true);
            }
            invalidate(hwnd);
        }
        HitAction::SetHotkeyAction(idx) => {
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.selected_action_idx = idx;
                    layout_edit_boxes(st);
                }
            });
            invalidate(hwnd);
        }
        HitAction::SaveHotkey => {
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    let keys_s = get_edit_text(st.edits.keys);
                    let (mods, vk) = match parse_combo(&keys_s) {
                        Ok(v) => v,
                        Err(e) => {
                            st.status_note = Some((e, true));
                            return;
                        }
                    };
                    let action_str = match st.selected_action_idx {
                        0..=3 => ACTION_KEYS[st.selected_action_idx].to_string(),
                        4 => {
                            let cmd = get_edit_text(st.edits.cmd);
                            if cmd.is_empty() {
                                st.status_note = Some(("Enter a command for Run action".to_string(), true));
                                return;
                            }
                            format!("run:{cmd}")
                        }
                        _ => return,
                    };
                    let backup = st.hotkeys.clone();
                    if let Some(ex) = st
                        .hotkeys
                        .iter_mut()
                        .find(|h| parse_combo(&h.keys).ok() == Some((mods, vk)))
                    {
                        ex.keys = keys_s;
                        ex.action = action_str;
                    } else {
                        st.hotkeys.push(HotkeyEntry { keys: keys_s, action: action_str });
                    }
                    match persist_and_apply(&st.remaps, &st.hotkeys) {
                        Ok(()) => st.status_note = Some(("Saved & applied".to_string(), false)),
                        Err(e) => {
                            st.hotkeys = backup;
                            st.status_note = Some((e, true));
                        }
                    }
                }
            });
            invalidate(hwnd);
        }
        HitAction::QuitApp => unsafe {
            PostQuitMessage(0);
        },
    }
}

fn hit_test(x: i32, y: i32) -> Option<(usize, HitAction)> {
    UI.with(|cell| {
        let opt = cell.borrow();
        let st = opt.as_ref()?;
        for (i, h) in st.hits.iter().enumerate().rev() {
            if x >= h.rect.left && x < h.rect.right && y >= h.rect.top && y < h.rect.bottom {
                return Some((i, h.action));
            }
        }
        None
    })
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint_window(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let new_hover = hit_test(x, y).map(|(i, _)| i);
            let changed = UI.with(|cell| {
                let mut opt = cell.borrow_mut();
                if let Some(st) = opt.as_mut() {
                    if st.hover_idx != new_hover {
                        st.hover_idx = new_hover;
                        return true;
                    }
                }
                false
            });
            if changed {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some((_, action)) = hit_test(x, y) {
                let _ = SetFocus(hwnd);
                handle_hit(hwnd, action);
            } else {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let changed = UI.with(|cell| {
                let mut opt = cell.borrow_mut();
                let Some(st) = opt.as_mut() else { return false };
                match st.tab {
                    Tab::Remaps => {
                        let max_s = st.remaps.len().saturating_sub(5);
                        let prev = st.remap_scroll;
                        if delta < 0 && st.remap_scroll < max_s {
                            st.remap_scroll += 1;
                        } else if delta > 0 && st.remap_scroll > 0 {
                            st.remap_scroll -= 1;
                        }
                        prev != st.remap_scroll
                    }
                    Tab::Shortcuts => {
                        let max_s = st.hotkeys.len().saturating_sub(5);
                        let prev = st.hotkey_scroll;
                        if delta < 0 && st.hotkey_scroll < max_s {
                            st.hotkey_scroll += 1;
                        } else if delta > 0 && st.hotkey_scroll > 0 {
                            st.hotkey_scroll -= 1;
                        }
                        prev != st.hotkey_scroll
                    }
                    _ => false,
                }
            });
            if changed {
                invalidate(hwnd);
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut _);
            SetTextColor(hdc, COLORREF(0x00F4_F4F6));
            SetBkColor(hdc, COLORREF(0x001D_1918));
            let br = UI.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|s| s.edits.dark_brush.0 as isize)
                    .unwrap_or(0)
            });
            LRESULT(br)
        }
        WM_CAP_FROM => {
            let vk = wparam.0 as u32;
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    set_edit_text(st.edits.from, &vk_to_name(vk));
                    st.capturing = None;
                }
            });
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_CAP_TO => {
            let vk = wparam.0 as u32;
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    set_edit_text(st.edits.to, &vk_to_name(vk));
                    st.capturing = None;
                }
            });
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_CAP_COMBO => {
            let vk = wparam.0 as u32;
            let mods = (lparam.0 & 0xFF) as u8;
            UI.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    set_edit_text(st.edits.keys, &combo_to_string(mods, vk));
                    st.capturing = None;
                }
            });
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            if id == 2 {
                handle_hit(hwnd, HitAction::Close);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            handle_hit(hwnd, HitAction::Close);
            LRESULT(0)
        }
        WM_DESTROY => {
            UI.with(|cell| {
                if let Some(st) = cell.borrow_mut().take() {
                    let _ = DeleteObject(st.edits.dark_brush);
                    let _ = DeleteObject(st.edits.font);
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn ensure_class() {
    REGISTER_ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hIcon: LoadIconW(hinst, PCWSTR(1 as *const u16)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

fn create_dark_edit(parent: HWND, id: i32, font: HFONT) -> HWND {
    unsafe {
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE(WS_CHILD.0 | ES_AUTOHSCROLL as u32 | WS_TABSTOP.0),
            0,
            0,
            100,
            22,
            parent,
            HMENU(id as isize as *mut _),
            GetModuleHandleW(None).unwrap_or_default(),
            None,
        )
        .unwrap_or_default();
        if !h.0.is_null() {
            SendMessageW(h, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        }
        h
    }
}

pub fn refresh_status_controls() {
    UI.with(|cell| {
        if let Some(st) = cell.borrow().as_ref() {
            if !st.hwnd.0.is_null() && unsafe { IsWindow(st.hwnd).as_bool() } {
                invalidate(st.hwnd);
            }
        }
    });
}

pub fn sync_from_config(cfg: &Config) {
    UI.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.remaps = cfg.remap_entries.clone();
            st.hotkeys = cfg.hotkey_entries.clone();
            if !st.hwnd.0.is_null() && unsafe { IsWindow(st.hwnd).as_bool() } {
                invalidate(st.hwnd);
            }
        }
    });
}

pub fn current_hwnd() -> HWND {
    UI.with(|cell| cell.borrow().as_ref().map(|s| s.hwnd).unwrap_or_default())
}

pub fn open() {
    ensure_class();
    let hwnd = UI.with(|cell| {
        let mut opt = cell.borrow_mut();
        if let Some(st) = opt.as_ref() {
            if !st.hwnd.0.is_null() && unsafe { IsWindow(st.hwnd).as_bool() } {
                return st.hwnd;
            }
        }

        unsafe {
            let dpi = GetDpiForSystem() as i32;
            let dpi = if dpi > 0 { dpi } else { 96 };
            let win_w = scale(760, dpi);
            let win_h = scale(550, dpi);
            let sx = GetSystemMetrics(SM_CXSCREEN);
            let sy = GetSystemMetrics(SM_CYSCREEN);
            let x = (sx - win_w) / 2;
            let y = (sy - win_h) / 2;

            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS_NAME,
                w!("KeyBloom Settings"),
                WS_POPUP | WS_SYSMENU,
                x,
                y,
                win_w,
                win_h,
                None,
                None,
                hinst,
                None,
            )
            .unwrap_or_default();

            let corner_pref: u32 = 2; // DWMWCP_ROUND
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(33),
                &corner_pref as *const _ as *const _,
                4,
            );
            let border_color: u32 = 0x0038_312F; // #2F3138
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(34),
                &border_color as *const _ as *const _,
                4,
            );

            let edit_font = make_font(dpi, 13, FW_NORMAL.0 as i32);
            let edits = EditBoxes {
                from: create_dark_edit(hwnd, ID_EDIT_FROM, edit_font),
                to: create_dark_edit(hwnd, ID_EDIT_TO, edit_font),
                keys: create_dark_edit(hwnd, ID_EDIT_KEYS, edit_font),
                cmd: create_dark_edit(hwnd, ID_EDIT_CMD, edit_font),
                dark_brush: CreateSolidBrush(COLORREF(0x001D_1918)),
                font: edit_font,
            };

            let st = UiState {
                hwnd,
                dpi,
                width: win_w,
                height: win_h,
                tab: Tab::General,
                remaps: Vec::new(),
                hotkeys: Vec::new(),
                selected_action_idx: 0,
                remap_scroll: 0,
                hotkey_scroll: 0,
                capturing: None,
                hover_idx: None,
                hits: Vec::new(),
                status_note: None,
                edits,
            };
            layout_edit_boxes(&st);
            *opt = Some(st);
            hwnd
        }
    });

    if hwnd.0.is_null() {
        return;
    }

    if let Ok(cfg) = config::load() {
        sync_from_config(&cfg);
    }

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    invalidate(hwnd);
}
