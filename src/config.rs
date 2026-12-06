use crate::keys::{parse_combo, parse_key};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

pub const DEFAULT_CONFIG: &str = include_str!("../config.toml");

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemapEntry {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HotkeyEntry {
    pub keys: String,
    pub action: String,
}

fn default_true() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct RawConfig {
    #[serde(default = "default_true")]
    type_effect: bool,
    #[serde(default = "default_true")]
    type_wave_effect: bool,
    #[serde(default)]
    remap: Vec<RemapEntry>,
    #[serde(default)]
    hotkey: Vec<HotkeyEntry>,
}

impl Default for RawConfig {
    fn default() -> Self {
        Self {
            type_effect: true,
            type_wave_effect: true,
            remap: Vec::new(),
            hotkey: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    ToggleTaskbar,
    ToggleAutohide,
    ToggleTray,
    Reload,
    Quit,
    Search,
    Run(String),
}

#[derive(Clone, Debug)]
pub struct Hotkey {
    pub mods: u8,
    pub vk: u32,
    pub action: Action,
}

#[derive(Clone)]
pub struct Config {
    pub type_effect: bool,
    pub type_wave_effect: bool,
    pub remaps: HashMap<u32, u32>,
    pub hotkeys: Vec<Hotkey>,
    pub remap_entries: Vec<RemapEntry>,
    pub hotkey_entries: Vec<HotkeyEntry>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            type_effect: true,
            type_wave_effect: true,
            remaps: HashMap::new(),
            hotkeys: Vec::new(),
            remap_entries: Vec::new(),
            hotkey_entries: Vec::new(),
        }
    }
}

/// File config.toml nằm cạnh file .exe; khi chạy `cargo run` thì ưu tiên file ở thư mục làm việc nếu tồn tại.
pub fn config_path() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("config.toml");
            if p.exists() {
                return p;
            }
            let cwd = PathBuf::from("config.toml");
            if cwd.exists() {
                return cwd;
            }
            return p;
        }
    }
    PathBuf::from("config.toml")
}

pub fn parse_action(s: &str) -> Result<Action, String> {
    let s = s.trim();
    if let Some(cmd) = s.strip_prefix("run:") {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return Err("action 'run:' thiếu lệnh cần chạy".to_string());
        }
        return Ok(Action::Run(cmd.to_string()));
    }
    match s.to_ascii_lowercase().as_str() {
        "toggle_taskbar" => Ok(Action::ToggleTaskbar),
        "toggle_autohide" => Ok(Action::ToggleAutohide),
        "toggle_tray" => Ok(Action::ToggleTray),
        "reload" => Ok(Action::Reload),
        "quit" => Ok(Action::Quit),
        "search" => Ok(Action::Search),
        _ => Err(format!("action '{s}' không hợp lệ")),
    }
}

pub fn parse(text: &str) -> Result<Config, String> {
    let raw: RawConfig = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut cfg = Config {
        type_effect: raw.type_effect,
        type_wave_effect: raw.type_wave_effect,
        ..Default::default()
    };

    for r in raw.remap {
        let from = parse_key(&r.from).ok_or(format!("remap: phím '{}' không hợp lệ", r.from))?;
        let to = parse_key(&r.to).ok_or(format!("remap: phím '{}' không hợp lệ", r.to))?;
        cfg.remaps.insert(from, to);
        cfg.remap_entries.push(r);
    }
    for h in raw.hotkey {
        let (mods, vk) = parse_combo(&h.keys)?;
        let action = parse_action(&h.action)?;
        cfg.hotkeys.push(Hotkey { mods, vk, action });
        cfg.hotkey_entries.push(h);
    }
    Ok(cfg)
}

/// Đọc config; nếu chưa có file thì tạo file mặc định.
pub fn load() -> Result<Config, String> {
    let path = config_path();
    if !path.exists() {
        let _ = std::fs::write(&path, DEFAULT_CONFIG);
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text)
}

/// Kiểm tra hợp lệ và lưu cấu hình từ giao diện Settings ra config.toml.
pub fn save(remaps: &[RemapEntry], hotkeys: &[HotkeyEntry]) -> Result<Config, String> {
    let cur = load().unwrap_or_default();
    save_with_effects(cur.type_effect, cur.type_wave_effect, remaps, hotkeys)
}

pub fn save_with_effects(
    type_effect: bool,
    type_wave_effect: bool,
    remaps: &[RemapEntry],
    hotkeys: &[HotkeyEntry],
) -> Result<Config, String> {
    let raw = RawConfig {
        type_effect,
        type_wave_effect,
        remap: remaps.to_vec(),
        hotkey: hotkeys.to_vec(),
    };
    let body = toml::to_string_pretty(&raw).map_err(|e| e.to_string())?;
    let content = format!(
        "# Cấu hình KeyBloom. Sửa qua bảng Settings hoặc nhấn Ctrl+Alt+R để nạp lại.\n\n{body}"
    );
    let parsed = parse(&content)?;
    let path = config_path();
    std::fs::write(&path, content).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_parses() {
        let c = parse(DEFAULT_CONFIG).expect("config mặc định phải hợp lệ");
        assert_eq!(c.remaps.get(&0x14), Some(&0x1B)); // CapsLock -> Esc
        assert_eq!(c.hotkeys.len(), 5);
    }

    #[test]
    fn bad_key_is_rejected() {
        assert!(parse("[[remap]]\nfrom = \"Nope\"\nto = \"A\"").is_err());
    }

    #[test]
    fn left_right_modifier_combo_parses() {
        let c = parse("[[hotkey]]\nkeys = \"LCtrl+Alt+T\"\naction = \"toggle_taskbar\"").unwrap();
        assert_eq!(c.hotkeys.len(), 1);
    }

    #[test]
    fn empty_run_action_is_rejected() {
        assert!(parse("[[hotkey]]\nkeys = \"Ctrl+Alt+N\"\naction = \"run:   \"").is_err());
    }
}
