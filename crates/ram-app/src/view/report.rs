//! The error report dialog.

use eframe::egui::{self, Ui};

use crate::app::App;
use crate::background::update;
use crate::dialog::Dialog;
use crate::services::hardware;
use crate::theme::Type;
use crate::widgets::{self, Button};

impl App {
    pub(crate) fn open_error_report(&mut self) {
        let text = crate::report::text(&hardware::windows_build());
        self.dialog = Some(Dialog::Report(text));
    }

    fn save_report(&mut self, text: String) {
        self.background.read(async move {
            let saved = tokio::task::spawn_blocking(move || {
                let path = rfd::FileDialog::new()
                    .set_title("Save the error report")
                    .set_file_name("suigin-report.txt")
                    .add_filter("Text", &["txt"])
                    .save_file();
                path.map(|path| std::fs::write(path, text))
            })
            .await;
            update(move |app| {
                if let Ok(Some(Err(error))) = saved {
                    app.warn(
                        format!("The report could not be saved: {error}."),
                        "Choose another folder, or copy the text instead.",
                    );
                }
            })
        });
    }
}

/// Returns true when it is to be closed.
pub(super) fn show(app: &mut App, ui: &mut Ui, text: &str) -> bool {
    widgets::dialog_title(ui, "Error report");
    widgets::text(
        ui,
        "Nothing is sent. It holds no names, addresses or sign-ins. Read it first.",
    );
    egui::ScrollArea::vertical()
        .id_salt("report")
        .max_height((ui.ctx().content_rect().height() - 260.0).max(80.0))
        .show(ui, |ui| {
            ui.add(egui::Label::new(Type::Secondary.text(text).monospace()).wrap());
        });
    let buttons = [
        Button::new("Close"),
        Button::new("Save\u{2026}"),
        Button::new("Copy").primary(),
    ];
    let answers = widgets::footer(ui, &[], &buttons);
    if answers[1].clicked() {
        app.save_report(text.to_owned());
    }
    if answers[2].clicked() {
        ui.ctx().copy_text(text.to_owned());
    }
    answers[0].clicked()
}
