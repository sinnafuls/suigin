//! When Roblox's local files are cleaned: before a launch, after the last
//! client closed, once the setting is on, and when the user asks. Never while a
//! client is open; what could not be done then stays due.

use std::sync::Arc;
use std::time::Duration;

use ram_core::privacy::{CleanOutcome, CleanPending, PrivacySettings, PrivacyStatus, RobloxOpen};
use ram_core::{Event, LaunchError, Severity};

use super::{Clients, blocking, lock};
use crate::{Engine, EngineError};

/// Between two tries by itself after one that failed.
const RETRY: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct State {
    /// The setting was on at the last scan.
    on: bool,
    /// A client was open at the last scan.
    had_client: bool,
    due: bool,
    /// Steady time before which a failed cleanup is not tried again.
    not_before: Duration,
    /// What the user was told about, so that it is said once.
    told: Option<CleanPending>,
    status: PrivacyStatus,
}

impl Engine {
    pub fn privacy_status(&self) -> PrivacyStatus {
        let clients = self.clients.as_ref();
        clients.map_or_else(PrivacyStatus::default, |c| lock(&c.privacy).status)
    }

    /// Cleans at once, if nothing of Roblox runs.
    pub async fn clean_now(&self) -> Result<CleanOutcome, EngineError> {
        let clients = self.clients()?;
        let how = self.settings()?.privacy;
        if !how.on() {
            return Err(LaunchError::Unsupported("the privacy cleanup is off").into());
        }
        self.clean(clients, how).await
    }

    /// Whatever comes of it, the launch goes on.
    pub(super) async fn clean_before_launch(&self, clients: &Clients) {
        let Ok(settings) = self.settings() else {
            return;
        };
        if !settings.privacy.on() {
            return;
        }
        lock(&clients.privacy).due = true;
        match self.clean(clients, settings.privacy).await {
            Ok(outcome) => self.tell(clients, outcome),
            Err(error) => tracing::warn!(%error, "Roblox's files were not cleaned"),
        }
    }

    /// After a scan.
    pub(super) async fn tend_privacy(
        &self,
        clients: &Clients,
        any_client: bool,
    ) -> Result<(), EngineError> {
        let how = self.settings()?.privacy;
        {
            let mut state = lock(&clients.privacy);
            if !how.on() {
                *state = State {
                    had_client: any_client,
                    ..State::default()
                };
                return Ok(());
            }
            state.due |= !state.on || state.had_client && !any_client;
            state.on = true;
            state.had_client = any_client;
            if !state.due {
                return Ok(());
            }
            if any_client {
                state.status.pending = Some(CleanPending::ClientOpen);
                return Ok(());
            }
            if self.clock.steady() < state.not_before {
                return Ok(());
            }
        }
        let outcome = self.clean(clients, how).await?;
        self.tell(clients, outcome);
        Ok(())
    }

    async fn clean(
        &self,
        clients: &Clients,
        how: PrivacySettings,
    ) -> Result<CleanOutcome, EngineError> {
        let launcher = Arc::clone(&clients.launcher);
        let processes = Arc::clone(&clients.processes);
        let hosts = lock(&clients.watch).in_tray();
        let outcome = blocking(move || {
            // Unknown counts as a client: then nothing is touched.
            let look = || {
                let open = processes.roblox_open().unwrap_or(RobloxOpen::Client);
                if open != RobloxOpen::Tray || hosts.is_empty() {
                    return open;
                }
                let hosting = processes
                    .list()
                    .map_or(true, |all| all.iter().any(|p| hosts.contains(&p.key)));
                if hosting { RobloxOpen::Client } else { open }
            };
            launcher.clean_traces(how.resets_install_ids(), &|| {
                let open = look();
                if open != RobloxOpen::Tray || !how.closes_tray() {
                    return open;
                }
                if let Err(error) = processes.close_tray() {
                    tracing::warn!(%error, "Roblox's tray process stayed open");
                }
                look()
            })
        })
        .await?;
        let mut state = lock(&clients.privacy);
        match outcome {
            CleanOutcome::Done(report) if report.complete() => {
                state.due = false;
                state.told = None;
                state.not_before = Duration::ZERO;
                state.status = PrivacyStatus {
                    last: Some((self.clock.now().local, report)),
                    pending: None,
                };
            }
            CleanOutcome::Done(_) => {
                state.due = true;
                state.not_before = self.clock.steady() + RETRY;
                state.status.pending = Some(CleanPending::Failed);
            }
            CleanOutcome::ClientOpen => state.status.pending = Some(CleanPending::ClientOpen),
            CleanOutcome::TrayOpen => {
                state.due = true;
                state.status.pending = Some(CleanPending::TrayOpen);
            }
            CleanOutcome::Busy => {}
        }
        Ok(outcome)
    }

    /// Says what the user can do something about, once.
    fn tell(&self, clients: &Clients, outcome: CleanOutcome) {
        let (about, message, next_step) = match outcome {
            CleanOutcome::TrayOpen => (
                CleanPending::TrayOpen,
                "Roblox's local files are not cleaned yet: its tray process is running.",
                "Right-click the Roblox icon near the clock and quit it. Suigin cleans then.",
            ),
            CleanOutcome::Done(report) if !report.complete() => (
                CleanPending::Failed,
                "Roblox's local files could not be cleaned.",
                "Close Roblox, then use Clean now in Settings, Privacy.",
            ),
            _ => return,
        };
        if lock(&clients.privacy).told.replace(about) == Some(about) {
            return;
        }
        self.emit(Event::Notice {
            severity: Severity::Warning,
            message: message.to_owned(),
            next_step: Some(next_step.to_owned()),
        });
    }
}
