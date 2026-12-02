use std::fmt;

use serde::{Deserialize, Serialize};

use crate::layout::placement::NodePlacement;

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;
pub const VK_SPACE: u32 = 0x20;

/// Named non-alphanumeric keys accepted in hotkey strings.
const NAMED_KEYS: &[(&str, u32)] = &[
    ("Space", VK_SPACE),
    ("Enter", 0x0D),
    ("Tab", 0x09),
    ("Backspace", 0x08),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("`", 0xC0),
];

/// A global hotkey: `MOD_*` flags plus a virtual-key code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub mods: u32,
    pub vk: u32,
}

impl Hotkey {
    /// Parses strings like `Ctrl+Alt+Space` (case-insensitive). At least one modifier is required.
    pub fn parse(s: &str) -> Option<Hotkey> {
        let mut mods = 0;
        let mut vk = None;
        for part in s.split('+').map(str::trim) {
            let lower = part.to_ascii_lowercase();
            match lower.as_str() {
                "ctrl" | "control" => mods |= MOD_CONTROL,
                "alt" => mods |= MOD_ALT,
                "shift" => mods |= MOD_SHIFT,
                "win" | "super" | "meta" => mods |= MOD_WIN,
                "" => return None,
                _ => {
                    if vk.is_some() {
                        return None;
                    }
                    vk = Some(Self::key_code(part)?);
                }
            }
        }
        (mods != 0).then_some(Hotkey { mods, vk: vk? })
    }

    /// False for combinations every other app relies on (Ctrl+C, Shift+A, Alt+F4): a global
    /// shortcut needs two modifiers, the Win key, or one modifier with a function key.
    pub fn is_global_safe(&self) -> bool {
        let function_key = (0x70..=0x87).contains(&self.vk);
        let alt_f4 = self.mods == MOD_ALT && self.vk == 0x73;
        self.mods.count_ones() >= 2
            || self.mods & MOD_WIN != 0
            || (self.mods != 0 && function_key && !alt_f4)
    }

    fn key_code(name: &str) -> Option<u32> {
        let upper = name.to_ascii_uppercase();
        let mut chars = upper.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && c.is_ascii_alphanumeric()
        {
            return Some(c as u32);
        }
        if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u32>().ok())
            && (1..=24).contains(&n)
        {
            return Some(0x70 + n - 1);
        }
        NAMED_KEYS
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|&(_, v)| v)
    }

    fn key_name(vk: u32) -> String {
        match vk {
            0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(String::from).unwrap_or_default(),
            0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
            _ => NAMED_KEYS
                .iter()
                .find(|&&(_, v)| v == vk)
                .map(|&(k, _)| k.to_string())
                .unwrap_or_else(|| format!("0x{vk:02X}")),
        }
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (flag, name) in [
            (MOD_CONTROL, "Ctrl"),
            (MOD_ALT, "Alt"),
            (MOD_SHIFT, "Shift"),
            (MOD_WIN, "Win"),
        ] {
            if self.mods & flag != 0 {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(&Self::key_name(self.vk))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MotionPref {
    #[default]
    System,
    Reduced,
    Full,
}

/// Which way the fan opens from the node. `Auto` picks the side with room (upwards first).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FanDirection {
    #[default]
    Auto,
    Up,
    Right,
    Down,
    Left,
}

impl FanDirection {
    pub const ALL: [FanDirection; 5] = [
        FanDirection::Auto,
        FanDirection::Up,
        FanDirection::Right,
        FanDirection::Down,
        FanDirection::Left,
    ];

    /// Screen angle in degrees (y grows downwards); `None` for `Auto`.
    pub fn degrees(self) -> Option<f32> {
        match self {
            FanDirection::Auto => None,
            FanDirection::Up => Some(-90.0),
            FanDirection::Right => Some(0.0),
            FanDirection::Down => Some(90.0),
            FanDirection::Left => Some(180.0),
        }
    }

    pub fn next(self) -> FanDirection {
        let i = Self::ALL.iter().position(|d| *d == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn label(self) -> &'static str {
        match self {
            FanDirection::Auto => "Automatic",
            FanDirection::Up => "Up",
            FanDirection::Right => "Right",
            FanDirection::Down => "Down",
            FanDirection::Left => "Left",
        }
    }
}

pub const IDLE_OPACITY_MAX: u8 = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hotkey: Hotkey,
    pub idle_secs: u32,
    /// Node opacity (percent) while idle; 0 fades it out completely.
    pub idle_opacity: u8,
    pub fan_direction: FanDirection,
    pub frequent_limit: u8,
    pub freeze: bool,
    pub activation_area: bool,
    pub yield_fullscreen: bool,
    pub hide_desktop_icons: bool,
    pub autostart: bool,
    pub reduced_motion: MotionPref,
    pub placement: Option<NodePlacement>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: Hotkey {
                mods: MOD_CONTROL | MOD_ALT,
                vk: VK_SPACE,
            },
            idle_secs: 15,
            idle_opacity: 50,
            fan_direction: FanDirection::Auto,
            frequent_limit: 10,
            freeze: false,
            activation_area: false,
            yield_fullscreen: true,
            hide_desktop_icons: false,
            autostart: false,
            reduced_motion: MotionPref::System,
            placement: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_parse_roundtrip() {
        let h = Hotkey::parse("Ctrl+Alt+Space").unwrap();
        assert_eq!(h.mods, MOD_CONTROL | MOD_ALT);
        assert_eq!(h.vk, VK_SPACE);
        assert_eq!(h.to_string(), "Ctrl+Alt+Space");
        assert!(Hotkey::parse("Ctrl+").is_none());
        assert!(Hotkey::parse("").is_none());
        assert!(Hotkey::parse("Space").is_none(), "a modifier is required");
        let w = Hotkey::parse("win+shift+o").unwrap();
        assert_eq!(w.mods, MOD_WIN | MOD_SHIFT);
        assert_eq!(w.vk, 'O' as u32);
        assert_eq!(w.to_string(), "Shift+Win+O");
        assert_eq!(Hotkey::parse("Ctrl+F12").unwrap().vk, 0x7B);
    }

    #[test]
    fn defaults_match_spec() {
        let s = Settings::default();
        assert_eq!(s.idle_secs, 15);
        assert_eq!(s.idle_opacity, 50);
        assert_eq!(s.fan_direction, FanDirection::Auto);
        assert_eq!(s.frequent_limit, 10);
        assert_eq!(s.hotkey.to_string(), "Ctrl+Alt+Space");
        assert!(s.yield_fullscreen);
        assert!(!s.hide_desktop_icons && !s.autostart && !s.freeze && !s.activation_area);
    }

    #[test]
    fn global_shortcuts_leave_everyday_keys_alone() {
        let safe = |s: &str| Hotkey::parse(s).unwrap().is_global_safe();
        for ok in [
            "Ctrl+Alt+Space",
            "Ctrl+Shift+O",
            "Win+O",
            "Ctrl+F12",
            "Alt+F1",
        ] {
            assert!(safe(ok), "{ok}");
        }
        for bad in ["Ctrl+C", "Shift+A", "Alt+Space", "Alt+F4", "Ctrl+Enter"] {
            assert!(!safe(bad), "{bad}");
        }
    }

    #[test]
    fn fan_direction_cycles_through_all() {
        let mut d = FanDirection::Auto;
        for _ in 0..FanDirection::ALL.len() {
            d = d.next();
        }
        assert_eq!(d, FanDirection::Auto);
        assert_eq!(FanDirection::Up.degrees(), Some(-90.0));
        assert_eq!(FanDirection::Auto.degrees(), None);
    }
}
