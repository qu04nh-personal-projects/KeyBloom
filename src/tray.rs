//! Icon khay hệ thống (System Tray), menu chuột phải và cửa sổ điều phối thông điệp chính.

use crate::actions;
use crate::config::{self, Action};
use crate::hook;
use crate::island::{self, ToastKind};
use crate::search_ui;
use crate::settings_ui;
use crate::type_garden;
use std::cell::RefCell;
use std::sync::Once;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS_NAME: PCWSTR = w!("KeyboardManagerTrayHost");
const TRAY_UID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 10;

// Menu item IDs
const IDM_OPEN_SETTINGS: u32 = 1001;
const IDM_TOGGLE_PAUSE: u32 = 1002;
const IDM_TOGGLE_TASKBAR: u32 = 1003;
const IDM_TOGGLE_AUTOHIDE: u32 = 1004;
const IDM_RELOAD: u32 = 1005;
const IDM_OPEN_CONFIG: u32 = 1006;
const IDM_QUIT: u32 = 1007;

struct TrayState {
    hwnd: HWND,
    icon_active: HICON,
    icon_paused: HICON,
    taskbar_created_msg: u32,
}

thread_local! {
    static TRAY: RefCell<Option<TrayState>> = const { RefCell::new(None) };
}

static REGISTER_ONCE: Once = Once::new();

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Nạp icon 32x32 từ resource nhúng trong file thực thi (ID 1 = active, ID 2 = paused).
fn create_tray_icon(paused: bool) -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let res_id = if paused { 2usize } else { 1usize };
        let cx = GetSystemMetrics(SM_CXSMICON).max(32);
        let cy = GetSystemMetrics(SM_CYSMICON).max(32);
        let handle = LoadImageW(
            hinst,
            PCWSTR(res_id as *const u16),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        )
        .unwrap_or_default();
        HICON(handle.0)
    }
}

fn fill_nid(hwnd: HWND, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let w_tip = to_wide(tip);
    let n = w_tip.len().min(nid.szTip.len());
    nid.szTip[..n].copy_from_slice(&w_tip[..n]);
    nid
}

