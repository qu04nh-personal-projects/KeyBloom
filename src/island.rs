//! Thông báo nổi dạng viên thuốc (Pill) ở cạnh trên màn hình:
//! hiệu ứng Aurora Mesh Gradient, Outer Glow tỏa sáng ở đáy & hai đầu, animation mượt 60fps.

use std::cell::RefCell;
use std::sync::Once;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS_NAME: PCWSTR = w!("KeyboardManagerIslandToast");
const TIMER_ANIM: usize = 1;
const TICK_MS: u32 = 16;

const FADE_IN_MS: u32 = 480;
const HOLD_MS: u32 = 2400;
const FADE_OUT_MS: u32 = 360;

/// Vị trí hiển thị thanh thông báo (đổi hằng số `TOAST_POSITION` bên dưới để tùy chỉnh).
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastPosition {
    TopCenter,
    TopLeft,
    TopRight,
    BottomCenter,
    BottomLeft,
    BottomRight,
}

const TOAST_POSITION: ToastPosition = ToastPosition::TopCenter;
const EDGE_OFFSET_X_PX: i32 = 12;
const EDGE_OFFSET_Y_PX: i32 = 36;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

impl ToastKind {
    #[allow(dead_code)]
    fn badge_rgb(self) -> (u8, u8, u8) {
        match self {
            ToastKind::Info => (96, 178, 255),
            ToastKind::Success => (72, 232, 185),
            ToastKind::Warning => (255, 206, 102),
            ToastKind::Error => (255, 118, 138),
        }
    }
}

struct CachedDibs {
    w: i32,
    h: i32,
    dc_main: HDC,
    bmp_main: HBITMAP,
    old_main: HGDIOBJ,
    main_ptr: *mut u32,
    text_alpha: Vec<u8>,
}

impl CachedDibs {
    fn destroy(&mut self) {
        unsafe {
            if !self.dc_main.0.is_null() {
                if !self.old_main.0.is_null() {
                    let _ = SelectObject(self.dc_main, self.old_main);
                }
                if !self.bmp_main.0.is_null() {
                    let _ = DeleteObject(self.bmp_main);
                }
                let _ = DeleteDC(self.dc_main);
            }
        }
        self.dc_main = HDC::default();
        self.bmp_main = HBITMAP::default();
        self.old_main = HGDIOBJ::default();
        self.main_ptr = std::ptr::null_mut();
    }
}

impl Drop for CachedDibs {
    fn drop(&mut self) {
        self.destroy();
    }
}

struct ToastState {
    hwnd: HWND,
    kind: ToastKind,
    text: String,
    elapsed_ms: u32,
    width: i32,
    height: i32,
    glow_pad: i32,
    target_x: i32,
    target_y: i32,
    dpi: i32,
    dibs: Option<CachedDibs>,
}

thread_local! {
    static STATE: RefCell<Option<ToastState>> = const { RefCell::new(None) };
}

static REGISTER_ONCE: Once = Once::new();

fn ensure_class() {
    REGISTER_ONCE.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

fn ensure_window() -> Option<HWND> {
    ensure_class();
    STATE.with(|cell| {
        let mut opt = cell.borrow_mut();
        if let Some(st) = opt.as_ref() {
            if !st.hwnd.0.is_null() && unsafe { IsWindow(st.hwnd).as_bool() } {
                return Some(st.hwnd);
            }
        }
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                CLASS_NAME,
                w!(""),
                WS_POPUP,
                0,
                0,
                100,
                40,
                None,
                None,
                hinst,
                None,
            )
            .ok()?;
            *opt = Some(ToastState {
                hwnd,
                kind: ToastKind::Info,
                text: String::new(),
                elapsed_ms: 0,
                width: 100,
                height: 40,
                glow_pad: 24,
                target_x: 0,
                target_y: 4,
                dpi: 96,
                dibs: None,
            });
            Some(hwnd)
        }
    })
}

#[inline]
fn scale(px: i32, dpi: i32) -> i32 {
    (px * dpi + 48) / 96
}

