//! What the window shows and does about account states and session checks.

use std::sync::Arc;

use eframe::egui::Ui;
use ram_core::{Account, AccountId, AccountState, Explanation, Severity, StateKind};
use time::OffsetDateTime;

use crate::account_list::ago_text;
use crate::app::{App, NoticeAction};
use crate::background::update;
use crate::icons::Icon;
use crate::protect::Held;
use crate::view::form_row;
use crate::widgets::{self, Button, Item, Status, Tone, switch};

impl App {
    /// The Sign-in column for an account with something to say. `None` while
    /// its state is ok.
    pub(crate) fn state_status(&self, id: AccountId) -> Option<Status> {
        let state = &self.account(id)?.state;
        let (icon, word, tone) = match state.kind {
            StateKind::Ok => return None,
            StateKind::Expired => (Icon::Error, "Expired", Tone::Error),
            StateKind::Moderated => (Icon::Ban, "Restricted", Tone::Error),
            StateKind::NeedsSecurityCheck => (Icon::Shield, "Security check", Tone::Warning),
            StateKind::LaunchFailed => (Icon::Warn, "Launch failed", Tone::Warning),
            StateKind::Done => (Icon::Check, "Done", Tone::Muted),
        };
        let words = match state.since {
            Some(since) => format!("{word}, {}", ago_text(since, OffsetDateTime::now_utc())),
            None => word.to_owned(),
        };
        Some(Status::new(icon, words, tone))
    }

    /// Why the account is in its state, for hover and screen readers.
    pub(crate) fn state_reason(&self, id: AccountId) -> Option<&str> {
        let state = &self.account(id)?.state;
        (state.kind != StateKind::Ok).then_some(state.reason.as_str())
    }

    pub(crate) fn on_account_state(&mut self, id: AccountId, state: AccountState) {
        let kind = state.kind;
        if let Some(account) = self.accounts.iter_mut().find(|a| a.id == id) {
            account.state = state;
        }
        // Sent only when the state changes, so this is said once.
        if kind == StateKind::NeedsSecurityCheck {
            self.security_notice(id);
        }
    }

    /// Offers the account's browser. The app never answers a check itself.
    fn security_notice(&mut self, id: AccountId) {
        let text = Explanation {
            message: format!("{}: Roblox asks for a security check.", self.name_of(id)),
            next_step: "Open its browser and complete the check yourself.".to_owned(),
        };
        self.act_notice(Severity::Warning, text, Some(NoticeAction::OpenBrowser(id)));
    }

    /// Says why a launch failed. A security check is said only once, however it
    /// was found.
    pub(crate) fn launch_failure(&mut self, id: AccountId, why: Explanation) {
        let kind = self.account(id).map(|a| a.state.kind);
        if kind == Some(StateKind::NeedsSecurityCheck) {
            return self.security_notice(id);
        }
        let expired = kind == Some(StateKind::Expired)
            || self.health.get(&id) == Some(&ram_core::SessionHealth::Expired);
        let text = Explanation {
            message: format!("{}: {}", self.name_of(id), why.message),
            next_step: why.next_step,
        };
        let action = expired.then_some(NoticeAction::SignIn(id));
        self.act_notice(Severity::Error, text, action);
    }

    pub(crate) fn done_item(&mut self, ui: &mut Ui, ids: &[AccountId]) {
        let done = |id: &AccountId| {
            self.account(*id)
                .is_some_and(|a| a.state.kind == StateKind::Done)
        };
        let marked = !ids.is_empty() && ids.iter().all(done);
        let words = if marked {
            "Remove done mark"
        } else {
            "Mark as done"
        };
        let item = Item::new(words).icon(Icon::Check).enabled(!ids.is_empty());
        if widgets::menu_item(ui, item).clicked() {
            let ids = ids.to_vec();
            if !marked && self.protected_count(&ids) > 0 {
                return self.ask_protected(Held::Done(ids));
            }
            self.set_done(ids, !marked);
        }
    }

    pub(crate) fn set_done(&mut self, ids: Vec<AccountId>, done: bool) {
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.set_done(&ids, done).await });
    }

    pub(crate) fn set_auto_refresh(&mut self, id: AccountId, on: bool) {
        let engine = Arc::clone(&self.engine);
        self.change(async move {
            let edit = |account: &mut Account| account.skip_auto_refresh = !on;
            engine.edit_account(id, edit).await
        });
    }

    /// The engine's usual check, with its pacing, over every account.
    pub(crate) fn check_all(&mut self) {
        self.check_health(self.accounts.iter().map(|a| a.id).collect());
    }

    pub(crate) fn check_health(&mut self, ids: Vec<AccountId>) {
        // One run at a time: a second would double the requests.
        if self.checking.is_some() {
            return self.info("A sign-in check is already running.");
        }
        // A run over everything counts as running, even over one account.
        if ids.len() > 1 || ids.len() == self.accounts.len() {
            self.checking = Some((0, ids.len()));
        }
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let checked = engine.check_health(&ids).await;
            update(move |app| {
                app.checking = None;
                if let Err(error) = checked {
                    app.report(&error);
                }
                app.refetch();
            })
        });
    }

    /// The button that stops a running check of several accounts.
    pub(crate) fn checking_button(&mut self, ui: &mut Ui) {
        let Some((done, total)) = self.checking else {
            return;
        };
        let words = format!("Stop checking ({done} of {total})");
        if ui.add(Button::new(&words)).clicked() {
            self.engine.cancel_checks();
        }
    }
}

/// The rows under Sign-in in the account detail. Returns the wanted position of
/// the renewal switch when it was pressed.
pub(crate) fn facts(ui: &mut Ui, account: &Account, width: f32) -> Option<bool> {
    let now = OffsetDateTime::now_utc();
    let line = |ui: &mut Ui, name: &str, value: String| {
        form_row(ui, name, width, |ui, label| {
            ui.add(eframe::egui::Label::new(value).wrap())
                .labelled_by(label);
        });
    };
    let state = &account.state;
    if state.kind != StateKind::Ok {
        let since = state
            .since
            .map(|at| format!(" Since {}.", ago_text(at, now)));
        let reason = format!("{}{}", state.reason, since.unwrap_or_default());
        line(ui, "Reason", reason);
    }
    if let Some(check) = &account.last_check {
        let value = format!("{}: {}", ago_text(check.at, now), check.reason);
        line(ui, "Last check", value);
    }
    crate::refused::facts(ui, account, width);
    let mut on = !account.skip_auto_refresh;
    let mut pressed = false;
    form_row(ui, "Auto renew", width, |ui, _| {
        pressed = switch(ui, &mut on, "Renew this sign-in by itself").changed();
    });
    pressed.then_some(on)
}
