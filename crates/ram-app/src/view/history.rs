//! The activity history, a view of the Running page.

use ram_core::history::{ClosedFor, HistoryEntry, HistoryKind, LaunchFailure};
use ram_core::{AccountId, SessionHealth};
use time::{Duration, OffsetDateTime};

use super::*;
use crate::app::App;
use crate::widgets::{Item, menu_item, select};
use eframe::egui::vec2;

#[derive(Default)]
pub(crate) struct HistoryView {
    pub open: bool,
    filter: Filter,
}

#[derive(Default)]
struct Filter {
    search: String,
    account: Option<AccountId>,
    group: Option<Group>,
    age: Age,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Launches,
    Losses,
    Watcher,
    Rotation,
    Goals,
    SignIn,
}

const GROUPS: [(Option<Group>, &str); 7] = [
    (None, "All kinds"),
    (Some(Group::Launches), "Launches"),
    (Some(Group::Losses), "Disconnects and rejoins"),
    (Some(Group::Watcher), "Watcher"),
    (Some(Group::Rotation), "Rotation"),
    (Some(Group::Goals), "Goals and done"),
    (Some(Group::SignIn), "Sign-in and security"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Age {
    #[default]
    All,
    Hour,
    Day,
    Week,
}

const AGES: [(Age, &str); 4] = [
    (Age::All, "Any time"),
    (Age::Hour, "Last hour"),
    (Age::Day, "Last 24 hours"),
    (Age::Week, "Last 7 days"),
];

fn group_of(kind: HistoryKind) -> Group {
    match kind {
        HistoryKind::LaunchQueued { .. }
        | HistoryKind::LaunchStarted { .. }
        | HistoryKind::LaunchFailed { .. } => Group::Launches,
        HistoryKind::Disconnected { .. }
        | HistoryKind::Crashed
        | HistoryKind::RejoinGaveUp { .. } => Group::Losses,
        HistoryKind::WatcherClosed { .. } => Group::Watcher,
        HistoryKind::Rotated { .. } => Group::Rotation,
        HistoryKind::GoalMet | HistoryKind::Done => Group::Goals,
        HistoryKind::RateLimited | HistoryKind::SecurityCheck | HistoryKind::SignInCheck { .. } => {
            Group::SignIn
        }
    }
}

fn failure(why: LaunchFailure) -> &'static str {
    match why {
        LaunchFailure::SignedOut => "the account is signed out",
        LaunchFailure::Restricted => "the account is restricted",
        LaunchFailure::SecurityCheck => "Roblox asked for a security check",
        LaunchFailure::Network => "Roblox could not be reached",
        LaunchFailure::RateLimited => "Roblox is limiting requests",
        LaunchFailure::Roblox => "Roblox refused it",
        LaunchFailure::ClientNotFound => "no Roblox installation was found",
        LaunchFailure::SingletonHeld => "another program holds Roblox's lock",
        LaunchFailure::ClientStart => "the client did not start",
        LaunchFailure::ClientSettings => "the client settings could not be written",
        LaunchFailure::ExitedEarly => "the client closed right away",
        LaunchFailure::NeedsMultiInstance => "multi-instance is off",
        LaunchFailure::ExperienceBan => "banned from the experience",
        LaunchFailure::Other => "it could not be started",
    }
}

fn rule(rule: ClosedFor) -> &'static str {
    match rule {
        ClosedFor::AtHome => "left at the home screen",
        ClosedFor::Disconnected => "disconnected",
        ClosedFor::LowMemory => "too little memory in use",
        ClosedFor::WrongTitle => "wrong window title",
        ClosedFor::TooMany => "too many clients",
        ClosedFor::NotResponding => "not responding",
        ClosedFor::NeverJoined => "never joined a game",
        ClosedFor::MemoryLoad => "the computer was short of memory",
        ClosedFor::TimedClose => "timed close",
        ClosedFor::TimedRestart => "timed restart",
        ClosedFor::BanMessage => "ban message on screen",
        ClosedFor::SecurityMessage => "security message on screen",
        ClosedFor::ErrorMessage => "error message on screen",
    }
}

/// The sentence for one entry.
fn words(kind: HistoryKind, name_of: impl Fn(AccountId) -> String) -> String {
    let rejoin = |relaunch| if relaunch { "Rejoin" } else { "Launch" };
    match kind {
        HistoryKind::LaunchQueued { relaunch } => format!("{} queued", rejoin(relaunch)),
        HistoryKind::LaunchStarted { relaunch } => format!("{} started", rejoin(relaunch)),
        HistoryKind::LaunchFailed { why, relaunch } => {
            format!("{} failed: {}", rejoin(relaunch), failure(why))
        }
        HistoryKind::RateLimited => "Roblox refused a sign-in for too many requests".to_owned(),
        HistoryKind::Disconnected { code: Some(code) } => {
            format!("Disconnected or kicked, error code {code}")
        }
        HistoryKind::Disconnected { code: None } => "Disconnected".to_owned(),
        HistoryKind::Crashed => "The client crashed".to_owned(),
        HistoryKind::WatcherClosed { rule: by } => format!("Closed by the watcher: {}", rule(by)),
        HistoryKind::RejoinGaveUp { attempts } => {
            format!("Rejoining gave up after {attempts} attempts")
        }
        HistoryKind::Rotated { to } => format!("Handed over to {}", name_of(to)),
        HistoryKind::GoalMet => "Goal met, marked done".to_owned(),
        HistoryKind::Done => "Marked done".to_owned(),
        HistoryKind::SecurityCheck => "Needs a security check".to_owned(),
        HistoryKind::SignInCheck { health } => match health {
            SessionHealth::Healthy => "Sign-in check: signed in",
            SessionHealth::Expired => "Sign-in check: signed out",
            SessionHealth::Moderated => "Sign-in check: restricted",
            SessionHealth::Stale => "Sign-in check: signed in, not refreshed for long",
            SessionHealth::Unknown => "Sign-in check: no answer",
        }
        .to_owned(),
    }
}

