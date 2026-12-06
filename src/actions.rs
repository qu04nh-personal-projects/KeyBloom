use crate::config::{config_path, Action};
use crate::island::{self, ToastKind};
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const RUN_REG_PATH: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE_NAME: PCWSTR = w!("KeyboardManager");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn taskbars() -> Vec<HWND> {
    let mut list = Vec::new();
    unsafe {
        if let Ok(h) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !h.0.is_null() {
                list.push(h);
            }
        }
        let mut prev = HWND::default();
        while let Ok(h) = FindWindowExW(None, prev, w!("Shell_SecondaryTrayWnd"), None) {
            if h.0.is_null() {
                break;
            }
            list.push(h);
            prev = h;
        }
    }
    list
}

pub fn set_taskbar_visible(visible: bool) {
    let cmd = if visible { SW_SHOW } else { SW_HIDE };
    for h in taskbars() {
        unsafe {
            let _ = ShowWindow(h, cmd);
        }
    }
}

static HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn is_taskbar_hidden() -> bool {
    if !HIDDEN.load(Ordering::SeqCst) {
        return false;
    }
    // Đồng bộ nếu Explorer tự hiện lại taskbar
    unsafe {
        if let Ok(h) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !h.0.is_null() && IsWindowVisible(h).as_bool() {
                HIDDEN.store(false, Ordering::SeqCst);
                return false;
            }
        }
    }
    true
}

pub fn is_autohide_enabled() -> bool {
    unsafe {
        let mut abd = appbar_data();
        (SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32) & ABS_AUTOHIDE != 0
    }
}

fn appbar_data() -> APPBARDATA {
    APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, ..Default::default() }
}

fn set_autohide(on: bool) {
    unsafe {
        let mut abd = appbar_data();
        abd.lParam = LPARAM(if on { ABS_AUTOHIDE } else { ABS_ALWAYSONTOP } as isize);
        SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

/// Ẩn hẳn taskbar mà không để lại viền kích hoạt khi rê chuột (tắt chế độ auto-hide).
fn hide_taskbar() {
    if is_taskbar_hidden() {
        return;
    }
    HIDDEN.store(true, Ordering::SeqCst);
    set_autohide(true);
    set_taskbar_visible(false);
}

/// Hiện lại taskbar và tắt chế độ auto-hide khi thoát khỏi trạng thái ẩn hẳn.
pub fn restore_taskbar() {
    if HIDDEN.swap(false, Ordering::SeqCst) {
        set_autohide(false);
    }
    set_taskbar_visible(true);
    set_tray_area_visible(true);
}

static TRAY_COVER_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static TRAY_COVER_COLOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x00202020);
static TRAY_COVER_ONCE: std::sync::Once = std::sync::Once::new();

unsafe extern "system" fn tray_cover_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let col = TRAY_COVER_COLOR.load(Ordering::SeqCst);
        let brush = CreateSolidBrush(COLORREF(col));
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        FillRect(hdc, &rc, brush);
        let _ = DeleteObject(brush);
        let _ = EndPaint(hwnd, &ps);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_tray_cover_hwnd() -> HWND {
    let cur = TRAY_COVER_HWND.load(Ordering::SeqCst);
    if cur != 0 {
        return HWND(cur as *mut std::ffi::c_void);
    }
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let cls = w!("KeyBloomTrayCover");
        TRAY_COVER_ONCE.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(tray_cover_proc),
                hInstance: hinst.into(),
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls,
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinst,
            None,
        )
        .unwrap_or_default();
        TRAY_COVER_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        hwnd
    }
}

fn primary_tray_rect() -> Option<(RECT, RECT)> {
    unsafe {
        let tb = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        if tb.0.is_null() {
            return None;
        }
        let mut tb_rc = RECT::default();
        if GetWindowRect(tb, &mut tb_rc).is_err() {
            return None;
        }
        if let Ok(tn) = FindWindowExW(tb, None, w!("TrayNotifyWnd"), None) {
            if !tn.0.is_null() {
                let mut tn_rc = RECT::default();
                if GetWindowRect(tn, &mut tn_rc).is_ok() && tn_rc.right > tn_rc.left + 8 {
                    return Some((tb_rc, tn_rc));
                }
            }
        }
        if let Ok(rb) = FindWindowExW(tb, None, w!("ReBarWindow32"), None) {
            if !rb.0.is_null() {
                let mut rb_rc = RECT::default();
                if GetWindowRect(rb, &mut rb_rc).is_ok() && rb_rc.right < tb_rc.right - 20 {
                    let tn_rc = RECT {
                        left: rb_rc.right,
                        top: tb_rc.top,
                        right: tb_rc.right,
                        bottom: tb_rc.bottom,
                    };
                    return Some((tb_rc, tn_rc));
                }
            }
        }
        None
    }
}

