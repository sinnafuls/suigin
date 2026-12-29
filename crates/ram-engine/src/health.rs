//! Session checks and account states.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use ram_core::history::HistoryKind;
use ram_core::roblox::NewLogin;
use ram_core::schedule::stops_schedule;
use ram_core::{
    AccountId, AccountState, ApiError, Credential, Event, Explain, Proof, SecretString,
    SessionCheck, SessionHealth, Severity, StateKind,
};
use ram_launch::queue::LONGEST_WAIT;
use time::UtcOffset;
use tokio::task::JoinSet;

use crate::{Engine, EngineError, belongs_to, set_user, store};

/// Checks running at the same time.
const AT_ONCE: usize = 3;
/// The wait after a rate limit that did not say how long.
const DEFAULT_PAUSE: Duration = Duration::from_secs(60);
/// Rate limits in a row, with no answer between them, that end a run.
const MOST_PAUSES: u32 = 5;

/// What an answer means for the state.
pub(crate) enum Verdict {
    Fault(StateKind, String),
    Proof(Proof),
    /// Nothing about the account.
    Unknown,
}

/// The checks in flight. Each finishes even if nobody waits any more: its reply
/// may carry a new cookie.
struct InFlight(JoinSet<(AccountId, Result<SessionHealth, EngineError>)>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.detach_all();
    }
}

impl Engine {
    /// Records, in memory only, what was learned about an account with the
    /// cookie `used`. Nothing when the account has another sign-in by now.
    /// `checked` is set for a session check. `true` when something changed.
    pub(crate) fn judge(
        &self,
        id: AccountId,
        used: Option<&SecretString>,
        verdict: Verdict,
        checked: Option<String>,
    ) -> Result<bool, EngineError> {
        let now = self.clock.wall().to_offset(UtcOffset::UTC);
        let changed = self.store.stage(|data| {
            let record = store::find_mut(data, id)?;
            let has = record.cookie.as_ref().map(|c| c.expose());
            if has != used.map(|c| c.expose()) {
                return None;
            }
            let account = &mut record.account;
            if matches!(verdict, Verdict::Proof(_)) {
                account.moderation = None;
            }
            let state = match &verdict {
                Verdict::Fault(kind, reason) => account.state.fault(*kind, reason, now),
                Verdict::Proof(proof) => account.state.proved(*proof),
                Verdict::Unknown => None,
            };
            if state.is_none() && checked.is_none() {
                return None;
            }
            if let Some(reason) = checked {
                account.last_check = Some(SessionCheck { at: now, reason });
            }
            if let Some(state) = &state {
                account.state = state.clone();
            }
            Some(state)
        })?;
        let Some(state) = changed else {
            return Ok(false);
        };
        if let Some(state) = state {
            if state.kind == StateKind::NeedsSecurityCheck {
                self.note(id, HistoryKind::SecurityCheck);
            }
            self.emit(Event::AccountState { account: id, state });
        }
        Ok(true)
    }

    /// [`Self::judge`], saved at once. A failed save is reported, not returned:
    /// the caller's own answer matters more, and the next save retries.
    pub(crate) async fn judge_and_save(
        &self,
        id: AccountId,
        used: Option<&SecretString>,
        verdict: Verdict,
    ) {
        if !matches!(self.judge(id, used, verdict, None), Ok(true)) {
            return;
        }
        if let Err(error) = self.store.save().await {
            self.warn(Severity::Error, &error);
        }
        self.emit(Event::DataChanged);
    }

    /// Notes what an error from a call made as `who` says about the account.
    pub(crate) async fn note_error(&self, who: &Credential, error: &ApiError) {
        if let Some((kind, reason)) = AccountState::told_by(error) {
            let fault = Verdict::Fault(kind, reason.to_owned());
            self.judge_and_save(who.account, Some(&who.cookie), fault)
                .await;
        }
    }

    /// Marks accounts as finished, or takes the mark away. An account that is
    /// signed out, restricted, asked for a security check or failed to launch
    /// keeps the state that says why.
    pub async fn set_done(
        self: &Arc<Self>,
        ids: &[AccountId],
        done: bool,
    ) -> Result<(), EngineError> {
        self.mark_done(ids, done, "marked_done").await
    }

