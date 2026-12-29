//! Keeps the windows of a group fitted to the screen while its setting is on.

use std::collections::HashMap;
use std::sync::Arc;

use ram_core::instance::{ProcessKey, WindowRect};
use ram_core::traits::VaultData;
use ram_core::{Account, AccountId};
use ram_watch::layout;

use super::{Clients, blocking, lock};
use crate::{Engine, EngineError};

/// A window is moved when its place changes, and not when the user moves it.
pub(super) type Fitted = HashMap<ProcessKey, WindowRect>;

/// The group whose fitting applies to the account now.
fn fitted_by<'a>(data: &'a VaultData, account: &'a Account) -> Option<&'a str> {
    let fits = |g: &&str| data.grouping.config(g).is_some_and(|c| c.fit.is_some());
    account.rule_groups().find(fits)
}

impl Engine {
    /// Puts fitted windows back that the user has moved, at the next scan.
    pub fn fit_again(&self) {
        if let Some(clients) = &self.clients {
            lock(&clients.fitted).clear();
        }
    }

    pub(super) async fn fit_windows(
        &self,
        clients: &Clients,
        settled: &[(ProcessKey, AccountId)],
    ) -> Result<(), EngineError> {
        let running: HashMap<AccountId, ProcessKey> =
            settled.iter().map(|&(key, id)| (id, key)).collect();
        // Asked first: neither is looked at while the data is held.
        let expected: Vec<(AccountId, bool)> = {
            let accounts = self.accounts()?;
            let watch = lock(&clients.watch);
            let kept = accounts.iter().filter_map(|a| {
                let open = watch.has_client(a.id);
                let kept = open || watch.keeps_place(a.id) || clients.queue.knows(a.id);
                kept.then_some((a.id, open))
            });
            kept.collect()
        };
        // One that is queued or waits to rejoin keeps its place, so that the
        // others are not moved twice.
        let groups = self.store.read(|data| {
            let fitting = data.grouping.configs.iter().filter_map(|config| {
                let how = config.fit?;
                let members = data.accounts.iter().filter(|r| {
                    let open = expected.iter().find(|(id, _)| *id == r.account.id);
                    open.is_some_and(|(_, open)| match open {
                        true => fitted_by(data, &r.account) == Some(config.group.as_str()),
                        false => r.account.is_in(&config.group),
                    })
                });
                Some((how, members.map(|r| r.account.id).collect::<Vec<_>>()))
            });
            fitting.collect::<Vec<_>>()
        })?;
        if groups.iter().all(|(_, members)| members.is_empty()) {
            lock(&clients.fitted).clear();
            return Ok(());
        }
        let gap = self.settings()?.system.gap;
        let before = lock(&clients.fitted).clone();
        let processes = Arc::clone(&clients.processes);
        let after = blocking(move || {
            let monitors = processes.monitors()?;
            let mut after = Fitted::new();
            for (how, members) in groups {
                let tiles = layout::fit(&monitors, members.len(), how, gap);
                for (account, tile) in members.into_iter().zip(tiles) {
                    let Some(&process) = running.get(&account) else {
                        continue;
                    };
                    let last = before.get(&process).copied();
                    if last == Some(tile) {
                        after.insert(process, tile);
                        continue;
                    }
                    // A minimised window is off every monitor and stays so.
                    let shown = processes
                        .window_rect(process)
                        .is_ok_and(|rect| layout::on_screen(rect, &monitors));
                    let moved = shown.then(|| processes.move_window(process, tile));
                    match moved {
                        Some(Ok(())) => {
                            after.insert(process, tile);
                        }
                        Some(Err(error)) => {
                            tracing::warn!(%error, "a window was not fitted to the screen");
                        }
                        None => {}
                    }
                }
            }
            Ok::<_, EngineError>(after)
        });
        *lock(&clients.fitted) = after.await??;
        Ok(())
    }
}
