//! Copying a password or cookie: kept out of the clipboard history and cloud
//! sync, and cleared after a minute.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ram_core::{AccountId, SecretString};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use zeroize::Zeroize;

use crate::app::App;
use crate::background::{Poster, update};

pub(crate) const CLEAR_AFTER: Duration = Duration::from_secs(60);
/// Another program may hold the clipboard open for a moment.
pub(crate) const RETRY_EVERY: Duration = Duration::from_secs(1);
pub(crate) const CLEAR_TRIES: u32 = 5;

pub(crate) type CopySecret = Arc<dyn Fn(&str) -> bool + Send + Sync>;
/// Empties the clipboard if it still holds this text. `false` when it could not
/// be done, so the text may still be there.
pub(crate) type ClearSecret = Arc<dyn Fn(&str) -> bool + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecretKind {
    Password,
    Cookie,
}

/// What we put on the clipboard. Dropping it, on the next copy or when the app
/// closes, clears it early.
pub(crate) struct Held {
    clearing: Clearing,
    runtime: Handle,
    timer: JoinHandle<()>,
}

#[derive(Clone)]
struct Clearing {
    secret: SecretString,
    clear: ClearSecret,
    done: Arc<AtomicBool>,
    poster: Poster,
}

impl Clearing {
    fn attempt(&self) -> bool {
        let done = self.done.load(Ordering::SeqCst) || (self.clear)(self.secret.expose());
        self.done.store(done, Ordering::SeqCst);
        done
    }

    /// Tries a few times and says so if the text could not be removed.
    async fn insist(self) {
        for _ in 1..CLEAR_TRIES {
            if self.attempt() {
                return;
            }
            tokio::time::sleep(RETRY_EVERY).await;
        }
        if !self.attempt() {
            self.poster.post(update(|app| {
                app.warn(
                    "The clipboard could not be cleared, so it may still hold what you copied.",
                    "Copy something else to replace it.",
                );
            }));
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.timer.abort();
        // One attempt here, on the UI thread; any more in the background.
        if !self.clearing.attempt() {
            self.runtime.spawn(self.clearing.clone().insist());
        }
    }
}

pub(crate) fn system_copy(text: &str) -> bool {
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return false;
    };
    let set = clipboard.set();
    #[cfg(windows)]
    let set = {
        use arboard::SetExtWindows;
        set.exclude_from_history()
            .exclude_from_cloud()
            .exclude_from_monitoring()
    };
    set.text(text).is_ok()
}

pub(crate) fn system_clear(text: &str) -> bool {
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return false;
    };
    let mut now = match clipboard.get_text() {
        Ok(now) => now,
        // Something that is not text replaced ours.
        Err(arboard::Error::ContentNotAvailable) => return true,
        Err(_) => return false,
    };
    let gone = now != text || clipboard.clear().is_ok();
    now.zeroize();
    gone
}

impl App {
    /// Only after the confirmation.
    pub(crate) fn copy_secret(&mut self, account: AccountId, kind: SecretKind) {
        let found = match kind {
            SecretKind::Password => self.engine.reveal_password(account),
            SecretKind::Cookie => self.engine.reveal_cookie(account).map(Some),
        };
        match found {
            Ok(Some(secret)) => self.hold_secret(secret),
            Ok(None) => {
                let name = self.name_of(account);
                self.warn(
                    format!("No password is saved for {name}."),
                    "Accounts added with Quick Log In or a cookie have none.",
                );
            }
            Err(error) => self.report(&error),
        }
    }

    /// Puts a secret on the clipboard and clears it a minute later.
    pub(crate) fn hold_secret(&mut self, secret: SecretString) {
        self.access.held = None;
        if !(self.platform.copy_secret)(secret.expose()) {
            return self.warn("Windows did not take the copy.", "Try again.");
        }
        let clearing = Clearing {
            secret,
            clear: Arc::clone(&self.platform.clear_secret),
            done: Arc::default(),
            poster: self.background.poster.clone(),
        };
        // Not through the UI thread, which may be asleep with the window.
        let later = clearing.clone();
        let timer = self.background.runtime.spawn(async move {
            tokio::time::sleep(CLEAR_AFTER).await;
            later.insist().await;
        });
        self.access.held = Some(Held {
            clearing,
            runtime: self.background.runtime.clone(),
            timer,
        });
        self.info("Copied. The clipboard is cleared in 60 seconds.");
    }
}
