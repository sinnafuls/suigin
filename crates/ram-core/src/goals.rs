//! Goal profiles and the stats file they are checked against. No I/O.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::schedule::ListOwner;

/// Editable starting points. They are the original tool's defaults, not facts
/// about the games today.
pub const BLOX_FRUITS: &str = r#"{
  "game": "",
  "at_least": { "level": 2600, "beli": 0, "fragment": 0, "tier": 0, "bounty_honor": 0 },
  "required": ["godhuman", "race_awakening", "race_v3", "full_gear"]
}"#;
pub const PET_SIMULATOR_99: &str = r#"{
  "game": "",
  "at_least": { "bucket": 5, "rank": 3, "unlocked_zones": 2, "gem": 20, "rebirth": 1 },
  "required": []
}"#;

/// Every listed check must pass. An unknown field is refused, so that a typo
/// does not silently drop a check.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GoalProfile {
    /// The `game` the stats file must name. Empty takes any.
    pub game: String,
    /// Numbers in `values` that must be at least this.
    pub at_least: BTreeMap<String, i64>,
    /// Names in `flags` that must be `true`.
    pub required: Vec<String>,
    /// The condition endpoint must agree as well.
    pub ask_endpoint: bool,
}

/// `<username>.stats.json`, as the stats script writes it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Stats {
    pub game: String,
    pub values: BTreeMap<String, f64>,
    pub flags: BTreeMap<String, bool>,
}

impl GoalProfile {
    /// The error says where the text is wrong.
    pub fn parse(text: &str) -> Result<Self, String> {
        let profile: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        if profile.checks_stats() || profile.ask_endpoint {
            Ok(profile)
        } else {
            Err("The goal has no check, so it could never be judged.".to_owned())
        }
    }

    pub fn checks_stats(&self) -> bool {
        !self.at_least.is_empty() || !self.required.is_empty()
    }

    /// The checks `stats` does not pass. A missing field does not pass.
    pub fn missing(&self, stats: &Stats) -> Vec<&str> {
        let mut missing = Vec::new();
        if !self.game.is_empty() && self.game != stats.game {
            missing.push("game");
        }
        for (name, &least) in &self.at_least {
            let enough = stats.values.get(name).is_some_and(|&v| v >= least as f64);
            if !enough {
                missing.push(name);
            }
        }
        for name in &self.required {
            if stats.flags.get(name) != Some(&true) {
                missing.push(name);
            }
        }
        missing
    }
}

/// The goal of an account or a group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub owner: ListOwner,
    #[serde(default)]
    pub enabled: bool,
    pub profile: GoalProfile,
}

#[cfg(test)]
#[path = "goals_tests.rs"]
mod tests;
