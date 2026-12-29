//! Place lists, the timed switch and what the completion webhook sends.
//! Nothing here does I/O.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::account::Account;
use crate::goals::Goal;
use crate::{AccountId, JoinTarget, StateKind, UserId};

/// Hours between timed switches unless the user chooses otherwise.
pub const DEFAULT_SWITCH_HOURS: u32 = 5;

/// Whose list it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListOwner {
    Account(AccountId),
    /// The group string, as accounts carry it.
    Group(String),
    /// The fallback for accounts whose own and group lists are empty.
    Global,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceEntry {
    pub target: JoinTarget,
    #[serde(default)]
    pub done: bool,
}

/// Why a list has nothing to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListEnd {
    /// Every place is marked done, or there is none.
    AllDone,
    /// The end was reached without wrapping, with places left behind.
    Reached,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceList {
    pub owner: ListOwner,
    #[serde(default)]
    pub places: Vec<PlaceEntry>,
    /// Where the search for the current place begins.
    #[serde(default)]
    pub at: usize,
    #[serde(default)]
    pub wrap: bool,
}

impl PlaceList {
    pub fn new(owner: ListOwner) -> Self {
        Self {
            owner,
            places: Vec::new(),
            at: 0,
            wrap: false,
        }
    }

    /// The place a start goes to.
    pub fn current(&self) -> Result<usize, ListEnd> {
        let open = |&index: &usize| !self.places[index].done;
        let from = self.at.min(self.places.len());
        let ahead = (from..self.places.len()).find(open);
        let found = ahead.or_else(|| (0..from).filter(|_| self.wrap).find(open));
        found.ok_or(if self.places.iter().all(|p| p.done) {
            ListEnd::AllDone
        } else {
            ListEnd::Reached
        })
    }

    /// Moves past the current place without marking it.
    pub fn skip(&mut self) {
        if let Ok(current) = self.current() {
            self.at = current + 1;
        }
    }

    pub fn set_done(&mut self, index: usize, done: bool) {
        if let Some(entry) = self.places.get_mut(index) {
            entry.done = done;
            // A place opened again must be reachable without wrapping.
            if !done {
                self.at = self.at.min(index);
            }
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.places.len() {
            self.places.remove(index);
            if index < self.at {
                self.at -= 1;
            }
        }
    }
}

/// One group's timed switch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupSwitch {
    pub group: String,
    pub enabled: bool,
    pub hours: u32,
    /// Why the app switched it off. Plain words, never a secret.
    pub stopped: Option<String>,
    /// The account whose turn it is, so that a restart of the app goes on.
    pub active: Option<AccountId>,
    /// How long that turn has lasted while the PC was awake.
    pub ran: Duration,
}

impl GroupSwitch {
    /// The next turn counts from zero.
    pub fn forget_turn(&mut self) {
        self.active = None;
        self.ran = Duration::ZERO;
    }
}

impl Default for GroupSwitch {
    fn default() -> Self {
        Self {
            group: String::new(),
            enabled: false,
            hours: DEFAULT_SWITCH_HOURS,
            stopped: None,
            active: None,
            ran: Duration::ZERO,
        }
    }
}

/// Everything about schedules that is kept in the vault.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Schedules {
    pub lists: Vec<PlaceList>,
    pub switches: Vec<GroupSwitch>,
    pub goals: Vec<Goal>,
}

impl Schedules {
    pub fn list(&self, owner: &ListOwner) -> Option<&PlaceList> {
        self.lists.iter().find(|l| l.owner == *owner)
    }

    pub fn list_mut(&mut self, owner: &ListOwner) -> &mut PlaceList {
        let at = self.lists.iter().position(|l| l.owner == *owner);
        let at = at.unwrap_or_else(|| {
            self.lists.push(PlaceList::new(owner.clone()));
            self.lists.len() - 1
        });
        &mut self.lists[at]
    }

    pub fn switch(&self, group: &str) -> Option<&GroupSwitch> {
        self.switches.iter().find(|s| s.group == group)
    }

