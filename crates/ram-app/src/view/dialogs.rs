//! Modal dialogs.

use eframe::egui::{self, Key, Modifiers, RichText};
use ram_core::AccountId;
use time::OffsetDateTime;

use crate::app::App;
use crate::dialog::{CookieEntry, Dialog, Import, ImportStep, Restore};
use crate::quick_login::{AddAccount, AddStep, QuickLogin, Step};
use crate::theme;

use super::forget;
use super::gate::{error, password};

/// What the user did in a dialog this frame.
enum Act {
    Close,
    LookUp,
    Approve,
    Decline,
    NewCode,
    Cookie,
    Browse,
    Preview,
    Commit,
    Remove(Vec<AccountId>),
    SignOut(AccountId),
    Sort,
    Restore,
    AcceptRisk,
    CloseAnyway,
    TryClose,
}

pub(super) fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut dialog) = app.dialog.take() else {
        return;
    };
    let hide = app.settings.general.hide_usernames;
    let mut act = None;
    egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        let tallest = (ctx.content_rect().height() - 80.0).max(200.0);
        egui::ScrollArea::vertical()
            .max_height(tallest)
            // Otherwise a step taller than the one before it is cut off.
            .min_scrolled_height(tallest)
            .show(ui, |ui| match &mut dialog {
                Dialog::QuickLogin(d) => {
                    quick_login(ui, d, &app.name_of(d.account), &mut act);
                }
                Dialog::AddAccount(d) => {
                    let name = match d.step {
                        AddStep::Done(id) => app.name_of(id),
                        _ => String::new(),
                    };
                    add_account(ui, d, &name, hide, &mut act);
                }
                Dialog::Cookie(d) => {
                    let name = d.account.map(|id| app.name_of(id));
                    cookie(ui, d, name, &mut act);
                }
                Dialog::Import(d) => import(ui, d, hide, &mut act),
                Dialog::Remove(ids) => {
                    ui.heading(if ids.len() == 1 {
                        format!("Remove {}?", app.name_of(ids[0]))
                    } else {
                        format!("Remove {} accounts?", ids.len())
                    });
                    ui.label(
                        "Their sign-ins and notes are deleted from this app. The Roblox \
                         accounts themselves are not affected. Earlier backups still hold them.",
                    );
                    buttons(ui, &mut act, "Remove", Act::Remove(ids.clone()));
                }
                Dialog::SignOutOthers(id) => {
                    ui.heading(format!("Sign out other sessions of {}?", app.name_of(*id)));
                    ui.label(
                        "Every other device and browser signed in to this account is signed \
                         out. This app stays signed in.",
                    );
                    buttons(ui, &mut act, "Sign them out", Act::SignOut(*id));
                }
                Dialog::SortByName => {
                    ui.heading("Sort all accounts by name?");
                    ui.label("This replaces the order you arranged. Groups stay as they are.");
                    buttons(ui, &mut act, "Sort", Act::Sort);
                }
                Dialog::Restore(d) => restore(ui, d, &mut act),
                Dialog::Risk(risk) => {
                    ui.heading(risk.title());
                    for paragraph in risk.notice() {
                        ui.label(*paragraph);
                        ui.add_space(4.0);
                    }
                    buttons(
                        ui,
                        &mut act,
                        "I accept the risk, turn it on",
                        Act::AcceptRisk,
                    );
                }
                Dialog::ExitFailed(why) => {
                    ui.heading("Your latest changes are not saved");
                    error(ui, &Some(why.clone()));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Try again").clicked() {
                            act = Some(Act::TryClose);
                        }
                        if ui.button("Keep the app open").clicked() {
                            act = Some(Act::Close);
                        }
                        if ui.button("Close and lose the changes").clicked() {
                            act = Some(Act::CloseAnyway);
                        }
                    });
                }
            });
    });
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        act = Some(Act::Close);
    }
    // Put it back first: the actions below work on the open dialog.
    app.dialog = Some(dialog);
    let Some(act) = act else {
        return;
    };
    match act {
        Act::Close => app.dialog = None,
        Act::LookUp => app.look_up(),
        Act::Approve => app.approve(),
        Act::Decline => app.decline(),
        Act::NewCode => app.open_add_account(),
        Act::Cookie => app.submit_cookie(),
        Act::Browse => app.browse(),
        Act::Preview => app.preview_import(),
        Act::Commit => app.commit_import(),
        Act::Remove(ids) => {
            app.dialog = None;
            app.remove(ids);
        }
        Act::SignOut(id) => {
            app.dialog = None;
            app.sign_out_others(id);
        }
        Act::Sort => {
            app.dialog = None;
            app.sort_by_name();
        }
        Act::Restore => app.restore(),
        Act::AcceptRisk => app.accept_risk(),
        Act::CloseAnyway => {
            app.dialog = None;
            app.may_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        Act::TryClose => {
            app.dialog = None;
            app.start_exit();
        }
    }
    ctx.request_repaint();
}

