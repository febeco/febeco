//! Key chord parsing for `Input.dispatchKeyEvent`.

use febeco_contracts::{FebecoError, FebecoResult};
use serde_json::{json, Value};

const ALT: u8 = 1;
const CTRL: u8 = 2;
const META: u8 = 4;
const SHIFT: u8 = 8;

/// Returns the (keyDown, keyUp) parameters for chords such as `Enter` or `Control+a`.
pub(crate) fn key_events(chord: &str) -> FebecoResult<(Value, Value)> {
    let unknown = || FebecoError::Internal(format!("unsupported key: {chord:?}"));
    let mut modifiers = 0u8;
    let mut rest = chord;
    while let Some((head, tail)) = rest.split_once('+') {
        if tail.is_empty() {
            break;
        }
        modifiers |= match head.to_ascii_lowercase().as_str() {
            "alt" => ALT,
            "control" | "ctrl" => CTRL,
            "meta" | "cmd" => META,
            "shift" => SHIFT,
            _ => return Err(unknown()),
        };
        rest = tail;
    }

    let named = match rest {
        "Enter" => Some(("Enter", "Enter", 13, "\r")),
        "Tab" => Some(("Tab", "Tab", 9, "")),
        "Escape" | "Esc" => Some(("Escape", "Escape", 27, "")),
        "Backspace" => Some(("Backspace", "Backspace", 8, "")),
        "Delete" => Some(("Delete", "Delete", 46, "")),
        "ArrowLeft" => Some(("ArrowLeft", "ArrowLeft", 37, "")),
        "ArrowUp" => Some(("ArrowUp", "ArrowUp", 38, "")),
        "ArrowRight" => Some(("ArrowRight", "ArrowRight", 39, "")),
        "ArrowDown" => Some(("ArrowDown", "ArrowDown", 40, "")),
        "PageUp" => Some(("PageUp", "PageUp", 33, "")),
        "PageDown" => Some(("PageDown", "PageDown", 34, "")),
        "End" => Some(("End", "End", 35, "")),
        "Home" => Some(("Home", "Home", 36, "")),
        "Space" | " " => Some((" ", "Space", 32, " ")),
        _ => None,
    };
    let (key, code, vk, text) = match named {
        Some((k, c, v, t)) => (k.to_string(), c.to_string(), v, t.to_string()),
        None => {
            let mut chars = rest.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return Err(unknown());
            };
            let (code, vk) = if c.is_ascii_alphabetic() {
                let upper = c.to_ascii_uppercase();
                (format!("Key{upper}"), upper as u32)
            } else if c.is_ascii_digit() {
                (format!("Digit{c}"), c as u32)
            } else {
                (String::new(), 0)
            };
            let text = if modifiers & SHIFT != 0 {
                c.to_uppercase().to_string()
            } else {
                c.to_string()
            };
            (text.clone(), code, vk, text)
        }
    };

    // Shortcuts must not also insert their character.
    let text = if modifiers & (CTRL | ALT | META) != 0 {
        String::new()
    } else {
        text
    };
    let base = json!({
        "key": key,
        "code": code,
        "windowsVirtualKeyCode": vk,
        "modifiers": modifiers,
    });
    let mut down = base.clone();
    down["type"] = json!(if text.is_empty() {
        "rawKeyDown"
    } else {
        "keyDown"
    });
    if !text.is_empty() {
        down["text"] = json!(text);
    }
    // Synthetic key events do not trigger editor shortcuts on their own.
    if modifiers & (CTRL | META) != 0 && key.eq_ignore_ascii_case("a") {
        down["commands"] = json!(["selectAll"]);
    }
    let mut up = base;
    up["type"] = json!("keyUp");
    Ok((down, up))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_keys_and_chords() {
        let (down, up) = key_events("Enter").unwrap();
        assert_eq!(down["text"], "\r");
        assert_eq!(up["type"], "keyUp");

        let (down, _) = key_events("Shift+Tab").unwrap();
        assert_eq!(down["modifiers"], 8);
        assert_eq!(down["type"], "rawKeyDown");

        let (down, _) = key_events("Control+a").unwrap();
        assert_eq!(down["commands"][0], "selectAll");
        assert!(down.get("text").is_none());

        assert_eq!(key_events("+").unwrap().0["text"], "+");
        assert!(key_events("Hyper+x").is_err());
        assert!(key_events("NotAKey").is_err());
    }
}
