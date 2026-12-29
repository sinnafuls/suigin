//! Exporting chosen accounts to a password-protected file, and importing one.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Ui};
use ram_core::{AccountId, Explain, Explanation, VaultError};
use ram_engine::{EngineError, ExportOptions, ExportPreview};

use super::gate::{error, password};
use crate::account_list::shown_name;
use crate::app::App;
use crate::background::update;
use crate::dialog::{Dialog, SecretInput};
use crate::widgets::{self, Button};

type Run = Box<dyn FnOnce(&mut App)>;

const EXTENSION: &str = "suigin-export";

pub(crate) enum Step {
    Export {
        ids: Vec<AccountId>,
        cookies: bool,
        passwords: bool,
    },
    Open,
    Preview {
        found: ExportPreview,
        chosen: Vec<bool>,
        keep_notes: bool,
    },
}

/// The dialog. Its password fields are wiped when it closes.
pub(crate) struct Transfer {
    serial: u64,
    pub path: String,
    pub password: SecretInput,
    pub confirm: SecretInput,
    pub step: Step,
    busy: bool,
    error: Option<Explanation>,
}

/// The vault's words speak of the account file, so these name the export.
fn why(failed: &EngineError) -> Explanation {
    let say = |message: &str, next: &str| Explanation {
        message: message.to_owned(),
        next_step: next.to_owned(),
    };
    match failed {
        EngineError::Vault(VaultError::Decrypt) => say(
            "The password is wrong, or the file is damaged.",
            "Check the password. If it is right, make the export again.",
        ),
        EngineError::Vault(VaultError::Corrupt(detail)) => say(
            &format!("The export could not be used: {detail}."),
            "Choose a file that Suigin exported.",
        ),
        EngineError::Vault(VaultError::TooNew { .. }) => say(
            "The export was made by a newer version of Suigin.",
            "Update this app.",
        ),
        EngineError::Vault(VaultError::Io(io))
            if io.kind() == std::io::ErrorKind::AlreadyExists =>
        {
            say(
                "That file exists and is not an account export.",
                "Choose another name.",
            )
        }
        EngineError::Vault(VaultError::Io(_)) => say(
            "The file could not be read or written.",
            "Check the path and that you may use that folder.",
        ),
        other => other.explain(),
    }
}

fn plural(count: usize) -> String {
    match count {
        1 => "1 account".to_owned(),
        count => format!("{count} accounts"),
    }
}

/// The path field and its file picker.
fn file_row(ui: &mut Ui, d: &mut Transfer) -> Option<Run> {
    let edit = egui::TextEdit::singleline(&mut d.path)
        .interactive(!d.busy)
        .desired_width(f32::INFINITY);
    widgets::labelled(ui, "File", edit);
    let pressed = ui.add(Button::new("Browse\u{2026}").enabled(!d.busy));
    let (serial, save) = (d.serial, matches!(d.step, Step::Export { .. }));
    pressed
        .clicked()
        .then(|| Box::new(move |app: &mut App| app.pick_export(serial, save)) as Run)
}

pub(super) fn dialog(app: &App, ui: &mut Ui, d: &mut Transfer) -> Option<Run> {
    let hide = app.settings.general.hide_usernames;
    let serial = d.serial;
    let mut run = None;
    let (words, ready) = match &mut d.step {
        Step::Export {
            ids,
            cookies,
            passwords,
        } => {
            widgets::dialog_title(ui, "Export accounts");
            widgets::text(
                ui,
                &format!(
                    "{} go into one file, encrypted with a password.",
                    plural(ids.len())
                ),
            );
            widgets::checkbox(ui, cookies, "Include sign-ins and private server links");
            widgets::checkbox(ui, passwords, "Include saved passwords");
            widgets::hint(
                ui,
                if *cookies || *passwords {
                    "Anyone with the file and its password can use these accounts."
                } else {
                    "Without sign-ins, each account has to be signed in again after import."
                },
            );
            run = file_row(ui, d);
            password(ui, "Password", &mut d.password.0);
            password(ui, "Password again", &mut d.confirm.0);
            widgets::hint(ui, "A lost password can't be recovered.");
            ("Export to file".to_owned(), true)
        }
        Step::Open => {
            widgets::dialog_title(ui, "Import an export");
            widgets::hint(ui, "Nothing is added before you have seen what is in it.");
            run = file_row(ui, d);
            password(ui, "Password of the export", &mut d.password.0);
            ("Show what is in it".to_owned(), true)
        }
        Step::Preview {
            found,
            chosen,
            keep_notes,
        } => {
            widgets::dialog_title(ui, "Choose what to add");
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    let rows = found
                        .records
                        .iter()
                        .zip(&found.listed)
                        .zip(chosen.iter_mut());
                    for (at, ((record, &listed), on)) in rows.enumerate() {
                        let mut name = shown_name(&record.account, hide, at + 1);
                        if listed {
                            name.push_str(", already in your list");
                        } else if record.cookie.is_none() {
                            name.push_str(", no sign-in");
                        }
                        if record.password.is_some() {
                            name.push_str(", with password");
                        }
                        ui.add_enabled_ui(!listed, |ui| widgets::checkbox(ui, on, &name));
                    }
                });
            widgets::checkbox(ui, keep_notes, "Keep aliases, descriptions and notes");
            widgets::hint(ui, "Accounts in your list are not changed.");
            let has_passwords = found.records.iter().any(|r| r.password.is_some());
            if has_passwords && !app.settings.general.save_passwords {
                widgets::hint(ui, "Save passwords is off, so passwords are not kept.");
            }
            let count = chosen.iter().filter(|&&on| on).count();
            (format!("Add {}", plural(count)), count > 0)
        }
    };
    error(ui, &d.error);
    let yes = Button::new(&words)
        .primary()
        .enabled(ready && !d.busy)
        .busy(d.busy);
    let answers = widgets::footer(ui, &[], &[Button::new("Cancel"), yes]);
    if answers[0].clicked() {
        run = Some(Box::new(|app: &mut App| app.dialog = None));
    }
    if answers[1].clicked() {
        run = Some(Box::new(move |app: &mut App| app.submit_transfer(serial)));
    }
    run
}

