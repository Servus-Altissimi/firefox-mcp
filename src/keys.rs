//! Key names to WebDriver key values.

use serde_json::{Value, json};

const NAMED: &[(&str, &str)] = &[
    ("backspace", "\u{E003}"),
    ("tab", "\u{E004}"),
    ("enter", "\u{E007}"),
    ("return", "\u{E007}"),
    ("shift", "\u{E008}"),
    ("control", "\u{E009}"),
    ("ctrl", "\u{E009}"),
    ("alt", "\u{E00A}"),
    ("option", "\u{E00A}"),
    ("pause", "\u{E00B}"),
    ("escape", "\u{E00C}"),
    ("esc", "\u{E00C}"),
    ("space", " "),
    ("pageup", "\u{E00E}"),
    ("pagedown", "\u{E00F}"),
    ("end", "\u{E010}"),
    ("home", "\u{E011}"),
    ("arrowleft", "\u{E012}"),
    ("left", "\u{E012}"),
    ("arrowup", "\u{E013}"),
    ("up", "\u{E013}"),
    ("arrowright", "\u{E014}"),
    ("right", "\u{E014}"),
    ("arrowdown", "\u{E015}"),
    ("down", "\u{E015}"),
    ("insert", "\u{E016}"),
    ("delete", "\u{E017}"),
    ("del", "\u{E017}"),
    ("meta", "\u{E03D}"),
    ("super", "\u{E03D}"),
    ("cmd", "\u{E03D}"),
];

/// Parses one chord such as `Control+Shift+t`, `Enter` or `Control++` into key values, modifiers first.
pub fn chord(text: &str) -> Result<Vec<String>, String> {
    let (prefix, last) = match text.strip_suffix("++") {
        Some(prefix) => (prefix, "+"),
        None if text == "+" => ("", "+"),
        None => text.rsplit_once('+').unwrap_or(("", text)),
    };
    let mut keys = Vec::new();
    if !prefix.is_empty() {
        for part in prefix.split('+') {
            keys.push(key(part).ok_or_else(|| format!("unknown key {part:?} in {text:?}"))?);
        }
    }
    keys.push(key(last).ok_or_else(|| format!("unknown key {last:?} in {text:?}"))?);
    Ok(keys)
}

fn key(name: &str) -> Option<String> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(c.to_string());
    }
    let lower = name.to_ascii_lowercase();
    if let Some((_, value)) = NAMED.iter().find(|(n, _)| *n == lower) {
        return Some((*value).to_string());
    }
    let n: u32 = lower.strip_prefix('f')?.parse().ok()?;
    (1..=12).contains(&n).then(|| char::from_u32(0xE031 + n - 1).map(String::from)).flatten()
}

/// Key actions pressing every chord in order: modifiers down, key down, all up in reverse.
pub fn press(chords: &[Vec<String>]) -> Vec<Value> {
    let mut actions = Vec::new();
    for keys in chords {
        actions.extend(keys.iter().map(|k| json!({"type": "keyDown", "value": k})));
        actions.extend(keys.iter().rev().map(|k| json!({"type": "keyUp", "value": k})));
    }
    actions
}

/// Key actions typing `text` one code point at a time; newline presses Enter and tab presses Tab.
pub fn typing(text: &str) -> Vec<Value> {
    let mut actions = Vec::new();
    for c in text.chars() {
        let value = match c {
            '\r' => continue,
            '\n' => "\u{E007}".to_string(),
            '\t' => "\u{E004}".to_string(),
            c => c.to_string(),
        };
        actions.push(json!({"type": "keyDown", "value": value}));
        actions.push(json!({"type": "keyUp", "value": value}));
    }
    actions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords() {
        assert_eq!(chord("Control+Shift+t").unwrap(), ["\u{E009}", "\u{E008}", "t"]);
        assert_eq!(chord("Enter").unwrap(), ["\u{E007}"]);
        assert_eq!(chord("ctrl++").unwrap(), ["\u{E009}", "+"]);
        assert_eq!(chord("+").unwrap(), ["+"]);
        assert_eq!(chord("F5").unwrap(), ["\u{E035}"]);
        assert_eq!(chord("é").unwrap(), ["é"]);
    }

    #[test]
    fn rejects_unknown() {
        assert!(chord("Hyper+x").unwrap_err().contains("Hyper"));
        assert!(chord("F13").is_err());
        assert!(chord("Control+").is_err());
    }

    #[test]
    fn typing_maps_newline() {
        let actions = typing("a\r\n");
        assert_eq!(actions.len(), 4);
        assert_eq!(actions[2], json!({"type": "keyDown", "value": "\u{E007}"}));
    }
}
