//! Modal dialogs.

use eframe::egui::{
    self, Align2, Event, Key, Modifiers, Pos2, Rect, Sense, Stroke, Ui, WidgetInfo,
    accesskit::Role, vec2,
};
use ram_core::AccountId;
use time::OffsetDateTime;

use crate::app::App;
use crate::dialog::{CookieEntry, Dialog, Import, ImportStep, Restore};
use crate::icons::{self, Icon};
use crate::quick_login::{AddAccount, AddStep, QuickLogin, Step};
use crate::theme::{self, Type};
use crate::widgets::{self, Button, RiskAnswer, Status, Tone, Width};

use super::forget;
use super::gate::{error, password};

/// What the user did in a dialog this frame.
enum Act {
    Close,
    LookUp,
    Approve,
    Decline,
    AnotherCode,
    NewCode,
    Cookie,
    PasteCookie,
    OpenImport,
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
    CloseAll,
    DeleteSession(uuid::Uuid),
    /// An action of a page's own dialog.
    Run(Box<dyn FnOnce(&mut App)>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    QuickLogin,
    Cookie,
    Original,
}

/// True when nothing with this key was drawn in the pass before.
fn first_frame(ctx: &egui::Context, key: &str) -> bool {
    let id = egui::Id::unique(("first frame", key));
    let now = ctx.cumulative_pass_nr();
    let last: Option<u64> = ctx.data(|d| d.get_temp(id));
    ctx.data_mut(|d| d.insert_temp(id, now));
    last.is_none_or(|last| last + 1 < now)
}

/// Draws the open dialog. Returns the area it covers.
pub(super) fn show(app: &mut App, ctx: &egui::Context) -> Option<Rect> {
    let mut dialog = app.dialog.take()?;
    let hide = app.settings.general.hide_usernames;
    let width = match &dialog {
        Dialog::AddAccount(_) => 660.0,
        Dialog::Cookie(d) if d.account.is_none() => 660.0,
        Dialog::Import(d) if matches!(d.step, ImportStep::Choose) => 660.0,
        Dialog::Import(_) => 600.0,
        Dialog::QuickLogin(_) => 360.0,
        _ => 420.0,
    };
    let mut act = None;
    let modal = widgets::dialog(ctx, width, |ui| match &mut dialog {
        Dialog::QuickLogin(d) => quick_login(app, ui, d, &mut act),
        Dialog::AddAccount(d) => {
            let name = match d.step {
                AddStep::Done(id) => app.name_of(id),
                _ => String::new(),
            };
            add_pane(ui, Method::QuickLogin, &mut act, |ui, act| {
                add_account(ui, d, &name, hide, act);
            });
        }
        Dialog::Cookie(d) => match d.account.map(|id| app.name_of(id)) {
            Some(name) => {
                widgets::dialog_title(ui, &format!("Sign in to {name} again"));
                cookie(ui, d, &mut act);
            }
            None => add_pane(ui, Method::Cookie, &mut act, |ui, act| {
                cookie(ui, d, act);
            }),
        },
        Dialog::Import(d) => {
            if matches!(d.step, ImportStep::Choose) {
                add_pane(ui, Method::Original, &mut act, |ui, act| {
                    import(app, ui, d, hide, act);
                });
            } else {
                import(app, ui, d, hide, &mut act);
            }
        }
        Dialog::Remove(ids) => {
            widgets::dialog_title(
                ui,
                &if ids.len() == 1 {
                    format!("Remove {}?", app.name_of(ids[0]))
                } else {
                    format!("Remove {} accounts?", ids.len())
                },
            );
            widgets::text(
                ui,
                "Their sign-ins and notes are deleted from this app. The Roblox accounts \
                 themselves are not affected. Earlier backups still hold them.",
            );
            buttons(
                ui,
                &mut act,
                Button::new("Remove").danger(),
                Act::Remove(ids.clone()),
            );
        }
        Dialog::SignOutOthers(id) => {
            widgets::dialog_title(
                ui,
                &format!("Sign out other sessions of {}?", app.name_of(*id)),
            );
            widgets::text(
                ui,
                "Every other device and browser signed in to this account is signed out. \
                 This app stays signed in.",
            );
            buttons(
                ui,
                &mut act,
                Button::new("Sign them out").primary(),
                Act::SignOut(*id),
            );
        }
        Dialog::SortByName => {
            widgets::dialog_title(ui, "Sort all accounts by name?");
            widgets::text(
                ui,
                "This replaces the order you arranged. Groups stay as they are.",
            );
            buttons(ui, &mut act, Button::new("Sort").primary(), Act::Sort);
        }
        Dialog::Restore(d) => restore(ui, d, &mut act),
        Dialog::CloseAll => {
            let title = match app.running.len() {
                1 => "Close the running client?".to_owned(),
                count => format!("Close all {count} clients?"),
            };
            widgets::dialog_title(ui, &title);
            widgets::text(
                ui,
                "They are not relaunched. Queued launches still start; cancel those in the \
                 launch queue.",
            );
            let close = Button::new("Close all").danger();
            buttons(ui, &mut act, close, Act::CloseAll);
        }
        Dialog::DeleteSession(id) => {
            let name = app.sessions.list.iter().find(|s| s.id == *id);
            let name = name.map_or("this session", |s| s.name.as_str());
            widgets::dialog_title(ui, &format!("Delete {name}?"));
            widgets::text(
                ui,
                "Its list of accounts, games, window positions and hotkey is deleted. The \
                 accounts stay.",
            );
            let delete = Button::new("Delete").danger();
            buttons(ui, &mut act, delete, Act::DeleteSession(*id));
        }
        Dialog::Game(d) => {
            act = super::games::dialog(ui, d).map(|run| Act::Run(Box::new(run)));
        }
        Dialog::Tool(d) => act = super::tools::dialog(app, ui, d).map(Act::Run),
        Dialog::Risk(risk) => {
            let focus = first_frame(ui.ctx(), "risk");
            let (what, risks) = risk.notice();
            let answer = widgets::risk_notice(
                ui,
                risk.title(),
                what,
                risks,
                "I understand, turn it on",
                focus,
            );
            match answer {
                Some(RiskAnswer::KeepOff) => act = Some(Act::Close),
                Some(RiskAnswer::Accept) => act = Some(Act::AcceptRisk),
                None => {}
            }
        }
        Dialog::ExitFailed(why) => {
            widgets::dialog_title(ui, "Your latest changes are not saved");
            error(ui, &Some(why.clone()));
            let answers = widgets::footer(
                ui,
                &[],
                &[
                    Button::new("Close and lose the changes").danger(),
                    Button::new("Keep the app open"),
                    Button::new("Try again").primary(),
                ],
            );
            for (answer, then) in answers
                .iter()
                .zip([Act::CloseAnyway, Act::Close, Act::TryClose])
            {
                if answer.clicked() {
                    act = Some(then);
                }
            }
        }
    });
    if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        act = Some(Act::Close);
    }
    let area = modal.response.rect;
    // Put it back first: the actions below work on the open dialog.
    app.dialog = Some(dialog);
    let Some(act) = act else {
        return Some(area);
    };
    match act {
        Act::Close => app.dialog = None,
        Act::LookUp => app.look_up(),
        Act::Approve => app.approve(),
        Act::Decline => app.decline(),
        Act::AnotherCode => {
            if let Some(Dialog::QuickLogin(d)) = &mut app.dialog {
                d.step = Step::Enter;
                d.focused = false;
            }
        }
        Act::NewCode => app.open_add_account(),
        Act::Cookie => app.submit_cookie(),
        Act::PasteCookie => app.open_cookie(None),
        Act::OpenImport => app.open_import(),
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
        Act::CloseAll => {
            app.dialog = None;
            app.close_all_clients();
        }
        Act::DeleteSession(id) => {
            app.dialog = None;
            app.delete_session(id);
        }
        Act::AcceptRisk => app.accept_risk(),
        Act::CloseAnyway => {
            app.dialog = None;
            app.may_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        Act::Run(run) => run(app),
        Act::TryClose => {
            app.dialog = None;
            app.start_exit();
        }
    }
    ctx.request_repaint();
    Some(area)
}

/// Cancel first, so that a stray second click never confirms.
fn buttons(ui: &mut Ui, act: &mut Option<Act>, yes: Button<'_>, then: Act) {
    let answers = widgets::footer(ui, &[], &[Button::new("Cancel"), yes]);
    if answers[0].clicked() {
        *act = Some(Act::Close);
    }
    if answers[1].clicked() {
        *act = Some(then);
    }
}

/// The last button of a footer is the filled one.
fn choices(ui: &mut Ui, act: &mut Option<Act>, list: Vec<(Button<'_>, Act)>) {
    let (buttons, acts): (Vec<_>, Vec<_>) = list.into_iter().unzip();
    for (answer, then) in widgets::footer(ui, &[], &buttons).iter().zip(acts) {
        if answer.clicked() {
            *act = Some(then);
        }
    }
}

/// The ways to add an account beside the one that is chosen.
fn add_pane(
    ui: &mut Ui,
    current: Method,
    act: &mut Option<Act>,
    content: impl FnOnce(&mut Ui, &mut Option<Act>),
) {
    let p = widgets::palette(ui);
    ui.horizontal(|ui| {
        widgets::dialog_title(ui, "Add account");
        ui.add_space((ui.available_width() - theme::CONTROL).max(0.0));
        if ui.add(Button::only(Icon::Close, "Close dialog")).clicked() {
            *act = Some(Act::Close);
        }
    });
    widgets::rule(ui);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        ui.vertical(|ui| {
            ui.set_width(210.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (method, icon, name, note) in [
                (
                    Method::QuickLogin,
                    Icon::Key,
                    "Quick Log In",
                    "No password needed",
                ),
                (
                    Method::Cookie,
                    Icon::Copy,
                    "Paste a cookie",
                    "One account at a time",
                ),
                (
                    Method::Original,
                    Icon::Folder,
                    "Original app",
                    "Import AccountData.json",
                ),
            ] {
                let on = method == current;
                let (rect, response) = ui.allocate_exact_size(vec2(210.0, 48.0), Sense::click());
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
                if on || response.hovered() {
                    let fill = if on { p.selected } else { p.hover };
                    ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, fill);
                }
                widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
                let at = Pos2::new(rect.left() + 18.0, rect.center().y);
                icons::paint(ui.painter(), icon, at, theme::ICON, p.text);
                for (words, style, colour, y) in [
                    (name, Type::Strong, p.text, 16.0),
                    (note, Type::Secondary, p.text3, 33.0),
                ] {
                    widgets::line(
                        ui.painter(),
                        rect.left_top() + vec2(36.0, y),
                        Align2::LEFT_CENTER,
                        rect.width() - 40.0,
                        words,
                        style,
                        colour,
                    );
                }
                if response.clicked() && !on {
                    *act = Some(match method {
                        Method::QuickLogin => Act::NewCode,
                        Method::Cookie => Act::PasteCookie,
                        Method::Original => Act::OpenImport,
                    });
                }
            }
        });
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(220.0);
            content(ui, act);
        });
    });
}

