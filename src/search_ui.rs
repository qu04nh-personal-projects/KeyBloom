//! Thanh tìm kiếm nổi (Spotlight / Taskbar Search) phong cách Dynamic Island:
//! - Mở/đóng bằng phím tắt Ctrl+Shift+Alt+S
//! - Giao diện Dark Smoked Glass + Neon Outer Glow giống thanh thông báo, có kính lúp ở bên phải
//! - Dùng child EDIT control để hỗ trợ đầy đủ IME tiếng Việt, Ctrl+A/C/V/X/Z, Shift+Arrow...
//! - Hộp kết quả bên dưới có bo góc & viền nhỏ hơn, hiển thị tối đa 3 ứng dụng/tệp phù hợp nhất.

use crate::config;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, OnceLock};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETSEL};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{ShellExecuteW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS_NAME: PCWSTR = w!("KeyboardManagerSearchIsland");
const TIMER_ANIM: usize = 1;
const TICK_MS: u32 = 16;
const MAX_RESULTS: usize = 3;
const INDEX_TTL_SECS: u64 = 60;
const ID_EDIT: i32 = 101;
const EDIT_CUT: u32 = 0x0300;
const EDIT_COPY: u32 = 0x0301;
const EDIT_PASTE: u32 = 0x0302;
const EDIT_UNDO: u32 = 0x00C7;

#[link(name = "imm32")]
extern "system" {
    fn ImmAssociateContext(hwnd: HWND, himc: isize) -> isize;
}

const PILL_WIDTH_PX: i32 = 500;
const PILL_HEIGHT_PX: i32 = 48;
const DROPDOWN_GAP_PX: i32 = 8;
const ROW_HEIGHT_PX: i32 = 48;
const DROPDOWN_PAD_Y_PX: i32 = 6;
const GLOW_PAD_PX: i32 = 22;

#[derive(Clone, Debug)]
struct SearchItem {
    name: String,
    name_lower: String,
    path: String,
    subtitle: String,
    is_app: bool,
}

struct IndexCache {
    items: Vec<SearchItem>,
    built_at: Instant,
}

static INDEX_CACHE: OnceLock<Mutex<Option<IndexCache>>> = OnceLock::new();
static INDEX_BUILDING: Mutex<bool> = Mutex::new(false);
static ORIG_EDIT_PROC: OnceLock<isize> = OnceLock::new();

fn cache_mutex() -> &'static Mutex<Option<IndexCache>> {
    INDEX_CACHE.get_or_init(|| Mutex::new(None))
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn strip_quotes(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

fn scan_dir(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    apps_only: bool,
    force_file: bool,
    source_label: &str,
    out: &mut Vec<SearchItem>,
    seen: &mut HashSet<String>,
) {
    if depth > max_depth || !dir.exists() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();
        if name_str.starts_with('.') || name_str.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        if path.is_dir() {
            if depth < max_depth {
                scan_dir(
                    &path,
                    depth + 1,
                    max_depth,
                    apps_only,
                    force_file,
                    source_label,
                    out,
                    seen,
                );
            }
            continue;
        }

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let is_shortcut = ext == "lnk" || ext == "url";
        let is_exe = ext == "exe";
        if apps_only && !is_shortcut && !is_exe {
            continue;
        }

        let display_name = if is_shortcut {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&name_str)
                .to_string()
        } else {
            name_str.to_string()
        };

        let name_lower = display_name.to_lowercase();
        if apps_only && (name_lower.contains("uninstall") || name_lower.contains("unins0")) {
            continue;
        }

        let full_path = path.to_string_lossy().to_string();
        let dedup_key = format!("{}|{}", name_lower, if force_file { "f" } else { "a" });
        if !seen.insert(dedup_key) {
            continue;
        }

        let is_app = if force_file {
            false
        } else {
            apps_only || is_exe || is_shortcut
        };

        let subtitle = if !source_label.is_empty() {
            source_label.to_string()
        } else {
            path.parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("File")
                .to_string()
        };

        out.push(SearchItem {
            name: display_name,
            name_lower,
            path: full_path,
            subtitle,
            is_app,
        });
    }
}

fn build_index() -> Vec<SearchItem> {
    let mut items = Vec::with_capacity(512);
    let mut seen = HashSet::new();

    // 1. Apps from config.toml (run:...)
    if let Ok(cfg) = config::load() {
        for hk in cfg.hotkey_entries {
            if let Some(raw_cmd) = hk.action.trim().strip_prefix("run:") {
                let cmd = strip_quotes(raw_cmd);
                let p = Path::new(&cmd);
                let display = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&cmd)
                    .to_string();
                let lower = display.to_lowercase();
                if seen.insert(format!("{lower}|a")) {
                    items.push(SearchItem {
                        name: display,
                        name_lower: lower,
                        path: cmd,
                        subtitle: format!("Shortcut {}", hk.keys),
                        is_app: true,
                    });
                }
            }
        }
    }

    // 2. Start Menu (All Users & Current User)
    if let Some(pd) = env_path("ProgramData") {
        scan_dir(
            &pd.join("Microsoft\\Windows\\Start Menu\\Programs"),
            0,
            4,
            true,
            false,
            "Application",
            &mut items,
            &mut seen,
        );
    }
    if let Some(ad) = env_path("APPDATA") {
        scan_dir(
            &ad.join("Microsoft\\Windows\\Start Menu\\Programs"),
            0,
            4,
            true,
            false,
            "Application",
            &mut items,
            &mut seen,
        );
    }

    // 3. Desktop, Downloads, Documents
    if let Some(up) = env_path("USERPROFILE") {
        scan_dir(
            &up.join("Desktop"),
            0,
            1,
            false,
            false,
            "Desktop",
            &mut items,
            &mut seen,
        );
        scan_dir(
            &up.join("Downloads"),
            0,
            2,
            false,
            true,
            "Downloads",
            &mut items,
            &mut seen,
        );
        scan_dir(
            &up.join("Documents"),
            0,
            2,
            false,
            true,
            "Documents",
            &mut items,
            &mut seen,
        );
    }
    scan_dir(
        Path::new(r"C:\Users\Public\Desktop"),
        0,
        1,
        false,
        false,
        "Desktop",
        &mut items,
        &mut seen,
    );

    // 4. Recent files
    if let Some(ad) = env_path("APPDATA") {
        scan_dir(
            &ad.join("Microsoft\\Windows\\Recent"),
            0,
            0,
            false,
            true,
            "Recent file",
            &mut items,
            &mut seen,
        );
    }

    items
}

fn ensure_index_async(notify_hwnd: Option<HWND>) {
    let need_refresh = {
        let guard = cache_mutex().lock().unwrap();
        match guard.as_ref() {
            None => true,
            Some(c) => c.built_at.elapsed().as_secs() >= INDEX_TTL_SECS,
        }
    };
    if !need_refresh {
        return;
    }
    {
        let mut building = INDEX_BUILDING.lock().unwrap();
        if *building {
            return;
        }
        *building = true;
    }
    let hwnd_raw = notify_hwnd.map(|h| h.0 as isize).unwrap_or(0);
    std::thread::spawn(move || {
        let items = build_index();
        {
            let mut guard = cache_mutex().lock().unwrap();
            *guard = Some(IndexCache {
                items,
                built_at: Instant::now(),
            });
        }
        {
            let mut building = INDEX_BUILDING.lock().unwrap();
            *building = false;
        }
        if hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(hwnd_raw as _), WM_USER + 42, WPARAM(0), LPARAM(0));
            }
        }
    });
}

fn subsequence_match(query: &str, target: &str) -> bool {
    let mut q_chars = query.chars();
    let Some(mut qc) = q_chars.next() else {
        return true;
    };
    for tc in target.chars() {
        if tc == qc {
            match q_chars.next() {
                Some(next) => qc = next,
                None => return true,
            }
        }
    }
    false
}

fn score_item(q: &str, item: &SearchItem) -> Option<i32> {
    if q.is_empty() {
        return None;
    }
    let mut score = if item.name_lower == q {
        1000
    } else if item.name_lower.starts_with(q) {
        700
    } else if item
        .name_lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(q))
    {
        500
    } else if let Some(pos) = item.name_lower.find(q) {
        320 - (pos as i32).min(120)
    } else if subsequence_match(q, &item.name_lower) {
        140
    } else if item.path.to_lowercase().contains(q) {
        80
    } else {
        return None;
    };

    if item.is_app {
        score += 45;
    }
    Some(score)
}

fn query_results(query: &str) -> Vec<SearchItem> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let guard = cache_mutex().lock().unwrap();
    let Some(cache) = guard.as_ref() else {
        return Vec::new();
    };
    let mut scored: Vec<(i32, &SearchItem)> = cache
        .items
        .iter()
        .filter_map(|it| score_item(&q, it).map(|s| (s, it)))
        .collect();

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.name.len().cmp(&b.1.name.len()))
            .then_with(|| a.1.name_lower.cmp(&b.1.name_lower))
    });
    scored
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, it)| it.clone())
        .collect()
}

#[repr(C)]
struct ShFileInfoW {
    h_icon: HICON,
    i_icon: i32,
    dw_attributes: u32,
    sz_display_name: [u16; 260],
    sz_type_name: [u16; 80],
}

#[link(name = "shell32")]
extern "system" {
    fn SHGetFileInfoW(
        psz_path: PCWSTR,
        dw_file_attributes: u32,
        psfi: *mut ShFileInfoW,
        cb_file_info: u32,
        u_flags: u32,
    ) -> usize;
}

fn extract_icon_rgba(path: &str, target_size: i32) -> Option<Vec<u32>> {
    unsafe {
        let wide = to_wide(path);
        let mut sfi = std::mem::zeroed::<ShFileInfoW>();
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            0,
            &mut sfi,
            std::mem::size_of::<ShFileInfoW>() as u32,
            SHGFI_ICON.0 | SHGFI_LARGEICON.0,
        );
        if res == 0 || sfi.h_icon.0.is_null() {
            return None;
        }
        let hicon = sfi.h_icon;

        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(screen_dc);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: target_size,
                biHeight: -target_size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0) else {
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);
            let _ = DestroyIcon(hicon);
            return None;
        };
        ReleaseDC(None, screen_dc);

        let old = SelectObject(mem_dc, bmp);
        let len = (target_size * target_size) as usize;
        let slice = std::slice::from_raw_parts_mut(ptr as *mut u32, len);
        slice.fill(0);

        let _ = DrawIconEx(
            mem_dc,
            0,
            0,
            hicon,
            target_size,
            target_size,
            0,
            None,
            DI_NORMAL,
        );

        let mut out = Vec::with_capacity(len);
        for &px in slice.iter() {
            let a = (px >> 24) & 0xFF;
            let r = (px >> 16) & 0xFF;
            let g = (px >> 8) & 0xFF;
            let b = px & 0xFF;
            let pr = (r * a + 127) / 255;
            let pg = (g * a + 127) / 255;
            let pb = (b * a + 127) / 255;
            out.push((a << 24) | (pr << 16) | (pg << 8) | pb);
        }

        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem_dc);
        let _ = DestroyIcon(hicon);
        Some(out)
    }
}

