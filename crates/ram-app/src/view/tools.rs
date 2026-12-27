//! Account tools: what can be done to one account on Roblox. A subpage of
//! Accounts.

use std::future::Future;
use std::sync::Arc;

use eframe::egui::{self, Align2, Key, Rect, Sense, Ui, WidgetInfo, accesskit::Role, pos2, vec2};
use ram_core::roblox::{FollowPrivacy, Outfit, PinState, User, WearResult};
use ram_core::{AccountId, ApiError, Explain, Explanation, SecretString};
use ram_engine::EngineError;

use crate::app::App;
use crate::background::update;
use crate::dialog::{Dialog, SecretInput};
use crate::icons::Icon;
use crate::theme::{self, Type};
use crate::view::forget;
use crate::widgets::{self, Button, Item, Tone, section, setting_row};

const FOLLOW: [(FollowPrivacy, &str); 5] = [
    (FollowPrivacy::Everyone, "Everyone"),
    (FollowPrivacy::Followers, "Friends, followed and followers"),
    (FollowPrivacy::Following, "Friends and followed"),
    (FollowPrivacy::Friends, "Friends"),
    (FollowPrivacy::NoOne, "No one"),
];

/// Where the text of the secret fields is remembered by egui.
const SECRET_FIELDS: [&str; 5] = [
    "tool current",
    "tool new",
    "tool again",
    "tool email password",
    "tool pin",
];

// ------------------------------------------------------------------- state

/// One visit to the page.
pub(crate) struct Tools {
    pub account: AccountId,
    /// Answers of an earlier visit are dropped.
    serial: u64,
    pin: Option<Result<PinState, Explanation>>,
    outfits: Option<Result<Vec<Outfit>, Explanation>>,
    chosen: Option<u64>,
    /// The outfit last worn and what the account does not own of it.
    missing: Option<(String, Vec<u64>)>,
    blocked: Option<Result<Vec<User>, Explanation>>,
    display_name: String,
    /// What was set in this visit; Roblox is not asked for it.
    follow: Option<FollowPrivacy>,
    friend: String,
    block: String,
    /// A call that changes the account is running.
    busy: bool,
    /// Roblox wants a security check before this can be done.
    challenge: Option<&'static str>,
}

pub(crate) enum ToolKind {
    Password {
        current: SecretInput,
        new: SecretInput,
        again: SecretInput,
        error: Option<&'static str>,
    },
    Email {
        password: SecretInput,
        email: String,
        error: Option<&'static str>,
    },
    Pin {
        pin: SecretInput,
        error: Option<&'static str>,
    },
    SignOut,
    DisplayName(String),
    Friend(User),
    Block(User),
    Unblock(User),
    Blocked,
    Wear(Outfit),
}

/// What to ask about a user once found.
type Ask = fn(User) -> ToolKind;

/// What a button of a dialog does.
type Run = Box<dyn FnOnce(&mut App)>;

pub(crate) struct ToolDialog {
    account: AccountId,
    pub kind: ToolKind,
}

#[cfg(test)]
impl Tools {
    pub(crate) fn set_friend(&mut self, name: &str) {
        name.clone_into(&mut self.friend);
    }
}

#[cfg(test)]
impl ToolDialog {
    pub(crate) fn fill_password(&mut self, old: &str, fresh: &str, repeat: &str) {
        if let ToolKind::Password {
            current,
            new,
            again,
            ..
        } = &mut self.kind
        {
            old.clone_into(&mut current.0);
            fresh.clone_into(&mut new.0);
            repeat.clone_into(&mut again.0);
        }
    }
}

// ----------------------------------------------------------------- actions

/// Opens the account's browser window, where the user finishes what Roblox
/// does not let the app do.
fn open_browser_for(app: &mut App, account: AccountId) {
    let name = app.name_of(account);
    app.warn(
        "The browser window is not part of this build yet.",
        format!("Sign in to {name} on roblox.com in your own browser and finish it there."),
    );
}

