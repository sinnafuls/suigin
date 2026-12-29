//! What Roblox's client and the browser windows leave on this PC.

use std::sync::Arc;

use eframe::egui::Ui;
use ram_core::privacy::{CleanOutcome, CleanPending, CleanReport, FileClean, PrivacyStatus};
use ram_core::{AccountId, Explain};
use time::OffsetDateTime;

use super::{flag, risky};
use crate::account_list::ago_text;
use crate::app::App;
use crate::background::update;
use crate::dialog::Risk;
use crate::widgets::{self, Button, section, setting_row};

/// Lives as long as the page is open.
#[derive(Default)]
pub(crate) struct State {
    cleaning: bool,
    /// What the last press on this page came to.
    said: Option<String>,
    looked: bool,
    /// Browser profiles that belong to no account.
    pub leftovers: Option<usize>,
}

fn file(name: &str, done: FileClean) -> String {
    let words = match done {
        FileClean::Cleaned => "cleaned",
        FileClean::AlreadyClean => "nothing to clean",
        FileClean::Missing => "not there",
        FileClean::Failed => "not cleaned",
    };
    format!("{name}: {words}")
}

fn summary(report: &CleanReport) -> String {
    let mut text = format!(
        "{}. {}",
        file("RobloxCookies.dat", report.cookies),
        file("appStorage.json", report.storage)
    );
    match report.removed {
        0 => {}
        1 => text.push_str(", 1 entry removed"),
        n => text.push_str(&format!(", {n} entries removed")),
    }
    text.push('.');
    text
}

fn outcome(outcome: CleanOutcome) -> String {
    match outcome {
        CleanOutcome::Done(report) if report.complete() => format!("Done. {}", summary(&report)),
        CleanOutcome::Done(report) => format!(
            "Not finished: a file is in use or could not be read. {}",
            summary(&report)
        ),
        CleanOutcome::ClientOpen => {
            "Nothing was cleaned: Roblox or Roblox Studio is open.".to_owned()
        }
        CleanOutcome::TrayOpen => "Nothing was cleaned: Roblox's tray process is running. \
                                   Right-click its icon near the clock and quit it."
            .to_owned(),
        CleanOutcome::Busy => "Nothing was cleaned: a client is being started.".to_owned(),
    }
}

