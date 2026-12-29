//! Signing in with pasted cookies: one, or many one after the other.

use std::sync::Arc;

use eframe::egui::{self, Ui};
use ram_core::{ApiError, Explain, Explanation, SecretString};
use ram_engine::EngineError;

use crate::app::App;
use crate::background::update;
use crate::dialog::{CookieEntry, Dialog};

pub(crate) enum Outcome {
    Waiting,
    Trying,
    Added { name: String, renewed: bool },
    Failed(String),
}

pub(crate) struct CookieLine {
    /// Enough to tell the lines apart, never the value.
    pub label: String,
    /// Kept until Roblox has answered for it.
    pub cookie: Option<SecretString>,
    /// What stood before the cookie, if anything.
    pub password: Option<SecretString>,
    /// Set for a `username:password` line, which is signed in to in a window.
    pub username: Option<String>,
    pub outcome: Outcome,
}

/// How every cookie Roblox hands out begins. The colon in it is why a line is
/// not simply split on colons.
const MARKER: &str = "_|WARNING:";

/// Stands for a line break in the one-line field, which would otherwise turn it
/// into a space that cannot be told from one in a password.
const LINE_BREAK: char = '\u{1e}';

/// Cookie text only, so that a `user:password` line is never sent anywhere.
pub(crate) fn is_cookie(text: &str) -> bool {
    !text.contains(char::is_whitespace)
        && (text.starts_with(MARKER)
            || (text.len() >= 100 && text.bytes().all(|b| b.is_ascii_graphic() && b != b':')))
}

/// Call before the field is shown.
pub(crate) fn keep_line_breaks(ui: &Ui) {
    let mark = LINE_BREAK.to_string();
    ui.input_mut(|input| {
        for event in &mut input.events {
            if let egui::Event::Paste(text) = event {
                *text = text.replace("\r\n", &mark).replace(['\n', '\r'], &mark);
            }
        }
    });
}

/// `cookie`, `username:cookie` or `username:password:cookie`. The password may
/// hold colons and spaces. Returns the password, if there is one, and the
/// cookie.
fn entry(text: &str) -> Option<(Option<&str>, &str)> {
    let start = text
        .find(MARKER)
        .unwrap_or_else(|| text.rfind(':').map_or(0, |at| at + 1));
    let (before, cookie) = text.split_at(start);
    if !is_cookie(cookie) {
        return None;
    }
    if before.is_empty() {
        return Some((None, cookie));
    }
    let before = before.strip_suffix(':')?;
    let (name, password) = match before.split_once(':') {
        Some((name, password)) => (name, Some(password)),
        None => (before, None),
    };
    if name.is_empty() || name.contains(char::is_whitespace) {
        return None;
    }
    Some((password.filter(|p| !p.is_empty()), cookie))
}

/// At most this many `username:password` lines at a time, on purpose: each one
/// is signed in to by hand.
pub(crate) const MOST_LOGINS: usize = 20;

/// The most a cookie file may hold. Real lists are a few lines; this stops a
/// mistaken pick, such as a video or a database, from being read whole.
pub(crate) const MOST_FILE_BYTES: u64 = 1024 * 1024;

/// Reads a cookie file chosen by the user. The file is only opened for reading,
/// and every buffer that held its text is wiped when dropped. Line breaks are
/// turned into the one-line field's own mark, so each cookie stays a line.
pub(crate) fn read_cookie_file(path: &std::path::Path) -> Result<SecretString, Explanation> {
    use std::io::Read;
    use zeroize::Zeroizing;
    let file = std::fs::File::open(path).map_err(|_| Explanation {
        message: "That file could not be opened.".to_owned(),
        next_step: "Choose a text file you can read.".to_owned(),
    })?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MOST_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Explanation {
            message: "That file could not be read.".to_owned(),
            next_step: "Choose a text file you can read.".to_owned(),
        })?;
    if bytes.len() as u64 > MOST_FILE_BYTES {
        return Err(Explanation {
            message: "That file is too large to be a cookie list.".to_owned(),
            next_step: "Choose a smaller text file.".to_owned(),
        });
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| Explanation {
        message: "That file could not be read as text.".to_owned(),
        next_step: "Save the cookies as a UTF-8 text file, one per line.".to_owned(),
    })?;
    if text.trim().is_empty() {
        return Err(Explanation {
            message: "That file has no cookies in it.".to_owned(),
            next_step: "Choose a file with one cookie per line.".to_owned(),
        });
    }
    let mut marked = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                marked.push(LINE_BREAK);
            }
            '\n' => marked.push(LINE_BREAK),
            other => marked.push(other),
        }
    }
    Ok(SecretString::new(marked))
}