impl App {
    pub(crate) fn open_password_tool(&mut self) {
        let Some(account) = self.tools.as_ref().map(|t| t.account) else {
            return;
        };
        let kind = ToolKind::Password {
            current: SecretInput::default(),
            new: SecretInput::default(),
            again: SecretInput::default(),
            error: None,
        };
        open(self, account, kind);
    }

    pub(crate) fn open_tools(&mut self, id: AccountId) {
        let Some(account) = self.account(id) else {
            return;
        };
        let display_name = if self.settings.general.hide_usernames {
            String::new()
        } else {
            account.display_name.clone().unwrap_or_default()
        };
        self.open_accounts();
        self.row_menu = false;
        let serial = self.next_serial();
        self.tools = Some(Tools {
            account: id,
            serial,
            pin: None,
            outfits: None,
            chosen: None,
            missing: None,
            blocked: None,
            display_name,
            follow: None,
            friend: String::new(),
            block: String::new(),
            busy: false,
            challenge: None,
        });
        self.load_pin(id, serial);
        self.load_outfits();
    }

    fn load_outfits(&mut self) {
        let Some(tools) = &mut self.tools else {
            return;
        };
        tools.outfits = None;
        let (serial, id) = (tools.serial, tools.account);
        let Some(user) = self.account(id).map(|a| a.user_id) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.outfits(user).await;
            update(move |app| {
                if let Some(tools) = app.visit(serial) {
                    tools.outfits = Some(found.map_err(|e| e.explain()));
                }
            })
        });
    }

    fn visit(&mut self, serial: u64) -> Option<&mut Tools> {
        self.tools.as_mut().filter(|t| t.serial == serial)
    }

    fn load_pin(&mut self, id: AccountId, serial: u64) {
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let state = engine.pin_state(id).await;
            update(move |app| {
                if let Some(tools) = app.visit(serial) {
                    tools.pin = Some(state.map_err(|e| e.explain()));
                }
            })
        });
    }

    /// Runs a call that changes the account. `what` finishes the sentence
    /// "try … again" after a security check. `saves` puts it in the write
    /// queue. `done` is called only when Roblox said yes.
    fn act_on<T: Send + 'static>(
        &mut self,
        what: &'static str,
        saves: bool,
        work: impl Future<Output = Result<T, EngineError>> + Send + 'static,
        done: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        let Some(tools) = &mut self.tools else {
            return;
        };
        tools.busy = true;
        tools.challenge = None;
        let serial = tools.serial;
        let job = async move {
            let result = work.await;
            update(move |app| {
                let here = app.visit(serial).map(|t| t.busy = false).is_some();
                match result {
                    Err(EngineError::Api(error @ ApiError::ChallengeRequired { .. })) => {
                        match app.visit(serial) {
                            Some(tools) => tools.challenge = Some(what),
                            None => app.report(&EngineError::Api(error)),
                        }
                    }
                    // Only a call that saved says anything about saving.
                    result if saves => {
                        if let Some(value) = app.saved(result) {
                            done(app, value);
                        }
                    }
                    Ok(value) => done(app, value),
                    Err(error) => app.report(&error),
                }
                if here && let Some(id) = app.tools.as_ref().map(|t| t.account) {
                    app.load_pin(id, serial);
                }
                app.refetch();
            })
        };
        if saves {
            self.background.write(job);
        } else {
            self.background.read(job);
        }
    }

    /// Looks a username up, then asks before doing anything to that user.
    fn look_up_user(&mut self, name: String, then: Ask) {
        let name = name.trim().to_owned();
        let Some(tools) = &mut self.tools else {
            return;
        };
        if name.is_empty() || tools.busy {
            return;
        }
        tools.busy = true;
        let (serial, account) = (tools.serial, tools.account);
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.api().find_user(&name).await;
            update(move |app| {
                let Some(tools) = app.visit(serial) else {
                    return;
                };
                tools.busy = false;
                match found {
                    Ok(user) if app.dialog.is_none() => {
                        let kind = then(user);
                        app.dialog = Some(Dialog::Tool(ToolDialog { account, kind }));
                    }
                    Ok(_) => {}
                    Err(ApiError::NotFound) => app.warn(
                        "There is no Roblox user with that name.",
                        "Check the spelling of the username.",
                    ),
                    Err(error) => app.report(&EngineError::Api(error)),
                }
            })
        });
    }

    fn load_blocked(&mut self) {
        let Some(tools) = &mut self.tools else {
            return;
        };
        tools.blocked = None;
        let (serial, id) = (tools.serial, tools.account);
        let engine = Arc::clone(&self.engine);
        self.background.read(async move {
            let found = engine.blocked_users(id).await;
            update(move |app| {
                if let Some(tools) = app.visit(serial) {
                    tools.blocked = Some(found.map_err(|e| e.explain()));
                }
            })
        });
    }

    fn set_follow(&mut self, value: FollowPrivacy) {
        let Some(id) = self.tools.as_ref().map(|t| t.account) else {
            return;
        };
        let engine = Arc::clone(&self.engine);
        self.act_on(
            "changing who can follow",
            false,
            async move { engine.set_follow_privacy(id, value).await },
            move |app, ()| {
                if let Some(tools) = &mut app.tools
                    && tools.account == id
                {
                    tools.follow = Some(value);
                }
                app.info("Who can follow this account was changed.");
            },
        );
    }

    /// The confirming button of the open dialog.
    fn confirm_tool(&mut self) {
        let Some(Dialog::Tool(dialog)) = &mut self.dialog else {
            return;
        };
        let id = dialog.account;
        let engine = Arc::clone(&self.engine);
        // Fields are checked first; a wrong one keeps the dialog open.
        match &mut dialog.kind {
            ToolKind::Password {
                current,
                new,
                again,
                error,
            } => {
                *error = if current.0.is_empty() || new.0.is_empty() {
                    Some("Enter the current and the new password.")
                } else if new.0 != again.0 {
                    Some("The two new passwords are not the same.")
                } else {
                    None
                };
                if error.is_some() {
                    return;
                }
                let (current, new) = (current.take(), new.take());
                again.clear();
                let name = self.name_of(id);
                self.dialog = None;
                self.act_on(
                    "changing the password",
                    true,
                    async move {
                        match engine.change_password(id, &current, new).await {
                            // Roblox took it; only saving it here failed.
                            Err(EngineError::Vault(why)) => Ok(Err(why)),
                            other => other.map(Ok),
                        }
                    },
                    move |app, saved| {
                        app.info(format!("The password of {name} was changed."));
                        app.saved(saved.map_err(EngineError::Vault));
                    },
                );
            }
            ToolKind::Email {
                password,
                email,
                error,
            } => {
                let address = email.trim().to_owned();
                *error = if password.0.is_empty() {
                    Some("Enter the password of the account.")
                } else if !address.contains('@') {
                    Some("Enter an email address.")
                } else {
                    None
                };
                if error.is_some() {
                    return;
                }
                let password = password.take();
                self.dialog = None;
                self.act_on(
                    "changing the email",
                    false,
                    async move { engine.change_email(id, &password, &address).await },
                    |app, ()| {
                        app.info("Roblox accepted the new email. It may ask you to verify it.");
                    },
                );
            }
            ToolKind::Pin { pin, error } => {
                if pin.0.len() != 4 || !pin.0.bytes().all(|b| b.is_ascii_digit()) {
                    *error = Some("A PIN has four digits.");
                    return;
                }
                let pin: SecretString = pin.take();
                self.dialog = None;
                self.act_on(
                    "unlocking the PIN",
                    false,
                    async move { engine.unlock_pin(id, &pin).await },
                    |app, ()| app.info("The PIN is unlocked."),
                );
            }
            ToolKind::SignOut => {
                self.dialog = None;
                self.act_on(
                    "signing out the other sessions",
                    true,
                    async move { engine.sign_out_others(id).await },
                    |app, ()| app.info("All other sessions of that account were signed out."),
                );
            }
            ToolKind::DisplayName(name) => {
                let name = name.clone();
                self.dialog = None;
                self.act_on(
                    "changing the display name",
                    true,
                    async move { engine.set_display_name(id, &name).await },
                    |app, ()| app.info("The display name was changed."),
                );
            }
            ToolKind::Friend(user) => {
                let to = user.id;
                self.dialog = None;
                self.act_on(
                    "sending the friend request",
                    false,
                    async move { engine.send_friend_request(id, to).await },
                    |app, ()| {
                        if let Some(tools) = &mut app.tools {
                            tools.friend.clear();
                        }
                        app.info("The friend request was sent.");
                    },
                );
            }
            ToolKind::Block(user) | ToolKind::Unblock(user) => {
                let who = user.id;
                let block = matches!(dialog.kind, ToolKind::Block(_));
                self.dialog = None;
                self.act_on(
                    if block { "blocking" } else { "unblocking" },
                    false,
                    async move { engine.set_blocked(id, who, block).await },
                    move |app, ()| {
                        if let Some(tools) = &mut app.tools {
                            tools.block.clear();
                        }
                        app.info(if block {
                            "The user was blocked."
                        } else {
                            "The user was unblocked."
                        });
                    },
                );
            }
            ToolKind::Blocked => self.dialog = None,
            ToolKind::Wear(outfit) => {
                let (outfit, name) = (outfit.id, outfit.name.clone());
                self.dialog = None;
                self.act_on(
                    "wearing the outfit",
                    false,
                    async move { engine.wear_outfit(id, outfit).await },
                    move |app, result: WearResult| {
                        let missing = result.missing_assets;
                        if missing.is_empty() {
                            app.info(format!("The account now wears {name}."));
                        }
                        if let Some(tools) = app.tools.as_mut().filter(|t| t.account == id) {
                            tools.missing = (!missing.is_empty()).then_some((name, missing));
                        }
                    },
                );
            }
        }
    }
}

