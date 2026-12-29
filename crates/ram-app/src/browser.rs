//! Browser windows: signing in on Roblox's own page, and windows signed in as
//! an account.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use ram_browser::{BrowserError, BrowserHost, SignIn};
use ram_core::{AccountId, Explain, Explanation, SecretString};
use ram_engine::EngineError;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::app::App;
use crate::background::update;
use crate::clipboard::Held;
use crate::dialog::Dialog;
use crate::pictures::Pictures;
use crate::refused::Anyway;

/// Where a browser window starts.
pub(crate) const HOME: &str = "https://www.roblox.com/home";

struct Window {
    serial: u64,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

/// What the browser, picture, clipboard and palette code keeps in [`App`].
#[derive(Default)]
pub(crate) struct Access {
    pub pictures: Pictures,
    pub browsers: Browsers,
    #[cfg(test)]
    pub windows: Option<crate::signin_list::FakeWindows>,
    /// A secret we put on the clipboard.
    pub held: Option<Held>,
    /// Put the keyboard in the launch bar's first text field.
    pub focus_target: bool,
}

/// The open windows, one per account.
#[derive(Default)]
pub(crate) struct Browsers(HashMap<AccountId, Window>);

impl Drop for Browsers {
    fn drop(&mut self) {
        // Dropping a window closes it.
        for window in self.0.values() {
            window.task.abort();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SignInStep {
    Ready,
    /// The window is open.
    Waiting,
    Adding,
}

/// The dialog that waits for a sign-in on Roblox's page.
pub(crate) struct BrowserSignIn {
    /// `None` adds an account; otherwise it signs this one in again.
    pub account: Option<AccountId>,
    pub serial: u64,
    pub step: SignInStep,
    pub error: Option<Explanation>,
    pub anyway: Anyway,
    task: Option<JoinHandle<()>>,
}

impl Drop for BrowserSignIn {
    fn drop(&mut self) {
        // Closing the dialog closes the window.
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

fn unavailable() -> Explanation {
    Explanation {
        message: "Browser windows are not available here.".to_owned(),
        next_step: "Add the account with Quick Log In or a cookie.".to_owned(),
    }
}

impl App {
    /// The browser, with profiles kept or cleared as the settings say.
    pub(crate) fn browser_host(&self) -> Option<BrowserHost> {
        let how = &self.settings.privacy;
        let host = self.platform.browser.clone()?;
        Some(host.with_profiles(how.fresh_sign_in, how.clear_browser_on_close))
    }

    /// Opens a window signed in as the account.
    pub(crate) fn open_browser(&mut self, account: AccountId, url: &str) {
        self.open_window(account, url, false);
    }

    /// The same in an empty profile that is deleted afterwards, to look into a
    /// cookie that Roblox refuses.
    pub(crate) fn open_temporary_browser(&mut self, account: AccountId) {
        self.open_window(account, HOME, true);
    }

    fn open_window(&mut self, account: AccountId, url: &str, temporary: bool) {
        let name = self.name_of(account);
        let Some(host) = self.browser_host() else {
            let why = unavailable();
            return self.warn(why.message, why.next_step);
        };
        if self.access.browsers.0.contains_key(&account) {
            return self.warn(
                format!("A browser window for {name} is already open."),
                "Switch to it, or close it to open another.",
            );
        }
        let cookie = match self.engine.reveal_cookie(account) {
            Ok(cookie) => cookie,
            Err(error) => return self.report(&error),
        };
        let serial = self.next_serial();
        let (stop, stopped) = oneshot::channel();
        let poster = self.background.poster.clone();
        let url = url.to_owned();
        let profile = (!temporary).then_some(account);
        let task = self.background.runtime.spawn(async move {
            let ended = window(host, profile, cookie, url, stopped).await;
            poster.post(update(move |app| app.browser_ended(account, serial, ended)));
        });
        self.access
            .browsers
            .0
            .insert(account, Window { serial, stop, task });
    }

    fn browser_ended(&mut self, account: AccountId, serial: u64, ended: Result<(), BrowserError>) {
        if self
            .access
            .browsers
            .0
            .get(&account)
            .is_none_or(|w| w.serial != serial)
        {
            return;
        }
        self.access.browsers.0.remove(&account);
        if let Err(error) = ended {
            let why = error.explain();
            let message = format!("{}: {}", self.name_of(account), why.message);
            self.warn(message, why.next_step);
        }
    }

    /// Deletes what the account's browser windows keep. They must be closed.
    pub(crate) fn clear_browser(&mut self, account: AccountId) {
        let Some(host) = self.platform.browser.clone() else {
            let why = unavailable();
            return self.warn(why.message, why.next_step);
        };
        self.background.read(async move {
            let result = host.delete_profile(account).await;
            update(move |app| {
                if let Err(error) = result {
                    let why = error.explain();
                    let message = format!("{}: {}", app.name_of(account), why.message);
                    app.warn(message, why.next_step);
                }
            })
        });
    }

    /// Closes the windows of removed accounts and deletes their profiles.
    pub(crate) fn discard_browsers(&mut self, ids: &[AccountId]) {
        let Some(host) = self.platform.browser.clone() else {
            return;
        };
        let going: Vec<_> = ids
            .iter()
            .map(|&id| (id, self.name_of(id), self.access.browsers.0.remove(&id)))
            .collect();
        self.background.read(async move {
            let mut failed = Vec::new();
            for (id, name, window) in going {
                if let Some(Window { stop, task, .. }) = window {
                    let _ = stop.send(());
                    let _ = task.await;
                }
                if let Err(error) = delete(&host, id).await {
                    failed.push((name, error.explain()));
                }
            }
            update(move |app| {
                for (name, why) in failed {
                    let message = format!(
                        "{name} was removed, but its browser profile was not: {}",
                        why.message
                    );
                    app.warn(message, why.next_step);
                }
            })
        });
    }

    /// Shows the dialog for signing in on Roblox's page.
    pub(crate) fn open_browser_sign_in(&mut self, account: Option<AccountId>) {
        let serial = self.next_serial();
        self.dialog = Some(Dialog::Browser(BrowserSignIn {
            account,
            serial,
            step: SignInStep::Ready,
            error: None,
            anyway: Anyway::default(),
            task: None,
        }));
    }

    fn browser_dialog(&mut self, serial: u64) -> Option<&mut BrowserSignIn> {
        match &mut self.dialog {
            Some(Dialog::Browser(dialog)) if dialog.serial == serial => Some(dialog),
            _ => None,
        }
    }

    pub(crate) fn start_browser_sign_in(&mut self) {
        let host = self.browser_host();
        let poster = self.background.poster.clone();
        let runtime = self.background.runtime.clone();
        let Some(Dialog::Browser(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.step != SignInStep::Ready {
            return;
        }
        let Some(host) = host else {
            dialog.error = Some(unavailable());
            return;
        };
        dialog.step = SignInStep::Waiting;
        dialog.error = None;
        dialog.anyway = Anyway::default();
        let serial = dialog.serial;
        dialog.task = Some(runtime.spawn(async move {
            let ended = host.sign_in().await;
            poster.post(update(move |app| app.signed_in(serial, ended)));
        }));
    }

    fn signed_in(&mut self, serial: u64, ended: Result<SignIn, BrowserError>) {
        let Some(dialog) = self.browser_dialog(serial) else {
            return;
        };
        let cookie = match ended {
            Ok(SignIn::Cookie(cookie)) => cookie,
            Ok(SignIn::Closed) => {
                dialog.step = SignInStep::Ready;
                return;
            }
            Err(error) => {
                dialog.step = SignInStep::Ready;
                dialog.error = Some(error.explain());
                return;
            }
        };
        dialog.step = SignInStep::Adding;
        let account = dialog.account;
        self.add_signed_in(serial, account, cookie);
    }

    pub(crate) fn add_signed_in(
        &mut self,
        serial: u64,
        account: Option<AccountId>,
        cookie: SecretString,
    ) {
        let engine = Arc::clone(&self.engine);
        let refused = account.is_none().then(|| cookie.clone());
        self.background.write(async move {
            let done = match account {
                Some(id) => engine.sign_in_again(id, cookie).await.map(|()| id),
                None => engine.add_by_cookie(cookie).await,
            };
            update(move |app| {
                let open = app.browser_dialog(serial).is_some();
                match done {
                    Err(error) if !matches!(error, EngineError::Vault(_)) => {
                        if let Some(dialog) = app.browser_dialog(serial) {
                            dialog.step = SignInStep::Ready;
                            dialog.error = Some(error.explain());
                            if let Some(cookie) = refused {
                                let label = "The browser sign-in";
                                dialog.anyway.keep(&error, label, None, cookie, None, None);
                            }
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
}

/// One window from opening to its end, in a temporary profile without an
/// account. `stopped` closes it.
async fn window(
    host: BrowserHost,
    profile: Option<AccountId>,
    cookie: SecretString,
    url: String,
    mut stopped: oneshot::Receiver<()>,
) -> Result<(), BrowserError> {
    let open = async {
        match profile {
            Some(account) => host.open_as(account, &cookie, &url).await,
            None => host.open_temporary(&cookie, &url).await,
        }
    };
    let mut window = tokio::select! {
        opened = open => opened?,
        _ = &mut stopped => return Ok(()),
    };
    tokio::select! {
        ended = window.closed() => ended,
        _ = stopped => {
            window.close().await;
            Ok(())
        }
    }
}

/// A window that was still opening lets go of its profile a moment late.
async fn delete(host: &BrowserHost, account: AccountId) -> Result<(), BrowserError> {
    for _ in 0..10 {
        match host.delete_profile(account).await {
            Err(BrowserError::ProfileInUse) => {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            done => return done,
        }
    }
    host.delete_profile(account).await
}
