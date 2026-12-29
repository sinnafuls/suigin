//! Protected accounts in the window: the toggle, and asking before an action on
//! a selection that includes one.

use std::sync::Arc;

use eframe::egui::{Rect, Ui, WidgetInfo, accesskit::Role};
use ram_core::{AccountId, JoinTarget};

use crate::app::App;
use crate::dialog::Dialog;
use crate::icons::{self, Icon};
use crate::widgets::{self, Item};

/// What waits for the user's yes.
pub(crate) enum Held {
    Launch(Vec<(AccountId, JoinTarget)>),
    Done(Vec<AccountId>),
    Close(Vec<AccountId>),
}

impl App {
    pub(crate) fn is_protected(&self, id: AccountId) -> bool {
        self.account(id).is_some_and(|a| a.protected)
    }

    pub(crate) fn protected_count(&self, ids: &[AccountId]) -> usize {
        ids.iter().filter(|&&id| self.is_protected(id)).count()
    }

    /// The account menu item: protects all of them, or none when all are.
    pub(crate) fn protect_item(&mut self, ui: &mut Ui, ids: &[AccountId]) {
        let all = !ids.is_empty() && self.protected_count(ids) == ids.len();
        let words = if all { "Stop protecting" } else { "Protect" };
        let item = Item::new(words).icon(Icon::Lock).enabled(!ids.is_empty());
        if widgets::menu_item(ui, item).clicked() {
            self.set_protected(ids.to_vec(), !all);
        }
    }

    pub(crate) fn set_protected(&mut self, ids: Vec<AccountId>, on: bool) {
        let engine = Arc::clone(&self.engine);
        self.change(async move { engine.edit_accounts(&ids, |a| a.protected = on).await });
    }

    pub(crate) fn ask_protected(&mut self, held: Held) {
        self.dialog = Some(Dialog::Protected(held));
    }

    /// The user said yes.
    pub(crate) fn run_held(&mut self, held: Held) {
        match held {
            Held::Launch(jobs) => self.start_jobs(jobs),
            Held::Done(ids) => self.set_done(ids, true),
            Held::Close(ids) => self.close_clients_of(&ids),
        }
    }

    /// The question's title, what it says and the button that goes on.
    pub(crate) fn held_words(&self, held: &Held) -> (String, String, &'static str) {
        let (ids, doing, button): (Vec<AccountId>, _, _) = match held {
            Held::Launch(jobs) => (jobs.iter().map(|j| j.0).collect(), "Launch", "Launch"),
            Held::Done(ids) => (ids.clone(), "Mark as done:", "Mark as done"),
            Held::Close(ids) => (ids.clone(), "Close the clients of", "Close"),
        };
        let what = match ids[..] {
            [id] => self.name_of(id),
            _ => format!("{} accounts", ids.len()),
        };
        let count = self.protected_count(&ids);
        let mut note = match (ids.len(), count) {
            (1, _) => "This account is protected.".to_owned(),
            (_, 1) => "One of them is protected.".to_owned(),
            _ => format!("{count} of them are protected."),
        };
        if matches!(held, Held::Done(_)) {
            note.push_str(" A protected account's client stays open and is not replaced.");
        }
        (format!("{doing} {what}?"), note, button)
    }
}

/// The mark of a protected account on its row or face.
pub(crate) fn badge(ui: &mut Ui, area: Rect, name: &str) {
    let p = widgets::palette(ui);
    icons::paint(ui.painter(), Icon::Lock, area.center(), 13.0, p.text2);
    let id = ui.scope_id().with(("protected", name));
    let mark = ui.interact(area, id, eframe::egui::Sense::empty());
    let label = format!("{name} is protected");
    mark.widget_info(|| WidgetInfo::labeled(Role::Image, true, &label));
}
