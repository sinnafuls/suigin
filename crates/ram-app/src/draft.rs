//! An account being edited in the side panel.

use std::collections::BTreeMap;

use std::time::Duration;

use ram_core::account::{DEFAULT_GROUP, JoinTarget, MAX_ALIAS_CHARS, MAX_DESCRIPTION_CHARS};
use ram_core::instance::{
    ProcessPriority, QuietHours, RelaunchPolicy, RestartOverride, WindowRect,
};
use ram_core::system::{ClientOverride, WatchOverride};
use ram_core::{Account, AccountId};
use time::Time;

use crate::launch::{fields_of, game_target};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Values {
    pub alias: String,
    pub description: String,
    pub group: String,
    pub fields: Vec<(String, String)>,
    /// The saved game, as typed.
    pub game: String,
    pub server: String,
    pub window: Option<WindowRect>,
    /// Empty to follow the setting.
    pub fps_cap: String,
    pub priority: ProcessPriority,
    pub rules: Rules,
    pub follow_group_relaunch: bool,
    pub restart: RestartMode,
    /// Hours, as typed. Used with [`RestartMode::Hours`].
    pub restart_hours: String,
    /// Processors, as typed. Empty to follow the setting, 0 for all.
    pub cpu_limit: String,
    pub mute: Option<bool>,
    pub watch: WatchOverride,
}

/// Which kind of [`RestartOverride`] is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RestartMode {
    Global,
    Off,
    Hours,
}

/// The relaunch rules, as typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rules {
    pub enabled: bool,
    pub attempts: String,
    pub cooldown_secs: String,
    pub reset_mins: String,
    /// `HH:MM`, or empty for no quiet hours.
    pub quiet_from: String,
    pub quiet_until: String,
}

impl Rules {
    pub(crate) fn of(policy: &RelaunchPolicy) -> Self {
        let clock = |t: Time| format!("{:02}:{:02}", t.hour(), t.minute());
        Self {
            enabled: policy.enabled,
            attempts: policy.max_attempts.to_string(),
            cooldown_secs: policy.cooldown.as_secs().to_string(),
            reset_mins: (policy.reset_after.as_secs() / 60).to_string(),
            quiet_from: policy
                .quiet_hours
                .map_or_else(String::new, |q| clock(q.from)),
            quiet_until: policy
                .quiet_hours
                .map_or_else(String::new, |q| clock(q.until)),
        }
    }

    pub(crate) fn policy(&self) -> Result<RelaunchPolicy, String> {
        let whole = |text: &str, what: &str| {
            text.trim()
                .parse::<u32>()
                .map_err(|_| format!("{what} must be a whole number."))
        };
        let clock = |text: &str| {
            let parsed = text
                .trim()
                .split_once(':')
                .and_then(|(h, m)| Time::from_hms(h.parse().ok()?, m.parse().ok()?, 0).ok());
            parsed.ok_or_else(|| "Quiet hours are written as 23:00.".to_owned())
        };
        let quiet_hours = match (self.quiet_from.trim(), self.quiet_until.trim()) {
            ("", "") => None,
            (from, until) => Some(QuietHours {
                from: clock(from)?,
                until: clock(until)?,
            }),
        };
        Ok(RelaunchPolicy {
            enabled: self.enabled,
            max_attempts: whole(&self.attempts, "Attempts")?,
            cooldown: Duration::from_secs(whole(&self.cooldown_secs, "The wait")?.into()),
            reset_after: Duration::from_secs(
                u64::from(whole(&self.reset_mins, "The reset time")?) * 60,
            ),
            quiet_hours,
        })
    }
}

impl Values {
    fn of(account: &Account) -> Self {
        let (game, server) = account
            .saved_target
            .as_ref()
            .map(fields_of)
            .unwrap_or_default();
        Self {
            game,
            server,
            window: account.window,
            fps_cap: account
                .fps_cap
                .map_or_else(String::new, |cap| cap.to_string()),
            priority: account.priority,
            rules: Rules::of(&account.relaunch),
            follow_group_relaunch: account.follow_group_relaunch,
            restart: match account.restart {
                RestartOverride::Global => RestartMode::Global,
                RestartOverride::Off => RestartMode::Off,
                RestartOverride::Hours(_) => RestartMode::Hours,
            },
            restart_hours: match account.restart {
                RestartOverride::Hours(hours) => hours.to_string(),
                _ => String::new(),
            },
            cpu_limit: account
                .client
                .cpu_limit
                .map_or_else(String::new, |n| n.to_string()),
            mute: account.client.mute,
            watch: account.watch,
            alias: account.alias.clone(),
            description: account.description.clone(),
            group: account.group.clone(),
            fields: account.fields.clone().into_iter().collect(),
        }
    }
}

/// An FPS cap as typed. Empty follows the setting.
pub(crate) fn fps_cap(text: &str) -> Result<Option<u16>, &'static str> {
    match text.trim() {
        "" => Ok(None),
        text => {
            let cap = text.parse::<u16>().ok().filter(|&cap| cap > 0);
            cap.map(Some).ok_or("The FPS cap must be a number.")
        }
    }
}