// ----------------------------------------------------------------- drawing

/// The square for an outfit's picture. The picture cache connects here.
fn outfit_picture(ui: &Ui, rect: Rect, _outfit: u64, name: &str) {
    widgets::face(ui, rect, None, name, false, theme::RADIUS_CONTROL);
}

pub(super) fn keys(app: &mut App, ctx: &egui::Context) {
    if !ctx.text_edit_focused()
        && !egui::Popup::is_any_open(ctx)
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape))
    {
        app.tools = None;
    }
}

pub(super) fn show(app: &mut App, ui: &mut Ui) {
    // Nothing typed into a closed dialog is kept.
    if !matches!(app.dialog, Some(Dialog::Tool(_))) {
        for field in SECRET_FIELDS {
            forget(ui.ctx(), egui::Id::unique(field));
        }
    }
    let p = widgets::palette(ui);
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.background))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(24, 12))
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(900.0));
                            content(app, ui);
                        });
                });
        });
}

fn content(app: &mut App, ui: &mut Ui) {
    let p = widgets::palette(ui);
    let Some(id) = app.tools.as_ref().map(|t| t.account) else {
        return;
    };
    let Some(account) = app.account(id) else {
        app.tools = None;
        return;
    };
    let (user, username) = (account.user_id, account.username.clone());
    let name = app.name_of(id);
    let mut back = false;
    ui.horizontal(|ui| {
        back = ui
            .add(Button::new("Accounts").icon(Icon::Left).quiet())
            .clicked();
        ui.label(Type::Body.text("/  Account tools").color(p.text3));
    });
    if back {
        app.tools = None;
        return;
    }
    let mut browser = false;
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        let picture = app.faces.get(&user);
        widgets::face(ui, rect, picture, &name, false, theme::RADIUS_CONTROL);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(Type::Dialog.text(&name));
            if !app.settings.general.hide_usernames {
                ui.label(Type::Body.text(&username).color(p.text3));
            }
        });
        ui.add_space(12.0);
        browser = ui
            .add(Button::new("Open browser").icon(Icon::External))
            .clicked();
    });
    let Some(tools) = &app.tools else {
        return;
    };
    if let Some(what) = tools.challenge {
        ui.add_space(8.0);
        let body = format!("Finish it in the browser window, then try {what} again.");
        widgets::notice(
            ui,
            Tone::Warning,
            "Roblox wants a security check",
            &body,
            false,
            |ui| {
                browser |= ui
                    .add(Button::new("Open browser").name("Open browser for the check"))
                    .clicked();
            },
        );
    }
    if browser {
        open_browser_for(app, id);
    }
    if app.tools.as_ref().is_some_and(|t| t.busy) {
        ui.add_space(8.0);
        widgets::working(ui, "Waiting for Roblox\u{2026}");
    }
    let busy = app.tools.as_ref().is_some_and(|t| t.busy);
    if ui.available_width() >= 680.0 {
        ui.columns(2, |columns| {
            sign_in(app, &mut columns[0], id, busy);
            profile(app, &mut columns[0], id, busy);
            people(app, &mut columns[1], busy);
            outfits(app, &mut columns[1], id, busy);
        });
    } else {
        sign_in(app, ui, id, busy);
        profile(app, ui, id, busy);
        people(app, ui, busy);
        outfits(app, ui, id, busy);
    }
}

