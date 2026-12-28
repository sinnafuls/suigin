//! WebView2 login and per-account browser windows.
//!
//! The windows live in a separate helper process ([`HELPER_NAME`]), one per
//! window, so WebView2 never shares the app's event loop and a crash in it
//! cannot take the app down. [`BrowserHost`] starts the helper and talks to it
//! over its stdin and stdout.
//!
//! WebView2 is driven through `webview2-com` rather than `wry`: the cookie
//! manager, the external URI scheme event and the autofill settings are all
//! needed, and using COM directly reaches every one of them.

mod error;
mod host;
mod policy;
mod profile;
mod protocol;
#[cfg(windows)]
mod win;

pub use error::BrowserError;
pub use host::{BrowserHost, BrowserWindow, HELPER_NAME, SignIn};

/// Whether a window signed in as an account may open `url`, so that a front end
/// can refuse an address before it reads a cookie.
pub fn allows_address(url: &str) -> bool {
    policy::allows_page(url, false)
}

/// The helper's entry point. Not part of the library's API: the helper binary
/// calls it with default options, and the window tests with their own.
#[cfg(windows)]
#[doc(hidden)]
pub mod helper {
    pub use crate::win::{Options, run};
}