fn state(on: bool, status: &PrivacyStatus, now: OffsetDateTime) -> String {
    if !on {
        return "Off. Suigin does not touch these files.".to_owned();
    }
    match (status.pending, &status.last) {
        (Some(CleanPending::ClientOpen), _) => {
            "Pending: it cleans when Roblox and Roblox Studio are closed.".to_owned()
        }
        (Some(CleanPending::TrayOpen), _) => {
            "Pending: quit Roblox's tray icon near the clock, then it cleans.".to_owned()
        }
        (Some(CleanPending::Failed), _) => {
            "Pending: the last try did not finish. It is tried again.".to_owned()
        }
        (None, Some((at, report))) => {
            format!("Cleaned {}. {}", ago_text(*at, now), summary(report))
        }
        (None, None) => "Not cleaned yet since Suigin started.".to_owned(),
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let privacy = app.editing.privacy;
    let on = privacy.on();
    section(ui, "Roblox's local files", |ui| {
        risky(
            app,
            ui,
            Risk::Privacy,
            on,
            "Clean accounts out of Roblox's files",
            "Before a launch, after the last client closes and when Suigin is unlocked.",
        );
        ui.add_enabled_ui(on, |ui| {
            risky(
                app,
                ui,
                Risk::InstallIds,
                privacy.resets_install_ids(),
                "Also reset Roblox's install IDs",
                "The client makes new ones.",
            );
            risky(
                app,
                ui,
                Risk::CloseTray,
                privacy.closes_tray(),
                "Close Roblox's tray process for it",
                "Only when no client is open.",
            );
        });
        // As saved, not as just switched.
        let on = app.settings.privacy.on();
        let status = app.engine.privacy_status();
        let about = state(on, &status, OffsetDateTime::now_utc());
        let cleaning = app.services.page.privacy.cleaning;
        setting_row(ui, "Status", &about, |ui, _| {
            let button = Button::new("Clean now").busy(cleaning);
            if ui.add(button.enabled(on && !cleaning)).clicked() {
                app.clean_now();
            }
        });
    });
    if let Some(said) = &app.services.page.privacy.said {
        widgets::hint(ui, said);
    }
    browser(app, ui);
}

fn browser(app: &mut App, ui: &mut Ui) {
    if !app.services.page.privacy.looked {
        app.services.page.privacy.looked = true;
        app.look_for_leftovers();
    }
    let here = app.platform.browser.is_some();
    section(ui, "Browser windows", |ui| {
        let privacy = &mut app.editing.privacy;
        flag(
            ui,
            "Empty browser for each sign-in",
            "Deleted afterwards. Roblox may show its security check more often.",
            &mut privacy.fresh_sign_in,
        );
        flag(
            ui,
            "Clear an account's browser when its window closes",
            "Otherwise each account keeps its own, separate from the others.",
            &mut privacy.clear_browser_on_close,
        );
        setting_row(
            ui,
            "Shared sign-in browser",
            "Cookies and files of the window you sign in with.",
            |ui, _| {
                let button = Button::new("Clear").name("Clear the sign-in browser");
                if ui.add(button.enabled(here)).clicked() {
                    app.clear_sign_in_browser();
                }
            },
        );
        let left = app.services.page.privacy.leftovers;
        let about = match left {
            None => "Browser profiles of accounts that are no longer here.".to_owned(),
            Some(0) => "None. Every browser profile belongs to an account.".to_owned(),
            Some(1) => "1 browser profile belongs to no account.".to_owned(),
            Some(n) => format!("{n} browser profiles belong to no account."),
        };
        setting_row(ui, "Leftover profiles", &about, |ui, _| {
            let button = Button::new("Delete").name("Delete leftover profiles");
            if ui
                .add(button.enabled(left.is_some_and(|n| n > 0)))
                .clicked()
            {
                app.delete_leftovers();
            }
        });
    });
}

impl App {
    fn clean_now(&mut self) {
        self.services.page.privacy.cleaning = true;
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let result = engine.clean_now().await;
            update(move |app| {
                let page = &mut app.services.page.privacy;
                page.cleaning = false;
                page.said = Some(match result {
                    Ok(done) => outcome(done),
                    Err(error) => {
                        let why = error.explain();
                        format!("{} {}", why.message, why.next_step)
                    }
                });
            })
        });
    }

    fn known_accounts(&self) -> Vec<AccountId> {
        self.accounts.iter().map(|a| a.id).collect()
    }

    fn look_for_leftovers(&self) {
        let Some(host) = self.platform.browser.clone() else {
            return;
        };
        let known = self.known_accounts();
        self.background.read(async move {
            // Unread, there is nothing to offer.
            let found = host.count_leftovers(known).await.ok();
            update(move |app| app.services.page.privacy.leftovers = found)
        });
    }

    fn delete_leftovers(&mut self) {
        let Some(host) = self.platform.browser.clone() else {
            return;
        };
        self.services.page.privacy.leftovers = None;
        let known = self.known_accounts();
        self.background.read(async move {
            let result = host.delete_leftovers(known).await;
            update(move |app| {
                match result {
                    Ok((_, 0)) => {}
                    Ok((_, left)) => app.warn(
                        format!("Leftover browser profiles that could not be deleted: {left}."),
                        "Close other programs that use them, then try again.",
                    ),
                    Err(error) => {
                        let why = error.explain();
                        app.warn(why.message, why.next_step);
                    }
                }
                app.look_for_leftovers();
            })
        });
    }

    fn clear_sign_in_browser(&mut self) {
        let Some(host) = self.platform.browser.clone() else {
            return;
        };
        self.background.read(async move {
            let result = host.clear_sign_in().await;
            update(move |app| match result {
                Ok(()) => {
                    app.services.page.privacy.said = Some("The sign-in browser is empty.".into());
                }
                Err(error) => {
                    let why = error.explain();
                    app.warn(why.message, why.next_step);
                }
            })
        });
    }
}