    /// [`Self::set_done`], with the reason the completion webhook is told.
    pub(crate) async fn mark_done(
        self: &Arc<Self>,
        ids: &[AccountId],
        done: bool,
        reason: &'static str,
    ) -> Result<(), EngineError> {
        let now = self.clock.wall().to_offset(UtcOffset::UTC);
        // Before the data is held: rotation fills the place of a client.
        let playing: Vec<AccountId> = ids.iter().copied().filter(|&id| self.in_use(id)).collect();
        let changed = self
            .change(|data| {
                let mut changed = Vec::new();
                for &id in ids {
                    let Some(record) = store::find_mut(data, id) else {
                        continue;
                    };
                    let state = &record.account.state;
                    let is_done = state.kind == StateKind::Done;
                    if done == is_done || done && stops_schedule(state.kind).is_some() {
                        continue;
                    }
                    record.account.state = if done {
                        AccountState {
                            kind: StateKind::Done,
                            reason: "Marked as done.".to_owned(),
                            since: Some(now),
                        }
                    } else {
                        AccountState::default()
                    };
                    changed.push((id, record.account.state.clone()));
                    // In the same change, so that nothing removes it first.
                    self.note_done(data, id, done, playing.contains(&id));
                }
                changed
            })
            .await?;
        let mut newly_done = Vec::new();
        for (account, state) in changed {
            if state.kind == StateKind::Done {
                newly_done.push(account);
                let kind = if reason == "goal_met" {
                    HistoryKind::GoalMet
                } else {
                    HistoryKind::Done
                };
                self.note(account, kind);
                self.report("account_done", account, reason);
            }
            self.emit(Event::AccountState { account, state });
        }
        self.tell_finished_groups(&newly_done);
        Ok(())
    }

    /// Stops the session checks that are running: no further account is asked
    /// about. Requests already sent are still answered.
    pub fn cancel_checks(&self) {
        self.stop_checks.send_modify(|run| *run += 1);
    }

    /// Checks accounts, a few at a time. A failure affects only its own
    /// account. A rate limit pauses the run, which then goes on.
    pub async fn check_health(self: &Arc<Self>, ids: &[AccountId]) -> Result<(), EngineError> {
        self.store.read(|_| ())?;
        let mut cancel = self.stop_checks.subscribe();
        let total = ids.len();
        let mut waiting: VecDeque<AccountId> = ids.iter().copied().collect();
        let mut running = InFlight(JoinSet::new());
        let (mut done, mut pauses) = (0, 0);
        let mut pause = None;
        let mut failed = None;
        loop {
            // A closed channel means the engine is going.
            let stopped = cancel.has_changed().unwrap_or(true) || failed.is_some();
            while !stopped
                && pause.is_none()
                && running.0.len() < AT_ONCE
                && let Some(id) = waiting.pop_front()
            {
                let engine = Arc::clone(self);
                running
                    .0
                    .spawn(async move { (id, engine.check_one(id).await) });
            }
            let Some(joined) = running.0.join_next().await else {
                // One save for many answers: each save rotates a backup.
                self.store.save().await?;
                self.emit(Event::DataChanged);
                match pause.take() {
                    Some(wait) if !stopped && !waiting.is_empty() => {
                        tokio::select! {
                            () = tokio::time::sleep(wait) => continue,
                            _ = cancel.changed() => break,
                        }
                    }
                    _ => break,
                }
            };
            let Ok((id, answer)) = joined else {
                failed = Some(EngineError::TaskFailed);
                continue;
            };
            let health = match answer {
                Ok(health) => health,
                Err(EngineError::Api(ApiError::RateLimited { retry_after })) => {
                    waiting.push_front(id);
                    if pause.is_none() {
                        pauses += 1;
                        if pauses > MOST_PAUSES {
                            failed = Some(ApiError::RateLimited { retry_after }.into());
                        }
                        let asked = retry_after.unwrap_or(DEFAULT_PAUSE);
                        pause = Some(asked.min(LONGEST_WAIT));
                    }
                    continue;
                }
                Err(error @ (EngineError::Locked | EngineError::Vault(_))) => {
                    failed = Some(error);
                    continue;
                }
                Err(error) => {
                    tracing::warn!(account = %id, %error, "session check failed");
                    SessionHealth::Unknown
                }
            };
            // Of many, only the problems: they would push out everything else.
            if total == 1 || health != SessionHealth::Healthy {
                self.note(id, HistoryKind::SignInCheck { health });
            }
            pauses = 0;
            done += 1;
            self.emit(Event::Health {
                account: id,
                health,
            });
            self.emit(Event::CheckProgress { done, total });
        }
        failed.map_or(Ok(()), Err)
    }