fn open(app: &mut App, account: AccountId, kind: ToolKind) {
    app.dialog = Some(Dialog::Tool(ToolDialog { account, kind }));
}

/// A row with one button that opens a dialog.
fn action(ui: &mut Ui, title: &str, about: &str, words: &str, name: &str, on: bool) -> bool {
    let mut clicked = false;
    setting_row(ui, title, about, |ui, _| {
        let button = Button::new(words).name(name).enabled(on);
        clicked = ui.add(button).clicked();
    });
    clicked
}

fn sign_in(app: &mut App, ui: &mut Ui, id: AccountId, busy: bool) {
    let Some(tools) = &app.tools else {
        return;
    };
    let (pin, locked) = match &tools.pin {
        None => ("Checking\u{2026}".to_owned(), false),
        Some(Ok(state)) if !state.enabled => ("No PIN is set.".to_owned(), false),
        Some(Ok(state)) if state.unlocked => ("Unlocked".to_owned(), false),
        Some(Ok(_)) => ("Locked".to_owned(), true),
        Some(Err(why)) => (format!("Not known. {}", why.message), true),
    };
    let mut wanted = None;
    let mut password = false;
    section(ui, "Sign-in", |ui| {
        password = action(ui, "Password", "", "Change", "Change password", !busy);
        if action(ui, "Email", "", "Change", "Change email", !busy) {
            wanted = Some(ToolKind::Email {
                password: SecretInput::default(),
                email: String::new(),
                error: None,
            });
        }
        let can = locked && !busy;
        if action(ui, "Account PIN", &pin, "Unlock", "Unlock PIN", can) {
            wanted = Some(ToolKind::Pin {
                pin: SecretInput::default(),
                error: None,
            });
        }
        let title = "Other sessions";
        let name = "Sign out other sessions";
        if action(ui, title, "", "Sign out all", name, !busy) {
            wanted = Some(ToolKind::SignOut);
        }
    });
    if password {
        app.open_password_tool();
    } else if let Some(kind) = wanted {
        open(app, id, kind);
    }
}

