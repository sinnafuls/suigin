//! Accounts, identifiers and join targets.
//!
//! [`Account`] holds no secrets, so it can be cloned into the UI, events and
//! API replies. Secrets live beside it in [`AccountRecord`], which only the
//! vault and the engine handle.

use crate::state::{AccountState, SessionCheck};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::instance::{ProcessPriority, RelaunchPolicy, RestartOverride, WindowRect};
use crate::moderation::Moderation;
use crate::secret::SecretString;
use crate::system::{ClientOverride, WatchOverride};

macro_rules! number_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u64);

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}

number_id!(
    /// A Roblox user.
    UserId
);
number_id!(
    /// A place, the thing a client joins.
    PlaceId
);
number_id!(
    /// A universe (experience), which groups places.
    UniverseId
);
number_id!(
    /// Ties a client process and its log to the account that launched it.
    BrowserTrackerId
);

/// Our own stable key for an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AccountId(pub Uuid);

impl AccountId {
    pub fn random() -> Self {
        Self(Uuid::new_v4())
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A running game server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(pub Uuid);

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Grants entry to a private server, so `Debug` hides it. It is stored in the
/// vault with the account or session that uses it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PrivateCode(pub String);

impl fmt::Debug for PrivateCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateCode([redacted])")
    }
}

/// Where a client should go.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JoinTarget {
    Place {
        place: PlaceId,
    },
    Server {
        place: PlaceId,
        job: JobId,
    },
    /// A private server. `access_code` is filled in by resolving the link. It
    /// is `Some` but empty for a share link, which joins by link code alone.
    PrivateServer {
        place: PlaceId,
        link_code: PrivateCode,
        access_code: Option<PrivateCode>,
    },
    FollowUser {
        user: UserId,
    },
}

/// Everything about an account that is safe to show.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub id: AccountId,
    pub user_id: UserId,
    pub username: String,
    pub display_name: Option<String>,
    pub alias: String,
    pub description: String,
    /// Raw group string, which may start with a numeric sort prefix. See
    /// [`GroupKey`].
    ///
    /// The heading it is listed under. It can be in `other_groups` as well.
    pub group: String,
    pub other_groups: BTreeSet<String>,
    /// The group it was last launched from. `None` when launched on its own.
    pub playing_in: Option<String>,
    /// Where it was last sent, so that it can rejoin after the app restarts.
    pub last_target: Option<JoinTarget>,
    pub fields: BTreeMap<String, String>,
    pub saved_target: Option<JoinTarget>,
    pub window: Option<WindowRect>,
    pub browser_tracker_id: Option<BrowserTrackerId>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub last_used: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub last_refresh_attempt: Option<OffsetDateTime>,
    pub skip_auto_refresh: bool,
    /// Nothing done unattended closes, restarts, starts, renews or removes it.
    pub protected: bool,
    pub state: AccountState,
    pub last_check: Option<SessionCheck>,
    /// What Roblox said while refusing the sign-in.
    pub moderation: Option<Moderation>,
    pub relaunch: RelaunchPolicy,
    /// Use the group's rejoin rules instead of `relaunch`.
    pub follow_group_relaunch: bool,
    pub restart: RestartOverride,
    pub fps_cap: Option<u16>,
    pub priority: ProcessPriority,
    pub client: ClientOverride,
    pub watch: WatchOverride,
}

pub const DEFAULT_GROUP: &str = "Default";
pub const MAX_ALIAS_CHARS: usize = 50;
pub const MAX_DESCRIPTION_CHARS: usize = 5000;

impl Default for Account {
    fn default() -> Self {
        Self {
            id: AccountId::random(),
            user_id: UserId(0),
            username: String::new(),
            display_name: None,
            alias: String::new(),
            description: String::new(),
            group: DEFAULT_GROUP.to_owned(),
            other_groups: BTreeSet::new(),
            playing_in: None,
            last_target: None,
            fields: BTreeMap::new(),
            saved_target: None,
            window: None,
            browser_tracker_id: None,
            last_used: None,
            last_refresh_attempt: None,
            skip_auto_refresh: false,
            protected: false,
            state: AccountState::default(),
            last_check: None,
            moderation: None,
            relaunch: RelaunchPolicy::default(),
            follow_group_relaunch: true,
            restart: RestartOverride::Global,
            fps_cap: None,
            priority: ProcessPriority::Normal,
            client: ClientOverride::default(),
            watch: WatchOverride::default(),
        }
    }
}

impl Account {
    /// Alias when set, otherwise the username.
    pub fn label(&self) -> &str {
        if self.alias.is_empty() {
            &self.username
        } else {
            &self.alias
        }
    }

