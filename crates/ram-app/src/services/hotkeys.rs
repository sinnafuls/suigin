//! The text of a session's hotkey, such as `Ctrl+Alt+1`.

/// The values of `RegisterHotKey`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hotkey {
    pub modifiers: u32,
    pub key: u32,
}

const ALT: u32 = 1;
const CTRL: u32 = 2;
const SHIFT: u32 = 4;
const WIN: u32 = 8;
const F1: u32 = 0x70;

/// Modifiers in the order Ctrl, Alt, Shift, Win, then one key: A-Z, 0-9 or
/// F1-F24. A letter or digit needs Ctrl, Alt or Win, or the hotkey would take
/// over ordinary typing in every program.
pub(crate) fn parse(text: &str) -> Option<Hotkey> {
    let mut parts: Vec<&str> = text.split('+').collect();
    let key = parts.pop()?;
    let mut modifiers = 0;
    let mut order = [("Ctrl", CTRL), ("Alt", ALT), ("Shift", SHIFT), ("Win", WIN)].into_iter();
    for part in parts {
        // Each search goes on from the last, which keeps the order.
        modifiers |= order.find(|(name, _)| *name == part)?.1;
    }
    let key = match key.as_bytes() {
        &[c @ (b'A'..=b'Z' | b'0'..=b'9')] if modifiers & (CTRL | ALT | WIN) != 0 => u32::from(c),
        [b'F', digits @ ..] if digits.first() != Some(&b'0') => {
            let number: u32 = std::str::from_utf8(digits).ok()?.parse().ok()?;
            (1..=24).contains(&number).then_some(F1 + number - 1)?
        }
        _ => return None,
    };
    Some(Hotkey { modifiers, key })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_documented_format_is_read() {
        let is = |text, modifiers, key| {
            assert_eq!(parse(text), Some(Hotkey { modifiers, key }), "{text}");
        };
        is("Ctrl+Alt+1", CTRL | ALT, 0x31);
        is("Ctrl+Alt+Shift+Win+Z", 15, 0x5a);
        is("F1", 0, F1);
        is("Shift+F24", SHIFT, F1 + 23);
        for bad in [
            "",
            "A",
            "Shift+A",
            "Alt+Ctrl+1",
            "Ctrl+Ctrl+1",
            "Ctrl+",
            "Ctrl+a",
            "Ctrl+F0",
            "Ctrl+F01",
            "Ctrl+F25",
            "Ctrl+Space",
            "ctrl+A",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
