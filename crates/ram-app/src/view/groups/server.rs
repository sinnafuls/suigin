//! How a group's public server is picked.

use eframe::egui::Ui;
use ram_core::groups::{GroupConfig, ServerStrategy};

use crate::widgets::{self, Item, setting_row};

const STRATEGIES: [(ServerStrategy, &str); 5] = [
    (ServerStrategy::Off, "Off"),
    (ServerStrategy::BestFit, "Best fit"),
    (ServerStrategy::Fullest, "Fullest"),
    (ServerStrategy::Emptiest, "Emptiest"),
    (ServerStrategy::Random, "Random"),
];

pub(super) fn strategy_row(ui: &mut Ui, config: &mut GroupConfig) {
    let title = "Pick a public server";
    let about = "For accounts that are given no server. Best fit is the fullest one with room \
                 for all of them.";
    setting_row(ui, title, about, |ui, _| {
        let current = STRATEGIES.iter().find(|s| s.0 == config.server_strategy);
        let current = current.map_or("", |s| s.1);
        widgets::select(ui, title, current, Some(140.0), |ui| {
            for (each, name) in STRATEGIES {
                if widgets::menu_item(ui, Item::new(name)).clicked() {
                    config.server_strategy = each;
                }
            }
        });
    });
}
