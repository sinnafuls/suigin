//! Cookies Roblox refuses: what it said about an account, and "Add anyway".
//! A refused cookie is only held by the open dialog, and is dropped with it
//! unless the user asks for it to be added.

use std::sync::Arc;

use eframe::egui::{self, Key, Ui};
use ram_core::moderation::Moderation;
use ram_core::{Account, ApiError, Explain, Explanation, SecretString, StateKind};
use ram_engine::{EngineError, Refused};
use time::OffsetDateTime;

use crate::app::App;
use crate::background::update;
use crate::dialog::Dialog;
use crate::paste::Outcome;
use crate::view::form_row;
use crate::widgets::{self, Button};

type Run = Box<dyn FnOnce(&mut App)>;

const UNSAID: &str = "Roblox did not say.";

struct Kept {
    /// Which cookie it is, never its value.
    label: String,
    /// Its place in a pasted list.
    line: Option<usize>,
    kind: StateKind,
    cookie: SecretString,
    password: Option<SecretString>,
    /// The username the line came with.
    name: String,
}

#[derive(Default)]
pub(crate) struct Anyway {
    kept: Vec<Kept>,
    pub open: bool,
    pub name: String,
    found: Option<Refused>,
    busy: bool,
    error: Option<Explanation>,
}

impl Anyway {
    /// Holds on to a cookie if the error says Roblox refuses it.
    pub fn keep(
        &mut self,
        error: &EngineError,
        label: &str,
        line: Option<usize>,
        cookie: SecretString,
        password: Option<SecretString>,
        name: Option<&str>,
    ) {
        let kind = match error {
            EngineError::Api(ApiError::Moderated) => StateKind::Moderated,
            EngineError::Api(ApiError::SessionExpired) => StateKind::Expired,
            _ => return,
        };
        let name = name.unwrap_or_default().to_owned();
        if self.kept.is_empty() {
            self.name = name.clone();
        }
        self.kept.push(Kept {
            label: label.to_owned(),
            line,
            kind,
            cookie,
            password,
            name,
        });
    }

    /// Drops the first one and turns to the next.
    fn next(&mut self) {
        if !self.kept.is_empty() {
            self.kept.remove(0);
        }
        self.name = self
            .kept
            .first()
            .map_or_else(String::new, |k| k.name.clone());
        self.found = None;
        self.error = None;
        self.open = !self.kept.is_empty();
    }
}

fn until_text(at: OffsetDateTime) -> String {
    let at = at.to_offset(time::UtcOffset::UTC);
    format!(
        "{}-{:02}-{:02} {:02}:{:02} UTC",
        at.year(),
        u8::from(at.month()),
        at.day(),
        at.hour(),
        at.minute()
    )
}

