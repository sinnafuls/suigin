//! Saved sessions of version 1.1.0 and older, which are groups now.

use std::collections::BTreeSet;

use ram_core::groups::{JoinMode, MAX_NAME_CHARS, all_names};
use ram_core::instance::WindowRect;
use ram_core::traits::VaultData;
use ram_core::{AccountId, JoinTarget};
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
pub(super) struct Session {
    name: String,
    entries: Vec<Entry>,
    hotkey: Option<String>,
    #[serde(default)]
    pool: Option<Uuid>,
    #[serde(default)]
    mode: JoinMode,
    #[serde(default)]
    rotation: Rotation,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Rotation {
    enabled: bool,
    source_group: Option<String>,
}

#[derive(Deserialize)]
struct Entry {
    account: AccountId,
    target: JoinTarget,
    window: Option<WindowRect>,
    #[serde(default)]
    server: Option<Uuid>,
}

/// Adds each session's accounts to a group of its name. A group of that name
/// that holds nobody else is used, and what it already says is kept.
pub(super) fn into_groups(sessions: Vec<Session>, data: &mut VaultData) {
    for session in sessions {
        let known: BTreeSet<AccountId> = {
            let all = data.accounts.iter().map(|r| r.account.id);
            let of_session = |id: &AccountId| session.entries.iter().any(|e| e.account == *id);
            all.filter(of_session).collect()
        };
        let group = group_for(&session.name, &known, data);
        for record in &mut data.accounts {
            if known.contains(&record.account.id) {
                record.account.join(&group);
            }
        }
        let members = data.accounts.iter().map(|r| &r.account);
        let listed: BTreeSet<_> = members
            .filter(|a| known.contains(&a.id))
            .map(|a| a.group.clone())
            .collect();
        let listed = listed.first().filter(|_| listed.len() == 1).cloned();
        let config = data.grouping.config_mut(&group);
        if config.pool.is_none() && config.mode == JoinMode::None {
            config.pool = session.pool;
            config.mode = session.mode;
        }
        config.hotkey = config.hotkey.take().or(session.hotkey);
        if !config.rotation.enabled && session.rotation.enabled {
            // Without a source, replacements came from the group a finished
            // account was listed under. Several of those cannot be said in one
            // group, and another source was not asked for, so it stays off.
            let source = session.rotation.source_group.or(listed);
            config.rotation.enabled = source.is_some();
            config.rotation.source_group = source.filter(|name| *name != group);
        }
        for entry in session.entries {
            if !known.contains(&entry.account) {
                continue;
            }
            let id = entry.account;
            config.places.entry(id).or_insert(entry.target);
            if let Some(server) = entry.server {
                config.assigned.entry(id).or_insert(server);
            }
            if let Some(rect) = entry.window {
                config.windows.entry(id).or_insert(rect);
            }
        }
    }
}

/// Launching the group must not start accounts the session did not have, so a
/// group with others in it is left alone and a new name is made.
fn group_for(name: &str, known: &BTreeSet<AccountId>, data: &VaultData) -> String {
    let name = match name.trim() {
        "" => "Session",
        name => name,
    };
    let names = all_names(data.accounts.iter().map(|r| &r.account), &data.grouping);
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    // Room for a number.
    let short: String = name.chars().take(MAX_NAME_CHARS - 5).collect();
    let mut number = 1;
    let mut wanted: String = name.chars().take(MAX_NAME_CHARS).collect();
    loop {
        let Some(taken) = names.iter().find(|have| same(have, &wanted)) else {
            return wanted;
        };
        let mut members = data.accounts.iter().filter(|r| r.account.is_in(taken));
        if members.all(|r| known.contains(&r.account.id)) {
            return (*taken).to_owned();
        }
        number += 1;
        wanted = format!("{short} {number}");
    }
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
