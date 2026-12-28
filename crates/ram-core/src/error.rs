//! Errors. Every one can explain itself to the user without leaking a secret.

use std::time::Duration;

use thiserror::Error;

use crate::secret::RedactedBody;

/// What to tell the user, and what they can do about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explanation {
    pub message: String,
    pub next_step: String,
}

impl Explanation {
    fn new(message: impl Into<String>, next_step: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next_step: next_step.into(),
        }
    }
}

/// Implemented by every error that can reach the UI.
pub trait Explain {
    fn explain(&self) -> Explanation;
}

/// Failure of a call to Roblox.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ApiError {
    #[error("the login code is invalid or has expired")]
    CodeInvalidOrExpired,
    #[error("the account's session has expired")]
    SessionExpired,
    #[error("the account is moderated")]
    Moderated,
    #[error("rate limited by Roblox")]
    RateLimited { retry_after: Option<Duration> },
    #[error("Roblox asked for a security check")]
    ChallengeRequired { kind: Option<String> },
    #[error("the account PIN is locked")]
    PinLocked,
    #[error("not found")]
    NotFound,
    #[error("could not reach Roblox ({0})")]
    Network(NetworkFailure),
    #[error("Roblox answered with status {status}: {body}")]
    Unexpected { status: u16, body: RedactedBody },
    /// A success status with a body we do not understand.
    #[error("Roblox sent a reply this version does not understand ({what})")]
    Malformed { what: &'static str },
    /// Rejected locally. Nothing was sent.
    #[error("{0}")]
    InvalidInput(&'static str),
}

/// Deliberately coarse: client library errors can contain full URLs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum NetworkFailure {
    #[error("timed out")]
    Timeout,
    #[error("connection failed")]
    Connect,
    #[error("connection interrupted")]
    Interrupted,
}

impl Explain for ApiError {
    fn explain(&self) -> Explanation {
        match self {
            Self::CodeInvalidOrExpired => Explanation::new(
                "Roblox did not accept that code. It is wrong, already used or expired.",
                "Get a new code on the other device and enter it here.",
            ),
            Self::SessionExpired => Explanation::new(
                "This account is signed out.",
                "Sign in to the account again.",
            ),
            Self::Moderated => Explanation::new(
                "Roblox has restricted this account.",
                "Open the account in a browser to read the notice.",
            ),
            Self::RateLimited { retry_after } => Explanation::new(
                "Roblox is limiting requests.",
                match retry_after {
                    Some(wait) => format!("Try again in {} seconds.", wait.as_secs().max(1)),
                    None => "Wait a minute, then try again.".to_owned(),
                },
            ),
            Self::ChallengeRequired { .. } => Explanation::new(
                "Roblox wants a security check for this action.",
                "Open the account in the browser window and complete it there.",
            ),
            Self::PinLocked => Explanation::new(
                "The account PIN is locked.",
                "Unlock the PIN, then try again.",
            ),
            Self::NotFound => Explanation::new(
                "Roblox could not find that.",
                "Check the name or ID and try again.",
            ),
            Self::Network(_) => Explanation::new(
                "Roblox could not be reached.",
                "Check your internet connection and try again.",
            ),
            Self::Unexpected { status, .. } => Explanation::new(
                format!("Roblox answered with an unexpected error (status {status})."),
                "Try again. If it keeps happening, report it with the log file.",
            ),
            Self::Malformed { .. } => Explanation::new(
                "Roblox sent a reply this version does not understand.",
                "Check for an update. If there is none, report it with the log file.",
            ),
            Self::InvalidInput(reason) => {
                Explanation::new(*reason, "Correct the value and try again.")
            }
        }
    }
}