fn profile(app: &mut App, ui: &mut Ui, id: AccountId, busy: bool) {
    let Some(tools) = &mut app.tools else {
        return;
    };
    let mut rename = None;
    let mut follow = None;
    section(ui, "Profile", |ui| {
        setting_row(ui, "Display name", "", |ui, label| {
            widgets::field(
                ui,
                egui::TextEdit::singleline(&mut tools.display_name).desired_width(120.0),
            )
            .labelled_by(label);
            let name = tools.display_name.trim();
            let save = Button::new("Save")
                .name("Save display name")
                .enabled(!busy && !name.is_empty());
            if ui.add(save).clicked() {
                rename = Some(name.to_owned());
            }
        });
        let current = FOLLOW.iter().find(|f| Some(f.0) == tools.follow);
        let current = current.map_or("Choose", |f| f.1);
        setting_row(ui, "Who can follow me into games", "", |ui, _| {
            ui.add_enabled_ui(!busy, |ui| {
                widgets::select(ui, "Who can follow", current, Some(130.0), |ui| {
                    for (value, name) in FOLLOW {
                        if widgets::menu_item(ui, Item::new(name)).clicked() {
                            follow = Some(value);
                        }
                    }
                });
            });
        });
    });
    if let Some(name) = rename {
        open(app, id, ToolKind::DisplayName(name));
    }
    if let Some(value) = follow {
        app.set_follow(value);
    }
}