pub fn set_tray_area_visible(visible: bool) {
    let cover = ensure_tray_cover_hwnd();
    if cover.0.is_null() {
        return;
    }
    unsafe {
        if visible {
            let _ = ShowWindow(cover, SW_HIDE);
        } else if let Some((tb_rc, tn_rc)) = primary_tray_rect() {
            let x = (tn_rc.left - 4).max(tb_rc.left);
            let y = tb_rc.top + 1;
            let cw = (tb_rc.right - x).max(1);
            let ch = (tb_rc.bottom - y).max(1);
            let sample_x = (x - 8).max(tb_rc.left + 2);
            let sample_y = (tb_rc.top + tb_rc.bottom) / 2;
            let sdc = GetDC(None);
            let px = GetPixel(sdc, sample_x, sample_y);
            ReleaseDC(None, sdc);
            if px.0 != CLR_INVALID {
                TRAY_COVER_COLOR.store(px.0, Ordering::SeqCst);
            }
            let _ = SetWindowPos(
                cover,
                HWND_TOPMOST,
                x,
                y,
                cw,
                ch,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(cover, None, true);
        }
    }
}

pub fn toggle_tray_area() {
    let cover = ensure_tray_cover_hwnd();
    let is_hidden = !cover.0.is_null() && unsafe { IsWindowVisible(cover).as_bool() };
    set_tray_area_visible(is_hidden);
    island::show_toast(
        ToastKind::Info,
        if is_hidden {
            "System tray shown"
        } else {
            "System tray hidden"
        },
    );
}

pub fn toggle_taskbar() {
    if is_taskbar_hidden() {
        restore_taskbar();
    } else {
        hide_taskbar();
    }
}

/// Bật/tắt chế độ tự ẩn taskbar; nếu đang ẩn hẳn thì tắt ẩn hẳn và chuyển sang bật auto-hide.
pub fn toggle_autohide() -> bool {
    if is_taskbar_hidden() {
        HIDDEN.store(false, Ordering::SeqCst);
        set_taskbar_visible(true);
        set_autohide(true);
        true
    } else {
        let next = !is_autohide_enabled();
        set_autohide(next);
        next
    }
}

fn split_command(cmd: &str) -> (&str, &str) {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (&rest[..end], rest[end + 1..].trim());
        }
    }
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return (trimmed, "");
    }
    if let Some(idx) = trimmed.find(char::is_whitespace) {
        (&trimmed[..idx], trimmed[idx..].trim())
    } else {
        (trimmed, "")
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn find_file_in_dir(dir: &std::path::Path, target_lower: &str, lnk_lower: Option<&str>, depth: usize, max_depth: usize) -> Option<String> {
    if depth > max_depth || !dir.exists() {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_lower = name.to_string_lossy().to_lowercase();
        if path.is_dir() {
            if depth < max_depth {
                if let Some(found) = find_file_in_dir(&path, target_lower, lnk_lower, depth + 1, max_depth) {
                    return Some(found);
                }
            }
        } else if name_lower == target_lower || lnk_lower.is_some_and(|l| name_lower == l) {
            return Some(path.to_string_lossy().to_string());
        }
    }
    None
}

fn query_app_paths_reg(exe_name: &str) -> Option<String> {
    let subkey = to_wide(&format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{exe_name}"));
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut hkey) == ERROR_SUCCESS {
                let mut buf = [0u16; 520];
                let mut cb = (buf.len() * 2) as u32;
                let mut kind = REG_VALUE_TYPE::default();
                let ok = RegQueryValueExW(hkey, None, None, Some(&mut kind), Some(buf.as_mut_ptr() as *mut u8), Some(&mut cb)) == ERROR_SUCCESS;
                let _ = RegCloseKey(hkey);
                if ok && cb >= 2 {
                    let len = (cb as usize / 2).saturating_sub(1);
                    let raw = String::from_utf16_lossy(&buf[..len]).trim_matches('"').trim().to_string();
                    if !raw.is_empty() && std::path::Path::new(&raw).exists() {
                        return Some(raw);
                    }
                }
            }
        }
    }
    None
}

