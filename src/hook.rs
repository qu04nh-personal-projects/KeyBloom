//! Low-level keyboard hook: đổi phím và bắt phím tắt toàn hệ thống.

use crate::config::{Action, Config};
use crate::keys::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Đánh dấu phím do chính chương trình gửi, để hook bỏ qua (tránh lặp vô hạn).
const MARKER: usize = 0x4B42_4D47;

/// Thông điệp gửi về cửa sổ chính: wParam = chỉ số hotkey.
pub const WM_RUN_HOTKEY: u32 = WM_APP + 1;

static CONFIG: Mutex<Option<Arc<Config>>> = Mutex::new(None);
static TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static PAUSED: AtomicBool = AtomicBool::new(false);

// Trạng thái bắt phím cho bảng Settings
static CAPTURE_HWND: AtomicIsize = AtomicIsize::new(0);
static CAPTURE_MSG: AtomicU32 = AtomicU32::new(0);
static CAPTURE_COMBO: AtomicBool = AtomicBool::new(false);

thread_local! {
    static SWALLOWED: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
}

pub fn set_target_hwnd(hwnd: HWND) {
    TARGET_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
}

pub fn set_config(config: Config) {
    let mut g = CONFIG.lock().unwrap();
    *g = Some(Arc::new(config));
    SWALLOWED.with(|s| s.borrow_mut().clear());
}

pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::SeqCst);
    if paused {
        SWALLOWED.with(|s| s.borrow_mut().clear());
    }
}

pub fn is_paused() -> bool {
    PAUSED.load(Ordering::SeqCst)
}

pub fn start_capture(hwnd: HWND, msg_id: u32, combo_mode: bool) {
    CAPTURE_MSG.store(msg_id, Ordering::SeqCst);
    CAPTURE_COMBO.store(combo_mode, Ordering::SeqCst);
    CAPTURE_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
}

pub fn stop_capture() {
    CAPTURE_HWND.store(0, Ordering::SeqCst);
}

pub fn hotkey_action(index: usize) -> Option<Action> {
    let g = CONFIG.lock().unwrap();
    g.as_ref()?.hotkeys.get(index).map(|h| h.action.clone())
}

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

fn current_mods() -> u8 {
    let mut m = 0;
    if down(VK_CONTROL) { m |= M_CTRL; }
    if down(VK_MENU) { m |= M_ALT; }
    if down(VK_SHIFT) { m |= M_SHIFT; }
    if down(VK_LWIN) || down(VK_RWIN) { m |= M_WIN; }
    m
}

fn send_key(vk: u32, key_up: bool, extended: bool) {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if key_up { flags |= KEYEVENTF_KEYUP; }
    if extended { flags |= KEYEVENTF_EXTENDEDKEY; }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk as u16),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: MARKER,
            },
        },
    };
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

/// Ngăn Start Menu (Win) hoặc Menu Bar (Alt) bật lên khi nhả modifier sau khi nuốt hotkey.
fn mask_modifier_menu(mods: u8) {
    if (mods & (M_ALT | M_WIN)) != 0 {
        send_key(0xE8, false, false);
        send_key(0xE8, true, false);
    }
}

fn is_extended(vk: u32) -> bool {
    matches!(
        vk,
        0x21..=0x28 | 0x2C..=0x2E | 0x5B..=0x5D | 0x6F | 0x90 | 0xA3 | 0xA5
    )
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if kb.dwExtraInfo != MARKER {
            let vk = kb.vkCode;
            let key_up = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);

            // Nhả phím đã bị nuốt lúc nhấn (hotkey hoặc capture)
            let was_swallowed = SWALLOWED.with(|s| {
                let mut set = s.borrow_mut();
                if key_up {
                    set.remove(&vk)
                } else if set.contains(&vk) {
                    if down(VIRTUAL_KEY(vk as u16)) {
                        // Auto-repeat khi đang giữ phím: nuốt tiếp, không kích hoạt lại
                        true
                    } else {
                        // Phím up bị hụt (ví dụ qua UAC): dọn trạng thái cũ
                        set.remove(&vk);
                        false
                    }
                } else {
                    false
                }
            });
            if was_swallowed {
                return LRESULT(1);
            }

            // Chế độ bắt phím cho Settings UI
            let cap_raw = CAPTURE_HWND.load(Ordering::SeqCst);
            if cap_raw != 0 {
                if !key_up {
                    let combo_mode = CAPTURE_COMBO.load(Ordering::SeqCst);
                    if combo_mode && is_modifier_vk(vk) {
                        return CallNextHookEx(None, code, wparam, lparam);
                    }
                    let mods = if combo_mode { current_mods() } else { 0 };
                    SWALLOWED.with(|s| { s.borrow_mut().insert(vk); });
                    if combo_mode {
                        mask_modifier_menu(mods);
                    }
                    CAPTURE_HWND.store(0, Ordering::SeqCst);
                    let msg_id = CAPTURE_MSG.load(Ordering::SeqCst);
                    let _ = PostMessageW(
                        HWND(cap_raw as *mut _),
                        msg_id,
                        WPARAM(vk as usize),
                        LPARAM(mods as isize),
                    );
                    return LRESULT(1);
                }
                return CallNextHookEx(None, code, wparam, lparam);
            }

            if !PAUSED.load(Ordering::SeqCst) {
                let cfg = CONFIG.try_lock().ok().and_then(|g| g.as_ref().cloned());
                if let Some(cfg) = cfg {
                    if !key_up {
                        let mods = current_mods();
                        // 1) Kiểm tra hotkey theo phím vật lý
                        if let Some(i) = cfg.hotkeys.iter().position(|h| h.vk == vk && h.mods == mods) {
                            SWALLOWED.with(|s| { s.borrow_mut().insert(vk); });
                            mask_modifier_menu(mods);
                            let target = TARGET_HWND.load(Ordering::SeqCst);
                            if target != 0 {
                                let _ = PostMessageW(
                                    HWND(target as *mut _),
                                    WM_RUN_HOTKEY,
                                    WPARAM(i),
                                    LPARAM(0),
                                );
                            }
                            return LRESULT(1);
                        }
                        // 2) Nếu phím có remap, kiểm tra hotkey trên phím sau remap
                        if let Some(&to) = cfg.remaps.get(&vk) {
                            if let Some(i) = cfg.hotkeys.iter().position(|h| h.vk == to && h.mods == mods) {
                                SWALLOWED.with(|s| { s.borrow_mut().insert(vk); });
                                mask_modifier_menu(mods);
                                let target = TARGET_HWND.load(Ordering::SeqCst);
                                if target != 0 {
                                    let _ = PostMessageW(
                                        HWND(target as *mut _),
                                        WM_RUN_HOTKEY,
                                        WPARAM(i),
                                        LPARAM(0),
                                    );
                                }
                                return LRESULT(1);
                            }
                        }
                    }

                    // 3) Đổi phím
                    if let Some(&to) = cfg.remaps.get(&vk) {
                        send_key(to, key_up, is_extended(to));
                        return LRESULT(1);
                    }
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

pub fn install() -> windows::core::Result<HHOOK> {
    unsafe {
        let hmod: HINSTANCE = GetModuleHandleW(None)?.into();
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hmod, 0)
    }
}
