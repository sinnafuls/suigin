//! "Join NAME's server" in the account menu.

use eframe::egui::{self, Ui, containers::menu::SubMenu};
use ram_core::account::JoinTarget;
use ram_core::roblox::PresenceKind;
use ram_core::{Account, AccountId};

use crate::app::App;
use crate::icons::Icon;
use crate::widgets::{self, Item};

impl App {
    /// The server an account is in, or why it cannot be joined.
    pub(crate) fn server_of(&self, id: AccountId) -> Result<JoinTarget, String> {
        let name = self.name_of(id);
        if !self.settings.general.show_presence {
            return Err("Turn on presence in Settings to see where accounts are.".to_owned());
        }
        let user = self.account(id).map(|a: &Account| a.user_id);
        let Some(presence) = user.and_then(|user| self.presence.get(&user)) else {
            return Err(format!("{name} is not known to be online."));
        };
        match (presence.kind, presence.place, &presence.job) {
            (PresenceKind::InGame, Some(place), Some(job)) => {
                Ok(JoinTarget::Server { place, job: *job })
            }
            (PresenceKind::InGame, ..) => Err(format!(
                "Roblox hides the server {name} is in. Its privacy settings decide who may join."
            )),
            (PresenceKind::Offline, ..) => Err(format!("{name} is offline.")),
            _ => Err(format!("{name} is not in a game.")),
        }
    }

    /// Launches `who` into the server `host` is in, as any launch.
    pub(crate) fn join_server(&mut self, host: AccountId, who: Vec<AccountId>) {
        match self.server_of(host) {
            Ok(target) => {
                let jobs: Vec<_> = who
                    .into_iter()
                    .filter(|&id| id != host)
                    .map(|id| (id, target.clone()))
                    .collect();
                if !jobs.is_empty() {
                    self.launch_jobs_now(jobs);
                }
            }
            Err(why) => self.warn(why, "Try again when the account is in a game."),
        }
    }
}

fn scroll(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.set_width(240.0);
    egui::ScrollArea::vertical()
        .max_height(300.0)
        .show(ui, content);
}

fn entry(text: &str, enabled: bool) -> Item<'_> {
    Item::new(text).icon(Icon::Games).enabled(enabled).submenu()
}

/// With one account selected, the others are picked here. With several, the
/// rest of the selection joins the one chosen.
pub(crate) fn menu(app: &mut App, ui: &mut Ui, ids: &[AccountId]) {
    if let [host] = *ids {
        let text = format!("Join {}'s server", app.name_of(host));
        let response = widgets::menu_item(ui, entry(&text, true));
        SubMenu::new().show(ui, &response, |ui| {
            scroll(ui, |ui| {
                if let Err(why) = app.server_of(host) {
                    widgets::hint(ui, &why);
                    return;
                }
                let others: Vec<AccountId> = app
                    .accounts
                    .iter()
                    .map(|a| a.id)
                    .filter(|&id| id != host)
                    .collect();
                if others.is_empty() {
                    widgets::hint(ui, "There is no other account to launch.");
                    return;
                }
                widgets::hint(ui, "Launch this account there:");
                for id in others {
                    let name = app.name_of(id);
                    if widgets::menu_item(ui, Item::new(&name)).clicked() {
                        app.join_server(host, vec![id]);
                    }
                }
            });
        });
        return;
    }
    let response = widgets::menu_item(ui, entry("Join a selected account's server", ids.len() > 1));
    SubMenu::new().show(ui, &response, |ui| {
        scroll(ui, |ui| {
            let mut none = None;
            let mut any = false;
            for &host in ids {
                match app.server_of(host) {
                    Ok(_) => {
                        any = true;
                        let text = format!("Join {}'s server", app.name_of(host));
                        if widgets::menu_item(ui, Item::new(&text)).clicked() {
                            app.join_server(host, ids.to_vec());
                        }
                    }
                    Err(why) => none = none.or(Some(why)),
                }
            }
            if !any && let Some(why) = none {
                widgets::hint(ui, &why);
            }
        });
    });
}
