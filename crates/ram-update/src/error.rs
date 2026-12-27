use std::io;
use std::time::Duration;

use ram_core::error::NetworkFailure;
use ram_core::{Explain, Explanation};
use thiserror::Error;

/// Failure to check for or install an update. No variant holds a URL or a
/// server's text.
#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("updates are switched off in this build")]
    Disabled,
    #[error("could not reach the update server ({0})")]
    Network(NetworkFailure),
    #[error("no release was found")]
    NotFound,
    #[error("the update server is limiting requests")]
    RateLimited { retry_after: Option<Duration> },
    #[error("the update server answered with status {0}")]
    Server(u16),
    #[error("the update server redirected somewhere that is not allowed")]
    RedirectRefused,
    #[error("could not understand {0}")]
    Malformed(&'static str),
    #[error("the download is larger than it should be")]
    TooLarge,
    #[error("the download is incomplete")]
    Truncated,
    #[error("the release is not signed")]
    SignatureMissing,
    #[error("the release's signature is not valid")]
    BadSignature,
    #[error("the signed release does not match what was offered ({0})")]
    Mismatch(&'static str),
    #[error("the release is not newer than this version")]
    NotNewer,
    #[error("the update package is not usable ({0})")]
    BadPackage(&'static str),
    #[error("another update is already running")]
    Busy,
    #[error("could not write the update: {0}")]
    Io(#[from] io::Error),
}

impl Explain for UpdateError {
    fn explain(&self) -> Explanation {
        const LATER: &str = "Try again later.";
        const REPORT: &str =
            "Do not install it by hand. Report this to the project, then try a later release.";
        let next_step = match self {
            Self::Disabled => "Get new versions from where you got this one.".to_owned(),
            Self::Network(_) => "Check your internet connection and try again.".to_owned(),
            Self::RateLimited {
                retry_after: Some(wait),
            } => format!("Try again in {} seconds.", wait.as_secs().max(1)),
            Self::NotFound
            | Self::RateLimited { retry_after: None }
            | Self::Server(_)
            | Self::Malformed(_)
            | Self::Truncated => LATER.to_owned(),
            Self::RedirectRefused
            | Self::TooLarge
            | Self::SignatureMissing
            | Self::BadSignature
            | Self::Mismatch(_)
            | Self::BadPackage(_) => REPORT.to_owned(),
            Self::NotNewer => "There is nothing to do.".to_owned(),
            Self::Busy => "Wait for the other update to finish.".to_owned(),
            Self::Io(_) => "Check that you can write to the app's folder and that the disk \
                            has room. The old version still works."
                .to_owned(),
        };
        let text = self.to_string();
        let mut chars = text.chars();
        let first = chars.next().into_iter().flat_map(char::to_uppercase);
        Explanation {
            message: first.chain(chars).chain(['.']).collect(),
            next_step,
        }
    }
}
