//! `username:password` lines, with stand-ins for the sign-in windows.

use ram_browser::{BrowserError, SignIn};
use tokio::sync::oneshot;

use super::*;
use crate::paste::{MOST_LOGINS, Outcome};

type Answer = oneshot::Sender<Result<SignIn, BrowserError>>;

/// The windows asked for: the username typed, and how to end each one.
#[derive(Clone, Default)]
struct Windows(Arc<Mutex<Asked>>);

type Asked = Vec<(String, Option<Answer>)>;

impl Windows {
    fn attach(&self, rig: &mut Rig) {
        let windows = self.clone();
        rig.app().access.windows = Some(Arc::new(move |name| {
            let (answer, ended) = oneshot::channel();
            windows.0.lock().unwrap().push((name, Some(answer)));
            ended
        }));
    }

    fn names(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().map(|w| w.0.clone()).collect()
    }

    fn end(&self, at: usize, how: Result<SignIn, BrowserError>) {
        let answer = self.0.lock().unwrap()[at].1.take().unwrap();
        answer.send(how).unwrap();
    }

    fn closed_by_the_app(&self, at: usize) -> bool {
        self.0.lock().unwrap()[at]
            .1
            .as_ref()
            .is_some_and(Answer::is_closed)
    }
}

/// Signs in as the user of a sample account.
fn cookie(user: u64) -> Result<SignIn, BrowserError> {
    Ok(SignIn::Cookie(format!("FAKE-COOKIE-{user}").into()))
}

fn setup(text: &str) -> (Rig, Windows) {
    let mut rig = Rig::new();
    let windows = Windows::default();
    windows.attach(&mut rig);
    rig.app().open_cookie(None);
    let Some(Dialog::Cookie(dialog)) = &mut rig.app().dialog else {
        panic!("no cookie dialog");
    };
    text.clone_into(&mut dialog.cookie.0);
    rig.app().submit_cookie();
    rig.settle();
    (rig, windows)
}

fn outcomes(rig: &mut Rig) -> Vec<&'static str> {
    let Some(Dialog::Cookie(dialog)) = &rig.app().dialog else {
        panic!("no cookie dialog");
    };
    dialog
        .lines
        .iter()
        .map(|line| match line.outcome {
            Outcome::Waiting => "waiting",
            Outcome::Trying => "trying",
            Outcome::Added { .. } => "added",
            Outcome::Failed(_) => "failed",
        })
        .collect()
}

fn password_of(rig: &Rig, name: &str) -> Option<String> {
    let data = rig.vault.open(&VaultKey::WindowsUser).unwrap();
    let record = data.accounts.iter().find(|r| r.account.username == name);
    record
        .unwrap()
        .password
        .as_ref()
        .map(|p| p.expose().clone())
}

#[test]
fn lines_are_shown_as_read_and_nothing_starts_by_itself() {
    let (mut rig, windows) = setup("zz_alpha:hunter2\nzz_bravo:_|WARNING-cut");
    rig.advance(Duration::from_secs(600));
    assert!(windows.names().is_empty());
    assert!(rig.shows("Nothing has started"));
    let painted = rig.painted();
    assert!(painted.contains("Sign-in window for zz_alpha"), "{painted}");
    assert!(
        painted.contains("Not a cookie or username:password"),
        "{painted}"
    );
    assert!(!painted.contains("hunter2"), "{painted}");
}

#[test]
fn one_window_at_a_time_and_the_next_only_after_a_sign_in() {
    let (mut rig, windows) = setup("zz_alpha:one\nzz_bravo:two");
    rig.click("Start");
    rig.turn();
    let Some(Dialog::Cookie(dialog)) = &rig.app().dialog else {
        panic!("no cookie dialog");
    };
    let serial = dialog.serial;
    // Neither another press nor the queue opens a second one.
    rig.app().submit_cookie();
    rig.app().add_next_cookie(serial);
    rig.advance(Duration::from_secs(600));
    assert_eq!(windows.names(), ["zz_alpha"]);
    assert_eq!(rig.count("validate"), 0);

    windows.end(0, cookie(1001));
    rig.wait(|_| windows.names().len() == 2);
    assert_eq!(outcomes(&mut rig), ["added", "trying"]);
    assert!(!rig.painted().contains("one\n"));
}