fn resolve_app_path(file: &str) -> Option<String> {
    let trimmed = file.trim();
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('/') || trimmed.contains(':') {
        return None;
    }
    let lower = trimmed.to_lowercase();
    let (target_exe, stem) = if let Some(s) = lower.strip_suffix(".exe") {
        (lower.clone(), s.to_string())
    } else {
        (format!("{lower}.exe"), lower.clone())
    };

    // 1. Kiểm tra PATH
    if let Some(path_os) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_os) {
            let p1 = dir.join(trimmed);
            if p1.is_file() {
                return Some(p1.to_string_lossy().to_string());
            }
            let p2 = dir.join(&target_exe);
            if p2.is_file() {
                return Some(p2.to_string_lossy().to_string());
            }
        }
    }

    // 2. Kiểm tra App Paths trong Registry
    if let Some(p) = query_app_paths_reg(&target_exe) {
        return Some(p);
    }

    // 3. Quét các thư mục cài đặt phổ biến (Spotify ở AppData\Roaming, VS Code ở LocalAppData\Programs, WindowsApps, Program Files)
    if let Some(appdata) = std::env::var_os("APPDATA").map(std::path::PathBuf::from) {
        if let Some(p) = find_file_in_dir(&appdata, &target_exe, None, 0, 2) {
            return Some(p);
        }
        let sm = appdata.join("Microsoft\\Windows\\Start Menu\\Programs");
        if let Some(p) = find_file_in_dir(&sm, &target_exe, Some(&format!("{stem}.lnk")), 0, 3) {
            return Some(p);
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from) {
        if let Some(p) = find_file_in_dir(&local.join("Programs"), &target_exe, None, 0, 2) {
            return Some(p);
        }
        if let Some(p) = find_file_in_dir(&local.join("Microsoft\\WindowsApps"), &target_exe, None, 0, 1) {
            return Some(p);
        }
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(pf) = std::env::var_os(var).map(std::path::PathBuf::from) {
            if let Some(p) = find_file_in_dir(&pf, &target_exe, None, 0, 2) {
                return Some(p);
            }
        }
    }
    if let Some(pd) = std::env::var_os("ProgramData").map(std::path::PathBuf::from) {
        let sm = pd.join("Microsoft\\Windows\\Start Menu\\Programs");
        if let Some(p) = find_file_in_dir(&sm, &target_exe, Some(&format!("{stem}.lnk")), 0, 3) {
            return Some(p);
        }
    }
    None
}

pub fn run_command(cmd: &str) {
    let (raw_file, args) = split_command(cmd);
    let resolved = resolve_app_path(raw_file);
    let file = resolved.as_deref().unwrap_or(raw_file);
    let w_file = to_wide(file);
    let w_args = if args.is_empty() { None } else { Some(to_wide(args)) };
    let res = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(w_file.as_ptr()),
            w_args.as_ref().map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if (res.0 as isize) <= 32 {
        // Fallback qua cmd /C start nếu là shell builtin hoặc chuỗi lệnh phức tạp
        let fallback = std::process::Command::new("cmd")
            .args(["/C", "start", "", cmd])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        if let Err(e) = fallback {
            island::show_toast(ToastKind::Error, &format!("Failed to launch '{cmd}': {e}"));
            return;
        }
    }
    let display = std::path::Path::new(file)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(file);
    island::show_toast(ToastKind::Info, &format!("Launched: {display}"));
}

pub fn open_config_file() {
    let path = config_path();
    let p_str = path.to_string_lossy().to_string();
    let w_path = to_wide(&p_str);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(w_path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_REG_PATH, 0, KEY_READ, &mut hkey) != ERROR_SUCCESS {
            return false;
        }
        let ok = RegQueryValueExW(hkey, RUN_VALUE_NAME, None, None, None, None) == ERROR_SUCCESS;
        let _ = RegCloseKey(hkey);
        ok
    }
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        let err = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_REG_PATH,
            0,
            KEY_SET_VALUE | KEY_READ,
            &mut hkey,
        );
        if err != ERROR_SUCCESS {
            return Err(format!("Không mở được Registry Run (mã {})", err.0));
        }

        let res = if enabled {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let quoted = format!("\"{}\"", exe.display());
            let wide = to_wide(&quoted);
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            let err = RegSetValueExW(hkey, RUN_VALUE_NAME, 0, REG_SZ, Some(bytes));
            if err == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(format!("Không ghi được autostart (mã {})", err.0))
            }
        } else {
            let err = RegDeleteValueW(hkey, RUN_VALUE_NAME);
            if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("Không tắt được autostart (mã {})", err.0))
            }
        };
        let _ = RegCloseKey(hkey);
        res
    }
}

/// Chạy các action đơn giản (Reload/Quit do vòng lặp chính xử lý).
pub fn execute(action: &Action) {
    match action {
        Action::ToggleTaskbar => {
            toggle_taskbar();
            let hidden = is_taskbar_hidden();
            island::show_toast(
                if hidden { ToastKind::Warning } else { ToastKind::Success },
                if hidden { "Taskbar hidden" } else { "Taskbar shown" },
            );
        }
        Action::ToggleAutohide => {
            let on = toggle_autohide();
            island::show_toast(
                if on { ToastKind::Info } else { ToastKind::Success },
                if on { "Taskbar auto-hide enabled" } else { "Taskbar auto-hide disabled" },
            );
        }
        Action::ToggleTray => toggle_tray_area(),
        Action::Run(cmd) => run_command(cmd),
        Action::Reload | Action::Quit | Action::Search => {}
    }
}
