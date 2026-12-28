//! Answers a challenge met while asking for a launch ticket, as far as the
//! settings allow. With solving off nothing here runs. Whatever cannot be
//! answered stays a security check, which marks the account, stops its
//! schedule and asks the user.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ram_captcha::{Kind, PowChallenge, SolverStatus, TimeLock};
use ram_core::challenge::{Challenge, ChallengePass, ContinueResult, TicketReply};
use ram_core::settings::CaptchaSettings;
use ram_core::{AccountId, ApiError, Event, SecretString, Severity};

use crate::{Engine, EngineError};

/// Whatever the settings file says, no launch answers more than this.
const MOST_CALLS: u32 = 5;

/// The secrets of the Captcha settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptchaSecret {
    /// The address of the third-party solver.
    SolverAddress,
    SolverToken,
    /// Where status reports are posted.
    ReportAddress,
}

/// What answering one proof-of-work challenge came to.
enum Worked {
    /// Send this with the ticket request.
    Passed(ChallengePass),
    /// Roblox asks for one more thing first.
    Next(Challenge),
    No,
}

/// Stops the arithmetic when the launch is cancelled.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Engine {
    /// The ticket of a launch.
    pub(crate) async fn launch_ticket(&self, id: AccountId) -> Result<SecretString, EngineError> {
        let how = self.settings()?.captcha;
        if !how.on() {
            let who = self.store.credential(id)?;
            return Ok(self.api.auth_ticket(&who).await?);
        }
        let ticket = self.answering(id, &how).await;
        match &ticket {
            Err(EngineError::Api(ApiError::SessionExpired)) => self.report_status(id, "dead", None),
            Err(EngineError::Api(ApiError::Moderated)) => self.report_status(id, "banned", None),
            _ => {}
        }
        ticket
    }

    async fn answering(
        &self,
        id: AccountId,
        how: &CaptchaSettings,
    ) -> Result<SecretString, EngineError> {
        let mut pass = None;
        let mut next = None;
        // Counted per launch.
        let mut used = 0;
        let challenge = loop {
            let challenge = match next.take() {
                Some(challenge) => challenge,
                None => {
                    let who = self.store.credential(id)?;
                    match self.api.ticket_or_challenge(&who, pass.as_ref()).await? {
                        TicketReply::Challenge(challenge) => challenge,
                        TicketReply::Ticket(ticket) => {
                            if used > 0 {
                                self.report_status(id, "solved", None);
                                self.emit(Event::Notice {
                                    severity: Severity::Info,
                                    message: format!(
                                        "A security check of {} was answered.",
                                        self.public_name(id)
                                    ),
                                    next_step: None,
                                });
                            }
                            return Ok(ticket);
                        }
                    }
                }
            };
            self.report_status(id, "captcha", Some(&challenge.kind));
            if used >= how.max_calls.min(MOST_CALLS) {
                break challenge;
            }
            used += 1;
            match ram_captcha::classify(&challenge) {
                Kind::ProofOfWork if how.solve_pow => {
                    match self.proof_of_work(id, &challenge).await {
                        Ok(Worked::Passed(passed)) => pass = Some(passed),
                        Ok(Worked::Next(more)) => next = Some(more),
                        Ok(Worked::No) => break challenge,
                        // Worse news than the check itself.
                        Err(EngineError::Api(
                            error @ (ApiError::SessionExpired | ApiError::Moderated),
                        )) => return Err(error.into()),
                        Err(EngineError::Api(error)) => {
                            tracing::warn!(account = %id, %error, "the puzzle was not passed");
                            break challenge;
                        }
                        Err(error) => return Err(error),
                    }
                }
                Kind::Captcha if how.solve_captcha && how.third_party_on() => {
                    if !self.ask_solver(id).await? {
                        break challenge;
                    }
                    pass = None;
                }
                Kind::ProofOfWork | Kind::Captcha | Kind::Unsupported => break challenge,
            }
        };
        let kind = Some(challenge.kind).filter(|kind| !kind.is_empty());
        Err(ApiError::ChallengeRequired { kind }.into())
    }

    async fn proof_of_work(
        &self,
        id: AccountId,
        challenge: &Challenge,
    ) -> Result<Worked, EngineError> {
        let Some(parsed) = PowChallenge::parse(challenge) else {
            return Ok(Worked::No);
        };
        let who = self.store.credential(id)?;
        let puzzle = self.api.pow_puzzle(&who, &parsed.session).await?;
        let Ok(lock) = TimeLock::parse(&puzzle) else {
            return Ok(Worked::No);
        };
        let stop = StopOnDrop(Arc::default());
        let stopped = Arc::clone(&stop.0);
        let solved = tokio::task::spawn_blocking(move || {
            lock.solve(|_, _| !stopped.load(Ordering::Relaxed))
        })
        .await;
        let Ok(Ok(solution)) = solved else {
            return Ok(Worked::No);
        };
        let who = self.store.credential(id)?;
        let Some(token) = self
            .api
            .pow_answer(&who, &parsed.session, &solution)
            .await?
        else {
            return Ok(Worked::No);
        };
        let continue_id = parsed.continue_id.clone();
        let (metadata, pass) = parsed.redeemed(&token);
        let who = self.store.credential(id)?;
        let done = self
            .api
            .continue_challenge(&who, &continue_id, "proofofwork", &metadata)
            .await?;
        Ok(match done {
            ContinueResult::Done => Worked::Passed(pass),
            ContinueResult::Next(more) => Worked::Next(more),
        })
    }

    /// Whether the third-party solver says the account is free to go on. It is
    /// sent the account's cookie.
    async fn ask_solver(&self, id: AccountId) -> Result<bool, EngineError> {
        let (url, token, username) = self.store.read(|data| {
            (
                data.secrets.third_party_solver_url.clone(),
                data.secrets.third_party_solver_token.clone(),
                crate::store::find(data, id).map(|r| r.account.username.clone()),
            )
        })?;
        let (Some(notifier), Some(url), Some(username)) =
            (self.scheduled.notifier.get(), url, username)
        else {
            return Ok(false);
        };
        let who = self.store.credential(id)?;
        let body = SecretString::new(
            serde_json::json!({
                "username": username,
                "cookie": who.cookie.expose(),
                "pow_only": false,
                "captcha_only": true,
            })
            .to_string(),
        );
        let reply = notifier.solve(&url, token.as_ref(), &body).await;
        let status = reply.as_deref().map(ram_captcha::solver_status);
        let why = match status {
            Some(SolverStatus::Solved | SolverStatus::NoCaptcha) => return Ok(true),
            Some(SolverStatus::LimitReached) => "it has reached its limit",
            Some(SolverStatus::Failed) => "it did not solve the captcha",
            None => "it could not be reached",
        };
        self.emit(Event::Notice {
            severity: Severity::Warning,
            message: format!("The captcha solver was asked, but {why}."),
            next_step: Some("Check the solver in Settings, Captcha.".to_owned()),
        });
        Ok(false)
    }

    /// Posts a status without a cookie, if an address is saved. Nothing waits
    /// for it.
    fn report_status(&self, id: AccountId, status: &'static str, captcha: Option<&str>) {
        let found = self.store.read(|data| {
            let url = data.secrets.status_report_url.clone()?;
            let username = crate::store::find(data, id)?.account.username.clone();
            Some((url, username))
        });
        let (Ok(Some((url, username))), Some(notifier)) = (found, self.scheduled.notifier.get())
        else {
            return;
        };
        let body = serde_json::json!({
            "username": username,
            "status": status,
            "captcha_type": captcha,
            "timestamp": self.clock.wall().unix_timestamp(),
        })
        .to_string();
        let notifier = Arc::clone(notifier);
        tokio::spawn(async move { notifier.completion(&url, &body).await });
    }

    /// Whether a secret of the Captcha page is saved. It is never handed out.
    pub fn has_captcha_secret(&self, which: CaptchaSecret) -> Result<bool, EngineError> {
        self.store.read(|data| {
            let secrets = &data.secrets;
            match which {
                CaptchaSecret::SolverAddress => secrets.third_party_solver_url.is_some(),
                CaptchaSecret::SolverToken => secrets.third_party_solver_token.is_some(),
                CaptchaSecret::ReportAddress => secrets.status_report_url.is_some(),
            }
        })
    }

    pub async fn set_captcha_secret(
        &self,
        which: CaptchaSecret,
        value: Option<SecretString>,
    ) -> Result<(), EngineError> {
        let address = which != CaptchaSecret::SolverToken;
        if address
            && value
                .as_ref()
                .is_some_and(|v| !v.expose().starts_with("https://"))
        {
            return Err(ApiError::InvalidInput("The address must start with https://.").into());
        }
        self.change(|data| {
            let secrets = &mut data.secrets;
            *match which {
                CaptchaSecret::SolverAddress => &mut secrets.third_party_solver_url,
                CaptchaSecret::SolverToken => &mut secrets.third_party_solver_token,
                CaptchaSecret::ReportAddress => &mut secrets.status_report_url,
            } = value;
        })
        .await
    }
}
