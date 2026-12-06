//! Chuyển tên phím ("CapsLock", "F5", "A"...) thành mã virtual-key của Windows và ngược lại.

pub const M_CTRL: u8 = 1;
pub const M_ALT: u8 = 2;
pub const M_SHIFT: u8 = 4;
pub const M_WIN: u8 = 8;

pub fn is_modifier_vk(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

pub fn parse_key(name: &str) -> Option<u32> {
    let n = name.trim().to_ascii_lowercase();
    if n.is_empty() {
        return None;
    }

    // Một ký tự A-Z / 0-9: mã VK trùng mã ASCII viết hoa
    if n.len() == 1 {
        let c = n.chars().next()?.to_ascii_uppercase();
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u32);
        }
    }

    // F1..F24
    if let Some(num) = n.strip_prefix('f') {
        if let Ok(i) = num.parse::<u32>() {
            if (1..=24).contains(&i) {
                return Some(0x6F + i);
            }
        }
    }

    // Numpad0..Numpad9
    if let Some(num) = n.strip_prefix("numpad") {
        if let Ok(i) = num.parse::<u32>() {
            if i <= 9 {
                return Some(0x60 + i);
            }
        }
    }

    let vk = match n.as_str() {
        "backspace" | "bksp" => 0x08,
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "shift" | "lshift" => 0xA0,
        "rshift" => 0xA1,
        "ctrl" | "control" | "lctrl" => 0xA2,
        "rctrl" => 0xA3,
        "alt" | "lalt" => 0xA4,
        "ralt" => 0xA5,
        "pause" => 0x13,
        "capslock" | "caps" => 0x14,
        "esc" | "escape" => 0x1B,
        "space" | "spacebar" => 0x20,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "printscreen" | "prtsc" | "printscr" | "snapshot" => 0x2C,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "lwin" | "win" => 0x5B,
        "rwin" => 0x5C,
        "apps" | "menu" => 0x5D,
        "multiply" | "numpad*" => 0x6A,
        "add" | "numpad+" => 0x6B,
        "subtract" | "numpad-" => 0x6D,
        "decimal" | "numpad." => 0x6E,
        "divide" | "numpad/" => 0x6F,
        "numlock" => 0x90,
        "scrolllock" => 0x91,
        "browserback" => 0xA6,
        "browserforward" => 0xA7,
        "browserrefresh" => 0xA8,
        "volumemute" => 0xAD,
        "volumedown" => 0xAE,
        "volumeup" => 0xAF,
        "medianext" => 0xB0,
        "mediaprev" => 0xB1,
        "mediastop" => 0xB2,
        "mediaplay" => 0xB3,
        ";" | "semicolon" => 0xBA,
        "=" | "equal" | "plus" => 0xBB,
        "," | "comma" => 0xBC,
        "-" | "minus" => 0xBD,
        "." | "period" | "dot" => 0xBE,
        "/" | "slash" => 0xBF,
        "`" | "grave" | "backtick" | "tilde" => 0xC0,
        "[" | "lbracket" => 0xDB,
        "\\" | "backslash" => 0xDC,
        "]" | "rbracket" => 0xDD,
        "'" | "quote" | "apostrophe" => 0xDE,
        _ => return None,
    };
    Some(vk)
}

