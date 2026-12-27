//! Hosts one WebView2 window for [`ram_browser::BrowserHost`]. It takes no
//! arguments and reads its request from stdin.

// No console window when started by the app.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    ram_browser::helper::run(ram_browser::helper::Options::default());
}
