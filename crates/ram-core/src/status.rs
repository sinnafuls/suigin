//! The one-line summary of the app. Counts only: no names and nothing secret.

use serde::{Deserialize, Serialize};

use crate::state::StateKind;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCounts {
    pub accounts: usize,
    pub ok: usize,
    pub expired: usize,
    pub moderated: usize,
    pub security_check: usize,
    /// `None` when nothing watches them.
    pub clients: Option<usize>,
    pub version: String,
    /// How long the app has run. `None` when it is not running.
    pub uptime_secs: Option<u64>,
}

impl StatusCounts {
    /// Counts accounts by their state. Clients and uptime are left to the caller.
    pub fn of(states: impl IntoIterator<Item = StateKind>, version: &str) -> Self {
        let mut counts = Self {
            version: version.to_owned(),
            ..Self::default()
        };
        for state in states {
            counts.accounts += 1;
            match state {
                StateKind::Ok => counts.ok += 1,
                StateKind::Expired => counts.expired += 1,
                StateKind::Moderated => counts.moderated += 1,
                StateKind::NeedsSecurityCheck => counts.security_check += 1,
                StateKind::LaunchFailed | StateKind::Done => {}
            }
        }
        counts
    }

    /// Everything, for the command line.
    pub fn line(&self) -> String {
        let mut line = format!(
            "Suigin {}: {} accounts, {} ok, {} expired, {} moderated, \
             {} needing a security check",
            self.version, self.accounts, self.ok, self.expired, self.moderated, self.security_check,
        );
        if let Some(clients) = self.clients {
            line.push_str(&format!(", {clients} clients running"));
        }
        match self.uptime_secs {
            Some(seconds) => {
                let minutes = seconds / 60;
                line.push_str(&format!(", up {} h {} min", minutes / 60, minutes % 60));
            }
            None => line.push_str(", app not running"),
        }
        line
    }

    /// For the window title and the tray tooltip. Trouble only when there is
    /// some, and no uptime, so that it changes only when something happens.
    pub fn short(&self) -> String {
        let mut line = format!("{}/{} ok", self.ok, self.accounts);
        if let Some(clients) = self.clients {
            line = format!("{clients} running, {line}");
        }
        for (count, word) in [
            (self.expired, "expired"),
            (self.moderated, "moderated"),
            (self.security_check, "to check"),
        ] {
            if count > 0 {
                line.push_str(&format!(", {count} {word}"));
            }
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_lines() {
        use StateKind as K;
        let states = [
            K::Ok,
            K::Ok,
            K::Expired,
            K::Moderated,
            K::NeedsSecurityCheck,
            K::LaunchFailed,
            K::Done,
        ];
        let mut counts = StatusCounts::of(states, "1.2.3");
        counts.clients = Some(2);
        counts.uptime_secs = Some(2 * 3600 + 5 * 60 + 59);
        assert_eq!(
            counts.line(),
            "Suigin 1.2.3: 7 accounts, 2 ok, 1 expired, 1 moderated, \
             1 needing a security check, 2 clients running, up 2 h 5 min"
        );
        assert_eq!(
            counts.short(),
            "2 running, 2/7 ok, 1 expired, 1 moderated, 1 to check"
        );
        let fine = StatusCounts::of([K::Ok], "1.2.3");
        assert_eq!(fine.short(), "1/1 ok");
        assert!(
            fine.line()
                .ends_with("0 needing a security check, app not running")
        );
    }
}