fn add_tray_icon(st: &TrayState) {
    let paused = hook::is_paused();
    let icon = if paused { st.icon_paused } else { st.icon_active };
    let tip = if paused {
        "KeyBloom (Đang tạm dừng)"
    } else {
        "KeyBloom (Đang hoạt động)"
    };
    let nid = fill_nid(st.hwnd, icon, tip);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

pub fn refresh_icon_and_tip() {
    TRAY.with(|cell| {
        if let Some(st) = cell.borrow().as_ref() {
            let paused = hook::is_paused();
            let icon = if paused { st.icon_paused } else { st.icon_active };
            let tip = if paused {
                "KeyBloom (Đang tạm dừng)"
            } else {
                "KeyBloom (Đang hoạt động)"
            };
            let nid = fill_nid(st.hwnd, icon, tip);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    });
}

fn show_context_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };

        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_SETTINGS as usize, w!("Mở bảng Cài đặt"));
        let _ = SetMenuDefaultItem(menu, IDM_OPEN_SETTINGS, 0);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        let pause_flags = if hook::is_paused() {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(
            menu,
            pause_flags,
            IDM_TOGGLE_PAUSE as usize,
            w!("Tạm dừng phím tắt & đổi phím"),
        );

        let tb_flags = if actions::is_taskbar_hidden() {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(
            menu,
            tb_flags,
            IDM_TOGGLE_TASKBAR as usize,
            w!("Ẩn / Hiện Taskbar\tCtrl+Alt+T"),
        );

        let ah_flags = if !actions::is_taskbar_hidden() && actions::is_autohide_enabled() {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        let _ = AppendMenuW(
            menu,
            ah_flags,
            IDM_TOGGLE_AUTOHIDE as usize,
            w!("Tự ẩn Taskbar\tCtrl+Alt+H"),
        );

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, IDM_RELOAD as usize, w!("Nạp lại config.toml\tCtrl+Alt+R"));
        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_CONFIG as usize, w!("Mở file config.toml"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, IDM_QUIT as usize, w!("Thoát\tCtrl+Alt+Q"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenuEx(
            menu,
            TPM_RIGHTBUTTON.0 | TPM_BOTTOMALIGN.0,
            pt.x,
            pt.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
    }
}

fn reload_config_with_toast() {
    match config::load() {
        Ok(c) => {
            hook::set_config(c.clone());
            type_garden::set_enabled(c.type_effect);
            type_garden::set_wave_enabled(c.type_wave_effect);
            settings_ui::sync_from_config(&c);
            island::show_toast(ToastKind::Success, "Config reloaded");
        }
        Err(e) => {
            island::show_toast(ToastKind::Error, &format!("Config error: {e}"));
        }
    }
}

fn handle_menu_command(id: u32) {
    match id {
        IDM_OPEN_SETTINGS => settings_ui::open(),
        IDM_TOGGLE_PAUSE => {
            let next = !hook::is_paused();
            hook::set_paused(next);
            refresh_icon_and_tip();
            settings_ui::refresh_status_controls();
            island::show_toast(
                if next { ToastKind::Warning } else { ToastKind::Success },
                if next { "Hotkeys paused" } else { "Hotkeys resumed" },
            );
        }
        IDM_TOGGLE_TASKBAR => actions::execute(&Action::ToggleTaskbar),
        IDM_TOGGLE_AUTOHIDE => actions::execute(&Action::ToggleAutohide),
        IDM_RELOAD => reload_config_with_toast(),
        IDM_OPEN_CONFIG => actions::open_config_file(),
        IDM_QUIT => unsafe {
            PostQuitMessage(0);
        },
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_msg = TRAY.with(|c| c.borrow().as_ref().map(|s| s.taskbar_created_msg).unwrap_or(0));
    if taskbar_msg != 0 && msg == taskbar_msg {
        TRAY.with(|c| {
            if let Some(st) = c.borrow().as_ref() {
                add_tray_icon(st);
            }
        });
        return LRESULT(0);
    }

    match msg {
        hook::WM_RUN_HOTKEY => {
            match hook::hotkey_action(wparam.0) {
                Some(Action::Quit) => PostQuitMessage(0),
                Some(Action::Reload) => reload_config_with_toast(),
                Some(Action::Search) => search_ui::toggle(),
                Some(a) => actions::execute(&a),
                None => {}
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let mouse_msg = lparam.0 as u32;
            match mouse_msg {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => settings_ui::open(),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_context_menu(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u32;
            handle_menu_command(id);
            LRESULT(0)
        }
        WM_DESTROY => {
            TRAY.with(|cell| {
                if let Some(st) = cell.borrow_mut().take() {
                    let nid = NOTIFYICONDATAW {
                        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                        hWnd: st.hwnd,
                        uID: TRAY_UID,
                        ..Default::default()
                    };
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                    let _ = DestroyIcon(st.icon_active);
                    let _ = DestroyIcon(st.icon_paused);
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn init() -> Option<HWND> {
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

    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("KeyboardManagerTrayHost"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )
        .ok()?;

        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
        let icon_active = create_tray_icon(false);
        let icon_paused = create_tray_icon(true);

        let state = TrayState {
            hwnd,
            icon_active,
            icon_paused,
            taskbar_created_msg,
        };
        add_tray_icon(&state);
        TRAY.with(|cell| {
            *cell.borrow_mut() = Some(state);
        });
        Some(hwnd)
    }
}

pub fn cleanup() {
    TRAY.with(|cell| {
        if let Some(st) = cell.borrow().as_ref() {
            unsafe {
                let _ = DestroyWindow(st.hwnd);
            }
        }
    });
}