fn heading(app: &App, ui: &mut Ui, id: AccountId, title: &str, under: &str) {
    let p = widgets::palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (face, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        let picture = app.account(id).and_then(|a| app.faces.get(&a.user_id));
        widgets::face(
            ui,
            face,
            picture,
            &app.name_of(id),
            false,
            theme::RADIUS_CARD,
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            widgets::dialog_title(ui, title);
            ui.add(egui::Label::new(Type::Body.text(under).color(p.text3)).wrap());
        });
    });
}

fn warning(ui: &mut Ui) {
    let p = widgets::palette(ui);
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.warning))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                widgets::icon(ui, Icon::Warn, p.warning);
                let words = "Never enter a code someone else gave you. Whoever has that code \
                             gets into this account.";
                ui.add(egui::Label::new(Type::Strong.text(words)).wrap());
            });
        });
}

fn quick_login(app: &App, ui: &mut Ui, d: &mut QuickLogin, act: &mut Option<Act>) {
    let name = app.name_of(d.account);
    match &d.step {
        Step::Enter | Step::LookingUp => {
            let under = format!("Sign another device in as {name}");
            heading(app, ui, d.account, "Quick Log In", &under);
            warning(ui);
            let idle = !matches!(d.step, Step::LookingUp);
            let label = ui.label(Type::Strong.text("Code"));
            let mut font = Type::FirstRun.font();
            font.size = 24.0;
            let edit = egui::TextEdit::singleline(&mut d.code.0)
                .id_salt("quick code")
                .font(font)
                .align(egui::Align2::CENTER_CENTER)
                .interactive(idle)
                .desired_width(f32::INFINITY);
            let field = widgets::field(ui, edit).labelled_by(label.id);
            if !std::mem::replace(&mut d.focused, true) {
                field.request_focus();
            }
            if d.code.0.is_empty() {
                forget(ui.ctx(), field.id);
            }
            error(ui, &d.error);
            widgets::hint(
                ui,
                if d.from_clipboard {
                    "Filled in from your clipboard. Check it before you continue."
                } else {
                    "Six characters, shown on the device you are signing in to."
                },
            );
            let ready = idle && !d.code.0.trim().is_empty();
            let look = Button::new("Look up code")
                .primary()
                .enabled(ready || !idle)
                .busy(!idle);
            choices(
                ui,
                act,
                vec![(Button::new("Cancel"), Act::Close), (look, Act::LookUp)],
            );
        }
        Step::Confirm(approval) => {
            let under = format!("It will be signed in as {name}");
            heading(app, ui, d.account, "Is this your device?", &under);
            device(ui, approval.device());
            warning(ui);
            let focus = !std::mem::replace(&mut d.focused, true);
            answers(ui, act, focus, false);
        }
        Step::Approving => {
            let under = format!("It will be signed in as {name}");
            heading(app, ui, d.account, "Is this your device?", &under);
            warning(ui);
            answers(ui, act, false, true);
        }
        Step::Approved | Step::Declined => {
            let (title, under) = if matches!(d.step, Step::Approved) {
                (
                    "Device signed in",
                    format!("The other device can now use {name}."),
                )
            } else {
                (
                    "Declined",
                    "Nothing was approved, and the code will expire by itself.".to_owned(),
                )
            };
            heading(app, ui, d.account, title, &under);
            choices(
                ui,
                act,
                vec![
                    (Button::new("Enter another code"), Act::AnotherCode),
                    (Button::new("Done").primary(), Act::Close),
                ],
            );
        }
    }
}