    pub fn is_in(&self, group: &str) -> bool {
        self.group == group || self.other_groups.contains(group)
    }

    /// Every group it is in, the one it is listed under first.
    pub fn groups(&self) -> impl Iterator<Item = &str> {
        let others = self.other_groups.iter().filter(|g| **g != self.group);
        std::iter::once(self.group.as_str()).chain(others.map(String::as_str))
    }

    /// The groups whose rules can apply to it now, the first that has a rule
    /// deciding: only the one it was launched from, or all of them when it was
    /// launched on its own.
    pub fn rule_groups(&self) -> impl Iterator<Item = &str> {
        let from = self.playing_in.as_deref().filter(|g| self.is_in(g));
        self.groups().filter(move |g| from.is_none_or(|f| f == *g))
    }

    /// Adds it to `group` without taking it out of another.
    pub fn join(&mut self, group: &str) {
        if self.group != group {
            self.other_groups.insert(group.to_owned());
        }
    }

    /// Lists it under `group`, in place of the group it was listed under.
    pub fn list_under(&mut self, group: String) {
        self.other_groups.remove(&group);
        self.group = group;
    }

    /// Moves it from one group to another and leaves its other groups alone.
    pub fn move_to(&mut self, from: &str, to: &str) {
        if self.group == from {
            self.list_under(to.to_owned());
        } else {
            self.other_groups.remove(from);
            self.join(to);
        }
    }

    /// Takes it out of `group`. One that is left in no group goes to
    /// [`DEFAULT_GROUP`].
    pub fn leave(&mut self, group: &str) {
        self.other_groups.remove(group);
        if self.group == group {
            self.group = self
                .other_groups
                .pop_first()
                .unwrap_or_else(|| DEFAULT_GROUP.to_owned());
        }
    }
}

/// An account with its secrets.
#[derive(Clone, Debug)]
pub struct AccountRecord {
    pub account: Account,
    /// `.ROBLOSECURITY`. `None` when the import had no usable cookie.
    pub cookie: Option<SecretString>,
    pub password: Option<SecretString>,
}

/// What an API call needs to act as an account.
#[derive(Clone, Debug)]
pub struct Credential {
    pub account: AccountId,
    pub cookie: SecretString,
}

/// Sort key and display name of a group.
///
/// Up to three leading digits set the order and are hidden. Only a leading
/// number counts, so `Alts 2` is shown unchanged.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GroupKey {
    pub order: Option<u16>,
    pub name: String,
}

impl GroupKey {
    pub fn parse(raw: &str) -> Self {
        let digits = raw.bytes().take(3).take_while(u8::is_ascii_digit).count();
        let (number, rest) = raw.split_at(digits);
        let name = rest.strip_prefix(char::is_whitespace).unwrap_or(rest);
        match number.parse() {
            Ok(order) if !name.is_empty() => Self {
                order: Some(order),
                name: name.to_owned(),
            },
            _ => Self {
                order: None,
                name: raw.to_owned(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_prefix_is_only_a_leading_number() {
        let key = |raw| {
            let key = GroupKey::parse(raw);
            (key.order, key.name)
        };
        assert_eq!(key("007 Bank"), (Some(7), "Bank".to_owned()));
        assert_eq!(key("1Alts"), (Some(1), "Alts".to_owned()));
        assert_eq!(key("Alts 2"), (None, "Alts 2".to_owned()));
        assert_eq!(key("42"), (None, "42".to_owned()));
        assert_eq!(key(""), (None, String::new()));
        assert_eq!(key("é1"), (None, "é1".to_owned()));
    }

    #[test]
    fn record_debug_has_no_secrets() {
        let record = AccountRecord {
            account: Account {
                saved_target: Some(JoinTarget::PrivateServer {
                    place: PlaceId(1),
                    link_code: PrivateCode("FAKE-LINK".into()),
                    access_code: None,
                }),
                ..Account::default()
            },
            cookie: Some("FAKE-COOKIE-1".into()),
            password: Some("FAKE-PASS".into()),
        };
        assert!(!format!("{record:?}").contains("FAKE"));
    }

    #[test]
    fn account_survives_json_and_missing_fields() {
        let account = Account {
            last_used: Some(OffsetDateTime::UNIX_EPOCH),
            ..Account::default()
        };
        let json = serde_json::to_string(&account).unwrap();
        assert_eq!(serde_json::from_str::<Account>(&json).unwrap(), account);
        let sparse: Account = serde_json::from_str(r#"{"username":"fake"}"#).unwrap();
        assert_eq!(sparse.group, DEFAULT_GROUP);
    }
}
