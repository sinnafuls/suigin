use std::fs;
use std::path::PathBuf;

use proptest::prelude::*;
use time::macros::datetime;
use windows_sys::Win32::Security::Cryptography::CRYPTPROTECT_LOCAL_MACHINE;

use super::*;

const PLAIN: &[u8] = include_bytes!("../../../../docs/legacy-vectors/plain.AccountData.json");
const PASSWORD_1: &[u8] =
    include_bytes!("../../../../docs/legacy-vectors/password1.AccountData.json");
const PASSWORD_2: &[u8] =
    include_bytes!("../../../../docs/legacy-vectors/password2.AccountData.json");

fn folder(files: &[(&str, &[u8])]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in files {
        fs::write(dir.path().join(name), bytes).unwrap();
    }
    let path = dir.path().join("AccountData.json");
    (dir, path)
}

fn preview(bytes: &[u8], password: Option<&str>) -> Result<ImportPreview, VaultError> {
    let (_dir, path) = folder(&[("AccountData.json", bytes)]);
    let password = password.map(SecretString::from);
    LegacyFiles::new().preview(&path, password.as_ref())
}

fn check_vector_accounts(found: &ImportPreview) {
    assert_eq!(found.problems, []);
    let [one, two] = &found.data.accounts[..] else {
        panic!("expected two accounts");
    };
    let secret = |s: &Option<SecretString>| s.as_ref().map(|s| s.expose().clone());

    let a = &one.account;
    assert_eq!((a.username.as_str(), a.user_id), ("FakeUserOne", UserId(1)));
    assert_eq!(secret(&one.cookie).as_deref(), Some("FAKE-COOKIE-1"));
    assert_eq!(secret(&one.password), None);
    assert_eq!(a.group, "Default");
    assert_eq!(
        a.browser_tracker_id,
        Some(BrowserTrackerId(100_000_000_001))
    );
    assert_eq!(
        a.last_used,
        Some(datetime!(2024-01-02 03:04:05.1234567 UTC))
    );
    assert_eq!(a.last_refresh_attempt, None);
    assert_eq!(a.saved_target, None);

    let b = &two.account;
    assert_eq!((b.username.as_str(), b.user_id), ("FakeUserTwo", UserId(2)));
    assert_eq!(secret(&two.cookie).as_deref(), Some("FAKE-COOKIE-2"));
    assert_eq!(secret(&two.password).as_deref(), Some("FAKE-PASSWORD"));
    assert_eq!(b.group, "1 Alts");
    assert_eq!(b.alias, "Zoë ✓");
    assert_eq!(b.description, "line1\nline2");
    assert_eq!(b.last_used, Some(datetime!(2024-06-07 08:09:10 UTC)));
    assert_eq!(b.browser_tracker_id, None);
    assert_eq!(
        b.saved_target,
        Some(JoinTarget::Place {
            place: PlaceId(1818)
        })
    );
    assert!(b.fields.is_empty());
    assert_ne!(a.id, b.id);
    assert!(!format!("{found:?}").contains("FAKE-"));
}

#[test]
fn every_vector_gives_the_expected_accounts() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../../../../docs/legacy-vectors/vectors.json")).unwrap();
    check_vector_accounts(&preview(PLAIN, None).unwrap());
    for (bytes, index) in [(PASSWORD_1, 0), (PASSWORD_2, 1)] {
        let password = vectors["vectors"][index]["password"].as_str().unwrap();
        check_vector_accounts(&preview(bytes, Some(password)).unwrap());
    }
}

#[test]
fn wrong_and_missing_passwords() {
    let wrong = preview(PASSWORD_1, Some("FAKE-WRONG")).unwrap_err();
    assert!(matches!(wrong, VaultError::Decrypt));
    assert!(!format!("{wrong:?} {wrong}").contains("FAKE"));
    assert!(matches!(
        preview(PASSWORD_1, None),
        Err(VaultError::PasswordRequired)
    ));
    let (_dir, path) = folder(&[("AccountData.json", PASSWORD_1)]);
    assert!(LegacyFiles::new().needs_password(&path).unwrap());
    let (_dir, path) = folder(&[("AccountData.json", b"[]")]);
    assert!(!LegacyFiles::new().needs_password(&path).unwrap());
}