/// A processor limit as typed. Empty follows the setting, 0 is all of them.
pub(crate) fn cpu_limit(text: &str) -> Result<Option<u32>, &'static str> {
    match text.trim() {
        "" => Ok(None),
        text => {
            let limit = text
                .parse()
                .map_err(|_| "The processor limit must be a number.");
            limit.map(Some)
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Draft {
    pub id: AccountId,
    pub original: Values,
    pub now: Values,
}

/// Only what the user changed, so that nothing else is overwritten.
#[derive(Clone, Debug, Default)]
pub(crate) struct Edit {
    alias: Option<String>,
    description: Option<String>,
    group: Option<String>,
    fields: Option<BTreeMap<String, String>>,
    target: Option<Option<JoinTarget>>,
    window: Option<Option<WindowRect>>,
    fps_cap: Option<Option<u16>>,
    priority: Option<ProcessPriority>,
    relaunch: Option<RelaunchPolicy>,
    follow_group_relaunch: Option<bool>,
    restart: Option<RestartOverride>,
    client: Option<ClientOverride>,
    watch: Option<WatchOverride>,
}

impl Edit {
    pub fn apply(self, account: &mut Account) {
        if let Some(alias) = self.alias {
            account.alias = alias;
        }
        if let Some(description) = self.description {
            account.description = description;
        }
        if let Some(group) = self.group {
            account.list_under(group);
        }
        if let Some(fields) = self.fields {
            account.fields = fields;
        }
        if let Some(target) = self.target {
            account.saved_target = target;
        }
        if let Some(window) = self.window {
            account.window = window;
        }
        if let Some(cap) = self.fps_cap {
            account.fps_cap = cap;
        }
        if let Some(priority) = self.priority {
            account.priority = priority;
        }
        if let Some(relaunch) = self.relaunch {
            account.relaunch = relaunch;
        }
        if let Some(follow) = self.follow_group_relaunch {
            account.follow_group_relaunch = follow;
        }
        if let Some(restart) = self.restart {
            account.restart = restart;
        }
        if let Some(client) = self.client {
            account.client = client;
        }
        if let Some(watch) = self.watch {
            account.watch = watch;
        }
    }
}

impl Draft {
    pub fn new(account: &Account) -> Self {
        let values = Values::of(account);
        Self {
            id: account.id,
            original: values.clone(),
            now: values,
        }
    }

    pub fn is_changed(&self) -> bool {
        self.original != self.now
    }

    /// The changes to save, or why they cannot be.
    pub fn edit(&self) -> Result<Edit, String> {
        let (old, new) = (&self.original, &self.now);
        let mut edit = Edit::default();
        if new.alias != old.alias {
            if new.alias.chars().count() > MAX_ALIAS_CHARS {
                return Err(format!(
                    "The alias can have at most {MAX_ALIAS_CHARS} characters."
                ));
            }
            edit.alias = Some(new.alias.clone());
        }
        if new.description != old.description {
            if new.description.chars().count() > MAX_DESCRIPTION_CHARS {
                return Err(format!(
                    "The description can have at most {MAX_DESCRIPTION_CHARS} characters."
                ));
            }
            edit.description = Some(new.description.clone());
        }
        if new.group != old.group {
            let group = new.group.trim();
            let group = if group.is_empty() {
                DEFAULT_GROUP
            } else {
                group
            };
            edit.group = Some(group.to_owned());
        }
        if new.fields != old.fields {
            let mut fields = BTreeMap::new();
            for (name, value) in &new.fields {
                let name = name.trim();
                if name.is_empty() {
                    if value.is_empty() {
                        continue;
                    }
                    return Err("Give every custom field a name.".to_owned());
                }
                if fields.insert(name.to_owned(), value.clone()).is_some() {
                    return Err(format!("Two custom fields are called {name}."));
                }
            }
            edit.fields = Some(fields);
        }
        if (&new.game, &new.server) != (&old.game, &old.server) {
            edit.target = Some(game_target(&new.game, &new.server)?);
        }
        if new.window != old.window {
            edit.window = Some(new.window);
        }
        if new.fps_cap != old.fps_cap {
            edit.fps_cap = Some(fps_cap(&new.fps_cap)?);
        }
        if new.priority != old.priority {
            edit.priority = Some(new.priority);
        }
        if new.rules != old.rules {
            edit.relaunch = Some(new.rules.policy()?);
        }
        if new.follow_group_relaunch != old.follow_group_relaunch {
            edit.follow_group_relaunch = Some(new.follow_group_relaunch);
        }
        if (new.restart, &new.restart_hours) != (old.restart, &old.restart_hours) {
            edit.restart = Some(match new.restart {
                RestartMode::Global => RestartOverride::Global,
                RestartMode::Off => RestartOverride::Off,
                RestartMode::Hours => RestartOverride::Hours(
                    new.restart_hours
                        .trim()
                        .parse()
                        .ok()
                        .filter(|&hours| hours > 0)
                        .ok_or("The restart time is a number of hours.")?,
                ),
            });
        }
        if (&new.cpu_limit, new.mute) != (&old.cpu_limit, old.mute) {
            edit.client = Some(ClientOverride {
                cpu_limit: cpu_limit(&new.cpu_limit)?,
                mute: new.mute,
            });
        }
        if new.watch != old.watch {
            edit.watch = Some(new.watch);
        }
        Ok(edit)
    }
}
