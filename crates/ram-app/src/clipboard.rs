//! Copying a password or cookie: kept out of the clipboard history and cloud
//! sync, and cleared after a minute.

use std::sync::Arc;
use std::time::Duration;

use ram_core::{AccountId, SecretString};
use tokio::task::JoinHandle;
use zeroize::Zeroize;

use crate::app::App;

pub(crate) const CLEAR_AFTER: Duration = Duration::from_secs(60);

pub(crate) type CopySecret = Arc<dyn Fn(&str) -> bool + Send + Sync>;
/// Empties the clipboard if it still holds this text.
pub(crate) type ClearSecret = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecretKind {
    Password,
    Cookie,
}

/// What we put on the clipboard. Dropping it, on the next copy or when the app
/// closes, clears it early.
pub(crate) struct Held {
    secret: SecretString,
    clear: ClearSecret,
    timer: JoinHandle<()>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.timer.abort();
        (self.clear)(self.secret.expose());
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
        set.exclude_from_history().exclude_from_cloud()
    };
    set.text(text).is_ok()
}

pub(crate) fn system_clear(text: &str) {
    let Ok(mut clipboard) = arboard::Clipboard::new() else {
        return;
    };
    let Ok(mut now) = clipboard.get_text() else {
        return;
    };
    if now == text {
        // Nothing to tell the user if it fails: the next copy replaces it.
        let _ = clipboard.clear();
    }
    now.zeroize();
}

impl App {
    /// Only after the confirmation.
    pub(crate) fn copy_secret(&mut self, account: AccountId, kind: SecretKind) {
        let found = match kind {
            SecretKind::Password => self.engine.reveal_password(account),
            SecretKind::Cookie => self.engine.reveal_cookie(account).map(Some),
        };
        let secret = match found {
            Ok(Some(secret)) => secret,
            Ok(None) => {
                let name = self.name_of(account);
                return self.warn(
                    format!("No password is saved for {name}."),
                    "Accounts added with Quick Log In or a cookie have none.",
                );
            }
            Err(error) => return self.report(&error),
        };
        self.access.held = None;
        if !(self.platform.copy_secret)(secret.expose()) {
            return self.warn("Windows did not take the copy.", "Try again.");
        }
        let clear = Arc::clone(&self.platform.clear_secret);
        let (later, value) = (Arc::clone(&clear), secret.clone());
        // Not through the UI thread, which may be asleep with the window.
        let timer = self.background.runtime.spawn(async move {
            tokio::time::sleep(CLEAR_AFTER).await;
            later(value.expose());
        });
        self.access.held = Some(Held {
            secret,
            clear,
            timer,
        });
        self.info("Copied. The clipboard is cleared in 60 seconds.");
    }
}