fn launch_item(item: &SearchItem) {
    unsafe {
        let path_w = to_wide(&item.path);
        let verb_w = to_wide("open");
        let _ = ShellExecuteW(
            None,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

// ---- Rendering helpers ----

fn scale(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn rounded_rect_sdf(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let r = r.min(hx).min(hy);
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 0.0001 {
        ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cx = ax + t * vx;
    let cy = ay + t * vy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn premul_bgra(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let a32 = a as u32;
    let pr = (r as u32 * a32 + 127) / 255;
    let pg = (g as u32 * a32 + 127) / 255;
    let pb = (b as u32 * a32 + 127) / 255;
    (a32 << 24) | (pr << 16) | (pg << 8) | pb
}

fn apply_motion_blur(pixels: &mut [u32], w: i32, h: i32, blur_x: f32, blur_y: f32) {
    let mag = (blur_x * blur_x + blur_y * blur_y).sqrt();
    if mag < 0.35 || w <= 2 || h <= 2 {
        return;
    }
    let src = pixels.to_vec();
    const OFFSETS: [f32; 5] = [-1.0, -0.5, 0.0, 0.5, 1.0];
    const WEIGHTS: [u32; 5] = [30, 56, 84, 56, 30];

    for y in 0..h {
        for x in 0..w {
            let mut sa: u32 = 0;
            let mut sr: u32 = 0;
            let mut sg: u32 = 0;
            let mut sb: u32 = 0;
            for k in 0..5 {
                let sx = (x as f32 + OFFSETS[k] * blur_x).round() as i32;
                let sy = (y as f32 + OFFSETS[k] * blur_y).round() as i32;
                let cx = sx.clamp(0, w - 1);
                let cy = sy.clamp(0, h - 1);
                let p = src[(cy * w + cx) as usize];
                let wt = WEIGHTS[k];
                sa += ((p >> 24) & 0xFF) * wt;
                sr += ((p >> 16) & 0xFF) * wt;
                sg += ((p >> 8) & 0xFF) * wt;
                sb += (p & 0xFF) * wt;
            }
            let idx = (y * w + x) as usize;
            pixels[idx] = ((sa >> 8) << 24) | ((sr >> 8) << 16) | ((sg >> 8) << 8) | (sb >> 8);
        }
    }
}

fn blend_over(dst: u32, sr: u8, sg: u8, sb: u8, sa: u8) -> u32 {
    if sa == 0 {
        return dst;
    }
    let sa32 = sa as u32;
    let inv = 255 - sa32;
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;

    let sr_p = (sr as u32 * sa32 + 127) / 255;
    let sg_p = (sg as u32 * sa32 + 127) / 255;
    let sb_p = (sb as u32 * sa32 + 127) / 255;

    let oa = (sa32 + (da * inv + 127) / 255).min(255);
    let or = (sr_p + (dr * inv + 127) / 255).min(255);
    let og = (sg_p + (dg * inv + 127) / 255).min(255);
    let ob = (sb_p + (db * inv + 127) / 255).min(255);
    (oa << 24) | (or << 16) | (og << 8) | ob
}

fn blend_premul(dst: u32, src: u32) -> u32 {
    let sa = (src >> 24) & 0xFF;
    if sa == 0 {
        return dst;
    }
    let inv = 255 - sa;
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;

    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;

    let oa = (sa + (da * inv + 127) / 255).min(255);
    let or = (sr + (dr * inv + 127) / 255).min(255);
    let og = (sg + (dg * inv + 127) / 255).min(255);
    let ob = (sb + (db * inv + 127) / 255).min(255);
    (oa << 24) | (or << 16) | (og << 8) | ob
}

fn border_neon_color(theta: f32, phase: f32) -> (f32, f32, f32, f32) {
    let s1 = 0.5 + 0.5 * (theta - phase).sin();
    let s2 = 0.5 + 0.5 * (theta * 2.0 + phase * 0.65 + 1.4).cos();
    let hot = (s1.powf(2.4) * 0.72 + s2.powf(2.0) * 0.28).clamp(0.0, 1.0);
    let r = lerp(52.0, 128.0, hot);
    let g = lerp(142.0, 224.0, hot);
    let b = lerp(255.0, 255.0, hot);
    (r, g, b, hot)
}

fn create_ui_font(px_height: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -px_height,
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
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            w!("Segoe UI"),
        )
    }
}

fn create_dib(w: i32, h: i32) -> Option<(HDC, HBITMAP, HGDIOBJ, *mut u32)> {
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(screen_dc);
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
            let _ = DeleteDC(mem_dc);
            ReleaseDC(None, screen_dc);
            return None;
        };
        ReleaseDC(None, screen_dc);
        let old = SelectObject(mem_dc, bmp);
        Some((mem_dc, bmp, old, ptr as *mut u32))
    }
}

fn draw_text_alpha_mask(
    w: i32,
    h: i32,
    font: HFONT,
    items: &[(String, RECT, u32)],
) -> Vec<u8> {
    let len = (w * h) as usize;
    let mut alpha = vec![0u8; len];
    let Some((dc, bmp, old, ptr)) = create_dib(w, h) else {
        return alpha;
    };
    unsafe {
        let slice = std::slice::from_raw_parts_mut(ptr, len);
        slice.fill(0);
        let old_font = SelectObject(dc, font);
        let _ = SetBkMode(dc, TRANSPARENT);
        let _ = SetTextColor(dc, COLORREF(0x00FFFFFF));
        for (txt, rc, flags) in items {
            let mut r = *rc;
            let mut wide = to_wide(txt);
            let wlen = wide.len().saturating_sub(1);
            let _ = DrawTextW(
                dc,
                &mut wide[..wlen],
                &mut r,
                DRAW_TEXT_FORMAT(flags | DT_NOPREFIX.0),
            );
        }
        let _ = SelectObject(dc, old_font);
        let _ = GdiFlush();

        for i in 0..len {
            let px = slice[i];
            let r = (px >> 16) & 0xFF;
            let g = (px >> 8) & 0xFF;
            let b = px & 0xFF;
            alpha[i] = ((r * 3 + g * 6 + b) / 10).min(255) as u8;
        }
        let _ = SelectObject(dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(dc);
    }
    alpha
}

fn measure_text_width(text: &str, font: HFONT) -> i32 {
    if text.is_empty() {
        return 0;
    }
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(screen_dc);
        ReleaseDC(None, screen_dc);
        let old_font = SelectObject(mem_dc, font);
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 2000,
            bottom: 100,
        };
        let mut wide = to_wide(text);
        let wlen = wide.len().saturating_sub(1);
        let _ = DrawTextW(
            mem_dc,
            &mut wide[..wlen],
            &mut rc,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = SelectObject(mem_dc, old_font);
        let _ = DeleteDC(mem_dc);
        rc.right - rc.left
    }
}

// ---- Type Garden quanh chữ trong thanh tìm kiếm ----

#[derive(Clone)]
struct GardenSeg {
    u0: f32,
    u1: f32,
    layer: u8,
}

#[derive(Clone)]
struct GardenThorn {
    u: f32,
    s: f32,
}

#[derive(Clone)]
struct GardenStem {
    id: u32,
    pts: Vec<(f32, f32)>,
    segs: Vec<GardenSeg>,
    thorns: Vec<GardenThorn>,
    d0: f32,
    dur: f32,
    w: f32,
}

#[derive(Clone)]
struct GardenLeaf {
    id: u32,
    x: f32,
    y: f32,
    a: f32,
    len: f32,
    bend: f32,
    layer: u8,
    d0: f32,
}

#[derive(Clone)]
struct GardenRose {
    id: u32,
    x: f32,
    y: f32,
    r: f32,
    rot: f32,
    ph1: f32,
    ph2: f32,
    turns: f32,
    layer: u8,
    d0: f32,
}

#[derive(Clone)]
struct GardenLetter {
    ch: char,
    id: u32,
    cx: f32,
    base_y: f32,
    tw: f32,
    ws: u32,
    wi: u32,
    age_ms: u32,
    tb_ms: u32,
    cut_ms: Option<u32>,
    dead_ms: Option<u32>,
    stems: Vec<GardenStem>,
    leaves: Vec<GardenLeaf>,
    roses: Vec<GardenRose>,
    end_stems: Vec<GardenStem>,
    end_leaves: Vec<GardenLeaf>,
    end_roses: Vec<GardenRose>,
    tend: Option<GardenStem>,
}

fn tg_rand(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_add(0x6D2B_79F5);
    let mut t = (*seed ^ (*seed >> 15)).wrapping_mul(1 | *seed);
    t = (t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t))) ^ t;
    ((t ^ (t >> 14)) as f32) / 4294967296.0
}

fn tg_h(n: f32) -> f32 {
    let x = (n).sin() * 43758.5453;
    x - x.floor()
}

fn tg_eo(t: f32) -> f32 {
    if t <= 0.0 {
        0.0
    } else if t >= 1.0 {
        1.0
    } else {
        1.0 - (1.0 - t).powi(3)
    }
}

fn tg_spr(t: f32, k: f32, _w: f32) -> f32 {
    if t <= 0.0 {
        0.0
    } else {
        1.0 - (-t * k).exp()
    }
}

fn tg_jit(id: u32, f: u32, amp: f32) -> (f32, f32, f32) {
    if amp <= 0.0 {
        return (0.0, 0.0, 0.0);
    }
    let idf = id as f32;
    let ff = f as f32;
    (
        (tg_h(idf * 1.37 + ff * 7.13) * 2.0 - 1.0) * amp,
        (tg_h(idf * 2.71 + ff * 3.11) * 2.0 - 1.0) * amp,
        (tg_h(idf * 5.3 + ff * 1.7) * 2.0 - 1.0) * 0.035,
    )
}

fn tg_bez(a: (f32, f32), b: (f32, f32), c: (f32, f32), d: (f32, f32), n: usize) -> Vec<(f32, f32)> {
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let u = 1.0 - t;
        let uu = u * u;
        let tt = t * t;
        pts.push((
            uu * u * a.0 + 3.0 * uu * t * b.0 + 3.0 * u * tt * c.0 + tt * t * d.0,
            uu * u * a.1 + 3.0 * uu * t * b.1 + 3.0 * u * tt * c.1 + tt * t * d.1,
        ));
    }
    pts
}

fn tg_at(pts: &[(f32, f32)], u: f32) -> ((f32, f32), f32) {
    let n = pts.len();
    let i = ((u * (n - 1) as f32).round() as usize).clamp(1, n.saturating_sub(2));
    let ang = (pts[i + 1].1 - pts[i - 1].1).atan2(pts[i + 1].0 - pts[i - 1].0);
    (pts[i], ang)
}

fn tg_vine(base: (f32, f32), dir: f32, len: f32, amp: f32, waves: f32, ph: f32, bend: f32, n: usize) -> Vec<(f32, f32)> {
    let mut pts = Vec::with_capacity(n + 1);
    pts.push(base);
    let step = len / n as f32;
    let mut x = base.0;
    let mut y = base.1;
    for i in 1..=n {
        let u = i as f32 / n as f32;
        let a = dir + bend * u + amp * (u * std::f32::consts::PI * waves + ph).sin() * (u * 3.0).min(1.0);
        x += a.cos() * step;
        y += a.sin() * step;
        pts.push((x, y));
    }
    pts
}

fn tg_curl(pts: &mut Vec<(f32, f32)>, sign: f32, rad: f32) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let e = pts[n - 1];
    let p = pts[n - 2];
    let a = (e.1 - p.1).atan2(e.0 - p.0);
    let c = (e.0 - a.sin() * sign * rad, e.1 + a.cos() * sign * rad);
    let a0 = (e.1 - c.1).atan2(e.0 - c.0);
    for i in 1..=14 {
        let u = i as f32 / 14.0;
        let t = a0 + sign * u * std::f32::consts::PI * 1.6;
        let rr = rad * (1.0 - 0.5 * u);
        pts.push((c.0 + t.cos() * rr, c.1 + t.sin() * rr));
    }
}

fn tg_weave(seed: &mut u32, start_layer: u8) -> Vec<GardenSeg> {
    let nc = 1 + (tg_rand(seed) * 3.0).floor() as usize;
    let mut cuts = Vec::with_capacity(nc);
    for _ in 0..nc {
        cuts.push(0.15 + tg_rand(seed) * 0.7);
    }
    cuts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut segs = Vec::with_capacity(nc + 1);
    let mut u0 = 0.0f32;
    let mut layer = start_layer;
    for c in cuts {
        if c <= u0 {
            continue;
        }
        segs.push(GardenSeg { u0, u1: c, layer });
        if tg_rand(seed) < 0.3 {
            let g = 0.02 + tg_rand(seed) * 0.03;
            u0 = (c + g).min(0.98);
        } else {
            u0 = c;
        }
        layer = 1 - layer;
    }
    segs.push(GardenSeg { u0, u1: 1.0, layer });
    segs
}

fn tg_layer_at(segs: &[GardenSeg], u: f32) -> u8 {
    for s in segs {
        if u >= s.u0 && u <= s.u1 {
            return s.layer;
        }
    }
    segs.last().map(|s| s.layer).unwrap_or(1)
}

fn tg_seg(
    pixels: &mut [u32],
    w: i32,
    h: i32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    radius: f32,
    rgb: (u8, u8, u8),
    alpha: u8,
) {
    if alpha == 0 || radius <= 0.05 {
        return;
    }
    let x0 = (ax.min(bx) - radius - 1.2).floor().max(0.0) as i32;
    let x1 = (ax.max(bx) + radius + 1.2).ceil().min((w - 1) as f32) as i32;
    let y0 = (ay.min(by) - radius - 1.2).floor().max(0.0) as i32;
    let y1 = (ay.max(by) + radius + 1.2).ceil().min((h - 1) as f32) as i32;
    let vx = bx - ax;
    let vy = by - ay;
    let len_sq = vx * vx + vy * vy;
    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let t = if len_sq > 0.0001 {
                (((px - ax) * vx + (py - ay) * vy) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = ax + t * vx;
            let cy = ay + t * vy;
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - radius;
            if d < 0.8 {
                let cov = (0.8 - d).clamp(0.0, 1.0);
                let a = ((alpha as f32) * cov).round() as u8;
                let idx = (y * w + x) as usize;
                pixels[idx] = blend_over(pixels[idx], rgb.0, rgb.1, rgb.2, a);
            }
        }
    }
}

fn tg_stroke_poly(
    pixels: &mut [u32],
    w: i32,
    h: i32,
    pts: &[(f32, f32)],
    width: f32,
    rgb: (u8, u8, u8),
    alpha: u8,
) {
    if pts.len() < 2 || alpha == 0 {
        return;
    }
    let rad = (width * 0.5).max(0.45);
    for i in 0..(pts.len() - 1) {
        tg_seg(pixels, w, h, pts[i].0, pts[i].1, pts[i + 1].0, pts[i + 1].1, rad, rgb, alpha);
    }
}

