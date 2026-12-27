//! Signing in with pasted cookies: one, or many one after the other.

use std::sync::Arc;

use ram_core::{ApiError, Explain, Explanation, SecretString};
use ram_engine::EngineError;

use crate::app::App;
use crate::background::update;
use crate::dialog::{CookieEntry, Dialog};

pub(crate) enum Outcome {
    Waiting,
    Trying,
    Added { name: String, renewed: bool },
    Failed(String),
}

pub(crate) struct CookieLine {
    /// Enough to tell the lines apart, never the value.
    pub label: String,
    /// Kept until Roblox has answered for it.
    pub cookie: Option<SecretString>,
    pub outcome: Outcome,
}

/// Cookie text only, so that a `user:password` line is never sent anywhere.
pub(crate) fn is_cookie(text: &str) -> bool {
    text.starts_with("_|WARNING:")
        || (text.len() >= 100 && text.bytes().all(|b| b.is_ascii_graphic() && b != b':'))
}

/// A cookie holds no white space, and a one-line field turns line breaks into
/// spaces.
fn lines(pasted: &str) -> Vec<CookieLine> {
    pasted
        .split_whitespace()
        .enumerate()
        .map(|(at, text)| {
            let cookie = is_cookie(text).then(|| SecretString::from(text));
            let outcome = match cookie {
                Some(_) => Outcome::Waiting,
                None => Outcome::Failed("Not a Roblox cookie".to_owned()),
            };
            CookieLine {
                // Its place only: no part of a secret is shown.
                label: format!("Line {}", at + 1),
                cookie,
                outcome,
            }
        })
        .collect()
}

fn refusal(message: &str) -> Explanation {
    Explanation {
        message: message.to_owned(),
        next_step: "Paste the .ROBLOSECURITY value only.".to_owned(),
    }
}

impl App {
    fn cookie_entry(&mut self, serial: u64) -> Option<&mut CookieEntry> {
        match &mut self.dialog {
            Some(Dialog::Cookie(dialog)) if dialog.serial == serial => Some(dialog),
            _ => None,
        }
    }

    /// The Sign in button, and "Try the rest".
    pub(crate) fn submit_cookie(&mut self) {
        let Some(Dialog::Cookie(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.busy {
            return;
        }
        dialog.error = None;
        let serial = dialog.serial;
        if !dialog.lines.is_empty() {
            dialog.busy = true;
            return self.add_next_cookie(serial);
        }
        let mut found = lines(&dialog.cookie.0);
        match found.len() {
            0 => {}
            1 => match found.pop().and_then(|line| line.cookie) {
                Some(cookie) => {
                    dialog.cookie.clear();
                    dialog.busy = true;
                    let account = dialog.account;
                    self.add_one_cookie(serial, account, cookie);
                }
                None => dialog.error = Some(refusal("That is not a Roblox cookie.")),
            },
            _ if dialog.account.is_some() => {
                dialog.error = Some(refusal("Paste one cookie to sign this account in again."));
            }
            _ => {
                dialog.cookie.clear();
                dialog.lines = found;
                dialog.busy = true;
                self.add_next_cookie(serial);
            }
        }
    }

    fn add_one_cookie(
        &mut self,
        serial: u64,
        account: Option<ram_core::AccountId>,
        cookie: SecretString,
    ) {
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = match account {
                Some(id) => engine.sign_in_again(id, cookie).await.map(|()| id),
                None => engine.add_by_cookie(cookie).await,
            };
            update(move |app| {
                let open = app.cookie_entry(serial).is_some();
                match done {
                    Err(error) if !matches!(error, EngineError::Vault(_)) => {
                        if let Some(dialog) = app.cookie_entry(serial) {
                            dialog.busy = false;
                            dialog.error = Some(error.explain());
                        } else {
                            app.report(&error);
                        }
                    }
                    done => {
                        if open {
                            app.dialog = None;
                        }
                        if let Some(id) = app.saved(done) {
                            app.selection.set(id);
                        }
                        app.refetch();
                    }
                }
            })
        });
    }

    /// One request at a time. Closing the dialog leaves the rest unsent.
    fn add_next_cookie(&mut self, serial: u64) {
        let Some(dialog) = self.cookie_entry(serial) else {
            return;
        };
        let next = dialog
            .lines
            .iter()
            .position(|line| matches!(line.outcome, Outcome::Waiting));
        let Some((at, cookie)) = next.and_then(|at| Some((at, dialog.lines[at].cookie.clone()?)))
        else {
            dialog.busy = false;
            return;
        };
        dialog.lines[at].outcome = Outcome::Trying;
        let known: Vec<_> = self.accounts.iter().map(|a| a.id).collect();
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = engine.add_by_cookie(cookie).await;
            update(move |app| {
                let limited = matches!(done, Err(EngineError::Api(ApiError::RateLimited { .. })));
                let outcome = match done {
                    Ok(id) => {
                        app.saved(Ok(()));
                        app.refetch();
                        Ok((app.name_of(id), known.contains(&id)))
                    }
                    Err(error) => {
                        let why = error.explain();
                        if matches!(error, EngineError::Vault(_)) {
                            app.saved::<()>(Err(error));
                            app.refetch();
                        }
                        Err(why)
                    }
                };
                let Some(dialog) = app.cookie_entry(serial) else {
                    return;
                };
                let line = &mut dialog.lines[at];
                match outcome {
                    Ok((name, renewed)) => {
                        line.cookie = None;
                        line.outcome = Outcome::Added { name, renewed };
                    }
                    Err(why) if limited => {
                        line.outcome = Outcome::Waiting;
                        dialog.error = Some(why);
                        dialog.busy = false;
                        return;
                    }
                    Err(why) => {
                        line.cookie = None;
                        line.outcome = Outcome::Failed(why.message);
                    }
                }
                app.add_next_cookie(serial);
            })
        });
    }
}