fn people(app: &mut App, ui: &mut Ui, busy: bool) {
    let Some(tools) = &mut app.tools else {
        return;
    };
    let id = tools.account;
    let mut wanted: Option<(String, Ask)> = None;
    let mut list = false;
    let person = |ui: &mut Ui, title: &str, field: &str, text: &mut String, words: &str| {
        let mut go = false;
        setting_row(ui, title, "", |ui, _| {
            let edit = egui::TextEdit::singleline(text)
                .hint_text("Username")
                .desired_width(110.0);
            let response = widgets::field(ui, edit);
            response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, field));
            go = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let button = Button::new(words).enabled(!busy && !text.trim().is_empty());
            go |= ui.add(button).clicked();
        });
        go
    };
    section(ui, "People", |ui| {
        let field = "Username to befriend";
        if person(ui, "Add a friend", field, &mut tools.friend, "Send request") {
            wanted = Some((tools.friend.clone(), ToolKind::Friend));
        }
        let field = "Username to block";
        if person(ui, "Block someone", field, &mut tools.block, "Block") {
            wanted = Some((tools.block.clone(), ToolKind::Block));
        }
        let name = "Show blocked users";
        list = action(ui, "Blocked users", "", "Show list", name, !busy);
    });
    if let Some((name, then)) = wanted {
        app.look_up_user(name, then);
    }
    if list {
        app.load_blocked();
        open(app, id, ToolKind::Blocked);
    }
}

fn outfit_tile(ui: &mut Ui, outfit: &Outfit, on: bool) -> bool {
    let p = widgets::palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(88.0, 104.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &outfit.name));
    if on || response.hovered() {
        let fill = if on { p.selected } else { p.hover };
        ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, fill);
    }
    widgets::focus_ring(ui, &response, theme::RADIUS_CONTROL);
    let picture = Rect::from_min_size(rect.min + vec2(8.0, 4.0), vec2(72.0, 72.0));
    outfit_picture(ui, picture, outfit.id, &outfit.name);
    widgets::line(
        ui.painter(),
        pos2(rect.center().x, rect.bottom() - 14.0),
        Align2::CENTER_CENTER,
        rect.width() - 8.0,
        &outfit.name,
        Type::Secondary,
        p.text,
    );
    response.on_hover_text(&outfit.name).clicked()
}

