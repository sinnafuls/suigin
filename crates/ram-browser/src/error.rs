//! Errors. None of them can hold a cookie or text produced by a page.

use std::io::ErrorKind;
use std::path::PathBuf;

use ram_core::error::{Explain, Explanation};
use thiserror::Error;

const RUNTIME_URL: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";

/// Failure of a browser window or its profile.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum BrowserError {
    #[error("the browser helper was not found at {path}")]
    HelperMissing { path: PathBuf },
    #[error("the browser helper could not be started ({0})")]
    HelperStart(ErrorKind),
    #[error("the browser helper stopped unexpectedly (exit code {code:?})")]
    HelperExited { code: Option<i32> },
    #[error("the browser helper stopped responding")]
    HelperHung,
    #[error("the browser helper sent an invalid message ({0})")]
    Protocol(&'static str),
    #[error("the Microsoft Edge WebView2 Runtime is not installed; get it from {RUNTIME_URL}")]
    RuntimeMissing,
    #[error(
        "the Microsoft Edge WebView2 Runtime is too old; get the current one from {RUNTIME_URL}"
    )]
    RuntimeTooOld,
    #[error("that browser profile is already open")]
    ProfileInUse,
    #[error("the browser profile folder could not be used ({0})")]
    Profile(ErrorKind),
    #[error("the browser profile could not be cleared")]
    NotCleared,
    #[error("refusing to delete a folder outside the browser profile folder")]
    OutsideProfileFolder,
    #[error("that address is not an https page on roblox.com")]
    UrlNotAllowed,
    #[error("the account has no usable cookie")]
    InvalidCookie,
    /// `code` is the HRESULT from Windows.
    #[error("the browser window could not be opened (error {code:#010x})")]
    Window { code: i32 },
    #[error("the WebView2 browser process crashed")]
    BrowserCrashed,
}

impl Explain for BrowserError {
    fn explain(&self) -> Explanation {
        let next_step = match self {
            Self::HelperMissing { .. } | Self::HelperStart(_) => {
                "Reinstall Suigin. Antivirus software may have removed the file."
            }
            Self::HelperExited { .. }
            | Self::HelperHung
            | Self::Protocol(_)
            | Self::BrowserCrashed => "Open the window again.",
            Self::RuntimeMissing | Self::RuntimeTooOld => {
                "Install the WebView2 Runtime, then try again."
            }
            Self::ProfileInUse => "Close that browser window, then try again.",
            Self::NotCleared => {
                "It is tried again before the profile is next opened. You can also clear it in \
                 Settings, Privacy or from the account's menu."
            }
            Self::Profile(_) | Self::OutsideProfileFolder => {
                "Check the browser folder in Suigin's data folder."
            }
            Self::UrlNotAllowed => "Use an address that starts with https://www.roblox.com/.",
            Self::InvalidCookie => "Sign in to the account again.",
            Self::Window { .. } => "Try again. If it keeps happening, repair the WebView2 Runtime.",
        };
        let text = self.to_string();
        let mut chars = text.chars();
        let first = chars.next().into_iter().flat_map(char::to_uppercase);
        Explanation {
            message: first.chain(chars).chain(['.']).collect(),
            next_step: next_step.to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_runtime_says_where_to_get_it() {
        let explanation = BrowserError::RuntimeMissing.explain();
        assert!(explanation.message.contains(RUNTIME_URL));
    }
}
