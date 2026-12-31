use uuid::Uuid;

use super::*;

const NAMES: [&str; 2] = ["Samurai", "1 \"Al\u{7f}ts\""];

struct Rig {
    settings: Settings,
    grouping: Grouping,
    names: Vec<String>,
}

impl Rig {
    fn new() -> Self {
        let pool = ServerPool {
            id: Uuid::from_u128(7),
            name: "Farm".to_owned(),
            servers: Vec::new(),
        };
        Self {
            settings: Settings::default(),
            grouping: Grouping {
                pools: vec![pool],
                ..Grouping::default()
            },
            names: NAMES.map(str::to_owned).to_vec(),
        }
    }

    fn now(&self) -> Now<'_> {
        Now {
            settings: &self.settings,
            grouping: &self.grouping,
            names: &self.names,
        }
    }

    /// Checks the text after one line was changed.
    fn with(&self, section: &str, key: &str, value: &str) -> Checked {
        let (text, base) = render(self.now());
        check(&change(&text, section, key, value), &base, self.now())
    }

    fn refused(&self, section: &str, key: &str, value: &str) {
        let checked = self.with(section, key, value);
        assert!(!checked.good(), "{section}.{key} = {value}");
    }
}

fn change(text: &str, section: &str, key: &str, value: &str) -> String {
    let (mut inside, mut found) = (false, false);
    let mut lines = Vec::new();
    for line in text.lines() {
        if line.starts_with('[') {
            inside = line == format!("[{section}]");
        }
        if inside && line.starts_with(&format!("{key} = ")) {
            found = true;
            lines.push(format!("{key} = {value}"));
        } else {
            lines.push(line.to_owned());
        }
    }
    assert!(found, "{section}.{key}");
    lines.join("\n")
}

#[test]
fn an_untouched_text_changes_nothing() {
    let rig = Rig::new();
    let (text, base) = render(rig.now());
    let checked = check(&text, &base, rig.now());
    assert_eq!(checked.problems, []);
    assert_eq!(checked.settings, rig.settings);
    assert_eq!(checked.groups.len(), 2);
    for group in checked.groups {
        assert_eq!(group, rig.grouping.config_or_default(&group.group));
    }
}

/// The text has to be accepted as typed too, not only as unchanged.
#[test]
fn every_value_it_writes_can_be_read() {
    let rig = Rig::new();
    let (text, _) = render(rig.now());
    let checked = check(&text, &Base::default(), rig.now());
    assert_eq!(checked.problems, []);
    assert_eq!(checked.settings, rig.settings);
}

#[test]
fn values_reach_the_settings() {
    let rig = Rig::new();
    let launch = |key, value| rig.with("launch", key, value).settings.launch;
    assert_eq!(launch("delay", "42").delay, Duration::from_secs(42));
    assert_eq!(launch("fps_cap", "30").fps_cap, Some(30));
    let server = launch("server", "\"fewest_players\"");
    assert!(server.shuffle_server && server.shuffle_prefers_smallest);
    let theme = rig
        .with("theme", "background", "\"#ffffff\"")
        .settings
        .theme;
    assert_eq!((theme.background, theme.dark), (Colour(0x00ff_ffff), false));
    let windows = rig.with("windows", "window_size", "\"800x600\"");
    let size = windows.settings.system.window_size.unwrap();
    assert_eq!((size.width, size.height), (800, 600));
}

#[test]
fn values_reach_only_their_group() {
    let rig = Rig::new();
    let group = |key, value| {
        let checked = rig.with("groups.\"Samurai\"", key, value);
        assert!(checked.good(), "{key}: {:?}", checked.problems);
        assert_eq!(
            checked.groups.iter().find(|g| g.group == NAMES[1]).cloned(),
            Some(rig.grouping.config_or_default(NAMES[1]))
        );
        let mut groups = checked.groups.into_iter();
        groups.find(|g| g.group == "Samurai").unwrap()
    };
    assert!(group("rejoin", "true").relaunch.enabled);
    assert_eq!(
        group("server_pool", "\"Farm\"").pool,
        Some(Uuid::from_u128(7))
    );
    assert_eq!(
        group("default_place", "1234").default_place,
        Some(PlaceId(1234))
    );
    assert!(group("fit_to_screen", "true").fit.is_some());
    assert!(group("split_processors", "true").split_processors);
    assert_eq!(group("fps_cap", "30").fps_cap, Some(30));
    assert_eq!(group("fps_cap", "\"off\"").fps_cap, None);
    let quiet = group("quiet_hours", "\"23:00-07:30\"").relaunch.quiet_hours;
    assert_eq!(quiet.unwrap().until, Time::from_hms(7, 30, 0).unwrap());
}

#[test]
fn what_the_pages_refuse_is_refused() {
    let rig = Rig::new();
    rig.refused("launch", "delay", "0");
    rig.refused("launch", "delay", "-1");
    rig.refused("launch", "fps_cap", "\"fast\"");
    rig.refused("general", "show_groups", "1");
    rig.refused("theme", "accent", "\"#12345\"");
    rig.refused("windows", "close_hotkey", "\"A\"");
    rig.refused("api", "port", "80");
    let group = "groups.\"Samurai\"";
    rig.refused(group, "server_pool", "\"Nowhere\"");
    rig.refused(group, "done_group", "\"Samurai\"");
    rig.refused(group, "quiet_hours", "\"25:00-07:00\"");
    let (text, base) = render(rig.now());
    for more in ["\n[nope]", "\n[groups.\"Nobody\"]", "\nx = 1", "\nx ="] {
        let checked = check(&format!("{text}{more}"), &base, rig.now());
        assert!(!checked.good(), "{more}");
    }
}

#[test]
fn a_problem_marks_its_value() {
    let rig = Rig::new();
    let (text, base) = render(rig.now());
    let text = change(&text, "launch", "delay", "99999");
    let checked = check(&text, &base, rig.now());
    assert_eq!(&text[checked.problems[0].range.clone()], "99999");
}

#[test]
fn a_change_made_elsewhere_meanwhile_stays() {
    let mut rig = Rig::new();
    let (text, base) = render(rig.now());
    let text = change(&text, "launch", "delay", "42");
    rig.settings.general.show_groups = !rig.settings.general.show_groups;
    let checked = check(&text, &base, rig.now());
    assert_eq!(checked.settings.launch.delay, Duration::from_secs(42));
    assert_eq!(
        checked.settings.general.show_groups,
        rig.settings.general.show_groups
    );
}

/// Nothing typed here may skip a notice.
#[test]
fn settings_with_a_notice_are_not_in_the_text() {
    let rig = Rig::new();
    let (text, base) = render(rig.now());
    for (section, key) in [
        ("launch", "multi_instance"),
        ("launch", "hold_client_cookie_file"),
        ("general", "auto_refresh_cookies"),
        ("general", "remove_finished"),
        ("api", "enabled"),
        ("api", "scopes"),
        ("captcha", "enabled"),
        ("captcha", "third_party"),
        ("memory", "enabled"),
        ("proxies", "enabled"),
        ("general", "privacy"),
    ] {
        let heading = format!("[{section}]\n");
        let text = text.replacen(&heading, &format!("{heading}{key} = true\n"), 1);
        let checked = check(&text, &base, rig.now());
        assert!(!checked.good(), "{section}.{key}");
        assert_eq!(checked.settings, rig.settings);
    }
    for section in [
        "privacy", "remote", "scripts", "unlocker", "reports", "regions",
    ] {
        let text = format!("{text}\n[{section}]\nenabled = true\n");
        assert!(!check(&text, &base, rig.now()).good(), "{section}");
    }
}