    /// Asks Roblox about one account and records the answer. The caller saves.
    pub(crate) async fn check_one(&self, id: AccountId) -> Result<SessionHealth, EngineError> {
        let who = match self.store.credential(id) {
            Ok(who) => who,
            Err(EngineError::Api(ApiError::SessionExpired)) => {
                let reason = "No sign-in is saved for this account.".to_owned();
                let fault = Verdict::Fault(StateKind::Expired, reason.clone());
                self.judge(id, None, fault, Some(reason))?;
                return Ok(SessionHealth::Expired);
            }
            Err(error) => return Err(error),
        };
        let answer = self.validate_session(id, &who.cookie).await?;
        let NewLogin { user, cookie } = match answer {
            Ok(login) => login,
            // Says nothing, and the account is asked about again.
            Err(error @ ApiError::RateLimited { .. }) => return Err(error.into()),
            Err(error) => {
                let (verdict, reason) = match AccountState::told_by(&error) {
                    Some((kind, reason)) => {
                        (Verdict::Fault(kind, reason.to_owned()), reason.to_owned())
                    }
                    None => (Verdict::Unknown, error.explain().message),
                };
                self.judge(id, Some(&who.cookie), verdict, Some(reason))?;
                match error {
                    ApiError::Moderated => {
                        self.note_moderation(&who, StateKind::Moderated).await?;
                    }
                    ApiError::SessionExpired => {
                        self.note_moderation(&who, StateKind::Expired).await?;
                    }
                    _ => {}
                }
                return match error {
                    ApiError::SessionExpired => Ok(SessionHealth::Expired),
                    ApiError::Moderated => Ok(SessionHealth::Moderated),
                    error => Err(error.into()),
                };
            }
        };
        let account = self
            .store
            .read(|data| store::find(data, id).map(|r| r.account.clone()))?
            .ok_or(EngineError::NoSuchAccount)?;
        if !belongs_to(&account, &user) {
            let reason = EngineError::WrongUser.explain().message;
            self.judge(id, Some(&who.cookie), Verdict::Unknown, Some(reason))?;
            return Err(EngineError::WrongUser);
        }
        if cookie.expose() != who.cookie.expose() {
            self.change(|data| {
                // A sign-in that finished during the check is newer: keep it.
                if let Some(record) = store::find_mut(data, id)
                    && record
                        .cookie
                        .as_ref()
                        .is_some_and(|now| now.expose() == who.cookie.expose())
                {
                    record.cookie = Some(cookie.clone());
                }
            })
            .await?;
        }
        let mut updated = account.clone();
        set_user(&mut updated, user.clone());
        if updated != account {
            self.edit_account(id, |current| set_user(current, user))
                .await?;
        }
        let stale_after = self.settings()?.general.stale_days;
        let old = stale_after.is_some_and(|days| {
            let limit = time::Duration::days(days.into());
            account
                .last_refresh_attempt
                .is_some_and(|at| self.clock.wall() - at > limit)
        });
        let (health, reason) = if old {
            (SessionHealth::Stale, "The sign-in works, but it is old.")
        } else {
            (SessionHealth::Healthy, "The sign-in works.")
        };
        let proof = Verdict::Proof(Proof::Check);
        self.judge(id, Some(&cookie), proof, Some(reason.to_owned()))?;
        Ok(health)
    }
}
