//! `username:password` lines of the paste dialog. Each one opens Roblox's own
//! sign-in page with the two typed in. The user presses Log in and passes any
//! check. One window at a time, and nothing moves on after a failure until the
//! user says so: this must not become a way to test a list of credentials.

use std::sync::Arc;
use std::time::Duration;

use ram_browser::{BrowserError, BrowserHost, SignIn};
use ram_core::roblox::NewLogin;
use ram_core::{ApiError, Explain, Explanation, SecretString};
use ram_engine::EngineError;
use tokio::task::JoinHandle;

use crate::app::App;
use crate::background::update;
use crate::dialog::Dialog;
use crate::paste::Outcome;

/// The open window of one line. Dropping it closes the window.
pub(crate) struct LoginWindow {
    serial: u64,
    /// The fields were not found.
    pub unfilled: bool,
    task: JoinHandle<()>,
}

impl Drop for LoginWindow {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Stands in for the browser windows: takes the username, answers when the
/// window ends.
#[cfg(test)]
pub(crate) type FakeWindows = Arc<
    dyn Fn(String) -> tokio::sync::oneshot::Receiver<Result<SignIn, BrowserError>> + Send + Sync,
>;

/// The window of the one before may take a moment to let the profile go.
async fn sign_in(
    host: BrowserHost,
    username: String,
    password: SecretString,
    unfilled: impl Fn() + Send + Sync,
) -> Result<SignIn, BrowserError> {
    for _ in 0..20 {
        match host.sign_in_filled(&username, &password, &unfilled).await {
            Err(BrowserError::ProfileInUse) => {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            done => return done,
        }
    }
    host.sign_in_filled(&username, &password, &unfilled).await
}

/// Where the line being tried is.
fn current(dialog: &crate::dialog::CookieEntry) -> Option<usize> {
    let trying = |line: &crate::paste::CookieLine| matches!(line.outcome, Outcome::Trying);
    dialog.lines.iter().position(trying)
}

impl App {
    pub(crate) fn open_login_window(&mut self, serial: u64, at: usize) {
        let window = self.next_serial();
        let host = self.browser_host();
        #[cfg(test)]
        let fake = self.access.windows.clone();
        let poster = self.background.poster.clone();
        let runtime = self.background.runtime.clone();
        let Some(Dialog::Cookie(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.serial != serial {
            return;
        }
        let line = &mut dialog.lines[at];
        let (Some(username), Some(password)) = (line.username.clone(), line.password.clone())
        else {
            return;
        };
        let told = poster.clone();
        let unfilled = move || {
            told.post(update(move |app| {
                if let Some(dialog) = app.cookie_entry(serial)
                    && let Some(open) = &mut dialog.window
                    && open.serial == window
                {
                    open.unfilled = true;
                }
            }));
        };
        #[cfg(test)]
        let work = async move {
            match (fake, host) {
                (Some(fake), _) => fake(username)
                    .await
                    .unwrap_or(Err(BrowserError::HelperExited { code: None })),
                (None, Some(host)) => sign_in(host, username, password, unfilled).await,
                (None, None) => Err(BrowserError::RuntimeMissing),
            }
        };
        #[cfg(not(test))]
        let work = {
            let Some(host) = host else {
                dialog.busy = false;
                dialog.error = Some(Explanation {
                    message: "Browser windows are not available here.".to_owned(),
                    next_step: "Add these accounts with Quick Log In or a cookie.".to_owned(),
                });
                return;
            };
            sign_in(host, username, password, unfilled)
        };
        line.outcome = Outcome::Trying;
        dialog.busy = true;
        let task = runtime.spawn(async move {
            let ended = work.await;
            poster.post(update(move |app| app.login_ended(serial, window, ended)));
        });
        dialog.window = Some(LoginWindow {
            serial: window,
            unfilled: false,
            task,
        });
    }

    fn login_ended(&mut self, serial: u64, window: u64, ended: Result<SignIn, BrowserError>) {
        let Some(dialog) = self.cookie_entry(serial) else {
            return;
        };
        if dialog.window.as_ref().is_none_or(|w| w.serial != window) {
            return;
        }
        dialog.window = None;
        let Some(at) = current(dialog) else {
            return;
        };
        let cookie = match ended {
            Ok(SignIn::Cookie(cookie)) => cookie,
            Ok(SignIn::Closed) => return self.end_line(serial, "Window closed, not signed in"),
            Err(error) => {
                // Nothing was tried, so the line stays.
                dialog.lines[at].outcome = Outcome::Waiting;
                dialog.busy = false;
                dialog.error = Some(error.explain());
                return;
            }
        };
        let engine = Arc::clone(&self.engine);
        let refused = cookie.clone();
        self.background.write(async move {
            let done = engine.identify(cookie).await;
            update(move |app| app.identified_login(serial, at, refused, done))
        });
    }

    fn identified_login(
        &mut self,
        serial: u64,
        at: usize,
        cookie: SecretString,
        done: Result<NewLogin, EngineError>,
    ) {
        let Some(dialog) = self.cookie_entry(serial) else {
            return;
        };
        match done {
            Ok(login) => {
                let named = dialog.lines[at].username.as_deref();
                if named.is_some_and(|name| name.eq_ignore_ascii_case(&login.user.name)) {
                    let password = dialog.lines[at].password.clone();
                    self.add_login(serial, at, login, password);
                } else {
                    dialog.other = Some(login);
                }
            }
            Err(EngineError::Api(error @ ApiError::RateLimited { .. })) => {
                // Not the line's fault, so it stays for "Try the rest".
                dialog.lines[at].outcome = Outcome::Waiting;
                dialog.busy = false;
                dialog.error = Some(error.explain());
            }
            Err(error) => {
                let why = error.explain();
                let line = &dialog.lines[at];
                let (label, name) = (line.label.clone(), line.username.clone());
                let password = line.password.clone();
                dialog
                    .anyway
                    .keep(&error, &label, Some(at), cookie, password, name.as_deref());
                self.fail_line(serial, why);
            }
        }
    }

    /// "Add it", after another user signed in than the line names. The line's
    /// password belongs to the other name, so it is not kept.
    pub(crate) fn add_other_login(&mut self) {
        let Some(Dialog::Cookie(dialog)) = &mut self.dialog else {
            return;
        };
        let serial = dialog.serial;
        if let (Some(login), Some(at)) = (dialog.other.take(), current(dialog)) {
            self.add_login(serial, at, login, None);
        }
    }

    fn add_login(
        &mut self,
        serial: u64,
        at: usize,
        login: NewLogin,
        password: Option<SecretString>,
    ) {
        let known: Vec<_> = self.accounts.iter().map(|a| a.id).collect();
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = engine.add_identified(login, password).await;
            update(move |app| match done {
                Ok(id) => {
                    app.saved(Ok(()));
                    app.refetch();
                    let (name, renewed) = (app.name_of(id), known.contains(&id));
                    let Some(dialog) = app.cookie_entry(serial) else {
                        return;
                    };
                    let line = &mut dialog.lines[at];
                    line.password = None;
                    line.outcome = Outcome::Added { name, renewed };
                    app.add_next_cookie(serial);
                }
                Err(error) => {
                    let why = error.explain();
                    app.saved::<()>(Err(error));
                    app.refetch();
                    app.fail_line(serial, why);
                }
            })
        });
    }

    /// Ends the line being tried and waits for the user.
    fn end_line(&mut self, serial: u64, why: &str) {
        let Some(dialog) = self.cookie_entry(serial) else {
            return;
        };
        dialog.window = None;
        dialog.other = None;
        dialog.busy = false;
        if let Some(at) = current(dialog) {
            dialog.lines[at].password = None;
            dialog.lines[at].outcome = Outcome::Failed(why.to_owned());
        }
    }

    fn fail_line(&mut self, serial: u64, why: Explanation) {
        self.end_line(serial, &why.message);
        if let Some(dialog) = self.cookie_entry(serial) {
            dialog.error = Some(why);
        }
    }

    /// "Skip": the user gives up on this line and asks for the next.
    pub(crate) fn skip_login(&mut self) {
        let Some(Dialog::Cookie(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.window.is_none() && dialog.other.is_none() {
            return;
        }
        let serial = dialog.serial;
        self.end_line(serial, "Skipped");
        if let Some(dialog) = self.cookie_entry(serial) {
            dialog.busy = true;
        }
        self.add_next_cookie(serial);
    }
}