impl App {
    fn open_transfer(&mut self, step: Step) {
        let serial = self.next_serial();
        self.dialog = Some(Dialog::Transfer(Transfer {
            serial,
            path: String::new(),
            password: SecretInput::default(),
            confirm: SecretInput::default(),
            step,
            busy: false,
            error: None,
        }));
    }

    pub(crate) fn open_export(&mut self) {
        let ids = self.selected();
        if !ids.is_empty() {
            self.open_transfer(Step::Export {
                ids,
                cookies: false,
                passwords: false,
            });
        }
    }

    pub(crate) fn open_export_import(&mut self) {
        self.open_transfer(Step::Open);
    }

    fn transfer(&mut self, serial: u64) -> Option<&mut Transfer> {
        match &mut self.dialog {
            Some(Dialog::Transfer(d)) if d.serial == serial => Some(d),
            _ => None,
        }
    }

    fn pick_export(&mut self, serial: u64, save: bool) {
        self.background.read(async move {
            let picked = tokio::task::spawn_blocking(move || {
                let files =
                    rfd::FileDialog::new().add_filter("Suigin account export", &[EXTENSION]);
                if save {
                    files
                        .set_file_name(format!("accounts.{EXTENSION}"))
                        .save_file()
                } else {
                    files.pick_file()
                }
            })
            .await;
            update(move |app| {
                if let (Ok(Some(path)), Some(d)) = (picked, app.transfer(serial)) {
                    d.path = path.display().to_string();
                    d.error = None;
                }
            })
        });
    }

    pub(crate) fn submit_transfer(&mut self, serial: u64) {
        let Some(d) = self.transfer(serial) else {
            return;
        };
        if d.busy {
            return;
        }
        let refuse = |d: &mut Transfer, message: &str, next: &str| {
            d.error = Some(Explanation {
                message: message.to_owned(),
                next_step: next.to_owned(),
            });
        };
        let path = PathBuf::from(d.path.trim());
        if !matches!(d.step, Step::Preview { .. }) {
            if path.as_os_str().is_empty() {
                return refuse(d, "No file is chosen.", "Choose a file or type its path.");
            }
            if d.password.0.is_empty() {
                return refuse(d, "The password is empty.", "Type a password.");
            }
        }
        if matches!(d.step, Step::Export { .. }) && d.password.0 != d.confirm.0 {
            return refuse(
                d,
                "The two passwords differ.",
                "Type the same password in both fields.",
            );
        }
        d.error = None;
        d.busy = true;
        let engine = Arc::clone(&self.engine);
        // Borrowed again, with the engine already taken.
        let Some(Dialog::Transfer(d)) = &mut self.dialog else {
            return;
        };
        match &d.step {
            Step::Export {
                ids,
                cookies,
                passwords,
            } => {
                let options = ExportOptions {
                    cookies: *cookies,
                    passwords: *passwords,
                };
                let ids = ids.clone();
                let path = match path.extension() {
                    Some(_) => path,
                    None => path.with_extension(EXTENSION),
                };
                let password = d.password.take();
                d.confirm.clear();
                self.background.read(async move {
                    let done = engine.export_accounts(path, &ids, password, options).await;
                    update(move |app| app.exported(serial, options, done))
                });
            }
            Step::Open => {
                let password = d.password.take();
                self.background.read(async move {
                    let read = engine.preview_export(path, password).await;
                    update(move |app| {
                        let Some(d) = app.transfer(serial) else {
                            return;
                        };
                        d.busy = false;
                        match read {
                            Ok(found) => {
                                d.step = Step::Preview {
                                    chosen: found.listed.iter().map(|&listed| !listed).collect(),
                                    found,
                                    keep_notes: true,
                                };
                            }
                            Err(failed) => d.error = Some(why(&failed)),
                        }
                    })
                });
            }
            Step::Preview {
                found,
                chosen,
                keep_notes,
            } => {
                let records: Vec<_> = found
                    .records
                    .iter()
                    .zip(chosen)
                    .filter(|&(_, &on)| on)
                    .map(|(record, _)| record.clone())
                    .collect();
                let keep_notes = *keep_notes;
                self.background.write(async move {
                    let done = engine.import_accounts(records, keep_notes).await;
                    update(move |app| {
                        let done = app.saved(done);
                        app.refetch();
                        if app.transfer(serial).is_some() {
                            app.dialog = None;
                        }
                        if let Some(done) = done {
                            app.info(format!("{} added.", plural(done.added)));
                        }
                    })
                });
            }
        }
    }

    fn exported(&mut self, serial: u64, options: ExportOptions, done: Result<usize, EngineError>) {
        match done {
            Ok(count) => {
                if self.transfer(serial).is_some() {
                    self.dialog = None;
                }
                let with = match (options.cookies, options.passwords) {
                    (true, true) => "with sign-ins and passwords",
                    (true, false) => "with sign-ins, without passwords",
                    (false, true) => "with passwords, without sign-ins",
                    (false, false) => "without sign-ins or passwords",
                };
                self.info(format!("{} exported, {with}.", plural(count)));
            }
            Err(failed) => {
                if let Some(d) = self.transfer(serial) {
                    d.busy = false;
                    d.error = Some(why(&failed));
                }
            }
        }
    }
}