fn device(ui: &mut Ui, device: &ram_core::quick_login::DeviceInfo) {
    let p = widgets::palette(ui);
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (what, value) in [("Device", &device.device), ("Location", &device.location)] {
                super::form_row(ui, what, 72.0, |ui, label| {
                    let value = value.as_deref().unwrap_or("Roblox did not say");
                    ui.add(egui::Label::new(Type::Strong.text(value)).wrap())
                        .labelled_by(label);
                });
            }
        });
}

/// Decline and Approve, the same size and look. Focus starts on Decline, and
/// Enter never approves.
fn answers(ui: &mut Ui, act: &mut Option<Act>, focus: bool, approving: bool) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        let decline = ui.add(Button::new("Decline").width(width).enabled(!approving));
        if focus {
            decline.request_focus();
        }
        // Only the button above may see the Enter key.
        ui.input_mut(|i| {
            i.events.retain(|e| {
                !matches!(
                    e,
                    Event::Key {
                        key: Key::Enter,
                        ..
                    }
                )
            });
        });
        let approve = ui.add(Button::new("Approve").width(width).busy(approving));
        if decline.clicked() {
            *act = Some(Act::Decline);
        }
        if approve.clicked() {
            *act = Some(Act::Approve);
        }
    });
}

/// The big code with its expiry, or the status alone.
fn code_box(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let p = widgets::palette(ui);
    egui::Frame::new()
        .fill(p.background)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(theme::RADIUS_CARD)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui);
        });
}