/// Cancel first, so that a stray second click never confirms.
fn buttons(ui: &mut egui::Ui, act: &mut Option<Act>, yes: &str, then: Act) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button("Cancel").clicked() {
            *act = Some(Act::Close);
        }
        if ui.button(yes).clicked() {
            *act = Some(then);
        }
    });
}

fn close_button(ui: &mut egui::Ui, act: &mut Option<Act>, text: &str) {
    if ui.button(text).clicked() {
        *act = Some(Act::Close);
    }
}

fn busy(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(text);
    });
}

fn quick_login(ui: &mut egui::Ui, d: &mut QuickLogin, name: &str, act: &mut Option<Act>) {
    ui.heading("Quick Log In");
    ui.label(format!("Sign another device in to {name}."));
    ui.add_space(4.0);
    let shades = theme::status(ui.visuals().dark_mode);
    ui.label(
        RichText::new(
            "Never enter a code someone else gave you. Whoever made the code gets full \
             access to this account.",
        )
        .strong()
        .color(shades.caution),
    );
    ui.add_space(8.0);
    match &d.step {
        Step::Enter | Step::Declined | Step::LookingUp => {
            if matches!(d.step, Step::Declined) {
                ui.label("Declined. Nothing was approved, and the code will expire by itself.");
                ui.add_space(4.0);
            }
            error(ui, &d.error);
            let idle = !matches!(d.step, Step::LookingUp);
            let label = ui.label("Code shown on the other device");
            let field = ui
                .add_enabled(
                    idle,
                    egui::TextEdit::singleline(&mut d.code.0)
                        .id_salt("quick code")
                        .font(egui::TextStyle::Monospace)
                        .desired_width(120.0),
                )
                .labelled_by(label.id);
            if !std::mem::replace(&mut d.focused, true) {
                field.request_focus();
            }
            if d.code.0.is_empty() {
                forget(ui.ctx(), field.id);
            }
            if d.from_clipboard {
                ui.weak("Filled in from your clipboard. Check it before you continue.");
            }
            if !idle {
                busy(ui, "Asking Roblox which device this is\u{2026}");
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ready = idle && !d.code.0.trim().is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new("Look up"))
                    .clicked()
                {
                    *act = Some(Act::LookUp);
                }
                close_button(ui, act, "Close");
            });
        }
        Step::Confirm(approval) => {
            ui.label("This device is asking to sign in:");
            let device = approval.device();
            egui::Grid::new("device").num_columns(2).show(ui, |ui| {
                for (what, value) in [("Device", &device.device), ("Location", &device.location)] {
                    ui.weak(what);
                    ui.label(value.as_deref().unwrap_or("Roblox did not say"));
                    ui.end_row();
                }
            });
            ui.label("Approve only if this is your own device and you started the sign-in.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Decline").clicked() {
                    *act = Some(Act::Decline);
                }
                if ui.button("Approve").clicked() {
                    *act = Some(Act::Approve);
                }
            });
        }
        Step::Approving => busy(ui, "Approving\u{2026}"),
        Step::Approved => {
            ui.label("Approved. The other device is signing in.");
            ui.add_space(8.0);
            close_button(ui, act, "Close");
        }
    }
}

fn add_account(
    ui: &mut egui::Ui,
    d: &mut AddAccount,
    added: &str,
    hide: bool,
    act: &mut Option<Act>,
) {
    ui.heading("Add an account with Quick Log In");
    ui.add_space(4.0);
    let new_code = |ui: &mut egui::Ui, act: &mut Option<Act>| {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Get a new code").clicked() {
                *act = Some(Act::NewCode);
            }
            close_button(ui, act, "Close");
        });
    };
    match &d.step {
        AddStep::Creating => {
            busy(ui, "Getting a code\u{2026}");
            close_button(ui, act, "Cancel");
        }
        AddStep::Waiting {
            code,
            expires_at,
            linked,
        } => {
            ui.label(
                "On a device where the account is already signed in, open Quick Log In and \
                 enter this code.",
            );
            ui.vertical_centered(|ui| {
                ui.add_space(6.0);
                let code = RichText::new(code.expose()).monospace().size(40.0).strong();
                ui.label(code);
                let left = (*expires_at - OffsetDateTime::now_utc())
                    .whole_seconds()
                    .max(0);
                ui.label(format!("Expires in {}:{:02}", left / 60, left % 60));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(1));
            });
            match linked {
                Some(name) => {
                    let who = match name {
                        Some(name) if !hide => format!("Code entered by {name}. "),
                        _ => "Code entered. ".to_owned(),
                    };
                    ui.label(
                        RichText::new(format!("{who}Approve it on your other device.")).strong(),
                    );
                }
                None => busy(ui, "Waiting for the code to be entered\u{2026}"),
            }
            error(ui, &d.problem);
            ui.add_space(8.0);
            close_button(ui, act, "Cancel");
        }
        AddStep::Finishing => busy(ui, "Approved. Signing in and saving\u{2026}"),
        AddStep::Done(_) => {
            ui.label(format!("{added} was added."));
            ui.add_space(8.0);
            close_button(ui, act, "Close");
        }
        AddStep::Expired => {
            ui.label("That code expired before it was approved.");
            new_code(ui, act);
        }
        AddStep::Cancelled => {
            ui.label("The sign-in was cancelled on the other device.");
            new_code(ui, act);
        }
        AddStep::Failed(why) => {
            error(ui, &Some(why.clone()));
            new_code(ui, act);
        }
    }
}