/// `username:password`, where the password may hold colons and spaces. Refused
/// when what follows the name could be a damaged cookie, so that one is never
/// typed into the sign-in page as a password.
fn login(text: &str) -> Option<(&str, &str)> {
    let (name, password) = text.split_once(':')?;
    let named = (3..=20).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let last = password.rsplit(':').next().unwrap_or(password);
    let cookie_like = password.contains("_|")
        || password.to_ascii_uppercase().contains("WARNING:")
        || last.len() >= 64 && last.bytes().all(|b| b.is_ascii_hexdigit());
    (named && !password.is_empty() && !cookie_like && !is_cookie(password))
        .then_some((name, password))
}

/// The entries of one line: the line itself, or, when it holds several cookies
/// or does not read as one entry, each word of it.
fn entries(line: &str) -> Vec<&str> {
    let cookies = line
        .split_whitespace()
        .filter(|word| word.contains(MARKER) || is_cookie(word.rsplit(':').next().unwrap_or(word)));
    let cookies = cookies.count();
    // Only a whole line is read as a username and password, never a word of it.
    let whole = cookies <= 1 && entry(line).is_some() || cookies == 0 && login(line).is_some();
    if whole {
        vec![line]
    } else {
        line.split_whitespace().collect()
    }
}

fn lines(pasted: &str) -> Vec<CookieLine> {
    let pasted = pasted.replace('\u{feff}', "");
    let rows: Vec<&str> = pasted
        .split(['\n', '\r', LINE_BREAK])
        .map(str::trim)
        .collect();
    let written = rows.iter().filter(|row| !row.is_empty()).count();
    let mut found: Vec<CookieLine> = Vec::new();
    let mut number = 0;
    for row in &rows {
        if row.is_empty() {
            continue;
        }
        number += 1;
        let words = entries(row);
        let split = words.len() > 1;
        for text in words {
            // Its place only: no part of a secret is shown.
            let at = if written > 1 { number } else { found.len() + 1 };
            let mut line = CookieLine {
                label: format!("Line {at}"),
                cookie: None,
                password: None,
                username: None,
                outcome: Outcome::Waiting,
            };
            match entry(text) {
                None => match login(text).filter(|_| !split) {
                    Some((name, password)) => {
                        let again = found.iter().find(|other| {
                            let other = other.username.as_deref();
                            other.is_some_and(|other| other.eq_ignore_ascii_case(name))
                        });
                        if let Some(first) = again {
                            let why =
                                format!("The same username as {}", first.label.to_lowercase());
                            line.outcome = Outcome::Failed(why);
                        } else {
                            line.username = Some(name.to_owned());
                            line.password = Some(SecretString::from(password));
                        }
                    }
                    None => {
                        let why = "Not a cookie or username:password";
                        line.outcome = Outcome::Failed(why.to_owned());
                    }
                },
                Some((password, cookie)) => {
                    let again = found
                        .iter()
                        .find(|other| other.cookie.as_ref().is_some_and(|c| c.expose() == cookie));
                    if let Some(first) = again {
                        let why = format!("The same cookie as {}", first.label.to_lowercase());
                        line.outcome = Outcome::Failed(why);
                    } else {
                        line.cookie = Some(SecretString::from(cookie));
                        line.password = password.map(SecretString::from);
                    }
                }
            }
            found.push(line);
        }
    }
    found
}

