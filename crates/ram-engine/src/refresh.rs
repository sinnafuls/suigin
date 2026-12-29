//! Renewing old sign-ins by itself.
//!
//! The only known way is to sign out every other session, so it needs both the
//! setting and the accepted notice. Roblox may answer and the answer may never
//! arrive, so the attempt is on disk before anything is sent: whatever happens,
//! an account is tried once and then left alone for [`DUE_AFTER`].

use std::sync::{Arc, Weak};
use std::time::Duration;

use ram_core::settings::General;
use ram_core::{AccountId, ApiError, Event, Explain, Proof, Severity, StateKind};
use time::UtcOffset;

use crate::health::Verdict;
use crate::{Engine, EngineError, store};

/// An account neither used nor renewed for this long is due.
pub(crate) const DUE_AFTER: time::Duration = time::Duration::days(20);
/// How often the accounts are looked over.
pub(crate) const LOOK_EVERY: Duration = Duration::from_secs(5 * 60);
/// The least time between two accounts.
pub(crate) const APART: Duration = Duration::from_secs(5);

/// Both the switch and the accepted notice are needed.
fn wanted(settings: &General) -> bool {
    settings.auto_refresh_cookies && settings.auto_refresh_risk_accepted
}

/// Whether the round goes on to the next account.
#[derive(PartialEq, Eq)]
enum Round {
    GoOn,
    Stop,
}

impl Engine {
    /// The accounts to renew now. Empty while locked or switched off.
    fn due(&self) -> Vec<AccountId> {
        let now = self.clock.wall();
        let ids = self.store.read(|data| {
            if !wanted(&data.settings.general) {
                return Vec::new();
            }
            let due = data.accounts.iter().filter(|record| {
                let account = &record.account;
                let last = account.last_used.max(account.last_refresh_attempt);
                record.cookie.is_some()
                    && !account.skip_auto_refresh
                    && !account.protected
                    && account.state.kind == StateKind::Ok
                    && last.is_none_or(|at| now - at > DUE_AFTER)
            });
            due.map(|record| record.account.id).collect()
        });
        ids.unwrap_or_default()
            .into_iter()
            .filter(|&id| !self.in_use(id))
            .collect()
    }

    /// Writes the attempt, then signs the other sessions out.
    async fn refresh_one(self: &Arc<Self>, id: AccountId) -> Round {
        // No launch or sign-in reads or replaces the cookie meanwhile.
        let _signing = self.signing.lock().await;
        // Things may have changed during the wait.
        if !self.due().contains(&id) {
            return Round::GoOn;
        }
        let now = self.clock.wall().to_offset(UtcOffset::UTC);
        let noted = self
            .change(|data| {
                if let Some(record) = store::find_mut(data, id) {
                    record.account.last_refresh_attempt = Some(now);
                }
            })
            .await;
        if let Err(error) = noted {
            // Not on disk, so nothing is sent: a restart would send it again.
            self.warn(Severity::Error, &error);
            return Round::Stop;
        }
        let Ok(who) = self.store.credential(id) else {
            return Round::GoOn;
        };
        match self.api.sign_out_others(&who).await {
            Ok(cookie) => {
                let saved = self
                    .change(|data| {
                        if let Some(record) = store::find_mut(data, id) {
                            record.cookie = Some(cookie.clone());
                        }
                    })
                    .await;
                if let Err(error) = saved {
                    let why = error.explain();
                    self.emit(Event::Notice {
                        severity: Severity::Error,
                        message: format!(
                            "A renewed sign-in could not be saved. {} Do not close the app.",
                            why.message
                        ),
                        next_step: Some(why.next_step),
                    });
                    // The saver that keeps rotated cookies tries once more.
                    self.store.rotated.notify_one();
                    return Round::Stop;
                }
                self.judge_and_save(id, Some(&cookie), Verdict::Proof(Proof::SignIn))
                    .await;
                Round::GoOn
            }
            Err(error @ (ApiError::RateLimited { .. } | ApiError::ChallengeRequired { .. })) => {
                tracing::warn!(account = %id, %error, "renewing sign-ins stopped");
                self.note_error(&who, &error).await;
                Round::Stop
            }
            Err(error) => {
                // The old cookie is kept, and asked about once.
                tracing::warn!(account = %id, %error, "a sign-in was not renewed");
                self.check_after_refresh(id).await
            }
        }
    }

    async fn check_after_refresh(&self, id: AccountId) -> Round {
        let answer = self.check_one(id).await;
        if let Err(error) = self.store.save().await {
            self.warn(Severity::Error, &error);
        }
        self.emit(Event::DataChanged);
        match answer {
            Ok(health) => {
                self.emit(Event::Health {
                    account: id,
                    health,
                });
                Round::GoOn
            }
            Err(EngineError::Api(
                ApiError::RateLimited { .. } | ApiError::ChallengeRequired { .. },
            )) => Round::Stop,
            Err(_) => Round::GoOn,
        }
    }
}

/// Looks every few minutes until the engine is dropped.
pub(crate) async fn keep_fresh(engine: Weak<Engine>) {
    loop {
        tokio::time::sleep(LOOK_EVERY).await;
        let Some(due) = engine.upgrade().map(|engine| engine.due()) else {
            return;
        };
        for (at, id) in due.into_iter().enumerate() {
            if at > 0 {
                // The engine is not held while waiting.
                tokio::time::sleep(APART).await;
            }
            let Some(engine) = engine.upgrade() else {
                return;
            };
            if engine.refresh_one(id).await == Round::Stop {
                break;
            }
        }
    }
}
