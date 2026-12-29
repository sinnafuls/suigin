//! The notifications that are off unless asked for. They are made from typed
//! values only, so no text from Roblox, a log or an error gets into one.

use std::collections::HashMap;
use std::time::Duration;

use ram_core::history::{ClosedFor, HistoryKind};
use ram_core::settings::NotificationSettings;
use ram_core::traits::VaultData;
use ram_core::{AccountId, StateKind};

use crate::Engine;

/// The same message about the same account is not sent again for this long.
const HELD: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Happened {
    Noted(Option<AccountId>, HistoryKind),
    GroupFinished(String),
}

#[derive(Default)]
pub(crate) struct Repeats(HashMap<(Option<AccountId>, String), Duration>);

impl Repeats {
    pub(crate) fn lets_through(
        &mut self,
        account: Option<AccountId>,
        text: &str,
        now: Duration,
    ) -> bool {
        self.0.retain(|_, sent| now.saturating_sub(*sent) < HELD);
        let key = (account, text.to_owned());
        let new = !self.0.contains_key(&key);
        if new {
            self.0.insert(key, now);
        }
        new
    }
}

/// The groups that have no account left to finish, among those of `done`.
pub(crate) fn finished_groups(data: &VaultData, done: &[AccountId]) -> Vec<String> {
    let mut groups: Vec<String> = data
        .accounts
        .iter()
        .filter(|r| done.contains(&r.account.id))
        .flat_map(|r| r.account.groups().map(str::to_owned))
        .collect();
    groups.sort();
    groups.dedup();
    let all_done = |group: &str| {
        let mut members = data.accounts.iter().filter(|r| r.account.is_in(group));
        members.all(|r| r.account.state.kind == StateKind::Done)
    };
    groups.retain(|group| {
        // One that takes replacements from elsewhere is finished with those.
        let config = data.grouping.config(group);
        let source = config.filter(|c| c.rotation.enabled);
        let source = source.and_then(|c| c.rotation.source_group.as_deref());
        all_done(group) && source.is_none_or(all_done)
    });
    groups
}

impl Engine {
    pub(crate) fn tell_finished_groups(&self, done: &[AccountId]) {
        let groups = self.store.read(|data| finished_groups(data, done));
        for group in groups.unwrap_or_default() {
            // Nobody may be listening.
            let _ = self
                .history_state
                .happened
                .send(Happened::GroupFinished(group));
        }
    }

    /// The account it is about and the words, when the user asked for it.
    pub(crate) fn words_for(
        &self,
        happened: &Happened,
        how: &NotificationSettings,
    ) -> Option<(Option<AccountId>, String)> {
        let (account, kind) = match happened {
            Happened::GroupFinished(group) => {
                let text = format!("Every account of group {group} is finished.");
                return how.on_group_finished.then_some((None, text));
            }
            Happened::Noted(account, kind) => (*account, *kind),
        };
        let (wanted, text) = match kind {
            HistoryKind::LaunchFailed { why, .. } => (
                how.on_launch_failed,
                format!("A launch failed: {}.", why.words()),
            ),
            HistoryKind::WatcherClosed { rule } => {
                // These two are already said as a disconnect.
                let said = how.on_disconnect
                    && matches!(rule, ClosedFor::BanMessage | ClosedFor::ErrorMessage);
                (
                    how.on_watcher_closed && !said,
                    format!("The watcher closed the client: {}.", rule.words()),
                )
            }
            HistoryKind::RejoinGaveUp { attempts } => (
                how.on_rejoin_gave_up,
                format!("Rejoining gave up after {attempts} attempts."),
            ),
            HistoryKind::Rotated { to } => (
                how.on_rotation,
                format!("Handed over to {}.", self.public_name(to)),
            ),
            HistoryKind::GoalMet => (how.on_goal_met, "The goal was met.".to_owned()),
            _ => return None,
        };
        wanted.then_some((account, text))
    }
}
