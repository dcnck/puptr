//! Общие описания и чтение хоткеев: popup не должен расходиться с TUI.

use std::{collections::HashMap, ops::Range, path::PathBuf};

pub struct Action {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub default_combo: &'static str,
}

#[cfg(unix)]
pub const ACTIONS: &[Action] = &[
    Action {
        id: "smart",
        label: "Перевод выделения",
        description: "Перевод: умный",
        default_combo: "ALT + code:53",
    },
    Action {
        id: "pick_compose",
        label: "Язык своего текста",
        description: "Перевод: язык сочинения",
        default_combo: "CTRL + ALT + code:53",
    },
    Action {
        id: "pick_read",
        label: "Язык чужого текста",
        description: "Перевод: язык чтения",
        default_combo: "CTRL + ALT + code:29",
    },
    Action {
        id: "tui",
        label: "Настройки",
        description: "Перевод: настройки",
        default_combo: "SUPER + SHIFT + code:28",
    },
];

#[cfg(not(unix))]
pub const ACTIONS: &[Action] = &[
    Action {
        id: "smart",
        label: "Перевод выделения",
        description: "Перевод выделенного текста",
        default_combo: "ALT + code:53",
    },
    Action {
        id: "pick_compose",
        label: "Язык своего текста",
        description: "Язык перевода с родного",
        default_combo: "CTRL + ALT + code:53",
    },
    Action {
        id: "pick_read",
        label: "Язык чужого текста",
        description: "Язык перевода чужого текста",
        default_combo: "CTRL + ALT + code:29",
    },
    Action {
        id: "tui",
        label: "Настройки",
        description: "Открыть настройки (TUI)",
        default_combo: "CTRL + ALT + code:28",
    },
    Action {
        id: "clipboard",
        label: "Перевод буфера",
        description: "Перевод буфера обмена (терминалы)",
        default_combo: "CTRL + ALT + code:54",
    },
];

pub fn bindings_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".config/hypr/bindings.lua")
}

pub fn current() -> HashMap<String, String> {
    std::fs::read_to_string(bindings_path())
        .map(|text| from_text(&text))
        .unwrap_or_default()
}

pub fn from_text(text: &str) -> HashMap<String, String> {
    let mut bindings = HashMap::new();
    for (combo, description) in parse_binds(text) {
        if let Some(action) = ACTIONS
            .iter()
            .find(|action| action.description == description)
        {
            bindings.insert(action.id.to_string(), combo);
        }
    }
    bindings
}

pub struct ParsedBind {
    pub combo: String,
    pub description: String,
    pub combo_range: Range<usize>,
}

pub fn parse_binds(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(parse_bind_line)
        .map(|binding| (binding.combo, binding.description))
        .collect()
}

fn quoted_literal(text: &str, start: usize) -> Option<(String, Range<usize>)> {
    let quote = text[start..].chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    let mut value = String::new();
    let mut escaped = false;
    for (offset, ch) in text[start + 1..].char_indices() {
        if escaped {
            value.push(match ch {
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                '\\' | '\'' | '"' => ch,
                _ => return None,
            });
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return Some((value, start..start + 1 + offset + ch.len_utf8()));
        } else {
            value.push(ch);
        }
    }
    None
}

