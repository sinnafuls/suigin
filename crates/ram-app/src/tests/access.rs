//! Browser windows, pictures, cookies, secrets, the palette and the damaged file.

use ram_browser::BrowserHost;

use super::*;
use crate::clipboard::SecretKind;
use crate::paste::{CookieLine, Outcome};
use crate::pictures::decode;

// ------------------------------------------- cookies, secrets and the palette

fn cookie_of(user: u64) -> String {
    format!("_|WARNING:-FAKE-COOKIE-{user}")
}

fn outcomes(app: &App) -> Vec<&'static str> {
    let Some(Dialog::Cookie(dialog)) = &app.dialog else {
        panic!("no cookie dialog");
    };
    let word = |line: &CookieLine| match line.outcome {
        Outcome::Waiting => "waiting",
        Outcome::Trying => "trying",
        Outcome::Added { .. } => "added",
        Outcome::Failed(_) => "failed",
    };
    dialog.lines.iter().map(word).collect()
}

fn paste(rig: &mut Rig, text: &str) {
    rig.app().open_cookie(None);
    let Some(Dialog::Cookie(dialog)) = &mut rig.app().dialog else {
        panic!("no cookie dialog");
    };
    text.clone_into(&mut dialog.cookie.0);
    rig.app().submit_cookie();
}

#[test]
fn pasted_cookies_are_tried_one_by_one_and_passwords_are_never_sent() {
    let mut rig = Rig::new();
    // A one-line field has turned the line breaks into spaces.
    let text = format!("zz_alpha:hunter2 {}  {}", cookie_of(1001), cookie_of(1002));
    paste(&mut rig, &text);
    rig.settle();
    assert_eq!(outcomes(rig.app()), ["failed", "added", "added"]);
    assert_eq!(rig.count("validate"), 2);
    assert!(!rig.painted().contains("hunter2"), "{}", rig.painted());
    assert!(!rig.painted().contains("FAKE"), "{}", rig.painted());
}

#[test]
fn a_rate_limit_stops_the_paste_and_keeps_the_rest() {
    let mut rig = Rig::new();
    rig.api
        .fail_next(ApiError::RateLimited { retry_after: None });
    paste(
        &mut rig,
        &format!("{} {}", cookie_of(1001), cookie_of(1002)),
    );
    rig.settle();
    assert_eq!(outcomes(rig.app()), ["waiting", "waiting"]);
    assert_eq!(rig.count("validate"), 1);

    rig.app().submit_cookie();
    rig.settle();
    assert_eq!(outcomes(rig.app()), ["added", "added"]);
}

#[test]
fn a_copied_cookie_needs_a_confirmation_and_is_cleared_after_a_minute() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.app().dialog = Some(Dialog::Secret(id, SecretKind::Cookie));
    rig.turn();
    rig.turn();
    assert!(focused(&rig, "Cancel"));
    assert_eq!(*rig.clipboard.lock().unwrap(), "");
    rig.click("Copy cookie");
    // The timer starts when the runtime first sees it.
    rig.turn();
    assert!(rig.clipboard.lock().unwrap().starts_with("FAKE-COOKIE"));
    rig.advance(Duration::from_secs(59));
    assert!(!rig.clipboard.lock().unwrap().is_empty());
    rig.advance(Duration::from_secs(2));
    assert_eq!(*rig.clipboard.lock().unwrap(), "");
}

#[test]
fn something_copied_since_is_left_on_the_clipboard() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.app().copy_secret(id, SecretKind::Cookie);
    // The timer starts when the runtime first sees it.
    rig.turn();
    "other".clone_into(&mut rig.clipboard.lock().unwrap());
    rig.advance(Duration::from_secs(61));
    assert_eq!(*rig.clipboard.lock().unwrap(), "other");
}

#[test]
fn the_palette_neither_matches_nor_shows_hidden_usernames() {
    let mut rig = Rig::new();
    let found = |rig: &mut Rig, query: &str| {
        rig.app().open_palette();
        if let Some(Dialog::Palette(palette)) = &mut rig.app().dialog {
            query.clone_into(&mut palette.query);
        }
        rig.turn();
        rig.turn();
        rig.painted()
    };
    assert!(found(&mut rig, "delta").contains("zz_delta"));

    rig.app().settings.general.hide_usernames = true;
    let shown = found(&mut rig, "delta");
    assert!(shown.contains("Nothing matches"), "{shown}");
    assert!(!found(&mut rig, "").contains("zz_"));
}

