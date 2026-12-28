//! The "Open browser at…" dialog.

use eframe::egui::{self, Key, Ui};

use crate::app::App;
use crate::browser_at::BrowserAt;
use crate::widgets::{self, Button};

use super::gate::error;

type Run = Box<dyn FnOnce(&mut App)>;

pub(super) fn dialog(app: &App, ui: &mut Ui, d: &mut BrowserAt) -> Option<Run> {
    let count = d.accounts.len();
    let open: Run = Box::new(App::submit_browser_at);
    let close: Run = Box::new(|app| app.dialog = None);
    if d.confirming {
        widgets::dialog_title(ui, &format!("Open {count} browser windows?"));
        widgets::text(ui, "One window opens for each selected account.");
        let yes = format!("Open {count} windows");
        // Cancel is where Open was, so that a second click there does nothing.
        let answers = widgets::footer(
            ui,
            &[],
            &[Button::new(&yes).primary(), Button::new("Cancel")],
        );
        if answers[0].clicked() {
            return Some(open);
        }
        return answers[1].clicked().then_some(close);
    }
    let who = match d.accounts.as_slice() {
        [one] => app.name_of(*one),
        _ => format!("{count} accounts"),
    };
    widgets::dialog_title(ui, &format!("Open browser as {who}"));
    widgets::text(
        ui,
        "Each account gets its own window, signed in. Suigin presses nothing on the page: \
         to join a group, press its button yourself.",
    );
    let edit = egui::TextEdit::singleline(&mut d.text)
        .hint_text("https://www.roblox.com/\u{2026} or a group ID")
        .desired_width(f32::INFINITY);
    let field = widgets::labelled(ui, "Address, group link or group ID", edit);
    if !std::mem::replace(&mut d.focused, true) {
        field.request_focus();
    }
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    error(ui, &d.error);
    let ready = !d.text.trim().is_empty();
    let answers = widgets::footer(
        ui,
        &[],
        &[
            Button::new("Cancel"),
            Button::new("Open").primary().enabled(ready),
        ],
    );
    if answers[0].clicked() {
        return Some(close);
    }
    (answers[1].clicked() || (entered && ready)).then_some(open)
}