#[test]
fn nothing_moves_on_after_a_failure() {
    let (mut rig, windows) = setup("zz_alpha:one\nzz_bravo:two\nzz_charlie:three");
    rig.click("Start");
    rig.turn();
    windows.end(0, Ok(SignIn::Closed));
    rig.settle();
    rig.advance(Duration::from_secs(600));
    assert_eq!(windows.names().len(), 1);
    assert_eq!(outcomes(&mut rig), ["failed", "waiting", "waiting"]);

    // A window that cannot be opened keeps its line.
    rig.click("Try the rest");
    rig.turn();
    windows.end(1, Err(BrowserError::BrowserCrashed));
    rig.settle();
    rig.advance(Duration::from_secs(600));
    assert_eq!(windows.names().len(), 2);
    assert_eq!(outcomes(&mut rig), ["failed", "waiting", "waiting"]);

    // A sign-in Roblox does not accept.
    rig.click("Try the rest");
    rig.turn();
    windows.end(2, cookie(555));
    rig.wait(|app| matches!(&app.dialog, Some(Dialog::Cookie(d)) if !d.busy));
    assert_eq!(windows.names().len(), 3);
    assert_eq!(outcomes(&mut rig), ["failed", "failed", "waiting"]);
}

#[test]
fn skip_closes_the_window_and_stop_ends_the_list() {
    let (mut rig, windows) = setup("zz_alpha:one\nzz_bravo:two\nzz_charlie:three");
    rig.click("Start");
    rig.turn();
    rig.click("Skip");
    rig.turn();
    assert!(windows.closed_by_the_app(0));
    assert_eq!(windows.names(), ["zz_alpha", "zz_bravo"]);
    assert_eq!(outcomes(&mut rig), ["failed", "trying", "waiting"]);
    rig.click("Stop");
    rig.turn();
    assert!(rig.app().dialog.is_none());
    assert!(windows.closed_by_the_app(1));
    assert_eq!(windows.names().len(), 2);
}

#[test]
fn another_user_is_asked_about_and_the_password_is_not_kept() {
    for add in [true, false] {
        let (mut rig, windows) = setup("zz_alpha:one");
        rig.app().editing.general.save_passwords = true;
        rig.app().commit_settings();
        rig.click("Start");
        rig.turn();
        windows.end(0, cookie(1002));
        rig.wait(|app| matches!(&app.dialog, Some(Dialog::Cookie(d)) if d.other.is_some()));
        assert!(rig.shows("You signed in as zz_bravo, not zz_alpha."));
        assert_eq!(outcomes(&mut rig), ["trying"]);
        rig.click(if add { "Add it" } else { "Skip" });
        rig.settle();
        assert_eq!(outcomes(&mut rig), [if add { "added" } else { "failed" }]);
        assert_eq!(password_of(&rig, "zz_bravo"), None);
    }
}

#[test]
fn the_password_is_kept_only_when_saving_passwords_is_on() {
    for save in [false, true] {
        let (mut rig, windows) = setup("ZZ_Alpha:p:a ss");
        rig.app().editing.general.save_passwords = save;
        rig.app().commit_settings();
        rig.click("Start");
        rig.turn();
        windows.end(0, cookie(1001));
        rig.wait(|app| matches!(&app.dialog, Some(Dialog::Cookie(d)) if !d.busy));
        assert_eq!(outcomes(&mut rig), ["added"]);
        let kept = password_of(&rig, "zz_alpha");
        assert_eq!(kept, save.then(|| "p:a ss".to_owned()));
    }
}

#[test]
fn more_than_twenty_lines_are_refused() {
    let text: Vec<_> = (0..=MOST_LOGINS).map(|n| format!("zz_{n:02}:pw")).collect();
    let (mut rig, windows) = setup(&text.join("\n"));
    assert!(rig.shows("That is 21 username:password lines. 20 is the most."));
    assert!(windows.names().is_empty());
    let Some(Dialog::Cookie(dialog)) = &rig.app().dialog else {
        panic!("no cookie dialog");
    };
    assert!(dialog.lines.is_empty());
}