pub fn parse_bind_line(line: &str) -> Option<ParsedBind> {
    let trimmed = line.trim_start();
    let after_name = trimmed
        .strip_prefix("o.bind")
        .or_else(|| trimmed.strip_prefix("o.rebind"))?;
    let after_paren = after_name.trim_start().strip_prefix('(')?.trim_start();
    let start = line.len() - after_paren.len();
    let (combo, combo_range) = quoted_literal(line, start)?;
    let rest = line[combo_range.end..]
        .trim_start()
        .strip_prefix(',')?
        .trim_start();
    let description = if rest.starts_with("nil") {
        String::new()
    } else {
        quoted_literal(line, line.len() - rest.len())?.0
    };
    Some(ParsedBind {
        combo,
        description,
        combo_range,
    })
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Mod {
    Super,
    Alt,
    Ctrl,
    Shift,
}

pub struct Combo {
    mods: Vec<Mod>,
    pub key: String,
}

impl Combo {
    pub fn has(&self, want: Mod) -> bool {
        self.mods.contains(&want)
    }

    pub fn to_key(&self) -> String {
        let mut mods = self.mods.clone();
        mods.sort_by_key(|modifier| match modifier {
            Mod::Super => 0,
            Mod::Alt => 1,
            Mod::Ctrl => 2,
            Mod::Shift => 3,
        });
        let names: Vec<&str> = mods
            .iter()
            .map(|modifier| match modifier {
                Mod::Super => "SUPER",
                Mod::Alt => "ALT",
                Mod::Ctrl => "CTRL",
                Mod::Shift => "SHIFT",
            })
            .collect();
        format!("{}+{}", names.join("+"), self.key)
    }
}

pub fn normalize(combo: &str) -> Combo {
    let mut mods = Vec::new();
    let mut key = String::new();
    for part in combo.split('+') {
        match part.trim().to_uppercase().as_str() {
            "SUPER" | "MOD4" | "WIN" => mods.push(Mod::Super),
            "ALT" | "MOD1" => mods.push(Mod::Alt),
            "CTRL" | "CONTROL" => mods.push(Mod::Ctrl),
            "SHIFT" => mods.push(Mod::Shift),
            "" => {}
            other => {
                key = match other.strip_prefix("CODE:") {
                    Some(number) => format!("code:{number}"),
                    None => xkb_code(other)
                        .map(|code| format!("code:{code}"))
                        .unwrap_or_else(|| other.to_lowercase()),
                }
            }
        }
    }
    Combo { mods, key }
}

pub fn display_combo(combo: &str) -> String {
    if combo.is_empty() {
        return "—".into();
    }
    let normalized = normalize(combo);
    let mut parts = Vec::new();
    for (modifier, label) in [
        (Mod::Super, "Super"),
        (Mod::Ctrl, "Ctrl"),
        (Mod::Alt, "Alt"),
        (Mod::Shift, "Shift"),
    ] {
        if normalized.has(modifier) {
            parts.push(label.to_string());
        }
    }
    let key = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"
        .chars()
        .map(|ch| ch.to_string())
        .chain((1..=12).map(|number| format!("F{number}")))
        .chain(
            [
                "Enter",
                "Space",
                "Tab",
                "Esc",
                "Backspace",
                "Up",
                "Down",
                "Left",
                "Right",
                "Home",
                "End",
                "PageUp",
                "PageDown",
                "Delete",
                "Insert",
            ]
            .into_iter()
            .map(str::to_string),
        )
        .find(|name| xkb_code(name).is_some_and(|code| normalized.key == format!("code:{code}")))
        .unwrap_or(normalized.key);
    parts.push(key);
    parts.join("+")
}

pub fn xkb_code(name: &str) -> Option<u32> {
    if name == " " {
        return Some(65);
    }
    let lower = name.trim().to_ascii_lowercase();
    let evdev = match lower.as_str() {
        "q" => 16,
        "w" => 17,
        "e" => 18,
        "r" => 19,
        "t" => 20,
        "y" => 21,
        "u" => 22,
        "i" => 23,
        "o" => 24,
        "p" => 25,
        "a" => 30,
        "s" => 31,
        "d" => 32,
        "f" => 33,
        "g" => 34,
        "h" => 35,
        "j" => 36,
        "k" => 37,
        "l" => 38,
        "z" => 44,
        "x" => 45,
        "c" => 46,
        "v" => 47,
        "b" => 48,
        "n" => 49,
        "m" => 50,
        "1" => 2,
        "2" => 3,
        "3" => 4,
        "4" => 5,
        "5" => 6,
        "6" => 7,
        "7" => 8,
        "8" => 9,
        "9" => 10,
        "0" => 11,
        "minus" | "-" => 12,
        "equal" | "=" => 13,
        "space" | " " => 57,
        "tab" => 15,
        "return" | "enter" => 28,
        "escape" | "esc" => 1,
        "backspace" => 14,
        "up" => 103,
        "down" => 108,
        "left" => 105,
        "right" => 106,
        "home" => 102,
        "end" => 107,
        "pageup" => 104,
        "pagedown" => 109,
        "delete" => 111,
        "insert" => 110,
        _ => return f_key_code(lower.strip_prefix('f')?.parse().ok()?),
    };
    Some(evdev + 8)
}

pub fn f_key_code(number: u8) -> Option<u32> {
    let evdev = match number {
        1..=10 => 58 + number as u32,
        11 => 87,
        12 => 88,
        _ => return None,
    };
    Some(evdev + 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn reads_actual_assignments_without_inventing_defaults() {
        let map = from_text(
            "-- o.bind(\"ALT + X\", \"Перевод: умный\", \"example\")\n\
            o.bind(\"ALT + code:24\", \"Перевод: умный\", \"puptr smart\")\n\
            o.bind(\"ALT + code:52\", \"Перевод: язык чтения\", \"puptr pick read\")\n",
        );
        assert_eq!(display_combo(&map["smart"]), "Alt+Q");
        assert_eq!(display_combo(&map["pick_read"]), "Alt+Z");
        assert!(!map.contains_key("pick_compose"));
        assert!(from_text("").is_empty());
    }

    #[cfg(not(unix))]
    #[test]
    fn windows_actions_cover_selection_and_clipboard_hotkeys() {
        let ids: Vec<&str> = ACTIONS.iter().map(|action| action.id).collect();
        assert_eq!(
            ids,
            vec!["smart", "pick_compose", "pick_read", "tui", "clipboard"]
        );
        assert_eq!(normalize("Win+Shift+T").to_key(), "SUPER+SHIFT+code:28");
    }
}