/// Chuyển mã VK về tên chuẩn để hiển thị và lưu config.
pub fn vk_to_name(vk: u32) -> String {
    if (0x41..=0x5A).contains(&vk) || (0x30..=0x39).contains(&vk) {
        return (vk as u8 as char).to_string();
    }
    if (0x70..=0x87).contains(&vk) {
        return format!("F{}", vk - 0x6F);
    }
    if (0x60..=0x69).contains(&vk) {
        return format!("Numpad{}", vk - 0x60);
    }
    let s = match vk {
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x10 | 0xA0 => "LShift",
        0xA1 => "RShift",
        0x11 | 0xA2 => "LCtrl",
        0xA3 => "RCtrl",
        0x12 | 0xA4 => "LAlt",
        0xA5 => "RAlt",
        0x13 => "Pause",
        0x14 => "CapsLock",
        0x1B => "Esc",
        0x20 => "Space",
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x2C => "PrintScreen",
        0x2D => "Insert",
        0x2E => "Delete",
        0x5B => "LWin",
        0x5C => "RWin",
        0x5D => "Apps",
        0x6A => "Multiply",
        0x6B => "Add",
        0x6D => "Subtract",
        0x6E => "Decimal",
        0x6F => "Divide",
        0x90 => "NumLock",
        0x91 => "ScrollLock",
        0xA6 => "BrowserBack",
        0xA7 => "BrowserForward",
        0xA8 => "BrowserRefresh",
        0xAD => "VolumeMute",
        0xAE => "VolumeDown",
        0xAF => "VolumeUp",
        0xB0 => "MediaNext",
        0xB1 => "MediaPrev",
        0xB2 => "MediaStop",
        0xB3 => "MediaPlay",
        0xBA => ";",
        0xBB => "=",
        0xBC => ",",
        0xBD => "-",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC => "\\",
        0xDD => "]",
        0xDE => "'",
        _ => return format!("0x{vk:02X}"),
    };
    s.to_string()
}

/// Phân tích "Ctrl+Alt+T" thành (mặt nạ modifier, mã phím chính).
pub fn parse_combo(s: &str) -> Result<(u8, u32), String> {
    let mut mods = 0u8;
    let mut key = None;
    for part in s.split('+') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            return Err(format!("'{s}': cú pháp phím tắt không hợp lệ"));
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "lctrl" | "rctrl" => mods |= M_CTRL,
            "alt" | "lalt" | "ralt" => mods |= M_ALT,
            "shift" | "lshift" | "rshift" => mods |= M_SHIFT,
            "win" | "lwin" | "rwin" | "super" => mods |= M_WIN,
            other => {
                if key.is_some() {
                    return Err(format!("'{s}': chỉ được có một phím chính"));
                }
                key = Some(parse_key(other).ok_or_else(|| format!("'{s}': phím '{other}' không hợp lệ"))?);
            }
        }
    }
    key.map(|k| (mods, k)).ok_or_else(|| format!("'{s}': thiếu phím chính"))
}

pub fn combo_to_string(mods: u8, vk: u32) -> String {
    let mut parts = Vec::new();
    if mods & M_CTRL != 0 { parts.push("Ctrl".to_string()); }
    if mods & M_ALT != 0 { parts.push("Alt".to_string()); }
    if mods & M_SHIFT != 0 { parts.push("Shift".to_string()); }
    if mods & M_WIN != 0 { parts.push("Win".to_string()); }
    parts.push(vk_to_name(vk));
    parts.join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combo_roundtrip_and_left_right_mods() {
        let (mods, vk) = parse_combo("Ctrl+Alt+T").unwrap();
        assert_eq!(mods, M_CTRL | M_ALT);
        assert_eq!(vk, 'T' as u32);
        assert_eq!(combo_to_string(mods, vk), "Ctrl+Alt+T");

        let (mods2, vk2) = parse_combo("LCtrl+RShift+F12").unwrap();
        assert_eq!(mods2, M_CTRL | M_SHIFT);
        assert_eq!(vk2, 0x7B);
        assert_eq!(combo_to_string(mods2, vk2), "Ctrl+Shift+F12");
    }

    #[test]
    fn key_aliases_parse() {
        assert_eq!(parse_key("Plus"), Some(0xBB));
        assert_eq!(parse_key("Spacebar"), Some(0x20));
        assert_eq!(parse_key("Numpad5"), Some(0x65));
        assert_eq!(vk_to_name(0x14), "CapsLock");
        assert_eq!(vk_to_name(0x1B), "Esc");
    }
}