fn add_account(ui: &mut Ui, d: &mut AddAccount, added: &str, hide: bool, act: &mut Option<Act>) {
    let again = |ui: &mut Ui, act: &mut Option<Act>| {
        choices(
            ui,
            act,
            vec![
                (Button::new("Close"), Act::Close),
                (Button::new("Get a new code").primary(), Act::NewCode),
            ],
        );
    };
    let ended = |ui: &mut Ui, icon, tone, words: &str| {
        code_box(ui, |ui| widgets::remark(ui, icon, tone, words));
    };
    let cancel = vec![(Button::new("Cancel"), Act::Close)];
    match &d.step {
        AddStep::Creating => {
            code_box(ui, |ui| widgets::working(ui, "Getting a code\u{2026}"));
            choices(ui, act, cancel);
        }
        AddStep::Waiting {
            code,
            expires_at,
            linked,
        } => {
            widgets::text(
                ui,
                "On a device that is already signed in to Roblox, open Quick Log In and \
                 enter this code.",
            );
            let left = (*expires_at - OffsetDateTime::now_utc())
                .whole_seconds()
                .max(0);
            let total = *d.lifetime.get_or_insert(left.max(1));
            code_box(ui, |ui| {
                let p = widgets::palette(ui);
                let mut font = Type::FirstRun.font();
                font.size = 34.0;
                ui.add(egui::Label::new(
                    egui::RichText::new(code.expose())
                        .font(font)
                        .extra_letter_spacing(6.0),
                ));
                let size = vec2(ui.available_width(), 3.0);
                let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_filled(bar, 1, p.border);
                let part = (left as f32 / total as f32).clamp(0.0, 1.0);
                ui.painter().rect_filled(
                    bar.with_max_x(bar.left() + bar.width() * part),
                    1,
                    p.text,
                );
                ui.horizontal(|ui| {
                    let words = format!("Expires in {}:{:02}", left / 60, left % 60);
                    ui.label(Type::Body.text(words).color(p.text2));
                    let copy = Button::new("Copy").icon(Icon::Copy).quiet();
                    ui.add_space((ui.available_width() - copy.size(ui).x).max(0.0));
                    if ui.add(copy).clicked() {
                        ui.ctx().copy_text(code.expose().to_owned());
                    }
                });
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(1));
            });
            match linked {
                Some(name) => {
                    let who = match name {
                        Some(name) if !hide => format!("Code entered by {name}."),
                        _ => "Code entered.".to_owned(),
                    };
                    let words = format!("{who} Approve it on your other device.");
                    widgets::remark(ui, Icon::User, Tone::Plain, &words);
                }
                None => widgets::working(ui, "Waiting for the code to be entered\u{2026}"),
            }
            error(ui, &d.problem);
            choices(ui, act, cancel);
        }
        AddStep::Finishing => {
            code_box(ui, |ui| {
                widgets::working(ui, "Approved. Signing in and saving\u{2026}");
            });
        }
        AddStep::Done(_) => {
            ended(
                ui,
                Icon::OkCircle,
                Tone::Success,
                &format!("{added} was added."),
            );
            choices(
                ui,
                act,
                vec![
                    (Button::new("Add another"), Act::NewCode),
                    (Button::new("Done").primary(), Act::Close),
                ],
            );
        }
        AddStep::Expired => {
            let words = "That code expired before it was approved.";
            ended(ui, Icon::Clock, Tone::Warning, words);
            again(ui, act);
        }
        AddStep::Cancelled => {
            let words = "The sign-in was cancelled on the other device.";
            ended(ui, Icon::Close, Tone::Warning, words);
            again(ui, act);
        }
        AddStep::Failed(why) => {
            error(ui, &Some(why.clone()));
            again(ui, act);
        }
    }
}