fn create_font(dpi: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -scale(14, dpi),
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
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

fn work_rect_for_cursor() -> RECT {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        }
    }
}

#[inline]
fn rounded_rect_sdf(px: f32, py: f32, cx: f32, cy: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    let out = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let inside = qx.max(qy).min(0.0);
    out + inside - r
}

#[inline]
fn premul_bgra(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let a32 = a as u32;
    let rp = (r as u32 * a32 + 127) / 255;
    let gp = (g as u32 * a32 + 127) / 255;
    let bp = (b as u32 * a32 + 127) / 255;
    (a32 << 24) | (rp << 16) | (gp << 8) | bp
}

#[inline]
fn blend_over(dst: u32, r: u8, g: u8, b: u8, a: u8) -> u32 {
    if a == 0 {
        return dst;
    }
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;

    let sa = a as u32;
    let inv = 255 - sa;
    let sr = (r as u32 * sa + 127) / 255;
    let sg = (g as u32 * sa + 127) / 255;
    let sb = (b as u32 * sa + 127) / 255;

    let out_a = (sa + ((da * inv + 127) / 255)).min(255);
    let out_r = (sr + ((dr * inv + 127) / 255)).min(255);
    let out_g = (sg + ((dg * inv + 127) / 255)).min(255);
    let out_b = (sb + ((db * inv + 127) / 255)).min(255);
    (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b
}

/// Hòa trộn Aurora Mesh Gradient mượt mà giữa xanh dương, tím nhạt, hồng đào, xanh ngọc, vàng nhạt và trắng sáng.
#[inline]
/// Màu neon chạy dọc viền kiểu video (Vàng cam rực -> Tím điện -> Xanh lam dịu)
fn border_neon_color(theta: f32, phase: f32, kind: ToastKind) -> (f32, f32, f32, f32) {
    let hot_angle = -0.35 + phase * 0.72;
    let diff = (theta - hot_angle).cos();
    let hot = ((diff + 1.0) * 0.5).powf(2.2);

    let (r, g, b) = match kind {
        ToastKind::Success => (
            42.0 * (1.0 - hot) + 160.0 * hot,
            215.0 * (1.0 - hot) + 255.0 * hot,
            175.0 * (1.0 - hot) + 210.0 * hot,
        ),
        ToastKind::Warning => (
            235.0 * (1.0 - hot) + 255.0 * hot,
            110.0 * (1.0 - hot) + 225.0 * hot,
            60.0 * (1.0 - hot) + 120.0 * hot,
        ),
        ToastKind::Error => (
            190.0 * (1.0 - hot) + 255.0 * hot,
            65.0 * (1.0 - hot) + 125.0 * hot,
            185.0 * (1.0 - hot) + 110.0 * hot,
        ),
        ToastKind::Info => {
            let mid = ((theta - (hot_angle - 1.4)).cos() * 0.5 + 0.5).powf(1.5);
            let base_r = 118.0 + 70.0 * mid;
            let base_g = 76.0 + 48.0 * mid;
            let base_b = 248.0 - 20.0 * mid;
            (
                base_r * (1.0 - hot) + 255.0 * hot,
                base_g * (1.0 - hot) + 188.0 * hot,
                base_b * (1.0 - hot) + 86.0 * hot,
            )
        }
    };

    (r.clamp(0.0, 255.0), g.clamp(0.0, 255.0), b.clamp(0.0, 255.0), hot)
}

fn prepare_resources(st: &mut ToastState) {
    unsafe {
        let dpi = GetDpiForSystem() as i32;
        st.dpi = if dpi > 0 { dpi } else { 96 };

        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(screen_dc);
        let font = create_font(st.dpi);
        let old_font = SelectObject(mem_dc, font);

        let mut wide: Vec<u16> = st.text.encode_utf16().collect();
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: scale(520, st.dpi),
            bottom: 0,
        };
        if !wide.is_empty() {
            DrawTextW(
                mem_dc,
                &mut wide,
                &mut rc,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
        }

        let _ = SelectObject(mem_dc, old_font);
        let _ = DeleteObject(font);
        let _ = DeleteDC(mem_dc);

        let glow_pad = scale(18, st.dpi);
        let pad_x = scale(22, st.dpi);
        let pill_w = (pad_x + rc.right + pad_x)
            .clamp(scale(160, st.dpi), scale(460, st.dpi));
        let pill_h = scale(40, st.dpi);

        st.glow_pad = glow_pad;
        st.width = pill_w + glow_pad * 2;
        st.height = pill_h + glow_pad * 2;

        let mon = work_rect_for_cursor();
        let pad_x = scale(EDGE_OFFSET_X_PX, st.dpi);
        let pad_y = scale(EDGE_OFFSET_Y_PX, st.dpi);
        let center_x = mon.left + ((mon.right - mon.left) - st.width) / 2;
        let left_x = mon.left + pad_x - st.glow_pad;
        let right_x = mon.right - st.width - pad_x + st.glow_pad;
        let top_y = mon.top + pad_y - st.glow_pad;
        let bottom_y = mon.bottom - st.height - pad_y + st.glow_pad;

        let (tx, ty) = match TOAST_POSITION {
            ToastPosition::TopCenter => (center_x, top_y),
            ToastPosition::TopLeft => (left_x, top_y),
            ToastPosition::TopRight => (right_x, top_y),
            ToastPosition::BottomCenter => (center_x, bottom_y),
            ToastPosition::BottomLeft => (left_x, bottom_y),
            ToastPosition::BottomRight => (right_x, bottom_y),
        };
        st.target_x = tx;
        st.target_y = ty;

        let need_new = st
            .dibs
            .as_ref()
            .map_or(true, |d| d.w != st.width || d.h != st.height);

        if need_new {
            st.dibs = None;
            let dc_main = CreateCompatibleDC(screen_dc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: st.width,
                    biHeight: -st.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut main_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            if let Ok(bmp_main) =
                CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut main_ptr, None, 0)
            {
                let old_main = SelectObject(dc_main, bmp_main);
                st.dibs = Some(CachedDibs {
                    w: st.width,
                    h: st.height,
                    dc_main,
                    bmp_main,
                    old_main,
                    main_ptr: main_ptr as *mut u32,
                    text_alpha: vec![0; (st.width * st.height) as usize],
                });
            } else {
                let _ = DeleteDC(dc_main);
            }
        }

        // Render mặt nạ chữ 1 lần cho nội dung hiện tại
        if let Some(dibs) = st.dibs.as_mut() {
            let dc_text = CreateCompatibleDC(screen_dc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: st.width,
                    biHeight: -st.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut text_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            if let Ok(bmp_text) =
                CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut text_ptr, None, 0)
            {
                let old_text = SelectObject(dc_text, bmp_text);
                let len = (st.width * st.height) as usize;
                let text_pixels = std::slice::from_raw_parts_mut(text_ptr as *mut u32, len);
                text_pixels.fill(0);

                let font = create_font(st.dpi);
                let old_font = SelectObject(dc_text, font);
                SetBkMode(dc_text, TRANSPARENT);
                SetTextColor(dc_text, COLORREF(0x00FF_FFFF));

                let mut text_rc = RECT {
                    left: glow_pad + scale(14, st.dpi),
                    top: glow_pad,
                    right: st.width - glow_pad - scale(14, st.dpi),
                    bottom: st.height - glow_pad,
                };
                let mut wide: Vec<u16> = st.text.encode_utf16().collect();
                if !wide.is_empty() {
                    DrawTextW(
                        dc_text,
                        &mut wide,
                        &mut text_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                }
                let _ = SelectObject(dc_text, old_font);
                let _ = DeleteObject(font);

                for idx in 0..len {
                    let tp = text_pixels[idx];
                    if (tp & 0x00FF_FFFF) != 0 {
                        let r = ((tp >> 16) & 0xFF) as u32;
                        let g = ((tp >> 8) & 0xFF) as u32;
                        let b = (tp & 0xFF) as u32;
                        dibs.text_alpha[idx] = ((r * 77 + g * 150 + b * 29) >> 8).min(255) as u8;
                    } else {
                        dibs.text_alpha[idx] = 0;
                    }
                }

                let _ = SelectObject(dc_text, old_text);
                let _ = DeleteObject(bmp_text);
            }
            let _ = DeleteDC(dc_text);
        }

        ReleaseDC(None, screen_dc);
    }
}

struct AnimParams {
    alpha: u8,
    y_offset: i32,
    scale_x: f32,
    scale_y: f32,
    text_alpha_mul: f32,
    blur_x: f32,
    blur_y: f32,
    done: bool,
}

fn apply_motion_blur(pixels: &mut [u32], w: i32, h: i32, blur_x: f32, blur_y: f32) {
    let mag = (blur_x * blur_x + blur_y * blur_y).sqrt();
    if mag < 0.35 || w <= 2 || h <= 2 {
        return;
    }
    let src = pixels.to_vec();
    // 5-tap directional kernel (weights sum to 256)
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

fn render_frame(st: &ToastState, anim: &AnimParams) {
    let Some(dibs) = st.dibs.as_ref() else { return };
    if dibs.main_ptr.is_null() {
        return;
    }

    let w = st.width;
    let h = st.height;
    let len = (w * h) as usize;
    let pixels = unsafe { std::slice::from_raw_parts_mut(dibs.main_ptr, len) };

    let dpi = st.dpi;
    let pad = st.glow_pad as f32;
    let pill_w = w as f32 - pad * 2.0;
    let pill_h = h as f32 - pad * 2.0;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let hx = (pill_w * 0.5) * anim.scale_x;
    let hy = (pill_h * 0.5) * anim.scale_y;
    let radius = hy; // border-radius: 9999px

    let cur_left = cx - hx;
    let cur_top = cy - hy;
    let cur_w = (hx * 2.0).max(1.0);
    let cur_h = (hy * 2.0).max(1.0);

    let elapsed_s = st.elapsed_ms as f32 * 0.001;
    let phase = elapsed_s * 4.2;
    let shimmer_u = ((elapsed_s * 1.15) % 1.9) - 0.45;

    // Nhịp thở của vùng sáng ngoài và gợn sóng khi mới xuất hiện
    let arrival_bloom = if elapsed_s < 0.75 {
        let bt = (elapsed_s / 0.75).sin();
        1.0 + 0.32 * bt
    } else {
        1.0
    };
    let _breathe = arrival_bloom * (1.0 + 0.14 * (elapsed_s * 5.0).sin());

    let cur_right = cx + hx;
    let text_safe_left = cur_left + scale(10, dpi) as f32;
    let text_safe_right = cur_right - scale(10, dpi) as f32;
    let text_border_margin = -(scale(4, dpi) as f32);

    let glow_reach = pad * 0.96;

    for y in 0..h {
        let py = y as f32 + 0.5;
        let v = (py - cur_top) / cur_h;
        for x in 0..w {
            let px = x as f32 + 0.5;
            let u = (px - cur_left) / cur_w;

            let d_pill = rounded_rect_sdf(px, py, cx, cy, hx, hy, radius);
            let theta = ((py - cy) / hy.max(1.0)).atan2((px - cx) / hx.max(1.0));
            let (nr, ng, nb, hot) = border_neon_color(theta, phase, st.kind);

            // 1) Neon Outer Border Glow tỏa ra ngoài viền (rực nhất ở góc vàng cam & tím như video)
            let mut c = 0u32;
            if d_pill > -1.0 && d_pill < glow_reach {
                let t = (1.0 - (d_pill.max(0.0) / glow_reach)).clamp(0.0, 1.0);
                let intensity = 0.45 + 0.75 * hot;
                let glow_a = (t.powf(2.6) * 145.0 * intensity).min(210.0) as u8;
                c = premul_bgra(nr as u8, ng as u8, nb as u8, glow_a);
            }

            // 2) Thân viên thuốc Dark Smoked Glass trong suốt + Viền Neon Glow Highlight
            if d_pill < 0.85 {
                let cov = (0.85 - d_pill).clamp(0.0, 1.0);

                // Nền kính tối trong suốt (~78% alpha để nhìn xuyên mờ phía sau, làm nổi bật viền neon)
                let vt = v.clamp(0.0, 1.0);
                let glass_a = (cov * (206.0 - vt * 16.0)).clamp(0.0, 255.0) as u8;
                let base_r = (22.0 - vt * 6.0) as u8;
                let base_g = (24.0 - vt * 6.0) as u8;
                let base_b = (34.0 - vt * 7.0) as u8;
                c = blend_over(c, base_r, base_g, base_b, glass_a);

                // Ánh hắt nhẹ từ viền neon vào bên trong mép kính
                let inner_dist = (-d_pill).max(0.0);
                if inner_dist < scale(14, dpi) as f32 {
                    let it = 1.0 - (inner_dist / scale(14, dpi) as f32);
                    let ia = (it * it * (38.0 + 52.0 * hot) * cov).min(110.0) as u8;
                    c = blend_over(c, nr as u8, ng as u8, nb as u8, ia);
                }

                // Tia sáng kính quét nhẹ trên bề mặt
                let du1 = u - shimmer_u;
                let sweep = 1.0 / (1.0 + du1 * du1 * 22.0);
                if sweep > 0.08 {
                    let sa = (sweep * 18.0 * cov).min(30.0) as u8;
                    c = blend_over(c, 255, 255, 255, sa);
                }

                // Viền Neon Glow Highlight (1.8px rực rỡ + lõi trắng sáng ở điểm hotspot)
                if d_pill > -2.2 {
                    let rim = (1.0 - ((d_pill + 0.35).abs() / 1.35)).clamp(0.0, 1.0);
                    let white_boost = hot * 0.55;
                    let rr = (nr + (255.0 - nr) * white_boost).min(255.0) as u8;
                    let rg = (ng + (255.0 - ng) * white_boost).min(255.0) as u8;
                    let rb = (nb + (255.0 - nb) * white_boost).min(255.0) as u8;
                    let ra = (rim * cov * (175.0 + 80.0 * hot)).min(255.0) as u8;
                    c = blend_over(c, rr, rg, rb, ra);
                }
            }

            // Chỉ hiện chữ hoàn toàn bên trong border an toàn (không bao giờ chạm viền hay orb)
            let idx = (y * w + x) as usize;
            let ta = dibs.text_alpha[idx];
            if ta != 0
                && d_pill < text_border_margin
                && px >= text_safe_left
                && px <= text_safe_right
                && anim.text_alpha_mul > 0.01
            {
                let effective_ta = ((ta as f32) * anim.text_alpha_mul).round().min(255.0) as u8;
                c = blend_over(c, 248, 250, 252, effective_ta);
            }
            pixels[idx] = c;
        }
    }

    apply_motion_blur(pixels, w, h, anim.blur_x, anim.blur_y);

    unsafe {
        let screen_dc = GetDC(None);
        let pt_dst = POINT {
            x: st.target_x,
            y: st.target_y + anim.y_offset,
        };
        let size = SIZE { cx: w, cy: h };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: anim.alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            st.hwnd,
            screen_dc,
            Some(&pt_dst),
            Some(&size),
            dibs.dc_main,
            Some(&pt_src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        ReleaseDC(None, screen_dc);
    }
}

fn animation_frame(elapsed_ms: u32, dpi: i32) -> AnimParams {
    let dir_sign = match TOAST_POSITION {
        ToastPosition::TopCenter | ToastPosition::TopLeft | ToastPosition::TopRight => -1,
        ToastPosition::BottomCenter | ToastPosition::BottomLeft | ToastPosition::BottomRight => 1,
    };

    if elapsed_ms < FADE_IN_MS {
        let t = elapsed_ms as f32 / FADE_IN_MS as f32;
        let alpha_t = (elapsed_ms as f32 / 180.0).clamp(0.0, 1.0);
        let alpha_ease = 1.0 - (1.0 - alpha_t).powi(3);

        // Ease-out mượt để border viên thuốc từ từ dãn rộng ra từ tâm
        let expand_ease = 1.0 - (1.0 - t).powi(4);

        let scale_x = 0.14 + 0.86 * expand_ease;
        let scale_y = 0.56 + 0.44 * (1.0 - (1.0 - t).powi(3));
        let text_alpha_mul = ((t - 0.34) / 0.56).clamp(0.0, 1.0);
        let dy = dir_sign * ((1.0 - expand_ease) * (scale(18, dpi) as f32)).round() as i32;
        let speed = (1.0 - t).powi(2);
        let blur_x = (speed * scale(4, dpi) as f32).clamp(0.0, 4.5);
        let blur_y = (speed * scale(2, dpi) as f32).clamp(0.0, 2.5);

        AnimParams {
            alpha: (alpha_ease * 255.0).round().clamp(0.0, 255.0) as u8,
            y_offset: dy,
            scale_x,
            scale_y,
            text_alpha_mul,
            blur_x,
            blur_y,
            done: false,
        }
    } else if elapsed_ms < FADE_IN_MS + HOLD_MS {
        AnimParams {
            alpha: 255,
            y_offset: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            text_alpha_mul: 1.0,
            blur_x: 0.0,
            blur_y: 0.0,
            done: false,
        }
    } else if elapsed_ms < FADE_IN_MS + HOLD_MS + FADE_OUT_MS {
        let t = (elapsed_ms - FADE_IN_MS - HOLD_MS) as f32 / FADE_OUT_MS as f32;
        let ease = 1.0 - t * t * t;
        let shrink = t * t;
        let scale_x = 1.0 - 0.68 * shrink;
        let scale_y = 1.0 - 0.32 * shrink;
        let text_alpha_mul = (1.0 - t / 0.42).clamp(0.0, 1.0);
        let dy = dir_sign * (shrink * (scale(18, dpi) as f32)).round() as i32;
        let blur_x = (t * scale(6, dpi) as f32).clamp(0.0, 7.0);
        let blur_y = (t * scale(4, dpi) as f32).clamp(0.0, 5.0);

        AnimParams {
            alpha: (ease * 255.0).round() as u8,
            y_offset: dy,
            scale_x,
            scale_y,
            text_alpha_mul,
            blur_x,
            blur_y,
            done: false,
        }
    } else {
        AnimParams {
            alpha: 0,
            y_offset: 0,
            scale_x: 1.0,
            scale_y: 1.0,
            text_alpha_mul: 0.0,
            blur_x: 0.0,
            blur_y: 0.0,
            done: true,
        }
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
            let mut hide = false;
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.elapsed_ms = st.elapsed_ms.saturating_add(TICK_MS);
                    let anim = animation_frame(st.elapsed_ms, st.dpi);
                    if anim.done {
                        hide = true;
                    } else {
                        render_frame(st, &anim);
                    }
                }
            });
            if hide {
                let _ = KillTimer(hwnd, TIMER_ANIM);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn show_toast(kind: ToastKind, message: &str) {
    let Some(hwnd) = ensure_window() else { return };
    STATE.with(|cell| {
        let mut opt = cell.borrow_mut();
        if let Some(st) = opt.as_mut() {
            st.kind = kind;
            st.text = message.to_string();
            st.elapsed_ms = 0;
            prepare_resources(st);
            let anim = animation_frame(0, st.dpi);
            render_frame(st, &anim);
        }
    });
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        SetTimer(hwnd, TIMER_ANIM, TICK_MS, None);
    }
}

#[allow(dead_code)]
pub fn show(message: &str) {
    show_toast(ToastKind::Info, message);
}
