//! What the user is told outside the window, and where.

use eframe::egui::{self, Key, Ui};

use super::{error, flag, optional};
use crate::app::App;
use crate::view::forget;
use crate::widgets::{self, Button, section, setting_row, switch};

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    let how = &mut app.editing.notifications;
    section(ui, "Tell me when", |ui| {
        flag(ui, "An account disconnects", "", &mut how.on_disconnect);
        flag(ui, "A sign-in expires", "", &mut how.on_session_expired);
        flag(ui, "A launch fails", "", &mut how.on_launch_failed);
        flag(
            ui,
            "The watcher closes a client",
            "",
            &mut how.on_watcher_closed,
        );
        flag(ui, "Rejoining gives up", "", &mut how.on_rejoin_gave_up);
        flag(
            ui,
            "An account hands over to another",
            "",
            &mut how.on_rotation,
        );
        flag(ui, "A group is finished", "", &mut how.on_group_finished);
        flag(ui, "A goal is met", "", &mut how.on_goal_met);
        flag(
            ui,
            "An account needs a security check",
            "Also sent with expired sign-ins.",
            &mut how.on_security_check,
        );
    });
    let saved = app.services.page.has_webhook;
    let every = &mut app.editing.system.status_every;
    let mut test = false;
    let mut remove = false;
    let mut test_saved = false;
    section(ui, "Where", |ui| {
        let title = "Windows notifications";
        setting_row(ui, title, "", |ui, _| {
            let button = Button::new("Send a test").name("Send a test notification");
            test = ui.add(button).clicked();
            switch(ui, &mut how.toast, title);
        });
        let title = "Discord messages";
        let about = if saved {
            "A webhook is saved. It is not shown again."
        } else {
            "Save a webhook address below first."
        };
        setting_row(ui, title, about, |ui, _| {
            if saved {
                let button = Button::new("Send a test").name("Test the saved webhook");
                test_saved = ui.add(button).clicked();
                let button = Button::new("Remove").name("Remove the webhook");
                remove = ui.add(button).clicked();
            }
            ui.add_enabled_ui(saved, |ui| switch(ui, &mut how.discord, title));
        });
    });
    widgets::hint(
        ui,
        "Account names are left out while usernames are hidden, unless the account has an alias.",
    );
    section(ui, "Status post", |ui| {
        ui.add_enabled_ui(saved, |ui| {
            let about = "CPU, memory and counts, without names. Only when something changed.";
            optional(
                ui,
                ("Post a status to Discord", about),
                every,
                30,
                1..=1440,
                " minutes apart",
            );
        });
    });
    section(ui, "Discord webhook", |ui| {
        egui::Frame::new().inner_margin(12).show(ui, |ui| {
            webhook(app, ui, saved);
        });
    });
    crate::view::schedules::webhook_settings(app, ui);
    if test_saved {
        app.test_saved_webhook(false);
    }
    if test {
        app.test_toast();
    }
    if remove {
        app.remove_webhook();
    }
}

/// The address is written, never shown.
fn webhook(app: &mut App, ui: &mut Ui, saved: bool) {
    ui.spacing_mut().item_spacing.y = 8.0;
    let name = if saved {
        "New webhook address"
    } else {
        "Webhook address"
    };
    let id = ui.make_persistent_id("webhook");
    let edit = egui::TextEdit::singleline(&mut app.services.page.webhook.0)
        .id(id)
        .password(true)
        .hint_text("https://discord.com/api/webhooks/\u{2026}")
        // Less the margins of the field.
        .desired_width(ui.available_width() - 18.0);
    let field = widgets::labelled(ui, name, edit);
    let typed = !app.services.page.webhook.0.trim().is_empty();
    if !typed && !field.has_focus() {
        // Undo would bring a cleared address back.
        forget(ui.ctx(), id);
    }
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    error(ui, &app.services.page.webhook_error);
    let (save, test) = ui
        .horizontal(|ui| {
            let save = Button::new("Save webhook").primary().enabled(typed);
            let save = ui.add(save).clicked();
            let test = Button::new("Test this address").enabled(typed);
            (save, ui.add(test).clicked())
        })
        .inner;
    if typed && (entered || save) {
        app.save_webhook();
    }
    if test {
        app.test_webhook();
    }
}