fn cookie(ui: &mut Ui, d: &mut CookieEntry, act: &mut Option<Act>) {
    widgets::text(
        ui,
        "Paste the .ROBLOSECURITY value of your own account. It is a full sign-in: never \
         share it, and never paste one somebody sent you.",
    );
    ui.add_enabled_ui(!d.busy, |ui| {
        if password(ui, "Cookie", &mut d.cookie.0) {
            *act = Some(Act::Cookie);
        }
    });
    error(ui, &d.error);
    let ready = !d.busy && !d.cookie.0.trim().is_empty();
    let sign_in = Button::new("Sign in")
        .primary()
        .enabled(ready || d.busy)
        .busy(d.busy);
    choices(
        ui,
        act,
        vec![(Button::new("Cancel"), Act::Close), (sign_in, Act::Cookie)],
    );
}

fn import(app: &App, ui: &mut Ui, d: &mut Import, hide: bool, act: &mut Option<Act>) {
    let only = "The file is only read. It is not changed, moved or deleted.";
    match &d.step {
        ImportStep::Choose | ImportStep::Reading => {
            let idle = matches!(d.step, ImportStep::Choose);
            widgets::text(ui, "Bring over your accounts from Roblox Account Manager. ");
            widgets::hint(ui, only);
            let p = widgets::palette(ui);
            let label = ui.label(
                Type::Secondary
                    .text("AccountData.json or one of its backups")
                    .color(p.text2),
            );
            ui.horizontal(|ui| {
                let browse = Button::new("Browse\u{2026}").enabled(idle);
                let room = ui.available_width() - browse.size(ui).x - 30.0;
                let edit = egui::TextEdit::singleline(&mut d.path)
                    .interactive(idle)
                    .desired_width(room.max(80.0));
                widgets::field(ui, edit).labelled_by(label.id);
                if ui.add(browse).clicked() {
                    *act = Some(Act::Browse);
                }
            });
            if d.needs_password && password(ui, "Password of that file", &mut d.password.0) {
                *act = Some(Act::Preview);
            }
            error(ui, &d.error);
            let ready = idle && d.file().is_some();
            let show = Button::new("Show what is in it")
                .primary()
                .enabled(ready || !idle)
                .busy(!idle);
            choices(
                ui,
                act,
                vec![(Button::new("Cancel"), Act::Close), (show, Act::Preview)],
            );
        }
        ImportStep::Preview(preview) => {
            widgets::dialog_title(ui, "Check before importing");
            widgets::hint(ui, only);
            error(ui, &d.error);
            let data = &preview.data;
            let states: Vec<Status> = data
                .accounts
                .iter()
                .map(|record| {
                    let id = record.account.user_id;
                    if id.0 != 0 && app.accounts.iter().any(|have| have.user_id == id) {
                        Status::new(Icon::Info, "Already here. Skipped", Tone::Plain)
                    } else if record.cookie.is_none() {
                        Status::new(
                            Icon::Warn,
                            "No sign-in. Added, sign in again",
                            Tone::Warning,
                        )
                    } else {
                        Status::new(Icon::OkCircle, "Ready", Tone::Plain)
                    }
                })
                .collect();
            let count = |icon| states.iter().filter(|s| s.icon == icon).count();
            let (ready, sign_in, here) =
                (count(Icon::OkCircle), count(Icon::Warn), count(Icon::Info));
            let new = ready + sign_in;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                Status::new(Icon::OkCircle, format!("{ready} ready"), Tone::Plain).show(ui);
                if sign_in > 0 {
                    let words = format!("{sign_in} without a sign-in");
                    Status::new(Icon::Warn, words, Tone::Warning).show(ui);
                }
                if here > 0 {
                    let words = format!("{here} already here");
                    Status::new(Icon::Info, words, Tone::Plain).show(ui);
                }
                if !preview.problems.is_empty() {
                    let words = format!("{} problems", preview.problems.len());
                    Status::new(Icon::Error, words, Tone::Error).show(ui);
                }
            });
            let games = format!(
                "Favourite games: {}. Recent games: {}.",
                data.favourites.len(),
                data.recent.len()
            );
            widgets::hint(ui, &games);

            let columns = [Width::Share(1.0), Width::Fixed(120.0), Width::Fixed(250.0)];
            ui.spacing_mut().item_spacing.y = 0.0;
            widgets::table_header(
                ui,
                &[
                    ("Account", columns[0], false),
                    ("Group", columns[1], false),
                    ("Result", columns[2], false),
                ],
            );
            egui::ScrollArea::vertical()
                .id_salt("import accounts")
                .max_height(180.0)
                .show_rows(ui, theme::ACCOUNT_ROW, states.len(), |ui, shown| {
                    let p = widgets::palette(ui);
                    for at in shown {
                        let account = &data.accounts[at].account;
                        let name = if hide {
                            format!("Account {}", at + 1)
                        } else {
                            account.username.clone()
                        };
                        let size = vec2(ui.available_width(), theme::ACCOUNT_ROW);
                        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                        widgets::row_back(ui, rect, false, false);
                        let cells = widgets::columns(rect, &columns);
                        for (cell, words) in cells.iter().zip([&name, &account.group]) {
                            widgets::line(
                                ui.painter(),
                                cell.left_center(),
                                Align2::LEFT_CENTER,
                                cell.width() - 8.0,
                                words,
                                Type::Body,
                                p.text,
                            );
                        }
                        states[at].paint(ui, cells[2]);
                    }
                });
            ui.spacing_mut().item_spacing.y = 8.0;
            if !preview.problems.is_empty() {
                egui::ScrollArea::vertical()
                    .id_salt("problems")
                    .max_height(90.0)
                    .show(ui, |ui| {
                        for problem in &preview.problems {
                            // Both halves can carry a username.
                            let words = if hide {
                                "An item could not be read. Show usernames to see which.".to_owned()
                            } else {
                                format!("{}: {}", problem.item, problem.detail)
                            };
                            widgets::remark(ui, Icon::Error, Tone::Error, &words);
                        }
                    });
            }
            ui.horizontal(|ui| {
                let name = "Also replace my settings with the imported ones";
                widgets::switch(ui, &mut d.with_settings, name);
                ui.label(name);
            });
            if d.with_settings {
                widgets::hint(
                    ui,
                    "Multi-instance, the cookie file option and the local API stay off. Turn \
                     them on in Settings after reading their notices.",
                );
            }
            let words = if new == 1 {
                "Import 1 account".to_owned()
            } else {
                format!("Import {new} accounts")
            };
            buttons(ui, act, Button::new(&words).primary(), Act::Commit);
        }
        ImportStep::Adding => {
            widgets::dialog_title(ui, "Importing");
            widgets::working(ui, "Adding and saving\u{2026}");
        }
        ImportStep::Done(summary) => {
            widgets::dialog_title(ui, "Import finished");
            ui.label(format!("Accounts added: {}", summary.added));
            ui.label(format!(
                "Already present, left as they were: {}",
                summary.skipped
            ));
            widgets::hint(ui, "The original file was not changed.");
            choices(ui, act, vec![(Button::new("Close").primary(), Act::Close)]);
        }
    }
}

fn restore(ui: &mut Ui, d: &mut Restore, act: &mut Option<Act>) {
    widgets::dialog_title(ui, "Restore this backup?");
    widgets::text(
        ui,
        &format!(
            "The accounts and settings are replaced by the backup from {}. What you have now \
             is kept as a new backup.",
            super::settings::when(d.backup.taken_at)
        ),
    );
    error(ui, &d.error);
    password(
        ui,
        "Backup password (leave empty if it had none)",
        &mut d.password.0,
    );
    let restore = Button::new("Restore").primary().busy(d.busy);
    buttons(ui, act, restore, Act::Restore);
}
