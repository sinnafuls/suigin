//! The account menu's actions on the clients of the selected accounts.

use eframe::egui::Ui;
use ram_core::AccountId;
use ram_core::instance::ProcessKey;

use crate::app::App;
use crate::icons::Icon;
use crate::protect::Held;
use crate::widgets::{self, Item};

impl App {
    /// The clients of these accounts, in their order.
    fn clients_of(&self, ids: &[AccountId]) -> Vec<ProcessKey> {
        let of = ids.iter().filter_map(|id| self.instances.get(id));
        of.map(|client| client.process).collect()
    }

    /// Nothing when none of them has a client.
    pub(crate) fn client_items(&mut self, ui: &mut Ui, ids: &[AccountId]) {
        let clients = self.clients_of(ids);
        if clients.is_empty() {
            return;
        }
        let show = Item::new("Show window").icon(Icon::Focus);
        if widgets::menu_item(ui, show).clicked() {
            self.client_call(move |engine| async move {
                // One that cannot be shown does not stop the others.
                let mut result = Ok(());
                for process in clients {
                    result = result.and(engine.focus_client(process).await);
                }
                result
            });
        }
        let close = Item::new("Close client").icon(Icon::Close);
        if widgets::menu_item(ui, close).clicked() {
            // Closing one client is not asked about.
            if ids.len() > 1 && self.protected_count(ids) > 0 {
                return self.ask_protected(Held::Close(ids.to_vec()));
            }
            self.close_clients_of(ids);
        }
    }

    pub(crate) fn close_clients_of(&self, ids: &[AccountId]) {
        self.close_each(self.clients_of(ids));
    }
}