impl Filter {
    fn keeps(&self, entry: &HistoryEntry, text: &str, now: OffsetDateTime) -> bool {
        let to = match entry.kind {
            HistoryKind::Rotated { to } => Some(to),
            _ => None,
        };
        let age = match self.age {
            Age::All => None,
            Age::Hour => Some(Duration::hours(1)),
            Age::Day => Some(Duration::days(1)),
            Age::Week => Some(Duration::weeks(1)),
        };
        self.account
            .is_none_or(|id| entry.account == Some(id) || to == Some(id))
            && self.group.is_none_or(|g| group_of(entry.kind) == g)
            && age.is_none_or(|age| now - entry.at <= age)
            && text
                .to_lowercase()
                .contains(&self.search.trim().to_lowercase())
    }
}

pub(super) fn actions(app: &mut App, ui: &mut Ui) {
    if ui.add(Button::new("Back to running")).clicked() {
        app.history.open = false;
    }
    let any = app.engine.history().is_ok_and(|h| !h.is_empty());
    if ui
        .add(Button::new("Clear history").danger().enabled(any))
        .clicked()
    {
        app.dialog = Some(Dialog::ClearHistory);
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let entries = app.engine.history().unwrap_or_default();
    ui.add_space(8.0);
    filters(app, ui);
    if !app.settings.general.keep_history {
        widgets::hint(
            ui,
            "The history is off, so nothing new is noted. See Settings, General.",
        );
    }
    let now = OffsetDateTime::now_utc();
    let lines: Vec<String> = entries
        .iter()
        .filter_map(|entry| {
            let who = entry.account.map_or_else(String::new, |id| app.name_of(id));
            let what = words(entry.kind, |id| app.name_of(id));
            let text = format!("{who} {what}");
            app.history.filter.keeps(entry, &text, now).then(|| {
                let at = entry.at;
                let time = format!("{} {:02}:{:02}", at.date(), at.hour(), at.minute());
                if who.is_empty() {
                    format!("{time}  {what}")
                } else {
                    format!("{time}  {who}: {what}")
                }
            })
        })
        .collect();
    if lines.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            widgets::text(
                ui,
                if entries.is_empty() {
                    "Nothing has been noted yet."
                } else {
                    "Nothing matches."
                },
            );
        });
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("history")
        .auto_shrink(false)
        .show_rows(ui, 24.0, lines.len(), |ui, shown| {
            for line in &lines[shown] {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 24.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_height(24.0);
                        ui.add_space(16.0);
                        ui.add(egui::Label::new(Type::Body.text(line)).truncate());
                    },
                );
            }
        });
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
}

fn filters(app: &mut App, ui: &mut Ui) {
    let accounts: Vec<(AccountId, String)> = app
        .accounts
        .iter()
        .map(|a| (a.id, app.name_of(a.id)))
        .collect();
    let filter = &mut app.history.filter;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(16.0);
        let search = egui::TextEdit::singleline(&mut filter.search)
            .hint_text("Search the history")
            .desired_width(200.0);
        widgets::field(ui, search);
        let current = filter
            .account
            .and_then(|id| accounts.iter().find(|a| a.0 == id))
            .map_or("All accounts", |a| a.1.as_str())
            .to_owned();
        select(ui, "Account", &current, Some(180.0), |ui| {
            if menu_item(ui, Item::new("All accounts")).clicked() {
                filter.account = None;
            }
            for (id, name) in &accounts {
                if menu_item(ui, Item::new(name)).clicked() {
                    filter.account = Some(*id);
                }
            }
        });
        let current = GROUPS.iter().find(|g| g.0 == filter.group);
        select(ui, "Kind", current.map_or("", |g| g.1), Some(200.0), |ui| {
            for (group, name) in GROUPS {
                if menu_item(ui, Item::new(name)).clicked() {
                    filter.group = group;
                }
            }
        });
        let current = AGES.iter().find(|a| a.0 == filter.age);
        select(ui, "Time", current.map_or("", |a| a.1), Some(140.0), |ui| {
            for (age, name) in AGES {
                if menu_item(ui, Item::new(name)).clicked() {
                    filter.age = age;
                }
            }
        });
    });
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn filters_by_account_kind_time_and_words() {
        let now = datetime!(2030-01-20 12:00 UTC);
        let (one, two) = (AccountId::random(), AccountId::random());
        let entry = HistoryEntry {
            at: now - Duration::hours(2),
            account: Some(one),
            kind: HistoryKind::Rotated { to: two },
        };
        let keeps = |filter: Filter| filter.keeps(&entry, "one Handed over to two", now);
        assert!(keeps(Filter::default()));
        assert!(keeps(Filter {
            account: Some(two),
            group: Some(Group::Rotation),
            age: Age::Day,
            search: "HANDED".into(),
        }));
        for filter in [
            Filter {
                account: Some(AccountId::random()),
                ..Filter::default()
            },
            Filter {
                group: Some(Group::Goals),
                ..Filter::default()
            },
            Filter {
                age: Age::Hour,
                ..Filter::default()
            },
            Filter {
                search: "crash".into(),
                ..Filter::default()
            },
        ] {
            assert!(!keeps(filter));
        }
    }
}