fn outfits(app: &mut App, ui: &mut Ui, id: AccountId, busy: bool) {
    let Some(tools) = &mut app.tools else {
        return;
    };
    let mut wear = None;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(Type::Strong.text("Outfits"));
        let chosen = match &tools.outfits {
            Some(Ok(list)) => list.iter().find(|o| Some(o.id) == tools.chosen),
            _ => None,
        };
        let button = Button::new("Wear outfit").enabled(!busy && chosen.is_some());
        if ui.add(button).clicked() {
            wear = chosen.cloned();
        }
    });
    match &tools.outfits {
        None => widgets::working(ui, "Loading outfits\u{2026}"),
        Some(Err(why)) => {
            widgets::remark(ui, Icon::Error, Tone::Error, &why.message);
            widgets::hint(ui, &why.next_step);
            if ui.add(Button::new("Try again")).clicked() {
                app.load_outfits();
                return;
            }
        }
        Some(Ok(list)) if list.is_empty() => {
            widgets::hint(ui, "This account has no saved outfits.");
        }
        Some(Ok(list)) => {
            ui.horizontal_wrapped(|ui| {
                for outfit in list {
                    if outfit_tile(ui, outfit, tools.chosen == Some(outfit.id)) {
                        tools.chosen = Some(outfit.id);
                    }
                }
            });
        }
    }
    if let Some((name, missing)) = &tools.missing {
        let title = match missing.len() {
            1 => format!("{name} is missing 1 item"),
            n => format!("{name} is missing {n} items"),
        };
        let items: Vec<String> = missing.iter().map(u64::to_string).collect();
        let body = format!(
            "This account does not own these item IDs: {}.",
            items.join(", ")
        );
        widgets::notice(ui, Tone::Warning, &title, &body, false, |_| {});
    }
    if let Some(outfit) = wear {
        open(app, id, ToolKind::Wear(outfit));
    }
}

// ----------------------------------------------------------------- dialogs

