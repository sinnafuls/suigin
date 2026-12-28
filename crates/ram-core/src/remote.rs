//! What the remote command channel carries, and what it shares with the
//! service: command ids and the memory of the ones already seen.

use std::collections::VecDeque;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A command as the server sends it. `action` is text so that an unknown one
/// still gets an answer.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub command_id: String,
    pub action: String,
    #[serde(default)]
    pub payload: Value,
    /// Roblox user ids the command is about.
    #[serde(default)]
    pub user_ids: Vec<u64>,
}

/// The payload can hold cookies.
impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Command")
            .field("command_id", &self.command_id)
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Failed,
    Ignored,
}

/// The answer to one command.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Reply {
    pub command_id: String,
    pub status: Status,
    #[serde(default)]
    pub detail: Value,
}

/// The detail can hold cookies.
impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reply")
            .field("command_id", &self.command_id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Printable ASCII without spaces, 1 to 128 of it: safe to log and to put in
/// an address.
pub fn usable_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

/// How many command ids are remembered.
pub const REMEMBERED: usize = 512;

/// The newest command ids, oldest first.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Seen(VecDeque<String>);

impl Seen {
    /// Remembers `id`. `false` when it was remembered already.
    pub fn first_time(&mut self, id: &str) -> bool {
        if self.0.iter().any(|seen| seen == id) {
            return false;
        }
        while self.0.len() >= REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back(id.to_owned());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeat_is_known_until_it_is_pushed_out() {
        let mut seen = Seen::default();
        assert!(seen.first_time("a"));
        assert!(!seen.first_time("a"));
        for n in 0..REMEMBERED {
            assert!(seen.first_time(&n.to_string()));
        }
        assert_eq!(seen.0.len(), REMEMBERED);
        assert!(seen.first_time("a"));
    }

    #[test]
    fn printing_a_command_or_reply_leaves_out_what_it_carries() {
        let command: Command = serde_json::from_str(
            r#"{"command_id":"1","action":"post_cookies","payload":{"c":"FAKE-SECRET"}}"#,
        )
        .unwrap();
        let reply = Reply {
            command_id: "1".to_owned(),
            status: Status::Ok,
            detail: Value::from("FAKE-SECRET"),
        };
        let printed = format!("{command:?} {reply:?}");
        assert!(!printed.contains("FAKE-SECRET"), "{printed}");
    }

    #[test]
    fn ids_are_short_printable_ascii() {
        for (id, usable) in [
            ("abc-1", true),
            ("", false),
            ("a b", false),
            ("a\n", false),
            ("a\u{7}", false),
            (&*"x".repeat(129), false),
        ] {
            assert_eq!(usable_id(id), usable, "{id:?}");
        }
    }
}
