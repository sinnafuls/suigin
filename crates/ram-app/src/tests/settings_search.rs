//! Settings search.

use eframe::egui::{Id, Shape, accesskit::Role};

use std::sync::Arc;

use async_trait::async_trait;
use ram_core::Explanation;
use ram_core::settings::ProxySource;
use ram_update::Installed;

use super::*;
use crate::services::hardware::Pc;
use crate::services::{Found, Source};
use crate::view::settings::search::{DRAWN, Drawn, INDEX, find, tab_name};

/// Rows that only say how things stand.
const NOT_SETTINGS: [&str; 1] = ["No running account"];

/// Only makes the rows about updates appear.
struct NoUpdates;

#[async_trait]
impl Source for NoUpdates {
    async fn check(&self, _: Option<String>) -> Result<Found, Explanation> {
        Ok(Found::Nothing)
    }
    async fn install(&self) -> Result<Installed, Explanation> {
        Ok(Installed::RestartNeeded)
    }
}

/// Turns on what makes more rows appear, then draws every tab.
fn rows_of_every_tab(rig: &mut Rig, webhook: bool) -> Vec<(Tab, Drawn)> {
    rig.app().services.updates = Some(Arc::new(NoUpdates));
    // The pages' own copy: leaving a page saves it over the settings.
    let settings = &mut rig.app().editing;
    settings.launch.shuffle_server = true;
    settings.launch.multi_instance_helper = Some("helper.exe".into());
    settings.scripts.tracker.url = "https://example.test/tracker".into();
    settings.scripts.game_change.url = "https://example.test/change".into();
    let mut all = Vec::new();
    for (tab, _) in Tab::ALL {
        rig.app().open_settings(tab);
        rig.app().services.page.has_token = true;
        rig.app().services.page.has_webhook = webhook;
        rig.app().services.page.pc = Some(Pc {
            processor: "fake".into(),
            memory: "fake".into(),
            windows: "fake".into(),
            graphics: "fake".into(),
            mainboard: "fake".into(),
            disk: "fake".into(),
        });
        rig.harness
            .ctx
            .data_mut(|d| d.remove::<Drawn>(Id::unique(DRAWN)));
        rig.turn();
        rig.turn();
        let drawn = rig.harness.ctx.data(|d| d.get_temp(Id::unique(DRAWN)));
        all.push((tab, drawn.unwrap_or_default()));
    }
    all
}

#[test]
fn every_row_drawn_is_in_the_search_index() {
    let mut rig = Rig::new();
    let mut missing = Vec::new();
    let mut all = rows_of_every_tab(&mut rig, false);
    rig.app().editing.proxies.source = ProxySource::WebShare;
    all.extend(rows_of_every_tab(&mut rig, true));
    for (tab, drawn) in &all {
        for (title, about) in drawn {
            let listed = INDEX.iter().any(|e| e.tab == *tab && e.label == title);
            if !listed && !NOT_SETTINGS.contains(&title.as_str()) {
                missing.push(format!("e(Tab::{tab:?}, {title:?}, {about:?}, \"\"),"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "rows missing from the settings search. Add to INDEX in view/settings/search.rs:\n{}",
        missing.join("\n")
    );
}

#[test]
fn every_tab_has_entries_and_none_is_listed_twice() {
    for (tab, name) in Tab::ALL {
        assert!(INDEX.iter().any(|e| e.tab == tab), "{name} has no entry");
    }
    let mut seen = HashSet::new();
    for entry in INDEX {
        let key = (tab_name(entry.tab), entry.label);
        assert!(seen.insert(key), "listed twice: {key:?}");
    }
}

#[test]
fn labels_descriptions_and_keywords_match_without_case() {
    let labels = |query: &str| find(query).iter().map(|e| e.label).collect::<Vec<_>>();
    assert_eq!(labels("MUTE CLI")[0], "Mute clients");
    assert!(labels("Screenshots").contains(&"Hide usernames, display names and user IDs"));
    assert!(labels("FPS").contains(&"Frame rate cap"));
    assert!(labels("").is_empty() && labels("  ").is_empty());
    assert!(labels("qqqq").is_empty());
}

/// Whether something is outlined as the chosen row is.
fn marked(rig: &Rig) -> bool {
    fn outlined(shape: &Shape, accent: egui::Color32) -> bool {
        match shape {
            Shape::Rect(r) => r.stroke.width == 2.0 && r.stroke.color == accent,
            Shape::Vec(shapes) => shapes.iter().any(|s| outlined(s, accent)),
            _ => false,
        }
    }
    let accent = theme::palette(&rig.harness.ctx).accent;
    let shapes = &rig.harness.output().shapes;
    shapes.iter().any(|c| outlined(&c.shape, accent))
}

fn type_search(rig: &mut Rig, query: &str) {
    rig.harness
        .get_by_role_and_label(Role::TextInput, "Search settings")
        .focus();
    rig.turn();
    rig.harness
        .get_by_role_and_label(Role::TextInput, "Search settings")
        .type_text(query);
    rig.turn();
    rig.turn();
}

#[test]
fn a_chosen_row_is_scrolled_to_and_marked_for_a_moment() {
    let mut rig = Rig::new();
    rig.app().open_settings(Tab::General);
    rig.turn();
    type_search(&mut rig, "mute");
    rig.click("Mute clients");
    for _ in 0..3 {
        rig.turn();
    }
    assert_eq!(rig.app().settings_tab, Tab::Windows);
    assert!(rig.app().settings_search.query.is_empty());
    // The last row of a page longer than the window.
    let rect = rig
        .harness
        .get_by_role_and_label(Role::CheckBox, "Mute clients")
        .rect();
    assert!(rect.top() > 0.0 && rect.bottom() <= 700.0, "{rect:?}");
    assert!(marked(&rig));
    for _ in 0..20 {
        rig.turn();
    }
    assert!(!marked(&rig));
}

#[test]
fn enter_takes_the_first_match_and_the_config_tab_is_one_too() {
    let mut rig = Rig::new();
    rig.app().open_settings(Tab::General);
    rig.turn();
    type_search(&mut rig, "toml");
    press(&mut rig, egui::Modifiers::NONE, egui::Key::Enter);
    rig.turn();
    assert_eq!(rig.app().settings_tab, Tab::Config);
}

#[test]
fn the_palette_lists_settings_and_opens_them() {
    let mut rig = Rig::new();
    rig.app().open_palette();
    rig.turn();
    assert!(!rig.painted().contains("Settings: "));
    if let Some(Dialog::Palette(palette)) = &mut rig.app().dialog {
        "Settings: frame rate".clone_into(&mut palette.query);
    }
    rig.turn();
    rig.turn();
    rig.click("Settings: Frame rate cap");
    rig.turn();
    assert!(rig.app().dialog.is_none());
    assert_eq!(rig.app().settings_tab, Tab::Launching);
    assert!(marked(&rig));
}
