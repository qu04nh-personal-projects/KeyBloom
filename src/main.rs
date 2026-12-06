#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod config;
mod hook;
mod island;
mod keys;
mod search_ui;
mod settings_ui;
mod tray;
mod type_garden;

use island::ToastKind;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::*;

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    match config::load() {
        Ok(c) => {
            type_garden::set_enabled(c.type_effect);
            type_garden::set_wave_enabled(c.type_wave_effect);
            hook::set_config(c);
        }
        Err(e) => {
            eprintln!("Lỗi config: {e}");
            island::show_toast(ToastKind::Error, &format!("Config error: {e}"));
        }
    }

    let Some(host_hwnd) = tray::init() else {
        eprintln!("Không khởi tạo được system tray.");
        return;
    };
    hook::set_target_hwnd(host_hwnd);

    let hook = match hook::install() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("Không cài được hook: {e}");
            tray::cleanup();
            return;
        }
    };

    island::show_toast(ToastKind::Success, "KeyBloom is ready");

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let settings_hwnd = settings_ui::current_hwnd();
            if !settings_hwnd.0.is_null()
                && IsWindowVisible(settings_hwnd).as_bool()
                && IsDialogMessageW(settings_hwnd, &msg).as_bool()
            {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = UnhookWindowsHookEx(hook);
    }

    tray::cleanup();
    // Luôn trả taskbar về trạng thái hiện khi thoát
    actions::restore_taskbar();
}
