use std::cell::RefCell;

use super::*;

#[derive(Default)]
struct App {
    on: RefCell<bool>,
    done: RefCell<Vec<&'static str>>,
}

impl AppControl for App {
    fn running(&self) -> Result<bool, &'static str> {
        Ok(*self.on.borrow())
    }
    fn start(&self) -> Result<(), &'static str> {
        self.done.borrow_mut().push("start");
        Ok(())
    }
    fn stop(&self) -> Result<(), &'static str> {
        self.done.borrow_mut().push("stop");
        Ok(())
    }
}

const TOKEN: [u8; TOKEN_BYTES] = [7; TOKEN_BYTES];

fn gate() -> Gate {
    Gate::new(Zeroizing::new(TOKEN.to_vec()))
}

fn request(token: &str, id: &str, action: &str) -> Vec<u8> {
    format!(r#"{{"token":"{token}","command_id":"{id}","action":"{action}"}}"#).into_bytes()
}

#[test]
fn nothing_is_done_without_the_token() {
    let good = hex(&TOKEN);
    let mut longer = good.to_string();
    longer.push('0');
    let extra = format!(
        r#"{{"token":"{}","command_id":"a","action":"start_app","exe":"C:\\x.exe"}}"#,
        *good
    );
    for bytes in [
        request("", "a", "start_app"),
        request(&good[..63], "a", "start_app"),
        request(&longer, "a", "start_app"),
        request(&"0".repeat(64), "a", "stop_app"),
        // A request cannot name a program.
        extra.into_bytes(),
        request(&good, "a", "run"),
        request(&good, "", "start_app"),
        b"not json".to_vec(),
        vec![b' '; LARGEST + 1],
    ] {
        let (app, mut gate) = (App::default(), gate());
        let (answer, _) = gate.handle(&bytes, Instant::now(), &app);
        assert_eq!(answer.status, Status::Failed);
        assert!(app.done.borrow().is_empty());
    }
}

#[test]
fn an_empty_installed_token_accepts_nobody() {
    let mut gate = Gate::new(Zeroizing::new(Vec::new()));
    let (answer, _) = gate.handle(
        &request("", "a", "stop_app"),
        Instant::now(),
        &App::default(),
    );
    assert_eq!(answer.status, Status::Failed);
}

#[test]
fn a_repeated_command_id_is_ignored() {
    let (app, mut gate) = (App::default(), gate());
    let bytes = request(&hex(&TOKEN), "a", "stop_app");
    assert_eq!(
        gate.handle(&bytes, Instant::now(), &app).0.status,
        Status::Ok
    );
    assert_eq!(
        gate.handle(&bytes, Instant::now(), &app).0.status,
        Status::Ignored
    );
    assert_eq!(*app.done.borrow(), ["stop"]);
}

#[test]
fn launches_are_three_seconds_apart() {
    let (app, mut gate) = (App::default(), gate());
    let token = hex(&TOKEN);
    let start = Instant::now();
    for (id, after, expected) in [
        ("a", 0, Status::Ok),
        ("b", 2, Status::Ignored),
        ("c", 3, Status::Ok),
    ] {
        let bytes = request(&token, id, "start_app");
        let at = start + Duration::from_secs(after);
        assert_eq!(gate.handle(&bytes, at, &app).0.status, expected, "{id}");
    }
    assert_eq!(app.done.borrow().len(), 2);
    *app.on.borrow_mut() = true;
    let bytes = request(&token, "d", "start_app");
    let (answer, _) = gate.handle(&bytes, start + Duration::from_secs(9), &app);
    assert_eq!(answer.detail, "already running");
    assert_eq!(app.done.borrow().len(), 2);
}
