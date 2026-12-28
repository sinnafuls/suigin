//! "Open browser at…": one window per selected account on an address the user
//! typed. Nothing on the page is pressed or run for them.

use ram_core::{AccountId, Explanation};

use crate::app::App;
use crate::dialog::Dialog;

/// More windows than this are asked about first.
const ASK_ABOVE: usize = 5;

pub(crate) struct BrowserAt {
    pub accounts: Vec<AccountId>,
    /// An address or a group ID, as typed.
    pub text: String,
    /// Waiting for a yes to opening many windows.
    pub confirming: bool,
    pub error: Option<Explanation>,
    /// The field was given the keyboard once.
    pub focused: bool,
}

/// The page `text` asks for, if the browser windows may open it. A bare number
/// is a group ID.
fn address(text: &str) -> Option<String> {
    let text = text.trim();
    let url = if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        let group = text.parse::<u64>().ok().filter(|&id| id > 0)?;
        format!("https://www.roblox.com/groups/{group}")
    } else {
        text.to_owned()
    };
    ram_browser::allows_address(&url).then_some(url)
}

impl App {
    pub(crate) fn open_browser_at_dialog(&mut self) {
        let accounts = self.selected();
        if accounts.is_empty() {
            return;
        }
        self.dialog = Some(Dialog::BrowserAt(BrowserAt {
            accounts,
            text: String::new(),
            confirming: false,
            error: None,
            focused: false,
        }));
    }

    pub(crate) fn submit_browser_at(&mut self) {
        let Some(Dialog::BrowserAt(dialog)) = &mut self.dialog else {
            return;
        };
        let Some(url) = address(&dialog.text) else {
            dialog.error = Some(Explanation {
                message: "Suigin does not open that address, so nothing was sent.".to_owned(),
                next_step: "Enter an address that starts with https://www.roblox.com/, or a \
                            group ID."
                    .to_owned(),
            });
            return;
        };
        dialog.error = None;
        if dialog.accounts.len() > ASK_ABOVE && !dialog.confirming {
            dialog.confirming = true;
            return;
        }
        let accounts = std::mem::take(&mut dialog.accounts);
        self.dialog = None;
        // Each reports its own failure; the others still open.
        for account in accounts {
            self.open_browser(account, &url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_ids_and_roblox_addresses_are_taken() {
        let group = "https://www.roblox.com/groups/7".to_owned();
        assert_eq!(address(" 7 "), Some(group));
        for url in [
            "https://www.roblox.com/communities/7/A-Group#!/about",
            "https://create.roblox.com/dashboard",
        ] {
            assert_eq!(address(url).as_deref(), Some(url));
        }
    }

    #[test]
    fn everything_else_is_refused() {
        for text in [
            "",
            "0",
            "99999999999999999999999",
            "-7",
            "www.roblox.com/groups/7",
            "http://www.roblox.com/groups/7",
            "https://roblox.com.evil.example/groups/7",
            "https://accounts.google.com/",
            "javascript:alert(1)",
            "roblox://placeId=1",
        ] {
            assert_eq!(address(text), None, "{text}");
        }
    }
}
