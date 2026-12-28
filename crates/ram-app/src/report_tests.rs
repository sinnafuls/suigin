use tracing_subscriber::layer::SubscriberExt;

use super::*;

/// One fake of every kind of secret.
const SECRETS: [&str; 15] = [
    "http://fakeproxyuser:fakeproxypass@proxy.example:8080",
    "FAKE-SERVICE-TOKEN-4567",
    "https://reports.example/FAKE-PATH",
    "_|WARNING:-DO-NOT-SHARE-THIS.--FAKE-COOKIE",
    "FAKE-AUTH-TICKET",
    "hunter2-fake-password",
    "FAKE-API-TOKEN-0123",
    "https://discord.com/api/webhooks/123/FAKE-HOOK",
    "FAKE-PRIVATE-SERVER-CODE",
    "https://www.roblox.com/games/1?privateServerLinkCode=FAKE",
    "fake_username",
    "9000000123",
    r"C:\Users\FakeWindowsName\AppData",
    "FakeWindowsName",
    "FakeDisplayName",
];

#[test]
fn no_secret_in_a_log_line_reaches_the_report() {
    let subscriber = tracing_subscriber::registry().with(Recent);
    tracing::subscriber::with_default(subscriber, || {
        for secret in SECRETS {
            // As a field, as a panic's place and written into the sentence.
            tracing::warn!(
                cookie = secret,
                error = %secret,
                user = ?secret,
                "session check failed"
            );
            tracing::error!(place = Some(secret), "internal error");
            tracing::error!("could not use {secret}");
            tracing::warn!("{secret}");
            tracing::warn!(target: "ram_engine::fake", "{}", secret);
            // Another crate's words are not ours to vouch for.
            tracing::error!(target: "reqwest", "{secret}");
        }
        tracing::error!(
            place = Some(r"crates\ram-app\src\app.rs:1:2"),
            "internal error"
        );
    });
    // What would be posted is made of the same entries.
    let sent = batch("build 1.2", &take_unsent());
    for secret in SECRETS {
        let quoted = serde_json::to_string(secret).unwrap();
        assert!(!sent.contains(secret), "{secret} in {sent}");
        assert!(
            !sent.contains(quoted.trim_matches('"')),
            "{secret} in {sent}"
        );
    }
    assert!(sent.contains("session check failed"), "{sent}");
    assert!(take_unsent().is_empty());
    let report = text("build 1.2");
    for secret in SECRETS {
        assert!(!report.contains(secret), "{secret} in {report}");
    }
    assert!(report.contains("session check failed"), "{report}");
    assert!(
        report.contains(r"(at crates\ram-app\src\app.rs:1:2)"),
        "{report}"
    );
    assert!(!report.contains("reqwest"), "{report}");
}

#[test]
fn the_report_is_capped_and_keeps_the_newest() {
    let lines: Vec<String> = (0..2000).map(|n| format!("entry {n:05}")).collect();
    let report = compose("build 1.2", &lines);
    assert!(report.len() <= MAX_BYTES, "{}", report.len());
    assert!(report.contains("entry 01999") && !report.contains("entry 00000"));
    assert!(report.starts_with("Suigin "));
    assert!(compose("build 1.2", &[]).ends_with("none\n"));
}

#[test]
fn the_queue_of_unsent_entries_is_bounded() {
    let queue = Mutex::new(VecDeque::new());
    for n in 0..KEPT + 20 {
        keep(&queue, format!("entry {n}"));
    }
    let queue = queue.into_inner().unwrap();
    assert_eq!(queue.len(), KEPT);
    assert_eq!(queue.front().map(String::as_str), Some("entry 20"));
}