/// A password or PIN field whose text egui can be told to forget.
fn secret(ui: &mut Ui, label: &str, field: &str, text: &mut SecretInput) -> bool {
    let id = egui::Id::unique(field);
    let edit = egui::TextEdit::singleline(&mut text.0)
        .id(id)
        .password(true)
        .desired_width(f32::INFINITY);
    let response = widgets::labelled(ui, label, edit);
    if text.0.is_empty() {
        forget(ui.ctx(), id);
    }
    response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn problem(ui: &mut Ui, error: Option<&'static str>) {
    if let Some(why) = error {
        widgets::remark(ui, Icon::Error, Tone::Error, why);
    }
}

/// The list of blocked users. Returns the one to unblock.
fn blocked(app: &App, ui: &mut Ui) -> Option<User> {
    let mut unblock = None;
    match app.tools.as_ref().and_then(|t| t.blocked.as_ref()) {
        None => widgets::working(ui, "Loading\u{2026}"),
        Some(Err(why)) => {
            widgets::remark(ui, Icon::Error, Tone::Error, &why.message);
            widgets::hint(ui, &why.next_step);
        }
        Some(Ok(list)) if list.is_empty() => {
            widgets::text(ui, "This account has not blocked anyone.");
        }
        Some(Ok(list)) => {
            let height = theme::CONTROL;
            egui::ScrollArea::vertical().max_height(300.0).show_rows(
                ui,
                height,
                list.len(),
                |ui, range| {
                    for user in &list[range] {
                        ui.horizontal(|ui| {
                            let label = app.user_label(user);
                            let name = format!("Unblock {label}");
                            if ui.add(Button::new("Unblock").name(&name)).clicked() {
                                unblock = Some(user.clone());
                            }
                            ui.label(Type::Body.text(label));
                        });
                    }
                },
            );
        }
    }
    unblock
}

/// The content of a dialog of this page. Returns what to do next.
pub(super) fn dialog(app: &App, ui: &mut Ui, dialog: &mut ToolDialog) -> Option<Run> {
    let account = dialog.account;
    let name = app.name_of(account);
    let mut submit = false;
    // The ID of a hidden own account would give it away.
    let who = |user: &User| {
        let own = app.accounts.iter().any(|a| a.user_id == user.id);
        if own && app.settings.general.hide_usernames {
            app.user_label(user)
        } else {
            format!("{}, user ID {}", app.user_label(user), user.id)
        }
    };
    let yes = match &mut dialog.kind {
        ToolKind::Password {
            current,
            new,
            again,
            error,
        } => {
            widgets::dialog_title(ui, &format!("Change the password of {name}"));
            submit |= secret(ui, "Current password", SECRET_FIELDS[0], current);
            submit |= secret(ui, "New password", SECRET_FIELDS[1], new);
            submit |= secret(ui, "New password again", SECRET_FIELDS[2], again);
            problem(ui, *error);
            "Change password"
        }
        ToolKind::Email {
            password,
            email,
            error,
        } => {
            widgets::dialog_title(ui, &format!("Change the email of {name}"));
            submit |= secret(ui, "Account password", SECRET_FIELDS[3], password);
            let edit = egui::TextEdit::singleline(email).desired_width(f32::INFINITY);
            let field = widgets::labelled(ui, "New email", edit);
            submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            problem(ui, *error);
            "Change email"
        }
        ToolKind::Pin { pin, error } => {
            widgets::dialog_title(ui, &format!("Unlock the PIN of {name}"));
            submit |= secret(ui, "PIN", SECRET_FIELDS[4], pin);
            problem(ui, *error);
            "Unlock"
        }
        ToolKind::SignOut => {
            widgets::dialog_title(ui, &format!("Sign out other sessions of {name}?"));
            widgets::text(
                ui,
                "Every other device and browser signed in to this account is signed out. \
                 This app stays signed in.",
            );
            "Sign them out"
        }
        ToolKind::DisplayName(new) => {
            widgets::dialog_title(ui, &format!("Change the display name of {name}?"));
            widgets::text(
                ui,
                &format!(
                    "The new display name is {new}. Roblox limits how often it can be changed, \
                     so you may not be able to change it back for a while."
                ),
            );
            "Change name"
        }
        ToolKind::Friend(user) => {
            widgets::dialog_title(ui, "Send a friend request?");
            widgets::text(ui, &format!("From {name} to {}.", who(user)));
            "Send request"
        }
        ToolKind::Block(user) => {
            widgets::dialog_title(ui, "Block this user?");
            widgets::text(ui, &format!("{name} will block {}.", who(user)));
            "Block user"
        }
        ToolKind::Unblock(user) => {
            widgets::dialog_title(ui, "Unblock this user?");
            widgets::text(ui, &format!("{name} will unblock {}.", who(user)));
            "Unblock user"
        }
        ToolKind::Blocked => {
            widgets::dialog_title(ui, &format!("Users blocked by {name}"));
            if let Some(user) = blocked(app, ui) {
                dialog.kind = ToolKind::Unblock(user);
                ui.ctx().request_repaint();
                return None;
            }
            let answers = widgets::footer(ui, &[], &[Button::new("Close")]);
            return answers[0]
                .clicked()
                .then(|| Box::new(|app: &mut App| app.dialog = None) as _);
        }
        ToolKind::Wear(outfit) => {
            widgets::dialog_title(ui, &format!("Wear {}?", outfit.name));
            widgets::text(
                ui,
                &format!(
                    "This replaces what the avatar of {name} wears now. Save the current look \
                     as an outfit first if you want it back."
                ),
            );
            "Wear it"
        }
    };
    let answers = widgets::footer(
        ui,
        &[],
        &[Button::new("Cancel"), Button::new(yes).primary()],
    );
    if answers[0].clicked() {
        Some(Box::new(|app: &mut App| app.dialog = None))
    } else if answers[1].clicked() || submit {
        Some(Box::new(App::confirm_tool))
    } else {
        None
    }
}