fn cookie(ui: &mut egui::Ui, d: &mut CookieEntry, name: Option<String>, act: &mut Option<Act>) {
    match name {
        Some(name) => ui.heading(format!("Sign in to {name} again")),
        None => ui.heading("Add an account with a cookie"),
    };
    ui.label(
        "Paste the .ROBLOSECURITY value of your own account. It is a full sign-in: never \
         share it, and never paste one somebody sent you.",
    );
    ui.add_space(6.0);
    error(ui, &d.error);
    ui.add_enabled_ui(!d.busy, |ui| {
        if password(ui, "Cookie", &mut d.cookie.0) {
            *act = Some(Act::Cookie);
        }
    });
    if d.busy {
        busy(ui, "Checking with Roblox\u{2026}");
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        close_button(ui, act, "Cancel");
        let ready = !d.busy && !d.cookie.0.trim().is_empty();
        if ui
            .add_enabled(ready, egui::Button::new("Sign in"))
            .clicked()
        {
            *act = Some(Act::Cookie);
        }
    });
}

fn import(ui: &mut egui::Ui, d: &mut Import, hide: bool, act: &mut Option<Act>) {
    ui.heading("Import from the original app");
    ui.label("The original file is only read. It is not changed, moved or deleted.");
    ui.add_space(6.0);
    error(ui, &d.error);
    match &d.step {
        ImportStep::Choose | ImportStep::Reading => {
            let idle = matches!(d.step, ImportStep::Choose);
            let label = ui.label("AccountData.json or one of its backups");
            ui.horizontal(|ui| {
                ui.add_enabled(
                    idle,
                    egui::TextEdit::singleline(&mut d.path).desired_width(320.0),
                )
                .labelled_by(label.id);
                if ui
                    .add_enabled(idle, egui::Button::new("Browse\u{2026}"))
                    .clicked()
                {
                    *act = Some(Act::Browse);
                }
            });
            if d.needs_password && password(ui, "Password of that file", &mut d.password.0) {
                *act = Some(Act::Preview);
            }
            if !idle {
                busy(ui, "Reading the file\u{2026}");
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                close_button(ui, act, "Cancel");
                let ready = idle && d.file().is_some();
                if ui
                    .add_enabled(ready, egui::Button::new("Show what is in it"))
                    .clicked()
                {
                    *act = Some(Act::Preview);
                }
            });
        }
        ImportStep::Preview(preview) => {
            let data = &preview.data;
            let without = data.accounts.iter().filter(|a| a.cookie.is_none()).count();
            ui.label(format!("Accounts: {}", data.accounts.len()));
            if without > 0 {
                ui.label(format!("  of which without a usable sign-in: {without}"));
            }
            ui.label(format!("Favourite games: {}", data.favourites.len()));
            ui.label(format!("Recent games: {}", data.recent.len()));
            ui.label("Accounts you already have are skipped, never overwritten.");
            if !preview.problems.is_empty() {
                ui.add_space(6.0);
                ui.label(format!("Problems: {}", preview.problems.len()));
                egui::ScrollArea::vertical()
                    .id_salt("problems")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        for problem in &preview.problems {
                            // Both halves can carry a username.
                            if hide {
                                ui.label("An item could not be read. Show usernames to see which.");
                            } else {
                                ui.label(format!("{}: {}", problem.item, problem.detail));
                            }
                        }
                    });
            }
            ui.add_space(6.0);
            ui.checkbox(
                &mut d.with_settings,
                "Also replace my settings with the imported ones",
            );
            if d.with_settings {
                ui.weak(
                    "Multi-instance, the cookie file option and the local API stay off. Turn \
                     them on in Settings after reading their notices.",
                );
            }
            buttons(ui, act, "Import", Act::Commit);
        }
        ImportStep::Adding => busy(ui, "Adding and saving\u{2026}"),
        ImportStep::Done(summary) => {
            ui.label(format!("Accounts added: {}", summary.added));
            ui.label(format!(
                "Already present, left as they were: {}",
                summary.skipped
            ));
            ui.label("The original file was not changed.");
            ui.add_space(8.0);
            close_button(ui, act, "Close");
        }
    }
}

fn restore(ui: &mut egui::Ui, d: &mut Restore, act: &mut Option<Act>) {
    ui.heading("Restore this backup?");
    ui.label(format!(
        "The accounts and settings are replaced by the backup from {}. What you have now is \
         kept as a new backup.",
        super::settings::when(d.backup.taken_at)
    ));
    ui.add_space(6.0);
    error(ui, &d.error);
    password(
        ui,
        "Backup password (leave empty if it had none)",
        &mut d.password.0,
    );
    if d.busy {
        busy(ui, "Restoring\u{2026}");
    } else {
        buttons(ui, act, "Restore", Act::Restore);
    }
}