#[test]
fn only_small_png_pictures_are_decoded() {
    let picture = |width: u32, height: u32| {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        let pixels = vec![200; (width * height * 3) as usize];
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        bytes
    };
    let image = decode(&picture(48, 40)).unwrap();
    assert_eq!(image.resolution(), [48, 40]);
    assert!(decode(&picture(513, 1)).is_none());
    assert!(decode(b"<svg/>").is_none());
    assert!(decode(&picture(48, 40)[..40]).is_none());
}

#[test]
fn a_damaged_file_shows_the_backups_and_is_not_written() {
    let vault = Arc::new(FlakyVault::default());
    let data = VaultData {
        accounts: sample(),
        ..VaultData::default()
    };
    for _ in 0..2 {
        vault.save(&data, &VaultKey::WindowsUser).unwrap();
    }
    vault.damaged.store(true, Ordering::SeqCst);
    let mut rig = Rig::open(vault);
    rig.wait(|app| matches!(app.phase, Phase::Damaged(_)) && app.backups.is_some());
    assert!(rig.shows("Your account file is damaged"));
    assert!(!rig.app().backups.as_ref().unwrap().is_empty());
    assert_eq!(rig.vault.saves.load(Ordering::SeqCst), 2);
}

#[test]
fn a_missing_browser_helper_is_reported_with_a_next_step() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    let folder = std::env::temp_dir().join("suigin-test-no-browser");
    let helper = folder.join("no-such-helper.exe");
    rig.app().platform.browser = Some(BrowserHost::new(&folder, Some(helper)));
    rig.app().open_browser(id, "https://www.roblox.com/home");
    rig.wait(|app| !app.notices.is_empty());
    assert!(!rig.painted().contains("FAKE-COOKIE"));

    rig.app().open_browser_sign_in(None);
    rig.app().start_browser_sign_in();
    rig.wait(|app| matches!(&app.dialog, Some(Dialog::Browser(d)) if d.error.is_some()));
}

#[test]
fn ctrl_k_picks_an_account_with_the_keyboard_alone() {
    use egui::{Key, Modifiers};
    let mut rig = Rig::new();
    press(&mut rig, Modifiers::CTRL, Key::K);
    assert!(matches!(rig.app().dialog, Some(Dialog::Palette(_))));
    press(&mut rig, Modifiers::NONE, Key::ArrowDown);
    press(&mut rig, Modifiers::NONE, Key::Enter);
    assert!(rig.app().dialog.is_none());
    let picked = rig.app().selection.only();
    assert_eq!(picked, Some(rig.id(1)));
}

#[test]
fn the_copy_menu_only_asks_before_a_secret_is_copied() {
    let mut rig = Rig::new();
    let id = rig.id(0);
    rig.app().selection.set(id);
    rig.app().row_menu = true;
    rig.turn();
    rig.turn();
    rig.click("Copy");
    rig.turn();
    rig.click("Session cookie\u{2026}");
    assert!(matches!(
        rig.app().dialog,
        Some(Dialog::Secret(of, SecretKind::Cookie)) if of == id
    ));
    assert_eq!(*rig.clipboard.lock().unwrap(), "");
}

#[test]
fn cookies_from_a_chosen_file_wait_for_sign_in_then_are_added() {
    let mut rig = Rig::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cookies.txt");
    std::fs::write(
        &path,
        format!("{}\r\n{}\r\n", cookie_of(1003), cookie_of(1004)),
    )
    .unwrap();
    let chosen = path.clone();
    rig.app().platform.pick_cookie_file = Arc::new(move || Some(chosen.clone()));
    rig.app().open_cookie(None);
    rig.turn();
    rig.turn();
    rig.click("From a file\u{2026}");
    rig.wait(|app| matches!(&app.dialog, Some(Dialog::Cookie(d)) if !d.cookie.0.is_empty()));
    assert_eq!(rig.count("validate"), 0);
    assert!(!rig.painted().contains("FAKE"));
    rig.click("Sign in");
    rig.settle();
    assert_eq!(outcomes(rig.app()), ["added", "added"]);
    assert_eq!(rig.count("validate"), 2);
}