#[test]
fn every_cut_of_a_locked_file_is_an_error() {
    // Only the cuts that fail before the slow key derivation, plus one after it.
    for length in 64..120 {
        assert!(
            matches!(
                preview(&PASSWORD_1[..length], Some("test1234")),
                Err(VaultError::Corrupt(_))
            ),
            "length {length}"
        );
    }
    assert!(matches!(
        preview(&PASSWORD_1[..PASSWORD_1.len() - 1], Some("test1234")),
        Err(VaultError::Decrypt)
    ));
}

#[test]
fn derived_key_matches_the_recorded_one() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../../../../docs/legacy-vectors/vectors.json")).unwrap();
    let hex = |value: &serde_json::Value| {
        let text = value.as_str().unwrap();
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect::<Vec<u8>>()
    };
    let vector = &vectors["vectors"][1];
    let key = legacy_key(
        vector["password"].as_str().unwrap(),
        &hex(&vector["salt_hex"]),
    )
    .unwrap();
    assert_eq!(key.to_vec(), hex(&vector["argon2i13_key_hex"]));
}

#[test]
fn dpapi_files_of_both_scopes_open() {
    for flags in [CRYPTPROTECT_LOCAL_MACHINE, 0] {
        let blob = win::protect(PLAIN, ENTROPY, flags).unwrap();
        check_vector_accounts(&preview(&blob, None).unwrap());
    }
}

#[test]
fn dpapi_with_other_entropy_is_reported() {
    let mut entropy = *ENTROPY;
    entropy[0] ^= 1;
    let blob = win::protect(PLAIN, &entropy, CRYPTPROTECT_LOCAL_MACHINE).unwrap();
    assert!(matches!(
        preview(&blob, None),
        Err(VaultError::WrongUserOrPc)
    ));
}

#[test]
fn empty_and_unreadable_files() {
    for empty in [&b""[..], b"[]", b"\xef\xbb\xbf[]"] {
        let found = preview(empty, None).unwrap();
        assert!(found.data.accounts.is_empty());
        assert_eq!(found.problems.len(), 1);
    }
    for junk in [&b"x"[..], b"{}", b"[", b"FAKE-COOKIE-1"] {
        let error = preview(junk, None).unwrap_err();
        assert!(matches!(error, VaultError::Corrupt(_)));
        assert!(!format!("{error:?} {error}").contains("FAKE"));
    }
}

#[test]
fn one_bad_account_does_not_stop_the_rest() {
    let json = br#"[
        42,
        ["FAKE-COOKIE-9"],
        {"Username":"FAKE-PASSWORD is not a name","SecurityToken":17},
        {"Username":"Broken","SecurityToken":"FAKE-COOKIE-3","UserID":"FAKE-ID",
         "LastUse":"FAKE-DATE","Fields":"FAKE-FIELDS","Group":null,"Alias":null},
        {"Username":"NoCookie","Password":["FAKE-PASSWORD"]},
        {"Username":"Good","SecurityToken":"FAKE-COOKIE-4","Region":"eu","Extra":1,
         "LastUse":"2024-01-02T03:04:05+02:00",
         "Fields":{"SavedPlaceId":"5","SavedJobId":"FAKE-LINK?privateServerLinkCode=abc123&x=1",
                   "Window_Position_X":"-8","Window_Position_Y":"0",
                   "Window_Width":"800","Window_Height":"600",
                   "NoCookieRefresh":"True","mine":7}}
    ]"#;
    let found = preview(json, None).unwrap();
    let names: Vec<_> = found
        .data
        .accounts
        .iter()
        .map(|r| r.account.username.as_str())
        .collect();
    assert_eq!(
        names,
        ["FAKE-PASSWORD is not a name", "Broken", "NoCookie", "Good"]
    );
    let problems = format!("{:?}", found.problems);
    assert!(!problems.contains("FAKE"), "{problems}");
    for expected in [
        "account 1",
        "account 2",
        "account 3",
        "Broken",
        "UserID",
        "LastUse",
        "Fields",
        "NoCookie",
        "Password",
    ] {
        assert!(problems.contains(expected), "{expected} in {problems}");
    }

    let good = &found.data.accounts[3].account;
    assert_eq!(good.fields["Region"], "eu");
    assert_eq!(good.fields["mine"], "7");
    assert_eq!(good.fields.len(), 2);
    assert!(good.skip_auto_refresh);
    assert_eq!(good.last_used, Some(datetime!(2024-01-02 03:04:05 +02:00)));
    assert_eq!(
        good.window,
        Some(WindowRect {
            x: -8,
            y: 0,
            width: 800,
            height: 600
        })
    );
    assert_eq!(
        good.saved_target,
        Some(JoinTarget::PrivateServer {
            place: PlaceId(5),
            link_code: PrivateCode("abc123".into()),
            access_code: None,
        })
    );
}

