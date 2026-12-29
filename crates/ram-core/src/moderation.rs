//! What Roblox says about an account it refuses. All of it is Roblox's text, so
//! it is bounded and stripped of control characters before it is kept.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

pub const MAX_REASON_CHARS: usize = 500;

/// `None` means Roblox did not say. Nothing here proves an account is gone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Moderation {
    pub reason: Option<String>,
    /// When the restriction ends.
    #[serde(with = "time::serde::rfc3339::option")]
    pub until: Option<OffsetDateTime>,
    /// The ban flag of the public profile.
    pub banned: Option<bool>,
}

impl Moderation {
    /// Takes in a later answer. One that says nothing about the restriction
    /// leaves the last specific one in place.
    pub fn learn(&mut self, new: Self) {
        if new.reason.is_some() || new.until.is_some() {
            self.reason = new.reason;
            self.until = new.until;
        }
        self.banned = new.banned.or(self.banned);
    }
}

/// Text from Roblox as it may be shown: one line, bounded, without control or
/// text-direction characters. `None` when nothing is left.
pub fn clean_text(text: &str) -> Option<String> {
    let turns = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let spaced: String = text
        .chars()
        .filter(|&c| !turns(c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = words.chars().take(MAX_REASON_CHARS).collect();
    (!cut.is_empty()).then_some(cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_one_bounded_line_and_a_silent_answer_keeps_the_last_reason() {
        let text = clean_text("  Spam\r\n\u{202e}\u{7}again ").unwrap();
        assert_eq!(text, "Spam again");
        assert_eq!(clean_text("\u{0}\n"), None);
        let long = clean_text(&"a".repeat(MAX_REASON_CHARS + 9)).unwrap();
        assert_eq!(long.chars().count(), MAX_REASON_CHARS);

        let mut kept = Moderation {
            reason: Some("Spam".to_owned()),
            until: None,
            banned: None,
        };
        kept.learn(Moderation {
            banned: Some(true),
            ..Moderation::default()
        });
        assert_eq!(kept.reason.as_deref(), Some("Spam"));
        kept.learn(Moderation::default());
        assert_eq!(kept.banned, Some(true));
    }
}