fn tg_stroke_range(
    pixels: &mut [u32],
    w: i32,
    h: i32,
    pts: &[(f32, f32)],
    a: f32,
    b: f32,
    width: f32,
    rgb: (u8, u8, u8),
    alpha: u8,
) {
    if pts.len() < 2 || b <= a || alpha == 0 {
        return;
    }
    let n = (pts.len() - 1) as f32;
    let ia = a.clamp(0.0, 1.0) * n;
    let ib = b.clamp(0.0, 1.0) * n;
    let lerp = |t: f32| -> (f32, f32) {
        let i = (t.floor() as usize).min(pts.len() - 2);
        let f = t - i as f32;
        (
            pts[i].0 + (pts[i + 1].0 - pts[i].0) * f,
            pts[i].1 + (pts[i + 1].1 - pts[i].1) * f,
        )
    };
    let mut seg = Vec::with_capacity(pts.len() + 2);
    seg.push(lerp(ia));
    let i_start = ia.floor() as usize + 1;
    let i_end = ib.ceil() as usize;
    for i in i_start..i_end.min(pts.len()) {
        if (i as f32) < ib {
            seg.push(pts[i]);
        }
    }
    seg.push(lerp(ib));
    tg_stroke_poly(pixels, w, h, &seg, width, rgb, alpha);
}

