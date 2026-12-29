//! What the account list shows and how it reacts, without any drawing.

use ram_core::groups::{Grouping, all_names};
use std::collections::{BTreeSet, HashSet};

use ram_core::{Account, AccountId, GroupKey};
use time::OffsetDateTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Group {
        raw: String,
        name: String,
        count: usize,
        collapsed: bool,
    },
    /// Index into the account slice.
    Account(usize),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ViewSort {
    /// The order the user arranged.
    #[default]
    Manual,
    RecentlyUsed,
    LeastRecentlyUsed,
}

fn group_order(raw: &str) -> (bool, Option<u16>, String, String) {
    let key = GroupKey::parse(raw);
    // Numbered groups come first, as they did when sorted as raw text.
    (
        key.order.is_none(),
        key.order,
        key.name.to_lowercase(),
        raw.to_owned(),
    )
}

/// The headings of the list: the raw group each account is listed under, in
/// display order.
pub(crate) fn group_names(accounts: &[Account]) -> Vec<String> {
    let mut names: Vec<String> = accounts
        .iter()
        .map(|a| a.group.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    names.sort_by_cached_key(|raw| group_order(raw));
    names
}

/// Every group there is, those without an account too, in display order.
pub(crate) fn all_group_names(accounts: &[Account], grouping: &Grouping) -> Vec<String> {
    let all = all_names(accounts, grouping).into_iter();
    let mut names: Vec<String> = all.map(str::to_owned).collect();
    names.sort_by_cached_key(|raw| group_order(raw));
    names
}

fn matches(account: &Account, needle: &str) -> bool {
    needle.is_empty()
        || [
            account.alias.as_str(),
            &account.username,
            account.display_name.as_deref().unwrap_or(""),
        ]
        .into_iter()
        .chain(account.groups())
        .any(|text| text.to_lowercase().contains(needle))
        || account.user_id.to_string() == needle
}

/// A search also looks inside collapsed groups.
pub(crate) fn rows(
    accounts: &[Account],
    search: &str,
    collapsed: &HashSet<String>,
    show_groups: bool,
    sort: ViewSort,
) -> Vec<Row> {
    let needle = search.trim().to_lowercase();
    let mut found: Vec<usize> = (0..accounts.len())
        .filter(|&i| matches(&accounts[i], &needle))
        .collect();
    match sort {
        ViewSort::Manual => {}
        ViewSort::RecentlyUsed => {
            found.sort_by_key(|&i| std::cmp::Reverse(accounts[i].last_used));
        }
        ViewSort::LeastRecentlyUsed => found.sort_by_key(|&i| accounts[i].last_used),
    }
    if !show_groups {
        return found.into_iter().map(Row::Account).collect();
    }
    let mut out = Vec::with_capacity(found.len());
    for raw in group_names(accounts) {
        let members: Vec<usize> = found
            .iter()
            .copied()
            .filter(|&i| accounts[i].group == raw)
            .collect();
        if members.is_empty() {
            continue;
        }
        let collapsed = needle.is_empty() && collapsed.contains(&raw);
        out.push(Row::Group {
            name: GroupKey::parse(&raw).name,
            count: members.len(),
            raw,
            collapsed,
        });
        if !collapsed {
            out.extend(members.into_iter().map(Row::Account));
        }
    }
    out
}

/// Every account ordered by name. Grouped display keeps each group together, so
/// this is also the order within each group.
pub(crate) fn alphabetical(accounts: &[Account]) -> Vec<AccountId> {
    let mut sorted: Vec<&Account> = accounts.iter().collect();
    sorted.sort_by_cached_key(|a| a.label().to_lowercase());
    sorted.into_iter().map(|a| a.id).collect()
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Selection {
    ids: HashSet<AccountId>,
    anchor: Option<AccountId>,
    /// Where the keyboard is.
    pub cursor: Option<AccountId>,
}

impl Selection {
    pub fn contains(&self, id: AccountId) -> bool {
        self.ids.contains(&id)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn only(&self) -> Option<AccountId> {
        (self.ids.len() == 1)
            .then(|| self.ids.iter().next().copied())
            .flatten()
    }

    /// In the order of `accounts`.
    pub fn in_order(&self, accounts: &[Account]) -> Vec<AccountId> {
        accounts
            .iter()
            .map(|a| a.id)
            .filter(|id| self.ids.contains(id))
            .collect()
    }

    pub fn set(&mut self, id: AccountId) {
        self.ids = HashSet::from([id]);
        self.anchor = Some(id);
        self.cursor = Some(id);
    }

    /// `visible` is the shown accounts from top to bottom, which Shift spans.
    pub fn click(&mut self, id: AccountId, ctrl: bool, shift: bool, visible: &[AccountId]) {
        let position = |wanted| visible.iter().position(|v| *v == wanted);
        let span = match (shift, self.anchor.and_then(position), position(id)) {
            (true, Some(from), Some(to)) => Some(from.min(to)..=from.max(to)),
            _ => None,
        };
        if let Some(span) = span {
            if !ctrl {
                self.ids.clear();
            }
            self.ids.extend(&visible[span]);
            self.cursor = Some(id);
        } else if ctrl {
            if !self.ids.remove(&id) {
                self.ids.insert(id);
            }
            self.anchor = Some(id);
            self.cursor = Some(id);
        } else {
            self.set(id);
        }
    }

    pub fn step(&mut self, down: bool, shift: bool, visible: &[AccountId]) {
        let at = self
            .cursor
            .and_then(|cursor| visible.iter().position(|v| *v == cursor));
        let next = match at {
            Some(at) if down => (at + 1).min(visible.len().saturating_sub(1)),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        if let Some(&id) = visible.get(next) {
            self.click(id, false, shift, visible);
        }
    }

    pub fn all(&mut self, visible: &[AccountId]) {
        self.ids = visible.iter().copied().collect();
        self.anchor = visible.first().copied();
        self.cursor = self.anchor;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Forgets accounts that no longer exist.
    pub fn retain(&mut self, accounts: &[Account]) {
        let known: HashSet<AccountId> = accounts.iter().map(|a| a.id).collect();
        self.ids.retain(|id| known.contains(id));
        self.anchor = self.anchor.filter(|id| known.contains(id));
        self.cursor = self.cursor.filter(|id| known.contains(id));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DropTarget {
    /// Before or after this account, joining its group.
    Beside { id: AccountId, after: bool },
    /// To the end of this group.
    Group(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    pub order: Vec<AccountId>,
    /// Accounts whose group changes, with the new raw group.
    pub regroup: Vec<(AccountId, String)>,
}

/// `None` when the drop changes nothing. Groups change only when `grouped`.
pub(crate) fn drop_accounts(
    accounts: &[Account],
    moving: &[AccountId],
    target: &DropTarget,
    grouped: bool,
) -> Option<Move> {
    let moved: Vec<AccountId> = accounts
        .iter()
        .map(|a| a.id)
        .filter(|id| moving.contains(id))
        .collect();
    let mut order: Vec<AccountId> = accounts
        .iter()
        .map(|a| a.id)
        .filter(|id| !moving.contains(id))
        .collect();
    let (at, group) = match target {
        DropTarget::Beside { id, after } => {
            let at = order.iter().position(|o| o == id)?;
            let group = accounts.iter().find(|a| a.id == *id)?.group.clone();
            (at + usize::from(*after), group)
        }
        DropTarget::Group(raw) => {
            let last = order
                .iter()
                .rposition(|id| accounts.iter().any(|a| a.id == *id && a.group == *raw));
            (last.map_or(order.len(), |at| at + 1), raw.clone())
        }
    };
    let regroup: Vec<(AccountId, String)> = accounts
        .iter()
        .filter(|a| grouped && moving.contains(&a.id) && a.group != group)
        .map(|a| (a.id, group.clone()))
        .collect();
    order.splice(at..at, moved);
    let unchanged = order.iter().eq(accounts.iter().map(|a| &a.id));
    (!unchanged || !regroup.is_empty()).then_some(Move { order, regroup })
}

/// Whether text the user typed contains the username or display name.
pub(crate) fn gives_away(account: &Account, text: &str) -> bool {
    let text = text.to_lowercase();
    [
        Some(account.username.as_str()),
        account.display_name.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|name| !name.is_empty() && text.contains(&name.to_lowercase()))
}

/// What an account is called on screen. In hide-usernames mode nothing that
/// identifies the Roblox user is used; `number` is its place in the list.
pub(crate) fn shown_name(account: &Account, hide: bool, number: usize) -> String {
    if !hide {
        return account.label().to_owned();
    }
    if account.alias.is_empty() || gives_away(account, &account.alias) {
        format!("Account {number}")
    } else {
        account.alias.clone()
    }
}

/// Whole days without use, when that is more than `limit`.
pub(crate) fn aged(account: &Account, limit: Option<u32>, now: OffsetDateTime) -> Option<i64> {
    let idle = now - account.last_used?;
    (idle > time::Duration::days(limit?.into())).then(|| idle.whole_days())
}

pub(crate) fn last_used_text(account: &Account, now: OffsetDateTime) -> String {
    account
        .last_used
        .map_or_else(|| "never".to_owned(), |at| ago_text(at, now))
}

pub(crate) fn ago_text(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let ago = now - at;
    match (ago.whole_minutes(), ago.whole_hours(), ago.whole_days()) {
        (..2, ..) => "just now".to_owned(),
        (minutes @ ..60, ..) => format!("{minutes} min ago"),
        (_, hours @ ..24, _) => format!("{hours} h ago"),
        (.., days @ ..60) => format!("{days} d ago"),
        _ => at.date().to_string(),
    }
}

pub(crate) fn profile_link(account: &Account) -> Option<String> {
    (account.user_id.0 != 0)
        .then(|| format!("https://www.roblox.com/users/{}/profile", account.user_id))
}