fn refusal(message: &str) -> Explanation {
    Explanation {
        message: message.to_owned(),
        next_step: "Paste the .ROBLOSECURITY value only.".to_owned(),
    }
}

impl App {
    pub(crate) fn cookie_entry(&mut self, serial: u64) -> Option<&mut CookieEntry> {
        match &mut self.dialog {
            Some(Dialog::Cookie(dialog)) if dialog.serial == serial => Some(dialog),
            _ => None,
        }
    }

    /// "From a file…": reads the chosen file into the cookie field. Nothing is
    /// sent until the user presses Sign in.
    pub(crate) fn browse_cookie_file(&mut self) {
        let Some(Dialog::Cookie(dialog)) = &self.dialog else {
            return;
        };
        if dialog.busy {
            return;
        }
        let serial = dialog.serial;
        let pick = Arc::clone(&self.platform.pick_cookie_file);
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || pick()).await;
            let read = picked.ok().flatten().map(|path| read_cookie_file(&path));
            update(move |app| {
                let Some(dialog) = app.cookie_entry(serial) else {
                    return;
                };
                dialog.error = None;
                match read {
                    Some(Ok(text)) => dialog.cookie.0 = text.expose().clone(),
                    Some(Err(why)) => dialog.error = Some(why),
                    None => {}
                }
            })
        });
    }

    /// The Sign in button, and "Try the rest".
    pub(crate) fn submit_cookie(&mut self) {
        let Some(Dialog::Cookie(dialog)) = &mut self.dialog else {
            return;
        };
        if dialog.busy {
            return;
        }
        dialog.error = None;
        let serial = dialog.serial;
        if dialog.lines.is_empty() {
            dialog.anyway = Default::default();
        }
        if !dialog.lines.is_empty() {
            dialog.busy = true;
            dialog.started = true;
            return self.add_next_cookie(serial);
        }
        let mut found = lines(&dialog.cookie.0);
        let logins = found.iter().filter(|line| line.username.is_some()).count();
        if logins > 0 {
            if dialog.account.is_some() {
                dialog.error = Some(refusal("Paste one cookie to sign this account in again."));
            } else if logins > MOST_LOGINS {
                dialog.error = Some(Explanation {
                    message: format!(
                        "That is {logins} username:password lines. {MOST_LOGINS} is the most."
                    ),
                    next_step: "Paste fewer lines.".to_owned(),
                });
            } else {
                // Shown first: nothing starts until the user has seen how each
                // line was read.
                dialog.cookie.clear();
                dialog.lines = found;
            }
            return;
        }
        match found.len() {
            0 => {}
            1 => match found.pop() {
                Some(CookieLine {
                    cookie: Some(cookie),
                    password,
                    ..
                }) => {
                    dialog.cookie.clear();
                    dialog.busy = true;
                    let account = dialog.account;
                    self.add_one_cookie(serial, account, cookie, password);
                }
                _ => {
                    dialog.error = Some(refusal("That is not a cookie or username:password."));
                }
            },
            _ if dialog.account.is_some() => {
                dialog.error = Some(refusal("Paste one cookie to sign this account in again."));
            }
            _ => {
                dialog.cookie.clear();
                dialog.lines = found;
                dialog.busy = true;
                dialog.started = true;
                self.add_next_cookie(serial);
            }
        }
    }

    fn add_one_cookie(
        &mut self,
        serial: u64,
        account: Option<ram_core::AccountId>,
        cookie: SecretString,
        password: Option<SecretString>,
    ) {
        let engine = Arc::clone(&self.engine);
        let refused = account
            .is_none()
            .then(|| (cookie.clone(), password.clone()));
        self.background.write(async move {
            let done = match account {
                Some(id) => {
                    let done = engine.sign_in_pasted(id, cookie, password).await;
                    done.map(|()| id)
                }
                None => engine.add_pasted(cookie, password).await,
            };
            update(move |app| {
                let open = app.cookie_entry(serial).is_some();
                match done {
                    Err(error) if !matches!(error, EngineError::Vault(_)) => {
                        if let Some(dialog) = app.cookie_entry(serial) {
                            dialog.busy = false;
                            dialog.error = Some(error.explain());
                            if let Some((cookie, password)) = refused {
                                let label = "The pasted cookie";
                                dialog
                                    .anyway
                                    .keep(&error, label, None, cookie, password, None);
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

    /// One line at a time: one request, or one sign-in window. Closing the
    /// dialog leaves the rest unsent.
    pub(crate) fn add_next_cookie(&mut self, serial: u64) {
        let Some(dialog) = self.cookie_entry(serial) else {
            return;
        };
        let trying = |line: &CookieLine| matches!(line.outcome, Outcome::Trying);
        if dialog.lines.iter().any(trying) {
            return;
        }
        let next = dialog
            .lines
            .iter()
            .position(|line| matches!(line.outcome, Outcome::Waiting));
        if let Some(at) = next
            && dialog.lines[at].username.is_some()
        {
            return self.open_login_window(serial, at);
        }
        let Some((at, cookie)) = next.and_then(|at| Some((at, dialog.lines[at].cookie.clone()?)))
        else {
            dialog.busy = false;
            return;
        };
        dialog.lines[at].outcome = Outcome::Trying;
        let password = dialog.lines[at].password.clone();
        let known: Vec<_> = self.accounts.iter().map(|a| a.id).collect();
        let engine = Arc::clone(&self.engine);
        let refused = (cookie.clone(), password.clone());
        self.background.write(async move {
            let done = engine.add_pasted(cookie, password).await;
            update(move |app| {
                if let Err(error) = &done
                    && let Some(dialog) = app.cookie_entry(serial)
                {
                    let label = dialog.lines[at].label.clone();
                    let (cookie, password) = refused;
                    dialog
                        .anyway
                        .keep(error, &label, Some(at), cookie, password, None);
                }
                let limited = matches!(done, Err(EngineError::Api(ApiError::RateLimited { .. })));
                let outcome = match done {
                    Ok(id) => {
                        app.saved(Ok(()));
                        app.refetch();
                        Ok((app.name_of(id), known.contains(&id)))
                    }
                    Err(error) => {
                        let why = error.explain();
                        if matches!(error, EngineError::Vault(_)) {
                            app.saved::<()>(Err(error));
                            app.refetch();
                        }
                        Err(why)
                    }
                };
                let Some(dialog) = app.cookie_entry(serial) else {
                    return;
                };
                let line = &mut dialog.lines[at];
                match outcome {
                    Ok((name, renewed)) => {
                        line.cookie = None;
                        line.password = None;
                        line.outcome = Outcome::Added { name, renewed };
                    }
                    Err(why) if limited => {
                        line.outcome = Outcome::Waiting;
                        dialog.error = Some(why);
                        dialog.busy = false;
                        return;
                    }
                    Err(why) => {
                        line.cookie = None;
                        line.password = None;
                        line.outcome = Outcome::Failed(why.message);
                    }
                }
                app.add_next_cookie(serial);
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COOKIE: &str = "_|WARNING:-DO-NOT-SHARE-THIS.|_FAKE";
    const OTHER: &str = "_|WARNING:-DO-NOT-SHARE-THIS.|_FAKE2";

    fn read(text: &str) -> Vec<(Option<String>, Option<String>)> {
        let owned = |s: Option<SecretString>| s.map(|s| s.expose().clone());
        let lines = lines(text).into_iter();
        lines
            .map(|l| (owned(l.password), owned(l.cookie)))
            .collect()
    }

    fn cookie(value: &str) -> (Option<String>, Option<String>) {
        (None, Some(value.to_owned()))
    }

    fn with(password: &str, value: &str) -> (Option<String>, Option<String>) {
        (Some(password.to_owned()), Some(value.to_owned()))
    }

    #[test]
    fn the_three_forms_with_colons_and_spaces_in_passwords() {
        assert_eq!(read(COOKIE), [cookie(COOKIE)]);
        assert_eq!(read(&format!("zz_a:{COOKIE}")), [cookie(COOKIE)]);
        let line = format!("zz_a:p:a ss:{COOKIE}");
        assert_eq!(read(&line), [with("p:a ss", COOKIE)]);
        // A cookie from before the warning prefix.
        let bare = "F".repeat(120);
        assert_eq!(read(&format!("zz_a:pw:{bare}")), [with("pw", &bare)]);
    }

    #[test]
    fn username_and_password_lines_are_told_apart_from_cookies() {
        let hex = "A1".repeat(40);
        let long = "F".repeat(120);
        // (line, the username and password it is read as)
        let table = [
            ("zz_a:pw".to_owned(), Some(("zz_a", "pw"))),
            ("zz_a:p:a ss word".to_owned(), Some(("zz_a", "p:a ss word"))),
            ("zz_a:\"');x()//".to_owned(), Some(("zz_a", "\"');x()//"))),
            // A damaged cookie is never taken for a password.
            ("zz_a:_|WARNING:-cut off".to_owned(), None),
            ("zz_a:pw:_|warning-typo".to_owned(), None),
            ("zz_a:WARNING:-DO-NOT-SHARE".to_owned(), None),
            (format!("zz_a:{hex}"), None),
            (format!("zz_a:pw:{hex}"), None),
            // A whole cookie is a cookie.
            (format!("zz_a:{COOKIE}"), None),
            (format!("zz_a:pw:{long}"), None),
            ("_|WARNING:-cut".to_owned(), None),
            ("zz a:pw".to_owned(), None),
            ("zz:pw".to_owned(), None),
            ("name@example.invalid:pw".to_owned(), None),
            ("zz_a:".to_owned(), None),
            ("nonsense".to_owned(), None),
        ];
        for (text, expected) in table {
            let found: Vec<_> = lines(&text)
                .into_iter()
                .filter_map(|line| Some((line.username?, line.password?.expose().clone())))
                .collect();
            let expected: Vec<_> = expected
                .map(|(name, password)| (name.to_owned(), password.to_owned()))
                .into_iter()
                .collect();
            assert_eq!(found, expected, "{text}");
        }
        // The same name twice opens one window.
        let twice = lines("zz_a:one\nZZ_A:two");
        assert!(matches!(twice[1].outcome, Outcome::Failed(_)));
        assert_eq!(twice[1].username, None);
    }

    #[test]
    fn a_bad_line_stops_nothing_and_marks_and_repeats_are_handled() {
        let text =
            format!("\u{feff}  {COOKIE}  \r\n\r\nnonsense\u{1e}zz_b:pw:{OTHER}\nzz_a:{COOKIE}");
        let found = lines(&text);
        let labels: Vec<_> = found.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(labels, ["Line 1", "Line 2", "Line 3", "Line 4"]);
        let none = (None, None);
        assert_eq!(
            read(&text),
            [cookie(COOKIE), none.clone(), with("pw", OTHER), none]
        );
        for line in found {
            if let Outcome::Failed(why) = line.outcome {
                assert!(!why.contains("nonsense") && !why.contains("FAKE"), "{why}");
            }
        }
    }

    #[test]
    fn a_cookie_file_is_read_as_lines_and_refused_when_unusable() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let path = write(
            "cookies.txt",
            format!("\u{feff}  {COOKIE}  \r\n\r\nzz_b:pw:{OTHER}\n").as_bytes(),
        );
        let text = read_cookie_file(&path).unwrap();
        assert_eq!(read(text.expose()), [cookie(COOKIE), with("pw", OTHER)]);
        assert!(read_cookie_file(&dir.path().join("missing.txt")).is_err());
        assert!(read_cookie_file(&write("empty.txt", b"  \r\n")).is_err());
        assert!(read_cookie_file(&write("binary.bin", &[0xff, 0xfe, 0x00])).is_err());
        let big = vec![b'a'; (MOST_FILE_BYTES + 1) as usize];
        let why = read_cookie_file(&write("big.txt", &big)).unwrap_err();
        assert!(why.message.contains("too large"), "{}", why.message);
        assert!(!why.message.contains("aaaa"));
    }
}