fn tg_fill_poly(
    pixels: &mut [u32],
    w: i32,
    h: i32,
    pts: &[(f32, f32)],
    rgb: (u8, u8, u8),
    alpha: u8,
) {
    let n = pts.len();
    if n < 3 || alpha == 0 {
        return;
    }
    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;
    for &(x, y) in pts {
        if x < min_x { min_x = x; }
        if x > max_x { max_x = x; }
        if y < min_y { min_y = y; }
        if y > max_y { max_y = y; }
    }
    let x0 = min_x.floor().max(0.0) as i32;
    let x1 = max_x.ceil().min((w - 1) as f32) as i32;
    let y0 = min_y.floor().max(0.0) as i32;
    let y1 = max_y.ceil().min((h - 1) as f32) as i32;
    if x0 > x1 || y0 > y1 {
        return;
    }

    // 2x2 supersampled coverage per pixel for crisp anti-aliased petals & leaves
    const SUB: [f32; 2] = [0.25, 0.75];
    let mut nodes = Vec::with_capacity(16);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let mut hits = 0u8;
            for &sy in &SUB {
                let py = y as f32 + sy;
                nodes.clear();
                let mut j = n - 1;
                for i in 0..n {
                    let (xi, yi) = pts[i];
                    let (xj, yj) = pts[j];
                    if (yi < py && yj >= py) || (yj < py && yi >= py) {
                        nodes.push(xi + (py - yi) / (yj - yi) * (xj - xi));
                    }
                    j = i;
                }
                nodes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                for &sx in &SUB {
                    let px = x as f32 + sx;
                    let mut inside = false;
                    for pair in nodes.chunks_exact(2) {
                        if px >= pair[0] && px <= pair[1] {
                            inside = true;
                            break;
                        }
                    }
                    if inside {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let a = ((alpha as u16 * hits as u16) / 4) as u8;
                let idx = (y * w + x) as usize;
                pixels[idx] = blend_over(pixels[idx], rgb.0, rgb.1, rgb.2, a);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct WordParams {
    rose_p: f32,
    leafy: f32,
    dens: f32,
    lean: f32,
    big: f32,
    curvy: f32,
    bridge_p: f32,
    w: f32,
}

fn tg_word_params(ws: u32) -> WordParams {
    let mut seed = ws.wrapping_mul(7).wrapping_add(13);
    let r = &mut seed;
    let dens = 1.0f32;
    WordParams {
        rose_p: 0.3 + tg_rand(r) * 0.3,
        leafy: (0.6 + tg_rand(r) * 0.8) * dens,
        dens,
        lean: (tg_rand(r) - 0.5) * 0.6,
        big: 0.85 + tg_rand(r) * 0.45,
        curvy: 0.8 + tg_rand(r) * 0.6,
        bridge_p: ((0.45 + tg_rand(r) * 0.35) * dens).min(0.95),
        w: 0.55,
    }
}

#[allow(clippy::too_many_arguments)]
fn tg_grow(
    seed: &mut u32,
    stems: &mut Vec<GardenStem>,
    leaves: &mut Vec<GardenLeaf>,
    roses: &mut Vec<GardenRose>,
    nid: &mut u32,
    p: WordParams,
    base: (f32, f32),
    dir: f32,
    len: f32,
    pts_override: Option<Vec<(f32, f32)>>,
    d0: f32,
    depth: u8,
    layer0: Option<u8>,
    tip_override: Option<&'static str>,
) {
    let tip = tip_override.unwrap_or_else(|| {
        let rv = tg_rand(seed);
        if rv < p.rose_p {
            "rose"
        } else if rv < 0.45 {
            "fan"
        } else if rv < 0.6 {
            "leaf"
        } else {
            "curl"
        }
    });

    let mut pts = pts_override.unwrap_or_else(|| {
        let amp = (0.35 + tg_rand(seed) * 0.45) * p.curvy;
        let waves = 1.0 + tg_rand(seed) * 1.6;
        let ph = tg_rand(seed) * std::f32::consts::TAU;
        let bend = (tg_rand(seed) - 0.5) * 1.2;
        tg_vine(base, dir, len, amp, waves, ph, bend, 24)
    });
    if tip == "curl" {
        let sign = if tg_rand(seed) < 0.5 { -1.0 } else { 1.0 };
        let rad = 0.05 + tg_rand(seed) * 0.05;
        tg_curl(&mut pts, sign, rad);
    }

    let l0 = layer0.unwrap_or_else(|| if tg_rand(seed) < 0.5 { 0 } else { 1 });
    let segs = tg_weave(seed, l0);
    let dur = (len * 520.0).max(260.0);
    let nt = (tg_rand(seed) * 2.5).floor() as usize;
    let mut thorns = Vec::with_capacity(nt);
    for _ in 0..nt {
        thorns.push(GardenThorn {
            u: 0.15 + tg_rand(seed) * 0.65,
            s: if tg_rand(seed) < 0.5 { -1.0 } else { 1.0 },
        });
    }

    let stem_id = *nid;
    *nid = nid.wrapping_add(1);
    stems.push(GardenStem {
        id: stem_id,
        pts: pts.clone(),
        segs: segs.clone(),
        thorns,
        d0,
        dur,
        w: if depth > 0 { 0.82 } else { 1.0 },
    });

    let nl = (tg_rand(seed) * 2.8 * p.leafy).floor() as usize;
    let mut sd = if tg_rand(seed) < 0.5 { -1.0 } else { 1.0 };
    for _ in 0..nl {
        let u = 0.25 + tg_rand(seed) * 0.6;
        let (q, a) = tg_at(&pts, u);
        sd = -sd;
        let leaf_id = *nid;
        *nid = nid.wrapping_add(1);
        leaves.push(GardenLeaf {
            id: leaf_id,
            x: q.0,
            y: q.1,
            a: a + sd * (0.55 + tg_rand(seed) * 0.5),
            len: (0.14 + tg_rand(seed) * 0.2) * if depth > 0 { 0.8 } else { 1.0 },
            bend: (tg_rand(seed) - 0.5) * 1.2,
            layer: tg_layer_at(&segs, u),
            d0: d0 + dur * u,
        });
    }

    let (tp, ta) = tg_at(&pts, 1.0);
    let td = d0 + dur * 0.8;
    let tl = tg_layer_at(&segs, 1.0);

    if tip == "rose" {
        let r_sz = (0.14 + tg_rand(seed) * 0.15) * p.big * if depth > 0 { 0.75 } else { 1.0 };
        let over = tp.1 > -0.78 && tp.1 < 0.05 && tp.0.abs() < p.w * 0.5;
        let layer = if over {
            if tg_rand(seed) < 0.22 { 1 } else { 0 }
        } else if tg_rand(seed) < 0.6 {
            1
        } else {
            tl
        };
        let rose_id = *nid;
        *nid = nid.wrapping_add(1);
        roses.push(GardenRose {
            id: rose_id,
            x: tp.0,
            y: tp.1,
            r: r_sz,
            rot: (tg_rand(seed) - 0.5) * 1.0,
            ph1: tg_rand(seed) * std::f32::consts::TAU,
            ph2: tg_rand(seed) * std::f32::consts::TAU,
            turns: 1.8 + tg_rand(seed) * 1.0,
            layer,
            d0: td,
        });
        if tg_rand(seed) < 0.2 {
            let oo = ta + if tg_rand(seed) < 0.5 { 1.0 } else { -1.0 } * 1.3;
            let rose_id2 = *nid;
            *nid = nid.wrapping_add(1);
            roses.push(GardenRose {
                id: rose_id2,
                x: tp.0 + oo.cos() * r_sz * 1.4,
                y: tp.1 + oo.sin() * r_sz * 1.4,
                r: r_sz * (0.6 + tg_rand(seed) * 0.3),
                rot: (tg_rand(seed) - 0.5) * 1.2,
                ph1: tg_rand(seed) * std::f32::consts::TAU,
                ph2: tg_rand(seed) * std::f32::consts::TAU,
                turns: 1.8 + tg_rand(seed),
                layer,
                d0: td + 120.0,
            });
        }
    } else if tip == "fan" {
        let spread = 0.6 + tg_rand(seed) * 0.3;
        for j in 0..2 {
            let leaf_id = *nid;
            *nid = nid.wrapping_add(1);
            leaves.push(GardenLeaf {
                id: leaf_id,
                x: tp.0,
                y: tp.1,
                a: ta + (j as f32 - 0.5) * spread,
                len: 0.2 + tg_rand(seed) * 0.2,
                bend: (j as f32 - 0.5) * 0.8,
                layer: tl,
                d0: td + j as f32 * 60.0,
            });
        }
    } else if tip == "leaf" {
        let leaf_id = *nid;
        *nid = nid.wrapping_add(1);
        leaves.push(GardenLeaf {
            id: leaf_id,
            x: tp.0,
            y: tp.1,
            a: ta + (tg_rand(seed) - 0.5) * 0.3,
            len: 0.16 + tg_rand(seed) * 0.16,
            bend: tg_rand(seed) - 0.5,
            layer: tl,
            d0: td,
        });
    }

    if depth == 0 && tg_rand(seed) < 0.3 {
        let u = 0.35 + tg_rand(seed) * 0.35;
        let (q, a) = tg_at(&pts, u);
        let sub_dir = a + if tg_rand(seed) < 0.5 { -1.0 } else { 1.0 } * (0.7 + tg_rand(seed) * 0.4);
        let sub_len = len * (0.35 + tg_rand(seed) * 0.2);
        let sub_l0 = tg_layer_at(&segs, u);
        tg_grow(
            seed, stems, leaves, roses, nid, p, q, sub_dir, sub_len,
            None, d0 + dur * u, 1, Some(sub_l0), None,
        );
    }
}

fn tg_build_letter(
    ch: char,
    id: u32,
    cx: f32,
    base_y: f32,
    tw: f32,
    ws: u32,
    wi: u32,
    prev_tw: Option<f32>,
    seed: &mut u32,
) -> GardenLetter {
    if ch == ' ' {
        return GardenLetter {
            ch,
            id,
            cx,
            base_y,
            tw,
            ws,
            wi,
            age_ms: 0,
            tb_ms: 0,
            cut_ms: None,
            dead_ms: None,
            stems: Vec::new(),
            leaves: Vec::new(),
            roses: Vec::new(),
            end_stems: Vec::new(),
            end_leaves: Vec::new(),
            end_roses: Vec::new(),
            tend: None,
        };
    }

    let mut r_seed = (ws ^ wi.wrapping_add(1).wrapping_mul(2654435761)).wrapping_add((tg_rand(seed) * 1e6) as u32);
    let r = &mut r_seed;
    let mut p = tg_word_params(ws);
    p.w = tw.max(0.35);

    let mut stems = Vec::new();
    let mut leaves = Vec::new();
    let mut roses = Vec::new();
    let mut nid = id.wrapping_mul(100);
    let in_x = |rr: &mut u32| (tg_rand(rr) - 0.5) * p.w * 0.7;

    let n_up = 1 + if tg_rand(r) < 0.45 * p.dens { 1 } else { 0 };
    for i in 0..n_up {
        let bx = in_x(r);
        let by = -tg_rand(r) * 0.3;
        let dir = -std::f32::consts::FRAC_PI_2 + p.lean * 0.5 + (tg_rand(r) - 0.5) * 0.7;
        let len = 0.55 + tg_rand(r) * 0.45;
        let tip = if wi == 0 && i == 0 { Some("rose") } else { None };
        tg_grow(r, &mut stems, &mut leaves, &mut roses, &mut nid, p, (bx, by), dir, len, None, 40.0 + i as f32 * 130.0, 0, None, tip);
    }

    if tg_rand(r) < 0.4 * p.dens {
        let bx = in_x(r);
        let by = -0.1 - tg_rand(r) * 0.35;
        let dir = std::f32::consts::FRAC_PI_2 + (tg_rand(r) - 0.5) * 0.8;
        let len = 0.32 + tg_rand(r) * 0.32;
        tg_grow(r, &mut stems, &mut leaves, &mut roses, &mut nid, p, (bx, by), dir, len, None, 160.0, 0, None, None);
    }

    if let Some(ptw) = prev_tw {
        if tg_rand(r) < p.bridge_p {
            let px = -(ptw + p.w) * 0.5;
            let a = (in_x(r), -0.05 - tg_rand(r) * 0.55);
            let b = (px + (tg_rand(r) - 0.5) * 0.25, -0.05 - tg_rand(r) * 0.55);
            let bulge = if tg_rand(r) < 0.55 { -1.0 } else { 1.0 } * (0.4 + tg_rand(r) * 0.4);
            let dx = b.0 - a.0;
            let mut pts = tg_bez(a, (a.0 + dx * 0.15, a.1 + bulge), (b.0 - dx * 0.15, b.1 + bulge * 0.9), b, 24);
            if tg_rand(r) < 0.45 {
                let keep = ((pts.len() as f32) * (0.7 + tg_rand(r) * 0.2)) as usize;
                pts.truncate(keep.max(4));
            }
            let tip = if tg_rand(r) < 0.5 { "curl" } else if tg_rand(r) < 0.5 { "leaf" } else { "rose" };
            tg_grow(r, &mut stems, &mut leaves, &mut roses, &mut nid, p, a, 0.0, dx.abs() + bulge.abs(), Some(pts), 90.0, 0, None, Some(tip));
        }
    }

    if wi == 0 {
        let bx = -p.w * 0.3;
        let by = -0.15 - tg_rand(r) * 0.4;
        let dir = std::f32::consts::PI + (tg_rand(r) - 0.5) * 1.2;
        let len = 0.45 + tg_rand(r) * 0.3;
        tg_grow(r, &mut stems, &mut leaves, &mut roses, &mut nid, p, (bx, by), dir, len, None, 120.0, 0, None, Some("curl"));
    }

    let mut t_seed = id.wrapping_mul(977).wrapping_add((tg_rand(seed) * 1e6) as u32);
    let mut t_stems = Vec::new();
    let mut t_leaves = Vec::new();
    let mut t_roses = Vec::new();
    let mut t_nid = id.wrapping_mul(100).wrapping_add(90);
    let t_dir = (tg_rand(&mut t_seed) - 0.5) * 1.4;
    let t_len = 0.45 + tg_rand(&mut t_seed) * 0.25;
    let t_by = -0.1 - tg_rand(&mut t_seed) * 0.45;
    tg_grow(&mut t_seed, &mut t_stems, &mut t_leaves, &mut t_roses, &mut t_nid, p, (p.w * 0.25, t_by), t_dir, t_len, None, 0.0, 1, None, Some("curl"));

    GardenLetter {
        ch,
        id,
        cx,
        base_y,
        tw,
        ws,
        wi,
        age_ms: 0,
        tb_ms: 0,
        cut_ms: None,
        dead_ms: None,
        stems,
        leaves,
        roses,
        end_stems: Vec::new(),
        end_leaves: Vec::new(),
        end_roses: Vec::new(),
        tend: t_stems.into_iter().next(),
    }
}

fn tg_gen_end(l: &mut GardenLetter, rel_ms: f32, seed: &mut u32) {
    let mut r_seed = l.ws.wrapping_add(l.wi.wrapping_mul(31)).wrapping_add((tg_rand(seed) * 1e6) as u32);
    let r = &mut r_seed;
    let mut p = tg_word_params(l.ws);
    p.w = l.tw.max(0.35);
    let mut nid = l.id.wrapping_mul(100).wrapping_add(50);
    let n = 1 + (tg_rand(r) * 2.5).floor() as usize;
    l.end_stems.clear();
    l.end_leaves.clear();
    l.end_roses.clear();
    for i in 0..n {
        let dir = -std::f32::consts::FRAC_PI_2 + 0.6 + (i as f32 - (n as f32 - 1.0) * 0.5) * 0.9 + (tg_rand(r) - 0.5) * 0.4;
        let bx = (tg_rand(r) - 0.2) * p.w * 0.6;
        let by = -tg_rand(r) * 0.5;
        let len = 0.4 + tg_rand(r) * 0.45;
        let tip = if i == 0 || tg_rand(r) < 0.5 { "rose" } else { "fan" };
        tg_grow(
            r,
            &mut l.end_stems,
            &mut l.end_leaves,
            &mut l.end_roses,
            &mut nid,
            p,
            (bx, by),
            dir,
            len,
            None,
            rel_ms + 40.0 + i as f32 * 90.0,
            1,
            None,
            Some(tip),
        );
    }
}

fn sync_garden_letters(st: &mut SearchState) {
    if !crate::type_garden::is_enabled() && !crate::type_garden::is_wave_enabled() {
        st.garden_letters.clear();
        return;
    }
    let dpi = st.dpi;
    let pad = scale(GLOW_PAD_PX, dpi) as f32;
    let pill_w = scale(PILL_WIDTH_PX, dpi) as f32;
    let pill_h = scale(PILL_HEIGHT_PX, dpi) as f32;
    let win_w = pill_w + pad * 2.0;
    let pill_left = win_w * 0.5 - pill_w * 0.5;
    let text_left = (pill_left as i32) + scale(22, dpi);
    let text_right = (pill_left + pill_w) as i32 - scale(52, dpi);
    let base_y = pad + pill_h * 0.5 + scale(6, dpi) as f32;
    let unit_s = 22.0 * (dpi as f32 / 96.0);

    let q_chars: Vec<char> = st.query.chars().collect();
    let active_indices: Vec<usize> = st
        .garden_letters
        .iter()
        .enumerate()
        .filter(|(_, l)| l.dead_ms.is_none())
        .map(|(i, _)| i)
        .collect();

    let mut common = 0usize;
    while common < q_chars.len()
        && common < active_indices.len()
        && st.garden_letters[active_indices[common]].ch == q_chars[common]
    {
        common += 1;
    }

    for &idx in &active_indices[common..] {
        if st.garden_letters[idx].dead_ms.is_none() {
            st.garden_letters[idx].dead_ms = Some(0);
        }
    }

    // Nếu Backspace xóa mất space, nối lại chữ trước đó
    if let Some(&last_alive) = active_indices[..common].last() {
        let prev = &mut st.garden_letters[last_alive];
        if prev.ch != ' ' && prev.cut_ms.is_some() {
            prev.cut_ms = None;
            prev.end_stems.clear();
            prev.end_leaves.clear();
            prev.end_roses.clear();
            prev.tb_ms = prev.age_ms;
        }
    }

    if common < q_chars.len() {
        let font = create_ui_font(scale(16, dpi), FW_MEDIUM.0 as i32);
        let mut prefix: String = q_chars[..common].iter().collect();
        for &ch in &q_chars[common..] {
            let x0 = text_left + measure_text_width(&prefix, font);
            prefix.push(ch);
            let x1 = text_left + measure_text_width(&prefix, font);
            let cx = ((x0 + x1) as f32 * 0.5).clamp(text_left as f32, (text_right - 4) as f32);
            let tw = ((x1 - x0) as f32 / unit_s).clamp(0.32, 1.2);

            if ch == ' ' {
                if let Some(prev) = st.garden_letters.iter_mut().rev().find(|l| l.dead_ms.is_none() && l.ch != ' ') {
                    if prev.cut_ms.is_none() {
                        let age_f = prev.age_ms as f32;
                        prev.cut_ms = Some(prev.age_ms);
                        tg_gen_end(prev, age_f, &mut st.garden_seed);
                    }
                }
                let id = st.garden_seed;
                let gl = tg_build_letter(' ', id, cx, base_y, tw, 0, 0, None, &mut st.garden_seed);
                st.garden_letters.push(gl);
                continue;
            }

            let prev_info = st
                .garden_letters
                .iter()
                .rev()
                .find(|l| l.dead_ms.is_none())
                .filter(|l| l.ch != ' ')
                .map(|l| (l.ws, l.wi, l.tw));

            let (ws, wi, prev_tw) = match prev_info {
                Some((pws, pwi, ptw)) => (pws, pwi + 1, Some(ptw)),
                None => {
                    let _ = tg_rand(&mut st.garden_seed);
                    (st.garden_seed, 0, None)
                }
            };

            let id = st.garden_seed;
            let gl = tg_build_letter(ch, id, cx, base_y, tw, ws, wi, prev_tw, &mut st.garden_seed);
            st.garden_letters.push(gl);
        }
        unsafe {
            let _ = DeleteObject(font);
        }
    }
}

fn tg_draw_leaf(
    pixels: &mut [u32],
    w: i32,
    h: i32,
    bx: f32,
    by: f32,
    a: f32,
    len: f32,
    bend: f32,
    col_leaf: (u8, u8, u8),
    col_vein: (u8, u8, u8),
    alpha: u8,
) {
    if len < 0.6 || alpha == 0 {
        return;
    }
    let ca = a.cos();
    let sa = a.sin();
    let px = -sa;
    let py = ca;
    let ax = |u: f32| -> (f32, f32) {
        let b = (std::f32::consts::PI * u).sin() * bend * 0.15 * len;
        (bx + ca * u * len + px * b, by + sa * u * len + py * b)
    };
    let hw = |u: f32| -> f32 { len * 0.18 * (std::f32::consts::PI * u.powf(0.8)).sin() };
    const N: usize = 7;
    let mut s1 = Vec::with_capacity(N + 1);
    let mut s2 = Vec::with_capacity(N + 1);
    for i in 0..=N {
        let u = i as f32 / N as f32;
        let c = ax(u);
        let width = hw(u);
        s1.push((c.0 + px * width, c.1 + py * width));
        s2.push((c.0 - px * width, c.1 - py * width));
    }
    let tip = ax(1.0);
    let base = ax(0.0);
    let mut poly = Vec::with_capacity(N * 2 + 2);
    poly.push(base);
    poly.extend_from_slice(&s1[1..N]);
    poly.push(tip);
    for p in s2[1..N].iter().rev() {
        poly.push(*p);
    }
    tg_fill_poly(pixels, w, h, &poly, col_leaf, alpha);
    if len > 4.0 {
        let mut vein = Vec::with_capacity(6);
        for i in 0..=5 {
            vein.push(ax(0.08 + 0.72 * i as f32 / 5.0));
        }
        tg_stroke_poly(pixels, w, h, &vein, (len * 0.04).max(0.7), col_vein, alpha);
    }
}

fn tg_draw_rose(
    pixels: &mut [u32],
    w: i32,
    h: i32,
    cx: f32,
    cy: f32,
    r: f32,
    rot: f32,
    rs: &GardenRose,
    age_ms: f32,
    col_petal: (u8, u8, u8),
    col_line: (u8, u8, u8),
    alpha: u8,
) {
    if r <= 0.6 || alpha == 0 {
        return;
    }
    let cr = rot.cos();
    let sr = rot.sin();
    let tr = |x: f32, y: f32| -> (f32, f32) { (cx + x * cr - y * sr, cy + x * sr + y * cr) };
    // 6 cánh hoa hồng xếp lớp từ sau ra trước
    const PETALS: [(f32, f32, f32, f32, f32, bool); 6] = [
        (0.0, -0.36, 0.56, 0.54, 0.0, false),
        (-0.5, -0.06, 0.6, 0.6, -0.35, false),
        (0.52, -0.06, 0.6, 0.6, 0.35, false),
        (-0.42, 0.3, 0.62, 0.48, 0.2, true),
        (0.47, 0.3, 0.62, 0.48, -0.2, true),
        (0.05, 0.42, 0.56, 0.38, 0.0, false),
    ];
    let ax0 = 0.0f32;
    let ay0 = 0.5f32;
    let lw = (r * 0.075).max(0.75);
    let st_ms = 85.0f32;

    for (i, &(qx, qy, qrx, qry, qang, edge)) in PETALS.iter().enumerate() {
        let s = tg_spr((age_ms - i as f32 * st_ms) / 1000.0, 8.0, 14.0);
        if s <= 0.001 {
            continue;
        }
        let open = (1.0 - s.min(1.0)) * if qx < 0.0 { 0.5 } else { -0.5 };
        let ang = qang + open;
        let ca = ang.cos();
        let sa = ang.sin();
        let pt = |th: f32| -> (f32, f32) {
            let rr = 1.0 + 0.08 * (3.0 * th + rs.ph1 + i as f32).sin() + 0.04 * (5.0 * th + rs.ph2).sin();
            let lx = th.cos() * qrx * rr;
            let ly = th.sin() * qry * rr;
            let px = qx + lx * ca - ly * sa;
            let py = qy + lx * sa + ly * ca;
            tr((ax0 + (px - ax0) * s) * r, (ay0 + (py - ay0) * s) * r)
        };
        let mut pts = Vec::with_capacity(14);
        for k in 0..14 {
            pts.push(pt(k as f32 / 14.0 * std::f32::consts::TAU));
        }
        tg_fill_poly(pixels, w, h, &pts, col_petal, alpha);
        if edge && r >= 4.0 && s > 0.4 {
            let mut arc = Vec::with_capacity(8);
            for k in 0..=7 {
                arc.push(pt(std::f32::consts::PI * (1.18 + 0.64 * k as f32 / 7.0)));
            }
            tg_stroke_range(pixels, w, h, &arc, 0.0, ((s - 0.4) / 0.5).min(1.0), lw * 0.8, col_line, alpha);
        }
    }

    let fr = tg_eo((age_ms - PETALS.len() as f32 * st_ms - 80.0) / 520.0);
    if fr > 0.0 && r > 2.2 {
        let turns = if r < 6.0 { rs.turns.min(1.3) } else { rs.turns };
        let mut sp = Vec::with_capacity(28);
        for i in 0..=27 {
            let u = i as f32 / 27.0;
            let th = rs.ph1 + u * turns * std::f32::consts::TAU;
            let rr = r * (0.08 + 0.57 * u);
            sp.push(tr(th.cos() * rr * 1.05, th.sin() * rr * 0.72 - 0.12 * r));
        }
        tg_stroke_range(pixels, w, h, &sp, 0.0, fr, lw, col_line, alpha);
        if r >= 4.5 {
            let mut scl = Vec::with_capacity(16);
            for i in 0..=15 {
                let u = i as f32 / 15.0;
                scl.push(tr((-0.72 + 1.5 * u) * r, 0.36 * r + 0.16 * r * (u * std::f32::consts::PI * 3.0).abs().sin()));
            }
            tg_stroke_range(pixels, w, h, &scl, 0.0, fr, lw, col_line, alpha);
        }
    }
}

fn render_garden_around_text(st: &SearchState, pixels: &mut [u32], w: i32, h: i32, target_layer: u8) {
    if !crate::type_garden::is_enabled() || st.garden_letters.is_empty() {
        return;
    }
    let s = 22.0 * (st.dpi as f32 / 96.0);
    let boil_frame = 0u32;
    let boil_amp = 0.0f32;
    let recoil_px = 6.0 * (st.dpi as f32 / 96.0);

    // Bảng màu Type Garden (Rose Noir + Christmas Pink trên nền Dark Glass)
    let col_stem = (50, 87, 255);    // #3257FF
    let col_vein = (12, 16, 26);     // #0C101A
    let col_petal = (232, 24, 58);   // #E8183A
    let col_line = (255, 227, 230);  // #FFE3E6

    let active_ids: Vec<u32> = st.garden_letters.iter().filter(|l| l.dead_ms.is_none()).map(|l| l.id).collect();

    for l in &st.garden_letters {
        if l.ch == ' ' {
            continue;
        }
        let kk = match l.dead_ms {
            Some(d) => 1.0 - tg_eo(d as f32 / 260.0),
            None => 1.0,
        };
        if kk <= 0.01 {
            continue;
        }
        let age = l.age_ms as f32;
        let wpt = |x: f32, y: f32| -> (f32, f32) { (x, y) };
        let alpha = (kk * 242.0).round() as u8;

        let draw_stem = |pixels: &mut [u32], st_item: &GardenStem, fr_override: Option<f32>| {
            let fr = fr_override.unwrap_or_else(|| tg_eo((age - st_item.d0) / st_item.dur) * kk);
            if fr <= 0.0 || st_item.pts.len() < 2 {
                return;
            }
            let j = tg_jit(st_item.id, boil_frame, boil_amp);
            let pts: Vec<(f32, f32)> = st_item
                .pts
                .iter()
                .map(|&(px, py)| wpt(l.cx + px * s + j.0, l.base_y + py * s + j.1))
                .collect();
            let sw = (s * 0.042 * st_item.w).max(0.95);
            for sg in &st_item.segs {
                if sg.layer != target_layer {
                    continue;
                }
                let b = sg.u1.min(fr);
                if b <= sg.u0 {
                    continue;
                }
                tg_stroke_range(pixels, w, h, &pts, sg.u0, b, sw, col_stem, alpha);
            }
            for th in &st_item.thorns {
                if fr > th.u && tg_layer_at(&st_item.segs, th.u) == target_layer {
                    let (p, a) = tg_at(&pts, th.u);
                    let d = a + th.s * 2.3;
                    let tl = s * 0.07;
                    tg_seg(
                        pixels, w, h,
                        p.0, p.1,
                        p.0 + d.cos() * tl, p.1 + d.sin() * tl,
                        sw * 0.5,
                        col_stem,
                        alpha,
                    );
                }
            }
        };

        for st_item in &l.stems {
            draw_stem(pixels, st_item, None);
        }
        for st_item in &l.end_stems {
            draw_stem(pixels, st_item, None);
        }

        // Tua cuốn cuối từ (tend) giật lại khi Space cắt
        if let Some(tend) = &l.tend {
            let pos = active_ids.iter().position(|&id| id == l.id);
            let next_is_space = match pos {
                Some(idx) => idx + 1 >= active_ids.len()
                    || st.garden_letters.iter().find(|x| x.id == active_ids[idx + 1]).map(|x| x.ch == ' ').unwrap_or(true),
                None => true,
            };
            if l.dead_ms.is_some() || next_is_space {
                let mut fr = tg_eo(((l.age_ms.saturating_sub(l.tb_ms)) as f32 - 150.0) / 450.0);
                if let Some(cut) = l.cut_ms {
                    let recoil = tg_eo((l.age_ms.saturating_sub(cut)) as f32 / 150.0) * (recoil_px / (0.6 * s)).min(0.85);
                    fr *= 1.0 - recoil;
                }
                draw_stem(pixels, tend, Some(fr * kk));
            }
        }

        let draw_leaf = |pixels: &mut [u32], lf: &GardenLeaf| {
            if lf.layer != target_layer {
                return;
            }
            let sc = tg_spr((age - lf.d0) / 1000.0, 7.0, 15.0) * kk;
            if sc <= 0.0 {
                return;
            }
            let j = tg_jit(lf.id, boil_frame, boil_amp);
            let p = wpt(l.cx + lf.x * s + j.0, l.base_y + lf.y * s + j.1);
            tg_draw_leaf(pixels, w, h, p.0, p.1, lf.a + j.2, lf.len * s * sc, lf.bend, col_stem, col_vein, alpha);
        };
        for lf in &l.leaves {
            draw_leaf(pixels, lf);
        }
        for lf in &l.end_leaves {
            draw_leaf(pixels, lf);
        }

        let draw_rose = |pixels: &mut [u32], rs: &GardenRose| {
            if rs.layer != target_layer {
                return;
            }
            let a = age - rs.d0;
            if a < 0.0 {
                return;
            }
            let j = tg_jit(rs.id, boil_frame, boil_amp);
            let p = wpt(l.cx + rs.x * s + j.0, l.base_y + rs.y * s + j.1);
            tg_draw_rose(pixels, w, h, p.0, p.1, rs.r * s * kk, rs.rot + j.2, rs, a, col_petal, col_line, alpha);
        };
        for rs in &l.roses {
            draw_rose(pixels, rs);
        }
        for rs in &l.end_roses {
            draw_rose(pixels, rs);
        }
    }
}

struct SearchState {
    hwnd: HWND,
    edit_hwnd: HWND,
    visible: bool,
    closing: bool,
    close_ms: u32,
    query: String,
    sel_start: usize,
    sel_end: usize,
    results: Vec<SearchItem>,
    selected_idx: usize,
    hovered_idx: Option<usize>,
    cur_sel_y: f32,
    cur_drop_h: f32,
    target_drop_h: f32,
    garden_letters: Vec<GardenLetter>,
    garden_seed: u32,
    elapsed_ms: u32,
    dpi: i32,
    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
    icon_cache: HashMap<String, Vec<u32>>,
}

thread_local! {
    static STATE: RefCell<Option<SearchState>> = const { RefCell::new(None) };
}
static REGISTER_ONCE: Once = Once::new();

fn ensure_class() {
    REGISTER_ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

fn compute_window_rect(dpi: i32, result_count: usize) -> (i32, i32, i32, i32) {
    let pad = scale(GLOW_PAD_PX, dpi);
    let pill_w = scale(PILL_WIDTH_PX, dpi);
    let pill_h = scale(PILL_HEIGHT_PX, dpi);
    let win_w = pill_w + pad * 2;
    let dropdown_h = if result_count > 0 {
        scale(DROPDOWN_GAP_PX, dpi)
            + scale(DROPDOWN_PAD_Y_PX, dpi) * 2
            + scale(ROW_HEIGHT_PX, dpi) * result_count as i32
    } else {
        0
    };
    let win_h = pill_h + dropdown_h + pad * 2;

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let win_x = (screen_w - win_w) / 2;
    // Đặt thanh tìm kiếm thấp hơn một chút (~18% chiều cao màn hình, gần phía trên trung tâm)
    let top_y = (screen_h as f32 * 0.18).round() as i32;
    let win_y = top_y - pad;
    (win_x, win_y, win_w, win_h)
}

fn sync_from_edit(st: &mut SearchState) {
    if st.edit_hwnd.0.is_null() {
        return;
    }
    unsafe {
        let len = GetWindowTextLengthW(st.edit_hwnd);
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(st.edit_hwnd, &mut buf);
        let new_query = String::from_utf16_lossy(&buf[..copied as usize]);

        let mut s_start: u32 = 0;
        let mut s_end: u32 = 0;
        let _ = SendMessageW(
            st.edit_hwnd,
            EM_GETSEL,
            WPARAM(&mut s_start as *mut u32 as usize),
            LPARAM(&mut s_end as *mut u32 as isize),
        );
        // Chuyển UTF-16 code unit offset sang char index
        let slice = &buf[..copied as usize];
        let c_start = String::from_utf16_lossy(&slice[..(s_start as usize).min(slice.len())])
            .chars()
            .count();
        let c_end = String::from_utf16_lossy(&slice[..(s_end as usize).min(slice.len())])
            .chars()
            .count();

        let query_changed = new_query != st.query;
        st.query = new_query;
        st.sel_start = c_start.min(c_end);
        st.sel_end = c_start.max(c_end);

        if query_changed {
            update_results_and_layout(st);
            sync_garden_letters(st);
        }
    }
}

fn update_results_and_layout(st: &mut SearchState) {
    st.results = query_results(&st.query);
    if st.selected_idx >= st.results.len() {
        st.selected_idx = 0;
    }
    st.hovered_idx = None;
    let icon_sz = scale(22, st.dpi);
    for item in &st.results {
        if !st.icon_cache.contains_key(&item.path) {
            if let Some(rgba) = extract_icon_rgba(&item.path, icon_sz) {
                st.icon_cache.insert(item.path.clone(), rgba);
            }
        }
    }
    let (x, y, w, h) = compute_window_rect(st.dpi, st.results.len());
    st.win_x = x;
    st.win_y = y;
    st.win_w = w;
    st.win_h = h;
    st.target_drop_h = if st.results.is_empty() {
        0.0
    } else {
        (scale(DROPDOWN_PAD_Y_PX, st.dpi) * 2
            + scale(ROW_HEIGHT_PX, st.dpi) * st.results.len() as i32) as f32
    };
    if st.cur_drop_h < 1.0 && st.target_drop_h > 0.0 {
        st.cur_drop_h = st.target_drop_h * 0.25;
    }
    if !st.results.is_empty() && st.cur_sel_y >= st.results.len() as f32 {
        st.cur_sel_y = st.selected_idx as f32;
    }
}

fn render(st: &SearchState) {
    if !st.visible || st.hwnd.0.is_null() {
        return;
    }
    let w = st.win_w;
    let h = st.win_h;
    let dpi = st.dpi;
    let pad = scale(GLOW_PAD_PX, dpi) as f32;
    let pill_w = scale(PILL_WIDTH_PX, dpi) as f32;
    let pill_h = scale(PILL_HEIGHT_PX, dpi) as f32;

    let Some((dc, bmp, old, ptr)) = create_dib(w, h) else {
        return;
    };
    let len = (w * h) as usize;
    let pixels = unsafe { std::slice::from_raw_parts_mut(ptr, len) };

    let open_t = (st.elapsed_ms as f32 / 420.0).clamp(0.0, 1.0);
    let ease_open = 1.0 - (1.0 - open_t).powi(4);
    let text_reveal = ((open_t - 0.22) / 0.58).clamp(0.0, 1.0);
    let close_t = if st.closing {
        (st.close_ms as f32 / 180.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let ease_close = 1.0 - (1.0 - close_t).powi(2);

    let alpha_mul = (1.0 - (1.0 - (st.elapsed_ms as f32 / 180.0).clamp(0.0, 1.0)).powi(3)) * (1.0 - ease_close);
    let alpha_u8 = (alpha_mul * 255.0).round().clamp(0.0, 255.0) as u8;
    let y_slide = ((1.0 - ease_open) * (-scale(12, dpi) as f32)
        + ease_close * (-scale(8, dpi) as f32))
        .round() as i32;
    let pill_scale_x = lerp(0.22, 1.0, ease_open) * lerp(1.0, 0.90, ease_close);
    let pill_scale_y = lerp(0.62, 1.0, ease_open) * lerp(1.0, 0.92, ease_close);

    let elapsed_s = st.elapsed_ms as f32 * 0.001;
    let phase = elapsed_s * 3.8;
    let shimmer_u = ((elapsed_s * 0.9) % 2.4) - 0.5;
    let glow_reach = pad * 0.92;

    let pill_cx = w as f32 * 0.5;
    let pill_cy = pad + pill_h * 0.5;
    let pill_hx = pill_w * 0.5 * pill_scale_x;
    let pill_hy = pill_h * 0.5 * pill_scale_y;
    let pill_left = pill_cx - pill_hx;
    let pill_top = pill_cy - pill_hy;
    let pill_radius = pill_hy;

    let has_results = !st.results.is_empty() && st.cur_drop_h > 2.0;
    let drop_gap = scale(DROPDOWN_GAP_PX, dpi) as f32;
    let drop_pad_y = scale(DROPDOWN_PAD_Y_PX, dpi) as f32;
    let row_h = scale(ROW_HEIGHT_PX, dpi) as f32;
    let drop_top = pad + pill_h + drop_gap;
    let full_drop_h = drop_pad_y * 2.0 + row_h * st.results.len() as f32;
    let drop_h = if has_results {
        st.cur_drop_h.min(full_drop_h)
    } else {
        0.0
    };
    let drop_w = pill_w - scale(8, dpi) as f32;
    let drop_cx = pill_cx;
    let drop_cy = drop_top + drop_h * 0.5;
    let drop_hx = drop_w * 0.5;
    let drop_hy = drop_h * 0.5;
    let drop_radius = scale(14, dpi) as f32;

    let font_input = create_ui_font(scale(16, dpi), FW_MEDIUM.0 as i32);
    let font_title = create_ui_font(scale(14, dpi), FW_SEMIBOLD.0 as i32);
    let font_sub = create_ui_font(scale(12, dpi), FW_NORMAL.0 as i32);

    let text_left = (pill_left as i32) + scale(22, dpi);
    let text_right = (pill_left + pill_w) as i32 - scale(52, dpi);
    let input_rc = RECT {
        left: text_left,
        top: pill_top as i32,
        right: text_right,
        bottom: (pill_top + pill_h) as i32,
    };

    let is_placeholder = st.query.is_empty();
    let display_query = if is_placeholder {
        "Search apps, files...".to_string()
    } else {
        st.query.clone()
    };
    let mask_input = draw_text_alpha_mask(
        w,
        h,
        font_input,
        &[(
            display_query,
            input_rc,
            DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0,
        )],
    );

    // Selection & caret positions
    let prefix_start: String = st.query.chars().take(st.sel_start).collect();
    let prefix_end: String = st.query.chars().take(st.sel_end).collect();
    let sel_x1 = (text_left + measure_text_width(&prefix_start, font_input)).min(text_right) as f32;
    let sel_x2 = (text_left + measure_text_width(&prefix_end, font_input)).min(text_right) as f32;
    let has_selection = !is_placeholder && st.sel_end > st.sel_start && sel_x2 > sel_x1;
    let caret_x = sel_x2.min((text_right - 2) as f32);
    let caret_top = pill_cy - scale(9, dpi) as f32;
    let caret_bot = pill_cy + scale(9, dpi) as f32;
    let caret_pulse = 0.5 + 0.5 * (elapsed_s * 5.2).sin();
    let caret_alpha = if !has_selection {
        (caret_pulse * 240.0).round() as u8
    } else {
        0
    };

    // Text masks for up to 3 results
    let mut title_items = Vec::new();
    let mut sub_items = Vec::new();
    let mut tag_items = Vec::new();
    let drop_left = drop_cx - drop_hx;
    let row_icon_x = (drop_left as i32) + scale(14, dpi);
    let icon_sz = scale(22, dpi);
    let row_text_left = row_icon_x + icon_sz + scale(12, dpi);
    let row_tag_w = scale(52, dpi);
    let row_text_right = (drop_cx + drop_hx) as i32 - scale(14, dpi) - row_tag_w;

    for (idx, item) in st.results.iter().enumerate() {
        let r_top = (drop_top + drop_pad_y + idx as f32 * row_h) as i32;
        title_items.push((
            item.name.clone(),
            RECT {
                left: row_text_left,
                top: r_top + scale(6, dpi),
                right: row_text_right,
                bottom: r_top + scale(25, dpi),
            },
            DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0,
        ));
        sub_items.push((
            item.subtitle.clone(),
            RECT {
                left: row_text_left,
                top: r_top + scale(24, dpi),
                right: row_text_right,
                bottom: r_top + scale(42, dpi),
            },
            DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0,
        ));
        let tag = if item.is_app { "App" } else { "File" }.to_string();
        tag_items.push((
            tag,
            RECT {
                left: row_text_right,
                top: r_top,
                right: (drop_cx + drop_hx) as i32 - scale(14, dpi),
                bottom: r_top + row_h as i32,
            },
            DT_SINGLELINE.0 | DT_VCENTER.0 | DT_RIGHT.0,
        ));
    }

    let mask_titles = if has_results {
        draw_text_alpha_mask(w, h, font_title, &title_items)
    } else {
        Vec::new()
    };
    let mask_subs = if has_results {
        draw_text_alpha_mask(w, h, font_sub, &sub_items)
    } else {
        Vec::new()
    };
    let mask_tags = if has_results {
        draw_text_alpha_mask(w, h, font_sub, &tag_items)
    } else {
        Vec::new()
    };

    unsafe {
        let _ = DeleteObject(font_input);
        let _ = DeleteObject(font_title);
        let _ = DeleteObject(font_sub);
    }

    let mag_cx = pill_left + pill_w - scale(26, dpi) as f32;
    let mag_cy = pill_cy - scale(1, dpi) as f32;
    let mag_r = scale(6, dpi) as f32;
    let mag_stroke = scale(2, dpi).max(2) as f32 * 0.52;
    let handle_ax = mag_cx + mag_r * 0.72;
    let handle_ay = mag_cy + mag_r * 0.72;
    let handle_bx = mag_cx + mag_r + scale(5, dpi) as f32;
    let handle_by = mag_cy + mag_r + scale(5, dpi) as f32;

    // Chuẩn bị dữ liệu sóng nhiễu loạn quanh các chữ đã gõ (để làm méo border & tạo sóng nền)
    let wave_on = crate::type_garden::is_wave_enabled() && !st.garden_letters.is_empty();
    let dpi_s = dpi as f32 / 96.0;
    let wave_reach_x = 42.0 * dpi_s;
    let wave_reach_y = 38.0 * dpi_s;
    let wave_inv_rx2 = 1.0 / (wave_reach_x * wave_reach_x);
    let wave_inv_ry2 = 1.0 / (wave_reach_y * wave_reach_y);
    let mut wave_min_x = f32::MAX;
    let mut wave_max_x = f32::MIN;
    let mut wave_pts: Vec<(f32, f32, f32)> = Vec::new();
    if wave_on {
        wave_pts.reserve(st.garden_letters.len());
        for l in &st.garden_letters {
            if l.ch == ' ' {
                continue;
            }
            let kk = tg_wave_pulse(l);
            if kk <= 0.01 {
                continue;
            }
            let ly = l.base_y - 5.0 * dpi_s;
            if l.cx < wave_min_x { wave_min_x = l.cx; }
            if l.cx > wave_max_x { wave_max_x = l.cx; }
            wave_pts.push((l.cx, ly, kk));
        }
    }
    let has_wave = !wave_pts.is_empty();
    let wave_t = st.elapsed_ms as f32 * 0.0042;
    let wave_freq = 0.088 / dpi_s;

    for y in 0..h {
        let py = y as f32 + 0.5;
        let v_pill = ((py - pill_top) / pill_h).clamp(0.0, 1.0);
        let in_wave_y = has_wave && py >= (pill_top - 16.0 * dpi_s) && py <= (pill_top + pill_h + 16.0 * dpi_s);
        for x in 0..w {
            let px = x as f32 + 0.5;
            let u_pill = (px - pill_left) / pill_w;

            let mut border_disp = 0.0f32;
            if in_wave_y && px >= (wave_min_x - wave_reach_x) && px <= (wave_max_x + wave_reach_x) {
                let mut env = 0.0f32;
                for &(lx, ly, kk) in &wave_pts {
                    let dx = px - lx;
                    if dx.abs() > wave_reach_x {
                        continue;
                    }
                    let dy = py - ly;
                    let d2 = dx * dx * wave_inv_rx2 + dy * dy * wave_inv_ry2;
                    if d2 < 1.0 {
                        let g = (1.0 - d2).powi(2) * kk;
                        if g > env {
                            env = g;
                        }
                    }
                }
                if env > 0.005 {
                    let nx = px * wave_freq;
                    let ny = py * wave_freq;
                    let warp = (nx * 1.15 - wave_t * 1.3 + (ny * 1.4 + wave_t * 0.9).sin()).sin();
                    let w_turb = (nx * 1.65 + warp * 1.45 - wave_t * 2.1).sin() * 0.65
                        + (ny * 1.9 - nx * 0.9 + warp * 1.1 + wave_t * 1.6).cos() * 0.35;
                    border_disp = w_turb * 6.5 * dpi_s * env;
                }
            }

            let d_pill = rounded_rect_sdf(px, py, pill_cx, pill_cy, pill_hx, pill_hy, pill_radius) + border_disp;
            let theta = ((py - pill_cy) / pill_hy).atan2((px - pill_cx) / pill_hx);
            let (nr, ng, nb, hot) = border_neon_color(theta, phase);

            let mut c = 0u32;

            if d_pill > -1.0 && d_pill < glow_reach {
                let t = (1.0 - (d_pill.max(0.0) / glow_reach)).clamp(0.0, 1.0);
                let intensity = 0.45 + 0.72 * hot;
                let glow_a = (t.powf(2.6) * 135.0 * intensity).min(200.0) as u8;
                c = premul_bgra(nr as u8, ng as u8, nb as u8, glow_a);
            }

            if d_pill < 0.85 {
                let cov = (0.85 - d_pill).clamp(0.0, 1.0);
                let glass_a = (cov * (212.0 - v_pill * 14.0)).clamp(0.0, 255.0) as u8;
                let base_r = (22.0 - v_pill * 5.0) as u8;
                let base_g = (24.0 - v_pill * 5.0) as u8;
                let base_b = (34.0 - v_pill * 6.0) as u8;
                c = blend_over(c, base_r, base_g, base_b, glass_a);

                let inner_dist = (-d_pill).max(0.0);
                if inner_dist < scale(14, dpi) as f32 {
                    let it = 1.0 - (inner_dist / scale(14, dpi) as f32);
                    let ia = (it * it * (34.0 + 44.0 * hot) * cov).min(100.0) as u8;
                    c = blend_over(c, nr as u8, ng as u8, nb as u8, ia);
                }

                let du = u_pill - shimmer_u;
                let sweep = 1.0 / (1.0 + du * du * 22.0);
                if sweep > 0.08 {
                    let sa = (sweep * 16.0 * cov).min(26.0) as u8;
                    c = blend_over(c, 255, 255, 255, sa);
                }

                if d_pill > -2.2 {
                    let rim = (1.0 - ((d_pill + 0.35).abs() / 1.35)).clamp(0.0, 1.0);
                    let white_boost = hot * 0.5;
                    let rr = (nr + (255.0 - nr) * white_boost).min(255.0) as u8;
                    let rg = (ng + (255.0 - ng) * white_boost).min(255.0) as u8;
                    let rb = (nb + (255.0 - nb) * white_boost).min(255.0) as u8;
                    let ra = (rim * cov * (170.0 + 80.0 * hot)).min(255.0) as u8;
                    c = blend_over(c, rr, rg, rb, ra);
                }
            }

            // Vùng chọn text (Ctrl+A, Shift+Arrow...)
            if has_selection
                && px >= sel_x1
                && px <= sel_x2
                && py >= caret_top - 2.0
                && py <= caret_bot + 2.0
                && d_pill < -3.0
            {
                c = blend_over(c, 59, 130, 246, 120);
            }

            // Kính lúp bên phải hộp tìm kiếm
            let d_ring = (((px - mag_cx).powi(2) + (py - mag_cy).powi(2)).sqrt() - mag_r).abs()
                - mag_stroke;
            let d_handle = dist_to_segment(px, py, handle_ax, handle_ay, handle_bx, handle_by)
                - mag_stroke;
            let d_mag = d_ring.min(d_handle);
            if d_mag < 0.75 && d_pill < -2.0 && text_reveal > 0.01 {
                let ma = ((0.75 - d_mag).clamp(0.0, 1.0) * 235.0 * text_reveal) as u8;
                c = blend_over(c, 226, 236, 250, ma);
            }

            // Hộp kết quả bên dưới (border nhỏ hơn & viền mảnh nhẹ)
            if has_results {
                let d_drop =
                    rounded_rect_sdf(px, py, drop_cx, drop_cy, drop_hx, drop_hy, drop_radius);
                if d_drop > -0.5 && d_drop < scale(12, dpi) as f32 {
                    let t = (1.0 - (d_drop.max(0.0) / scale(12, dpi) as f32)).clamp(0.0, 1.0);
                    let sa = (t.powf(2.4) * 75.0) as u8;
                    c = blend_over(c, 18, 28, 48, sa);
                }
                if d_drop < 0.85 {
                    let cov = (0.85 - d_drop).clamp(0.0, 1.0);
                    let v_d = ((py - drop_top) / drop_h).clamp(0.0, 1.0);
                    let ga = (cov * (222.0 - v_d * 10.0)).clamp(0.0, 255.0) as u8;
                    c = blend_over(c, 18, 21, 31, ga);

                    // Highlight trượt mượt theo cur_sel_y + hover nhẹ
                    if let Some(hov_idx) = st.hovered_idx {
                        if hov_idx != st.selected_idx {
                            let hov_cy = drop_top + drop_pad_y + (hov_idx as f32 + 0.5) * row_h;
                            let d_hov = rounded_rect_sdf(
                                px,
                                py,
                                drop_cx,
                                hov_cy,
                                drop_hx - scale(6, dpi) as f32,
                                row_h * 0.5 - scale(2, dpi) as f32,
                                scale(9, dpi) as f32,
                            );
                            if d_hov < 0.7 {
                                let rc = (0.7 - d_hov).clamp(0.0, 1.0);
                                c = blend_over(c, 96, 165, 250, (rc * 26.0) as u8);
                            }
                        }
                    }
                    let sel_cy = drop_top + drop_pad_y + (st.cur_sel_y + 0.5) * row_h;
                    let d_sel = rounded_rect_sdf(
                        px,
                        py,
                        drop_cx,
                        sel_cy,
                        drop_hx - scale(6, dpi) as f32,
                        row_h * 0.5 - scale(2, dpi) as f32,
                        scale(9, dpi) as f32,
                    );
                    if d_sel < 0.7 && py <= drop_top + drop_h - 2.0 {
                        let rc = (0.7 - d_sel).clamp(0.0, 1.0);
                        c = blend_over(c, 96, 165, 250, (rc * 54.0) as u8);
                        if d_sel > -1.3 {
                            let rim = (1.0 - ((d_sel + 0.3).abs() / 1.0)).clamp(0.0, 1.0);
                            c = blend_over(c, 130, 195, 255, (rim * rc * 95.0) as u8);
                        }
                    }

                    if d_drop > -1.35 {
                        let rim = (1.0 - ((d_drop + 0.3).abs() / 1.05)).clamp(0.0, 1.0);
                        let ra = (rim * cov * 110.0).min(255.0) as u8;
                        c = blend_over(c, 125, 175, 245, ra);
                    }
                }
            }

            let idx = (y * w + x) as usize;
            if has_results && py <= drop_top + drop_h - 3.0 {
                let tt = mask_titles[idx];
                if tt != 0 {
                    c = blend_over(c, 244, 247, 252, tt);
                }
                let ts = mask_subs[idx];
                if ts != 0 {
                    c = blend_over(c, 148, 163, 184, ts);
                }
                let tg = mask_tags[idx];
                if tg != 0 {
                    c = blend_over(c, 115, 175, 245, (tg as u16 * 210 / 255) as u8);
                }
            }

            pixels[idx] = c;
        }
    }

    // Lớp 0: sóng nhiễu loạn + thân, lá, hoa nằm phía sau chữ
    render_wave_around_text(
        st,
        pixels,
        w,
        h,
        pill_top,
        pill_h,
        pill_cx,
        pill_cy,
        pill_hx,
        pill_hy,
        pill_radius,
    );
    render_garden_around_text(st, pixels, w, h, 0);

    // Vẽ chữ tìm kiếm & con trỏ lên trên lớp 0
    let y0_pill = (pill_top - 2.0).floor().max(0.0) as i32;
    let y1_pill = (pill_top + pill_h + 2.0).ceil().min((h - 1) as f32) as i32;
    let x0_pill = text_left.max(0);
    let x1_pill = text_right.min(w - 1);
    for y in y0_pill..=y1_pill {
        let py = y as f32 + 0.5;
        for x in x0_pill..=x1_pill {
            let px = x as f32 + 0.5;
            let d_pill = rounded_rect_sdf(px, py, pill_cx, pill_cy, pill_hx, pill_hy, pill_radius);
            if d_pill >= -3.0 {
                continue;
            }
            let idx = (y * w + x) as usize;
            let mut c = pixels[idx];
            let ta = mask_input[idx];
            if ta != 0 && text_reveal > 0.01 {
                let ta_vis = (ta as f32 * text_reveal).round() as u8;
                if is_placeholder {
                    c = blend_over(c, 148, 163, 184, (ta_vis as u16 * 185 / 255) as u8);
                } else {
                    c = blend_over(c, 248, 250, 252, ta_vis);
                }
            }
            if caret_alpha > 0
                && text_reveal > 0.01
                && (px - caret_x).abs() < 0.9
                && py >= caret_top
                && py <= caret_bot
            {
                let ca_vis = (caret_alpha as f32 * text_reveal).round() as u8;
                c = blend_over(c, 125, 200, 255, ca_vis);
            }
            pixels[idx] = c;
        }
    }

    // Lớp 1: thân, lá, hoa đan xen phía trước chữ
    render_garden_around_text(st, pixels, w, h, 1);

    if has_results {
        for (row_idx, item) in st.results.iter().enumerate() {
            if let Some(rgba) = st.icon_cache.get(&item.path) {
                let r_top = (drop_top + drop_pad_y + row_idx as f32 * row_h) as i32;
                let iy0 = r_top + (row_h as i32 - icon_sz) / 2;
                let ix0 = row_icon_x;
                for iy in 0..icon_sz {
                    let dst_y = iy0 + iy;
                    if dst_y < 0 || dst_y >= h {
                        continue;
                    }
                    for ix in 0..icon_sz {
                        let dst_x = ix0 + ix;
                        if dst_x < 0 || dst_x >= w {
                            continue;
                        }
                        let src_px = rgba[(iy * icon_sz + ix) as usize];
                        if (src_px >> 24) != 0 {
                            let d_idx = (dst_y * w + dst_x) as usize;
                            pixels[d_idx] = blend_premul(pixels[d_idx], src_px);
                        }
                    }
                }
            }
        }
    }

    let open_vel = (1.0 - open_t).powi(2);
    let close_vel = if st.closing { close_t } else { 0.0 };
    let blur_x = ((open_vel * 3.5 + close_vel * 2.5) * scale(1, dpi) as f32).clamp(0.0, 4.5);
    let blur_y = ((open_vel * 5.5 + close_vel * 4.5) * scale(1, dpi) as f32).clamp(0.0, 6.0);
    apply_motion_blur(pixels, w, h, blur_x, blur_y);

    unsafe {
        let screen_dc = GetDC(None);
        let pt_dst = POINT {
            x: st.win_x,
            y: st.win_y + y_slide,
        };
        let size = SIZE { cx: w, cy: h };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha_u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            st.hwnd,
            screen_dc,
            Some(&pt_dst),
            Some(&size),
            dc,
            Some(&pt_src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        ReleaseDC(None, screen_dc);
        let _ = SelectObject(dc, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(dc);
    }
}

fn tg_wave_pulse(l: &GardenLetter) -> f32 {
    if let Some(d) = l.dead_ms {
        return 1.0 - tg_eo(d as f32 / 220.0);
    }
    let age = l.age_ms as f32;
    const RISE_MS: f32 = 130.0;
    const TOTAL_MS: f32 = 1100.0;
    if age >= TOTAL_MS {
        return 0.0;
    }
    if age < RISE_MS {
        tg_eo(age / RISE_MS)
    } else {
        let u = (age - RISE_MS) / (TOTAL_MS - RISE_MS);
        (1.0 - u).powi(2)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_wave_around_text(
    st: &SearchState,
    pixels: &mut [u32],
    w: i32,
    h: i32,
    pill_top: f32,
    pill_h: f32,
    pill_cx: f32,
    pill_cy: f32,
    pill_hx: f32,
    pill_hy: f32,
    pill_radius: f32,
) {
    if !crate::type_garden::is_wave_enabled() || st.garden_letters.is_empty() {
        return;
    }
    let dpi_s = st.dpi as f32 / 96.0;
    let reach_x = 34.0 * dpi_s;
    let reach_y = 24.0 * dpi_s;
    let inv_rx2 = 1.0 / (reach_x * reach_x);
    let inv_ry2 = 1.0 / (reach_y * reach_y);

    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut active_pts: Vec<(f32, f32, f32)> = Vec::with_capacity(st.garden_letters.len());
    for l in &st.garden_letters {
        if l.ch == ' ' {
            continue;
        }
        let kk = tg_wave_pulse(l);
        if kk <= 0.01 {
            continue;
        }
        let ly = l.base_y - 5.0 * dpi_s;
        if l.cx < min_x { min_x = l.cx; }
        if l.cx > max_x { max_x = l.cx; }
        active_pts.push((l.cx, ly, kk));
    }
    if active_pts.is_empty() {
        return;
    }

    let x0 = (min_x - reach_x).floor().max(0.0) as i32;
    let x1 = (max_x + reach_x).ceil().min((w - 1) as f32) as i32;
    let y0 = (pill_top + 1.0).floor().max(0.0) as i32;
    let y1 = (pill_top + pill_h - 1.0).ceil().min((h - 1) as f32) as i32;
    let t = st.elapsed_ms as f32 * 0.0038;
    let freq = 0.095 / dpi_s;

    for y in y0..=y1 {
        let py = y as f32 + 0.5;
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let d_pill = rounded_rect_sdf(px, py, pill_cx, pill_cy, pill_hx, pill_hy, pill_radius);
            if d_pill >= -1.5 {
                continue;
            }

            let mut env = 0.0f32;
            for &(lx, ly, kk) in &active_pts {
                let dx = px - lx;
                if dx.abs() > reach_x {
                    continue;
                }
                let dy = py - ly;
                let d2 = dx * dx * inv_rx2 + dy * dy * inv_ry2;
                if d2 < 1.0 {
                    let g = (1.0 - d2).powi(2) * kk;
                    if g > env {
                        env = g;
                    }
                }
            }
            if env <= 0.01 {
                continue;
            }

            // Sóng nhiễu loạn 2 tầng (domain-warped turbulence wave)
            let nx = px * freq;
            let ny = py * freq;
            let warp = (nx * 1.15 - t * 1.3 + (ny * 1.4 + t * 0.9).sin()).sin();
            let w1 = ((nx * 1.7 + warp * 1.35 - t * 2.1).sin() * 0.5 + 0.5).powf(2.2);
            let w2 = ((ny * 2.1 - nx * 0.85 + warp * 1.1 + t * 1.6).cos() * 0.5 + 0.5).powf(2.4);
            let wave = (w1 * 0.65 + w2 * 0.55).min(1.0);
            let alpha = (env * wave * 115.0).round().min(140.0) as u8;
            if alpha == 0 {
                continue;
            }

            // Pha màu cyan -> violet -> pink theo sóng
            let c_mix = (0.5 + 0.5 * (nx * 0.9 - t + warp).sin()).clamp(0.0, 1.0);
            let r = (75.0 + c_mix * 165.0) as u8;
            let g = (195.0 - c_mix * 95.0) as u8;
            let b = (255.0 - c_mix * 45.0) as u8;
            let idx = (y * w + x) as usize;
            pixels[idx] = blend_over(pixels[idx], r, g, b, alpha);
        }
    }
}

fn finish_close_window(st: &mut SearchState) {
    st.visible = false;
    st.closing = false;
    st.close_ms = 0;
    unsafe {
        let _ = KillTimer(st.hwnd, TIMER_ANIM);
        let _ = ShowWindow(st.hwnd, SW_HIDE);
    }
}

fn close_window(st: &mut SearchState) {
    if !st.visible || st.closing {
        return;
    }
    st.closing = true;
    st.close_ms = 0;
}

fn force_foreground(hwnd: HWND, edit_hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        if fg_tid != 0 && fg_tid != cur_tid {
            let _ = AttachThreadInput(cur_tid, fg_tid, true);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(edit_hwnd);
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        } else {
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(edit_hwnd);
        }
    }
}

fn hit_test_row(st: &SearchState, x: i32, y: i32) -> Option<usize> {
    if st.results.is_empty() {
        return None;
    }
    let dpi = st.dpi;
    let pad = scale(GLOW_PAD_PX, dpi);
    let pill_h = scale(PILL_HEIGHT_PX, dpi);
    let drop_gap = scale(DROPDOWN_GAP_PX, dpi);
    let drop_pad_y = scale(DROPDOWN_PAD_Y_PX, dpi);
    let row_h = scale(ROW_HEIGHT_PX, dpi);
    let drop_w = scale(PILL_WIDTH_PX - 8, dpi);
    let drop_left = (st.win_w - drop_w) / 2;
    let drop_right = drop_left + drop_w;

    if x < drop_left || x > drop_right {
        return None;
    }
    let list_top = pad + pill_h + drop_gap + drop_pad_y;
    let rel_y = y - list_top;
    if rel_y < 0 {
        return None;
    }
    let idx = (rel_y / row_h) as usize;
    if idx < st.results.len() {
        Some(idx)
    } else {
        None
    }
}

fn hit_test_magnifier(st: &SearchState, x: i32, y: i32) -> bool {
    let dpi = st.dpi;
    let pad = scale(GLOW_PAD_PX, dpi);
    let pill_w = scale(PILL_WIDTH_PX, dpi);
    let pill_h = scale(PILL_HEIGHT_PX, dpi);
    let mag_x = pad + pill_w - scale(26, dpi);
    let mag_y = pad + pill_h / 2;
    let dx = x - mag_x;
    let dy = y - mag_y;
    let r = scale(18, dpi);
    dx * dx + dy * dy <= r * r
}

unsafe extern "system" fn edit_sub_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl = (GetKeyState(VK_CONTROL.0 as i32) & -0x8000i16) != 0;
            match vk {
                x if x == VK_ESCAPE.0 => {
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            close_window(st);
                        }
                    });
                    return LRESULT(0);
                }
                x if x == VK_RETURN.0 => {
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            if let Some(item) = st.results.get(st.selected_idx).cloned() {
                                close_window(st);
                                launch_item(&item);
                            }
                        }
                    });
                    return LRESULT(0);
                }
                x if x == VK_UP.0 => {
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            if !st.results.is_empty() {
                                st.selected_idx = if st.selected_idx == 0 {
                                    st.results.len() - 1
                                } else {
                                    st.selected_idx - 1
                                };
                                render(st);
                            }
                        }
                    });
                    return LRESULT(0);
                }
                x if x == VK_DOWN.0 || x == VK_TAB.0 => {
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            if !st.results.is_empty() {
                                st.selected_idx = (st.selected_idx + 1) % st.results.len();
                                render(st);
                            }
                        }
                    });
                    return LRESULT(0);
                }
                0x41 if ctrl => {
                    // Ctrl+A: Select all
                    let _ = SendMessageW(hwnd, EM_SETSEL, WPARAM(0), LPARAM(-1));
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            sync_from_edit(st);
                            render(st);
                        }
                    });
                    return LRESULT(0);
                }
                0x43 if ctrl => {
                    // Ctrl+C: Copy
                    let _ = SendMessageW(hwnd, EDIT_COPY, WPARAM(0), LPARAM(0));
                    return LRESULT(0);
                }
                0x56 if ctrl => {
                    // Ctrl+V: Paste
                    let _ = SendMessageW(hwnd, EDIT_PASTE, WPARAM(0), LPARAM(0));
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            sync_from_edit(st);
                            render(st);
                        }
                    });
                    return LRESULT(0);
                }
                0x58 if ctrl => {
                    // Ctrl+X: Cut
                    let _ = SendMessageW(hwnd, EDIT_CUT, WPARAM(0), LPARAM(0));
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            sync_from_edit(st);
                            render(st);
                        }
                    });
                    return LRESULT(0);
                }
                0x5A if ctrl => {
                    // Ctrl+Z: Undo
                    let _ = SendMessageW(hwnd, EDIT_UNDO, WPARAM(0), LPARAM(0));
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            sync_from_edit(st);
                            render(st);
                        }
                    });
                    return LRESULT(0);
                }
                x if x == VK_BACK.0 && ctrl => {
                    // Ctrl+Backspace: xóa toàn bộ hoặc từ trước
                    let _ = SetWindowTextW(hwnd, w!(""));
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            sync_from_edit(st);
                            render(st);
                        }
                    });
                    return LRESULT(0);
                }
                _ => {}
            }
        }
        WM_CHAR => {
            let code = wparam.0 as u32;
            // Nuốt các control char từ Ctrl+A/C/V/X/Z, Enter, Esc, Tab khỏi EDIT để không phát tiếng beep
            if (code < 0x20 && code != 0x08) || code == 0x7F {
                return LRESULT(0);
            }
        }
        WM_KEYUP | WM_LBUTTONUP => {
            let orig = ORIG_EDIT_PROC.get().copied().unwrap_or(0);
            let res = if orig != 0 {
                let proc_fn: WNDPROC = std::mem::transmute(orig);
                CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            };
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.visible {
                        sync_from_edit(st);
                        render(st);
                    }
                }
            });
            return res;
        }
        WM_KILLFOCUS => {
            let new_focus = HWND(wparam.0 as *mut _);
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.visible && new_focus != st.hwnd && new_focus != st.edit_hwnd {
                        close_window(st);
                    }
                }
            });
        }
        _ => {}
    }
    let orig = ORIG_EDIT_PROC.get().copied().unwrap_or(0);
    if orig != 0 {
        let proc_fn: WNDPROC = std::mem::transmute(orig);
        CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER if wparam.0 == TIMER_ANIM => {
            STATE.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut() {
                    if let Some(st) = borrow.as_mut() {
                        if st.visible {
                            st.elapsed_ms = st.elapsed_ms.saturating_add(TICK_MS);
                            for gl in &mut st.garden_letters {
                                gl.age_ms = gl.age_ms.saturating_add(TICK_MS);
                                if let Some(d) = gl.dead_ms.as_mut() {
                                    *d = d.saturating_add(TICK_MS);
                                }
                            }
                            st.garden_letters
                                .retain(|gl| gl.dead_ms.map(|d| d < 240).unwrap_or(true));
                            // Nội suy mượt chiều cao hộp kết quả & vị trí highlight
                            st.cur_drop_h += (st.target_drop_h - st.cur_drop_h) * 0.28;
                            if (st.target_drop_h - st.cur_drop_h).abs() < 0.5 {
                                st.cur_drop_h = st.target_drop_h;
                            }
                            let target_sel = st.selected_idx as f32;
                            st.cur_sel_y += (target_sel - st.cur_sel_y) * 0.34;
                            if (target_sel - st.cur_sel_y).abs() < 0.01 {
                                st.cur_sel_y = target_sel;
                            }
                            if st.closing {
                                st.close_ms = st.close_ms.saturating_add(TICK_MS);
                                if st.close_ms >= 140 {
                                    finish_close_window(st);
                                    return;
                                }
                            }
                            render(st);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        m if m == WM_USER + 42 => {
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.visible && !st.query.is_empty() {
                        update_results_and_layout(st);
                        render(st);
                    }
                }
            });
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == ID_EDIT && code == EN_CHANGE {
                STATE.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(st) = borrow.as_mut() {
                            if st.visible {
                                sync_from_edit(st);
                                render(st);
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_KILLFOCUS => {
            let new_focus = HWND(wparam.0 as *mut _);
            STATE.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut() {
                    if let Some(st) = borrow.as_mut() {
                        if st.visible && new_focus != st.hwnd && new_focus != st.edit_hwnd {
                            close_window(st);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETFOCUS => {
            STATE.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    if !st.edit_hwnd.0.is_null() {
                        let _ = SetFocus(st.edit_hwnd);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let hov = hit_test_row(st, x, y);
                    if hov != st.hovered_idx {
                        st.hovered_idx = hov;
                        render(st);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if let Some(idx) = hit_test_row(st, x, y) {
                        if let Some(item) = st.results.get(idx).cloned() {
                            close_window(st);
                            launch_item(&item);
                        }
                    } else if hit_test_magnifier(st, x, y) {
                        if let Some(item) = st.results.get(st.selected_idx).cloned() {
                            close_window(st);
                            launch_item(&item);
                        }
                    } else if !st.edit_hwnd.0.is_null() {
                        let _ = SetFocus(st.edit_hwnd);
                    }
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn ensure_window() -> Option<(HWND, HWND)> {
    ensure_class();
    STATE.with(|cell| {
        let mut opt = cell.borrow_mut();
        if let Some(st) = opt.as_ref() {
            if !st.hwnd.0.is_null() && unsafe { IsWindow(st.hwnd).as_bool() } {
                return Some((st.hwnd, st.edit_hwnd));
            }
        }
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let dpi = (GetDpiForSystem() as i32).max(96);
            let (wx, wy, ww, wh) = compute_window_rect(dpi, 0);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS_NAME,
                w!("KeyboardManagerSearch"),
                WS_POPUP,
                wx,
                wy,
                ww,
                wh,
                None,
                None,
                hinst,
                None,
            )
            .ok()?;

            let pad = scale(GLOW_PAD_PX, dpi);
            let pill_w = scale(PILL_WIDTH_PX, dpi);
            let pill_h = scale(PILL_HEIGHT_PX, dpi);
            let edit_x = pad + scale(22, dpi);
            let edit_y = pad + scale(12, dpi);
            let edit_w = pill_w - scale(74, dpi);
            let edit_h = pill_h - scale(24, dpi);

            let edit_hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | ES_AUTOHSCROLL as u32),
                edit_x,
                edit_y,
                edit_w,
                edit_h,
                hwnd,
                HMENU(ID_EDIT as *mut _),
                hinst,
                None,
            )
            .unwrap_or_default();

            let _ = ImmAssociateContext(hwnd, 0);

            if !edit_hwnd.0.is_null() {
                let _ = ImmAssociateContext(edit_hwnd, 0);
                let prev = SetWindowLongPtrW(
                    edit_hwnd,
                    GWLP_WNDPROC,
                    edit_sub_proc as *const () as isize,
                );
                let _ = ORIG_EDIT_PROC.set(prev);
            }

            *opt = Some(SearchState {
                hwnd,
                edit_hwnd,
                visible: false,
                closing: false,
                close_ms: 0,
                query: String::new(),
                sel_start: 0,
                sel_end: 0,
                results: Vec::new(),
                selected_idx: 0,
                hovered_idx: None,
                cur_sel_y: 0.0,
                cur_drop_h: 0.0,
                target_drop_h: 0.0,
                garden_letters: Vec::new(),
                garden_seed: 0x2468_ACE1,
                elapsed_ms: 0,
                dpi,
                win_x: wx,
                win_y: wy,
                win_w: ww,
                win_h: wh,
                icon_cache: HashMap::new(),
            });
            Some((hwnd, edit_hwnd))
        }
    })
}

pub fn toggle() {
    let Some((hwnd, edit_hwnd)) = ensure_window() else {
        return;
    };
    ensure_index_async(Some(hwnd));

    let was_visible = STATE.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|b| b.as_ref().map(|s| s.visible && !s.closing))
            .unwrap_or(false)
    });

    if was_visible {
        STATE.with(|cell| {
            if let Ok(mut borrow) = cell.try_borrow_mut() {
                if let Some(st) = borrow.as_mut() {
                    close_window(st);
                }
            }
        });
        return;
    }

    unsafe {
        if !edit_hwnd.0.is_null() {
            let _ = SetWindowTextW(edit_hwnd, w!(""));
        }
    }

    let opened = STATE.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            return false;
        };
        let Some(st) = borrow.as_mut() else {
            return false;
        };
        st.visible = true;
        st.closing = false;
        st.close_ms = 0;
        st.query.clear();
        st.sel_start = 0;
        st.sel_end = 0;
        st.results.clear();
        st.selected_idx = 0;
        st.hovered_idx = None;
        st.cur_sel_y = 0.0;
        st.cur_drop_h = 0.0;
        st.target_drop_h = 0.0;
        st.garden_letters.clear();
        st.elapsed_ms = 16;
        st.dpi = unsafe { (GetDpiForSystem() as i32).max(96) };
        let (wx, wy, ww, wh) = compute_window_rect(st.dpi, 0);
        st.win_x = wx;
        st.win_y = wy;
        st.win_w = ww;
        st.win_h = wh;
        render(st);
        true
    });

    if opened {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetTimer(hwnd, TIMER_ANIM, TICK_MS, None);
        }
        force_foreground(hwnd, edit_hwnd);
    }
}