/// Failure of the account file.
#[derive(Debug, Error)]
pub enum VaultError {
    #[error("the account file needs a password")]
    PasswordRequired,
    #[error("wrong password, or the account file is damaged")]
    Decrypt,
    #[error("Windows could not decrypt the file for this user on this PC")]
    WrongUserOrPc,
    #[error("the account file is damaged ({0})")]
    Corrupt(&'static str),
    #[error("the account file was written by a newer version ({found})")]
    TooNew { found: u16 },
    #[error("the saved file did not match when read back")]
    VerifyFailed,
    #[error("another copy of the app has the account file open")]
    InUse,
    #[error("could not access the account file: {0}")]
    Io(#[from] std::io::Error),
}

impl Explain for VaultError {
    fn explain(&self) -> Explanation {
        let next_step = match self {
            Self::PasswordRequired => "Enter the password for this file.",
            Self::Decrypt => "Check the password. If it is right, restore a backup.",
            Self::WrongUserOrPc => {
                "Open the file on the PC and Windows user that created it, then lock it with a password to move it."
            }
            Self::Corrupt(_) => "Restore a backup.",
            Self::TooNew { .. } => "Update this app.",
            Self::VerifyFailed => {
                "The previous version is still in the backups. Check the disk, then save again."
            }
            Self::InUse => "Close the other copy and try again.",
            Self::Io(_) => "Check that the folder exists and that you can write to it.",
        };
        Explanation::new(sentence(self), next_step)
    }
}

/// Failure to start a client.
#[derive(Debug, Error)]
pub enum LaunchError {
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error("Roblox is not installed")]
    ClientNotFound,
    #[error("Roblox is already running and holds its single-instance lock")]
    SingletonHeld,
    #[error("the client could not be started: {0}")]
    Spawn(std::io::Error),
    #[error("the client settings could not be written: {0}")]
    ClientSettings(std::io::Error),
    #[error("the client closed before it joined")]
    ExitedEarly,
    #[error("the launch was cancelled")]
    Cancelled,
    /// The account is known to be signed out, so nothing was tried.
    #[error("this account is signed out")]
    AccountExpired,
    /// The account is known to be restricted, so nothing was tried.
    #[error("Roblox has restricted this account")]
    AccountModerated,
    #[error("this is not supported: {0}")]
    Unsupported(&'static str),
    #[error("only one client can run at a time while multi-instance is off")]
    NeedsMultiInstance,
    /// One experience's own ban, which says nothing about the account
    /// elsewhere. Holds the reason its creator gave, maybe empty.
    #[error("this experience has banned the account{}", given(.0))]
    ExperienceBan(String),
}

fn given(reason: &str) -> String {
    if reason.is_empty() {
        String::new()
    } else {
        format!(" ({reason})")
    }
}

impl Explain for LaunchError {
    fn explain(&self) -> Explanation {
        let next_step = match self {
            Self::Api(error) => return error.explain(),
            Self::ClientNotFound => "Install Roblox from roblox.com, then try again.",
            Self::SingletonHeld => {
                "Close Roblox, including its icon in the system tray, then try again."
            }
            Self::Spawn(_) => "Reinstall Roblox if this keeps happening.",
            Self::ClientSettings(_) => "Close Roblox and try again, or turn the FPS cap off.",
            Self::ExitedEarly => "Try again. Roblox may be updating.",
            Self::Cancelled => "Start it again when you are ready.",
            Self::AccountExpired => "Sign in to the account again, or check its sign-in.",
            Self::AccountModerated => {
                "Open the account in a browser to read the notice, then check its sign-in."
            }
            Self::Unsupported(_) => "Change the setting that asked for it.",
            Self::NeedsMultiInstance => {
                "Launch one account, or turn on multi-instance in the settings."
            }
            Self::ExperienceBan(_) => "Choose another game for this account.",
        };
        Explanation::new(sentence(self), next_step)
    }
}

/// Failure to observe or control a running client.
#[derive(Debug, Error)]
pub enum WatchError {
    #[error("the client is no longer running")]
    Gone,
    #[error("Windows denied access to the client")]
    AccessDenied,
    #[error("the client has no window yet")]
    NoWindow,
    #[error("Windows reported an error: {0}")]
    Os(#[from] std::io::Error),
}

impl Explain for WatchError {
    fn explain(&self) -> Explanation {
        let next_step = match self {
            Self::Gone => "Launch the account again.",
            Self::AccessDenied => "Do not run Roblox as administrator.",
            Self::NoWindow => "Wait for the game window to open.",
            Self::Os(_) => "Try again.",
        };
        Explanation::new(sentence(self), next_step)
    }
}

fn sentence(error: &impl std::fmt::Display) -> String {
    let text = error.to_string();
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).chain(['.']).collect(),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_time_reaches_the_user() {
        let error = ApiError::RateLimited {
            retry_after: Some(Duration::from_secs(12)),
        };
        assert_eq!(error.explain().next_step, "Try again in 12 seconds.");
    }

    #[test]
    fn messages_are_sentences() {
        assert_eq!(
            VaultError::TooNew { found: 9 }.explain().message,
            "The account file was written by a newer version (9)."
        );
    }
}