/// The three things Roblox may have said, each in words.
fn said(moderation: Option<&Moderation>) -> [(&'static str, String); 3] {
    let moderation = moderation.cloned().unwrap_or_default();
    let banned = match moderation.banned {
        Some(true) => "The public profile is marked as banned.".to_owned(),
        Some(false) => "The public profile is not marked as banned.".to_owned(),
        None => UNSAID.to_owned(),
    };
    [
        (
            "Roblox says",
            moderation.reason.unwrap_or_else(|| UNSAID.to_owned()),
        ),
        (
            "Until",
            moderation
                .until
                .map_or_else(|| UNSAID.to_owned(), until_text),
        ),
        ("Profile", banned),
    ]
}

/// The rows of the account detail.
pub(crate) fn facts(ui: &mut Ui, account: &Account, width: f32) {
    if account.moderation.is_none() && account.state.kind != StateKind::Moderated {
        return;
    }
    for (name, value) in said(account.moderation.as_ref()) {
        form_row(ui, name, width, |ui, label| {
            ui.add(egui::Label::new(value).wrap()).labelled_by(label);
        });
    }
}

/// The button under a refusal.
pub(crate) fn offer(ui: &mut Ui, anyway: &mut Anyway) {
    let Some(first) = anyway.kept.first() else {
        return;
    };
    let words = match anyway.kept.len() {
        1 => format!("{}: Roblox refuses this cookie.", first.label),
        count => format!("Roblox refuses {count} cookies."),
    };
    widgets::hint(ui, &words);
    if ui.add(Button::new("Add anyway\u{2026}")).clicked() {
        anyway.open = true;
    }
}

/// Asks which account a refused cookie is, then shows it before adding.
pub(crate) fn panel(ui: &mut Ui, anyway: &mut Anyway, serial: u64, hide: bool) -> Option<Run> {
    let first = anyway.kept.first()?;
    let state = match first.kind {
        StateKind::Moderated => "restricted",
        _ => "expired",
    };
    widgets::text(
        ui,
        &format!(
            "{}: Roblox refuses this cookie, so Suigin cannot tell whose it is. Enter the \
             username. It is added marked {state} and is not launched.",
            first.label
        ),
    );
    let mut run: Option<Run> = None;
    let edit = egui::TextEdit::singleline(&mut anyway.name)
        .interactive(!anyway.busy)
        // A typed name is as telling as a shown one.
        .password(hide)
        .desired_width(f32::INFINITY);
    let field = widgets::labelled(ui, "Username of this account", edit);
    if field.changed() {
        anyway.found = None;
    }
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if let Some(found) = &anyway.found {
        if !hide {
            let user = &found.user;
            widgets::text(
                ui,
                &format!("{} ({}), user ID {}", user.name, user.display_name, user.id),
            );
        }
        for (name, value) in said(Some(&found.moderation)) {
            widgets::hint(ui, &format!("{name}: {value}"));
        }
        widgets::hint(ui, "Check that this is the account the cookie came from.");
    }
    if let Some(why) = &anyway.error {
        widgets::remark(
            ui,
            crate::icons::Icon::Error,
            widgets::Tone::Error,
            &why.message,
        );
        widgets::hint(ui, &why.next_step);
    }
    let ready = !anyway.busy && !anyway.name.trim().is_empty();
    let yes = if anyway.found.is_some() {
        Button::new("Add anyway").primary()
    } else {
        Button::new("Look up").primary()
    };
    let answers = widgets::footer(
        ui,
        &[Button::new("Back")],
        &[
            Button::new("Leave it out"),
            yes.enabled(ready).busy(anyway.busy),
        ],
    );
    if answers[0].clicked() {
        anyway.open = false;
    }
    if answers[1].clicked() {
        anyway.next();
    }
    if (answers[2].clicked() || entered) && ready {
        // Enter only looks up: adding takes a press.
        if anyway.found.is_none() {
            run = Some(Box::new(move |app| app.look_up_refused(serial)));
        } else if answers[2].clicked() {
            run = Some(Box::new(move |app| app.add_refused(serial)));
        }
    }
    run
}

impl App {
    fn anyway(&mut self, serial: u64) -> Option<&mut Anyway> {
        match &mut self.dialog {
            Some(Dialog::Cookie(d)) if d.serial == serial => Some(&mut d.anyway),
            Some(Dialog::Browser(d)) if d.serial == serial => Some(&mut d.anyway),
            _ => None,
        }
    }

    pub(crate) fn look_up_refused(&mut self, serial: u64) {
        let Some(anyway) = self.anyway(serial) else {
            return;
        };
        let name = anyway.name.trim().to_owned();
        let Some(first) = anyway.kept.first() else {
            return;
        };
        if anyway.busy || name.is_empty() {
            return;
        }
        let (cookie, kind) = (first.cookie.clone(), first.kind);
        anyway.busy = true;
        anyway.error = None;
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.look_up_refused(&cookie, kind, &name).await;
            update(move |app| {
                let Some(anyway) = app.anyway(serial) else {
                    return;
                };
                anyway.busy = false;
                match found {
                    Ok(found) => anyway.found = Some(found),
                    Err(EngineError::Api(ApiError::NotFound)) => {
                        anyway.error = Some(Explanation {
                            message: "There is no Roblox user with that name.".to_owned(),
                            next_step: "Check the spelling of the username.".to_owned(),
                        });
                    }
                    Err(error) => anyway.error = Some(error.explain()),
                }
            })
        });
    }

    pub(crate) fn add_refused(&mut self, serial: u64) {
        let Some(anyway) = self.anyway(serial) else {
            return;
        };
        let (Some(first), false) = (anyway.kept.first(), anyway.busy) else {
            return;
        };
        let (line, cookie, password) = (first.line, first.cookie.clone(), first.password.clone());
        let Some(found) = anyway.found.clone() else {
            return;
        };
        anyway.busy = true;
        let engine = Arc::clone(&self.engine);
        self.background.write(async move {
            let done = engine.add_refused(found, cookie, password).await;
            update(move |app| app.refused_added(serial, line, done))
        });
    }

    fn refused_added(
        &mut self,
        serial: u64,
        line: Option<usize>,
        done: Result<ram_core::AccountId, EngineError>,
    ) {
        let id = match done {
            Ok(id) => id,
            Err(error @ EngineError::Vault(_)) => {
                self.saved::<()>(Err(error));
                self.refetch();
                self.dialog = None;
                return;
            }
            Err(error) => {
                if let Some(anyway) = self.anyway(serial) {
                    anyway.busy = false;
                    anyway.error = Some(error.explain());
                }
                return;
            }
        };
        self.saved(Ok(()));
        self.refetch();
        let name = self.name_of(id);
        self.info(format!(
            "{name} was added. A temporary browser from its menu shows what Roblox says."
        ));
        if let Some(anyway) = self.anyway(serial) {
            anyway.busy = false;
            anyway.next();
        }
        match (&mut self.dialog, line) {
            (Some(Dialog::Cookie(d)), Some(at)) if d.serial == serial => {
                if let Some(line) = d.lines.get_mut(at) {
                    line.outcome = Outcome::Added {
                        name,
                        renewed: false,
                    };
                }
            }
            (Some(Dialog::Cookie(d)), None) if d.serial == serial => {
                self.dialog = None;
                self.selection.set(id);
            }
            (Some(Dialog::Browser(d)), _) if d.serial == serial => {
                self.dialog = None;
                self.selection.set(id);
            }
            _ => {}
        }
    }
}