    pub fn switch_mut(&mut self, group: &str) -> &mut GroupSwitch {
        let at = self.switches.iter().position(|s| s.group == group);
        let at = at.unwrap_or_else(|| {
            self.switches.push(GroupSwitch {
                group: group.to_owned(),
                ..GroupSwitch::default()
            });
            self.switches.len() - 1
        });
        &mut self.switches[at]
    }

    pub fn any_enabled(&self) -> bool {
        self.switches.iter().any(|s| s.enabled)
    }

    /// The account's own goal, else its group's, when it is on.
    pub fn goal_for(&self, account: AccountId, group: &str) -> Option<&Goal> {
        let find = |owner| self.goals.iter().find(|g| g.owner == owner);
        find(ListOwner::Account(account))
            .or_else(|| find(ListOwner::Group(group.to_owned())))
            .filter(|goal| goal.enabled)
    }

    /// [`Self::goal_for`] over the groups whose rules apply to the account.
    pub fn goal_of(&self, account: &Account) -> Option<&Goal> {
        let mut groups = account.rule_groups();
        groups.find_map(|group| self.goal_for(account.id, group))
    }

    /// Nothing runs until the user turns it on again.
    pub fn switch_off(&mut self) {
        for goal in &mut self.goals {
            goal.enabled = false;
        }
        for switch in &mut self.switches {
            switch.enabled = false;
            switch.forget_turn();
        }
    }

    /// Every owner that is a group, and the switch's own name.
    pub fn rename_group(&mut self, old: &str, new: &str) {
        let goals = self.goals.iter_mut().map(|g| &mut g.owner);
        let lists = self.lists.iter_mut().map(|l| &mut l.owner);
        for owner in goals.chain(lists) {
            if matches!(owner, ListOwner::Group(name) if name == old) {
                *owner = ListOwner::Group(new.to_owned());
            }
        }
        for switch in self.switches.iter_mut().filter(|s| s.group == old) {
            switch.group = new.to_owned();
        }
    }

    pub fn remove_group(&mut self, group: &str) {
        let owned = |owner: &ListOwner| matches!(owner, ListOwner::Group(name) if name == group);
        self.goals.retain(|g| !owned(&g.owner));
        self.lists.retain(|l| !owned(&l.owner));
        self.switches.retain(|s| s.group != group);
    }

    /// Drops the lists of removed accounts.
    pub fn forget(&mut self, accounts: &[AccountId]) {
        self.goals.retain(|g| match g.owner {
            ListOwner::Account(id) => !accounts.contains(&id),
            ListOwner::Group(_) | ListOwner::Global => true,
        });
        self.lists.retain(|l| match l.owner {
            ListOwner::Account(id) => !accounts.contains(&id),
            ListOwner::Group(_) | ListOwner::Global => true,
        });
    }
}

/// Whether a timed switch may start an account in this state.
pub fn may_switch_to(state: StateKind) -> bool {
    matches!(state, StateKind::Ok | StateKind::LaunchFailed)
}

/// Why an account in play in this state ends the schedule of its group.
/// Carrying on with another account would be working around Roblox.
pub fn stops_schedule(state: StateKind) -> Option<&'static str> {
    match state {
        StateKind::Expired => Some("Roblox no longer accepts its sign-in"),
        StateKind::Moderated => Some("Roblox restricted it"),
        StateKind::NeedsSecurityCheck => Some("Roblox asked it for a security check"),
        StateKind::LaunchFailed => Some("it could not be launched"),
        StateKind::Ok | StateKind::Done => None,
    }
}

/// The same for a disconnect code: kicks, bans and refused joins.
pub fn disconnect_stops_schedule(code: u32) -> Option<&'static str> {
    match code {
        267 | 268 => Some("it was kicked from the game"),
        524 => Some("it was not allowed to join the game"),
        600 => Some("it was banned from the game"),
        _ => None,
    }
}

/// The body of a completion webhook. Never holds a cookie or a token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompletionReport {
    pub event: &'static str,
    pub account_id: AccountId,
    pub user_id: UserId,
    /// Left out while usernames are hidden.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    pub reason: &'static str,
    #[serde(with = "time::serde::rfc3339")]
    pub timestamp: OffsetDateTime,
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
mod tests;