const SETTINGS: &[u8] = b"\xef\xbb\xbf# comment\r\n[General]\r\n\
    AccountJoinDelay=12\r\nHideUsernames=True\r\nMaxRecentGames=junk\r\n\
    UnlockFPS=true\r\nEnableMultiRbx=true\r\nSavePasswords=false\r\n\
    [Developer]\r\nEnableWebServer=true\r\n\
    [WebServer]\r\nWebServerPort=8000\r\nPassword=FAKE-API-PASSWORD\r\nAllowGetCookie=true\r\n\
    [Watcher]\r\nEnabled=true\r\nExitIfNoConnection=true\r\n\
    [Prompts]\r\n0123456789abcdef0123456789abcdef=true\r\n";

const THEME: &[u8] = b"[RBX Alt Manager]\nFormsBG=#FFFFFF\nFormsFG=#102030\nButtonsBC=red\n";

const RECENT: &[u8] = br#"[{"Details":{"placeId":1818,"name":"Fake Place"},"ImageUrl":null},
    {"Details":null}]"#;

const FAVOURITES: &[u8] = br#"[{"Name":"Fav","PlaceID":7,"PrivateServer":""},
    {"Name":"Srv","PlaceID":8,"PrivateServer":"11111111-2222-3333-4444-555555555555"},
    {"Name":"Odd","PlaceID":9,"PrivateServer":"FAKE-NONSENSE"}]"#;

fn full_folder() -> (tempfile::TempDir, PathBuf) {
    folder(&[
        ("AccountData.json", PLAIN),
        ("RAMSettings.ini", SETTINGS),
        ("RAMTheme.ini", THEME),
        ("RecentGames.json", RECENT),
        ("FavoriteGames.json", FAVOURITES),
    ])
}

#[test]
fn files_beside_the_accounts_are_mapped_with_risky_features_off() {
    let (_dir, path) = full_folder();
    let found = LegacyFiles::new().preview(&path, None).unwrap();
    let settings = &found.data.settings;
    assert_eq!(settings.launch.delay.as_secs(), 12);
    assert_eq!(settings.launch.fps_cap, Some(120));
    assert!(settings.general.hide_usernames);
    assert!(!settings.general.save_passwords);
    assert_eq!(settings.general.max_recent_games, 8);
    assert_eq!(settings.api.port, 8000);
    assert_eq!(
        settings.watch.close_disconnected_after.unwrap().as_secs(),
        60
    );
    assert!(!settings.launch.multi_instance);
    assert!(!settings.launch.multi_instance_risk_accepted);
    assert!(!settings.api.enabled);
    assert!(settings.api.scopes.is_empty());
    assert!(found.data.secrets.api_token.is_none());

    assert!(!settings.theme.dark);
    assert_eq!(settings.theme.background.0, 0xFFFFFF);
    assert_eq!(settings.theme.text.0, 0x102030);

    assert_eq!(found.data.recent.len(), 1);
    assert_eq!(found.data.recent[0].place, PlaceId(1818));
    assert_eq!(found.data.favourites.len(), 3);
    assert!(matches!(
        found.data.favourites[1].target,
        JoinTarget::Server { .. }
    ));

    let problems = format!("{:?}", found.problems);
    assert!(!problems.contains("FAKE"), "{problems}");
    for expected in [
        "multi-instance",
        "local API",
        "cookie access",
        "ButtonsBC",
        "RecentGames.json: entry 2",
        "FavoriteGames.json: entry 3",
    ] {
        assert!(problems.contains(expected), "{expected} in {problems}");
    }
    assert_eq!(found.problems.len(), 6, "{problems}");
}

#[test]
fn region_text_is_imported_and_the_feature_stays_off() {
    // (the address in the file, the one taken, whether it is reported)
    for (address, taken, reported) in [
        (
            "https://lookup.example/<ip>",
            "https://lookup.example/<ip>",
            false,
        ),
        // The original's default, which is plain http.
        ("http://ip-api.com/json/<ip>", "", false),
        ("http://lookup.example/<ip>", "", true),
        ("https://lookup.example/", "", true),
    ] {
        let ini = format!("[General]\r\nIPApiLink={address}\r\nServerRegionFormat=<country>\r\n");
        let (_dir, path) = folder(&[
            ("AccountData.json", PLAIN),
            ("RAMSettings.ini", ini.as_bytes()),
        ]);
        let found = LegacyFiles::new().preview(&path, None).unwrap();
        let regions = &found.data.settings.regions;
        assert_eq!(regions.lookup_address, taken, "{address}");
        assert_eq!(regions.format, "<country>");
        assert!(!regions.enabled && !regions.notice_accepted);
        let problems = format!("{:?}", found.problems);
        assert_eq!(
            problems.contains("IP lookup address"),
            reported,
            "{problems}"
        );
    }
}

#[test]
fn source_files_are_only_read() {
    let (dir, path) = full_folder();
    let snapshot = || {
        let mut files: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| {
                let path = entry.unwrap().path();
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                (path.clone(), fs::read(path).unwrap(), modified)
            })
            .collect();
        files.sort();
        files
    };
    // Read-only attributes make any attempt to open for writing fail.
    for (path, ..) in snapshot() {
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
    }
    let before = snapshot();
    LegacyFiles::new().needs_password(&path).unwrap();
    let found = LegacyFiles::new().preview(&path, None).unwrap();
    assert_eq!(found.data.accounts.len(), 2);
    assert_eq!(snapshot(), before);
    for (path, ..) in before {
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();
    }
}

/// Bytes that reach the parsers: random, or JSON-like and INI-like text.
fn input() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..400),
        r#"\[(\{"(Username|SecurityToken|Fields|LastUse|UserID|SavedPlaceId|Details|placeId|PlaceID|PrivateServer)":(null|-?[0-9]{1,30}|"[ -~é✓]{0,30}"|\{\}|\[\])\},?){0,5}\]?"#
            .prop_map(String::into_bytes),
        r"(\[(General|Watcher|Roblox Account Manager)\]\n((AccountJoinDelay|AccountJoinDelayMS|MaxFPSValue|UnlockFPS|FormsBG|Enabled)=[#0-9a-fé]{0,30}\n){0,4}){0,3}"
            .prop_map(String::into_bytes),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn arbitrary_files_never_panic(accounts in input(), other in input()) {
        let (_dir, path) = folder(&[
            ("AccountData.json", &accounts),
            ("RAMSettings.ini", &other),
            ("RAMTheme.ini", &other),
            ("RecentGames.json", &other),
            ("FavoriteGames.json", &other),
        ]);
        let importer = LegacyFiles::new();
        let _ = importer.needs_password(&path);
        let _ = importer.preview(&path, None);
        // Again beside a good account file, so the other parsers surely run.
        fs::write(&path, "[]").unwrap();
        prop_assert!(importer.preview(&path, None).is_ok());
    }

    /// A short locked file never reaches the key derivation.
    #[test]
    fn arbitrary_locked_bodies_are_errors(body in proptest::collection::vec(any::<u8>(), 0..55)) {
        let mut bytes = RAM_HEADER.to_vec();
        bytes.extend(body);
        prop_assert!(preview(&bytes, Some("FAKE-PASS")).is_err());
    }
}
