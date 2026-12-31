//! The ordinary settings as TOML text, and back.
//!
//! What is a secret, runs a program or needs a notice is not part of the text,
//! so that nothing typed or pasted there can turn it on.

use std::collections::HashMap;
use std::fmt;
use std::ops::{Range, RangeInclusive};
use std::time::Duration;

use ram_core::PlaceId;
use ram_core::groups::{
    FitScreen, GroupConfig, Grouping, JoinMode, ServerPool, ServerStrategy, good_name,
};
use ram_core::instance::QuietHours;
use ram_core::settings::{Colour, ProxyMode, ProxySettings, ProxySource, Settings, SingletonMode};
use ram_core::system::{GridOrder, WindowSize};
use time::Time;
use toml::de::{DeTable, DeValue};

use crate::editor::Problem;
use crate::services::{hotkeys, system};
use crate::theme;
use crate::widgets::Tone;

const HEADER: &str = "\
# The ordinary settings of Suigin. Nothing changes until you save with Ctrl+S.
# A line you leave out keeps its value. Your own comments are not kept.
# Sign-ins, server links, keys and whatever needs a notice stay on their own pages.
";
/// Comments of a section start in the same column, unless a value is longer.
const COMMENTS_AT: usize = 40;
const GROUPS: &str = "groups";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Typed {
    Flag(bool),
    Number(u64),
    Text(String),
    /// A kind of value no setting has.
    Other,
}

impl Typed {
    fn of(value: &DeValue<'_>) -> Self {
        match value {
            DeValue::Boolean(on) => Self::Flag(*on),
            DeValue::String(text) => Self::Text(text.clone().into_owned()),
            DeValue::Integer(n) => {
                u64::from_str_radix(n.as_str(), n.radix()).map_or(Self::Other, Self::Number)
            }
            _ => Self::Other,
        }
    }
}

impl fmt::Display for Typed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Flag(on) => on.fmt(f),
            Self::Number(n) => n.fmt(f),
            Self::Text(text) => f.write_str(&quote(text)),
            Self::Other => Ok(()),
        }
    }
}

/// A TOML string. JSON has the same escapes, but leaves this one character.
fn quote(text: &str) -> String {
    let json = serde_json::Value::from(text).to_string();
    json.replace('\u{7f}', "\\u007F")
}

type Set<'a, T> = Box<dyn FnMut(T) + 'a>;
/// Says what to write instead when the text does not fit.
type Write<'a> = Box<dyn FnMut(&str) -> Result<(), String> + 'a>;

/// A setting: its value, and how to change it.
enum Slot<'a> {
    Flag(&'a mut bool),
    Number {
        value: Option<u64>,
        /// The word for no number, where that is a choice.
        none: Option<&'static str>,
        range: RangeInclusive<u64>,
        set: Set<'a, Option<u64>>,
    },
    Choice {
        value: usize,
        names: Vec<&'static str>,
        set: Set<'a, usize>,
    },
    Text {
        value: String,
        set: Write<'a>,
    },
}

impl Slot<'_> {
    fn value(&self) -> Typed {
        match self {
            Self::Flag(on) => Typed::Flag(**on),
            Self::Number { value, none, .. } => match value {
                Some(n) => Typed::Number(*n),
                None => Typed::Text(none.unwrap_or_default().to_owned()),
            },
            Self::Choice { value, names, .. } => {
                Typed::Text(names.get(*value).copied().unwrap_or_default().to_owned())
            }
            Self::Text { value, .. } => Typed::Text(value.clone()),
        }
    }

    /// What can be written, unless the comment has to say it.
    fn choices(&self) -> Option<String> {
        match self {
            Self::Flag(_) | Self::Text { .. } => None,
            Self::Number { range, none, .. } => {
                let mut words = if *range.end() >= u64::from(u32::MAX) {
                    "a whole number".to_owned()
                } else {
                    format!("{} to {}", range.start(), range.end())
                };
                if let Some(none) = none {
                    words.push_str(&format!(", or \"{none}\""));
                }
                Some(words)
            }
            Self::Choice { names, .. } => {
                let quoted: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
                let (last, first) = quoted.split_last()?;
                Some(format!("{} or {last}", first.join(", ")))
            }
        }
    }

    fn put(&mut self, typed: Typed) -> Result<(), String> {
        match (&mut *self, typed) {
            (Self::Flag(on), Typed::Flag(new)) => {
                **on = new;
                return Ok(());
            }
            (Self::Number { range, set, .. }, Typed::Number(n)) if range.contains(&n) => {
                set(Some(n));
                return Ok(());
            }
            (Self::Number { none, set, .. }, Typed::Text(text)) if *none == Some(&text) => {
                set(None);
                return Ok(());
            }
            (Self::Choice { names, set, .. }, Typed::Text(text)) => {
                if let Some(at) = names.iter().position(|name| *name == text) {
                    set(at);
                    return Ok(());
                }
            }
            (Self::Text { set, .. }, Typed::Text(text)) => return set(&text),
            _ => {}
        }
        Err(match (&*self, self.choices()) {
            (_, Some(choices)) => format!("Write {choices}."),
            (Self::Flag(_), None) => "Write true or false.".to_owned(),
            _ => "Write text in quotes.".to_owned(),
        })
    }
}

struct Field<'a> {
    key: &'static str,
    about: &'static str,
    slot: Slot<'a>,
}

fn field<'a>(key: &'static str, about: &'static str, slot: Slot<'a>) -> Field<'a> {
    Field { key, about, slot }
}

fn flag<'a>(key: &'static str, about: &'static str, on: &'a mut bool) -> Field<'a> {
    field(key, about, Slot::Flag(on))
}

fn whole<T>(value: &mut T, range: RangeInclusive<u64>) -> Slot<'_>
where
    T: Copy + TryFrom<u64> + TryInto<u64>,
{
    Slot::Number {
        value: (*value).try_into().ok(),
        none: None,
        range,
        set: Box::new(move |n| {
            if let Some(Ok(n)) = n.map(T::try_from) {
                *value = n;
            }
        }),
    }
}

fn maybe<'a, T>(
    value: &'a mut Option<T>,
    none: &'static str,
    range: RangeInclusive<u64>,
) -> Slot<'a>
where
    T: Copy + TryFrom<u64> + TryInto<u64>,
{
    Slot::Number {
        value: value.and_then(|n| n.try_into().ok()),
        none: Some(none),
        range,
        set: Box::new(move |n| *value = n.and_then(|n| T::try_from(n).ok())),
    }
}

/// `unit` is how many seconds one is.
fn time(value: &mut Duration, unit: u64, range: RangeInclusive<u64>) -> Slot<'_> {
    Slot::Number {
        value: Some(value.as_secs() / unit),
        none: None,
        range,
        set: Box::new(move |n| {
            if let Some(n) = n {
                *value = Duration::from_secs(n * unit);
            }
        }),
    }
}

fn maybe_time(value: &mut Option<Duration>, unit: u64, range: RangeInclusive<u64>) -> Slot<'_> {
    Slot::Number {
        value: value.map(|v| v.as_secs() / unit),
        none: Some("off"),
        range,
        set: Box::new(move |n| *value = n.map(|n| Duration::from_secs(n * unit))),
    }
}

fn choice<'a, T: Copy + PartialEq>(
    value: &'a mut T,
    all: &'static [(&'static str, T)],
) -> Slot<'a> {
    Slot::Choice {
        value: all.iter().position(|(_, v)| v == value).unwrap_or(0),
        names: all.iter().map(|(name, _)| *name).collect(),
        set: Box::new(move |at| *value = all[at].1),
    }
}

fn colour(value: &mut Colour) -> Slot<'_> {
    Slot::Text {
        value: format!("#{:06x}", value.0),
        set: Box::new(move |text| {
            let digits = text.strip_prefix('#').filter(|d| d.len() == 6);
            let digits = digits.filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));
            let number = digits.and_then(|d| u32::from_str_radix(d, 16).ok());
            *value = Colour(number.ok_or("Write a colour like \"#1a2b3c\".")?);
            Ok(())
        }),
    }
}

fn check_hotkey(text: &str) -> Result<(), String> {
    if text.is_empty() || hotkeys::parse(text).is_some() {
        return Ok(());
    }
    Err("Write a hotkey like \"Ctrl+Alt+R\" or \"F9\", or \"\" for none.".to_owned())
}

fn hotkey(value: &mut String) -> Slot<'_> {
    Slot::Text {
        value: value.clone(),
        set: Box::new(move |text| {
            check_hotkey(text)?;
            text.clone_into(value);
            Ok(())
        }),
    }
}

fn size(value: &mut Option<WindowSize>) -> Slot<'_> {
    let words = |s: WindowSize| format!("{}x{}", s.width, s.height);
    Slot::Text {
        value: value.map_or("off".to_owned(), words),
        set: Box::new(move |text| {
            if text == "off" {
                *value = None;
                return Ok(());
            }
            let read = text.split_once('x').and_then(|(width, height)| {
                Some(WindowSize {
                    width: width.parse().ok()?,
                    height: height.parse().ok()?,
                })
            });
            let fits = |s: &WindowSize| {
                (200..=7680).contains(&s.width) && (150..=4320).contains(&s.height)
            };
            let why = "Write a size from \"200x150\" to \"7680x4320\", or \"off\".";
            *value = Some(read.filter(fits).ok_or(why)?);
            Ok(())
        }),
    }
}

fn quiet_hours(value: &mut Option<QuietHours>) -> Slot<'_> {
    let clock = |t: Time| format!("{:02}:{:02}", t.hour(), t.minute());
    Slot::Text {
        value: value.map_or("off".to_owned(), |q| {
            format!("{}-{}", clock(q.from), clock(q.until))
        }),
        set: Box::new(move |text| {
            if text == "off" {
                *value = None;
                return Ok(());
            }
            let clock = |text: &str| {
                let (hour, minute) = text.split_once(':')?;
                Time::from_hms(hour.parse().ok()?, minute.parse().ok()?, 0).ok()
            };
            let read = text.split_once('-').and_then(|(from, until)| {
                Some(QuietHours {
                    from: clock(from)?,
                    until: clock(until)?,
                })
            });
            *value = Some(read.ok_or("Write hours like \"23:00-07:00\", or \"off\".")?);
            Ok(())
        }),
    }
}

const SERVERS: [&str; 3] = ["any", "random", "fewest_players"];
const METHODS: &[(&str, SingletonMode)] = &[
    ("event_name", SingletonMode::EventName),
    ("mutex_name", SingletonMode::MutexName),
    ("both", SingletonMode::Both),
];
const ORDERS: &[(&str, GridOrder)] = &[
    ("started", GridOrder::Started),
    ("manual", GridOrder::Manual),
    ("name", GridOrder::Name),
    ("last_used", GridOrder::LastUsed),
];
const SOURCES: &[(&str, ProxySource)] = &[
    ("list", ProxySource::List),
    ("web_share", ProxySource::WebShare),
];
const MODES: &[(&str, ProxyMode)] = &[
    ("round_robin", ProxyMode::RoundRobin),
    ("random", ProxyMode::Random),
    ("sticky", ProxyMode::Sticky),
];
const JOINING: &[(&str, JoinMode)] = &[
    ("none", JoinMode::None),
    ("round_robin", JoinMode::RoundRobin),
    ("assigned", JoinMode::Assigned),
];

const STRATEGIES: &[(&str, ServerStrategy)] = &[
    ("off", ServerStrategy::Off),
    ("best_fit", ServerStrategy::BestFit),
    ("fullest", ServerStrategy::Fullest),
    ("emptiest", ServerStrategy::Emptiest),
    ("random", ServerStrategy::Random),
];

type Section<'a> = (&'static str, Vec<Field<'a>>);

/// Every setting of the text, with the limits of the settings pages.
fn sections(settings: &mut Settings) -> Vec<Section<'_>> {
    let Settings {
        general,
        launch,
        watch,
        api,
        notifications,
        theme,
        system,
        captcha,
        memory,
        proxies,
        ..
    } = settings;
    let title = &mut watch.close_unless_title;
    let country = &mut proxies.webshare_country;
    let (shuffle, smallest) = (
        &mut launch.shuffle_server,
        &mut launch.shuffle_prefers_smallest,
    );
    let server = match (*shuffle, *smallest) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => 2,
    };
    let general = vec![
        flag(
            "show_groups",
            "Groups in the account list",
            &mut general.show_groups,
        ),
        flag(
            "double_click_launch",
            "Instead of editing the alias",
            &mut general.double_click_launch,
        ),
        flag(
            "hide_usernames",
            "For streams and screenshots",
            &mut general.hide_usernames,
        ),
        flag(
            "keep_history",
            "The activity history under Running",
            &mut general.keep_history,
        ),
        flag(
            "show_images",
            "Faces and game icons",
            &mut general.show_images,
        ),
        flag(
            "show_presence",
            "Who is online or in a game",
            &mut general.show_presence,
        ),
        field(
            "presence_interval",
            "Seconds between checks",
            time(&mut general.presence_interval, 1, 30..=3600),
        ),
        field(
            "aging_days",
            "Mark accounts unused this long",
            maybe(&mut general.aging_days, "off", 1..=3650),
        ),
        field(
            "stale_days",
            "Call a sign-in old after this long",
            maybe(&mut general.stale_days, "off", 1..=3650),
        ),
        field(
            "max_recent_games",
            "Recent games to keep",
            whole(&mut general.max_recent_games, 0..=100),
        ),
        flag(
            "save_passwords",
            "Encrypted with your accounts",
            &mut general.save_passwords,
        ),
        flag("start_with_windows", "", &mut general.start_with_windows),
        flag("minimise_to_tray", "", &mut general.minimise_to_tray),
        flag(
            "check_for_updates",
            "Once a day",
            &mut general.check_for_updates,
        ),
    ];
    let launch = vec![
        field(
            "delay",
            "Seconds between launches",
            time(&mut launch.delay, 1, 1..=600),
        ),
        field(
            "max_delay",
            "Seconds, when Roblox asks to slow down",
            time(&mut launch.max_delay, 1, 1..=3600),
        ),
        field(
            "min_launch_gap",
            "Minutes between launches of one account",
            maybe_time(&mut launch.min_launch_gap, 60, 1..=1440),
        ),
        flag(
            "close_previous_instance",
            "Close the client the account already has",
            &mut launch.close_previous_instance,
        ),
        field(
            "suspend_after_launch",
            "Seconds to freeze a new client",
            maybe_time(&mut launch.suspend_after_launch, 1, 1..=30),
        ),
        flag(
            "check_experience_ban",
            "Ask Roblox before a launch",
            &mut launch.check_experience_ban,
        ),
        field(
            "fps_cap",
            "Frames per second",
            maybe(&mut launch.fps_cap, "off", 1..=1000),
        ),
        field(
            "server",
            "When none is set",
            Slot::Choice {
                value: server,
                names: SERVERS.to_vec(),
                set: Box::new(move |at| {
                    *shuffle = at > 0;
                    *smallest = at == 2;
                }),
            },
        ),
        field(
            "server_pages",
            "Pages of servers to pick from",
            whole(&mut launch.shuffle_pages, 1..=50),
        ),
        flag(
            "use_protocol_handler",
            "Start through a bootstrapper you installed",
            &mut launch.use_protocol_handler,
        ),
        field(
            "multi_instance_method",
            "",
            choice(&mut launch.singleton_mode, METHODS),
        ),
    ];
    let watch = vec![
        flag(
            "enabled",
            "Close clients by the rules below",
            &mut watch.enabled,
        ),
        flag(
            "ignore_existing",
            "Leave clients from before Suigin alone",
            &mut watch.ignore_existing,
        ),
        flag(
            "close_at_home",
            "Back on the home screen",
            &mut watch.close_at_home,
        ),
        flag("close_not_responding", "", &mut watch.close_not_responding),
        field(
            "close_disconnected_after",
            "Seconds",
            maybe_time(&mut watch.close_disconnected_after, 1, 5..=3600),
        ),
        field(
            "close_unjoined_after",
            "Seconds without joining a game",
            maybe_time(&mut watch.close_unjoined_after, 1, 30..=3600),
        ),
        field(
            "close_below_memory_mb",
            "Usually a frozen client",
            maybe(&mut watch.close_below_memory_mb, "off", 1..=100_000),
        ),
        field(
            "close_above_memory_load",
            "Percent of the PC's memory",
            maybe(&mut watch.close_above_memory_load, "off", 50..=99),
        ),
        field(
            "memory_cooldown",
            "Seconds between such closes",
            time(&mut watch.memory_cooldown, 1, 10..=3600),
        ),
        field(
            "close_unless_title",
            "Close windows with another title. Empty is off",
            Slot::Text {
                value: title.clone().unwrap_or_default(),
                set: Box::new(move |text| {
                    *title = (!text.trim().is_empty()).then(|| text.to_owned());
                    Ok(())
                }),
            },
        ),
        field(
            "max_instances",
            "The newest are closed",
            maybe(&mut watch.max_instances, "off", 1..=100),
        ),
        field(
            "restart_every_hours",
            "Each client joins its game again",
            maybe(&mut watch.restart_every_hours, "off", 1..=168),
        ),
        flag(
            "timed_close",
            "Close clients after a time, without a relaunch",
            &mut watch.timed_close,
        ),
        field(
            "timed_close_after",
            "Minutes",
            time(&mut watch.timed_close_after, 60, 1..=6000),
        ),
        flag(
            "timed_close_all",
            "All clients together",
            &mut watch.timed_close_all,
        ),
        field(
            "minimise_every",
            "Seconds",
            maybe_time(&mut watch.minimise_every, 1, 2..=3000),
        ),
        flag(
            "remember_windows",
            "Window positions",
            &mut watch.remember_windows,
        ),
        field(
            "scan_interval",
            "Seconds between looks at the clients",
            time(&mut watch.scan_interval, 1, 1..=60),
        ),
    ];
    let windows = vec![
        field(
            "window_size",
            "Of new clients, like \"800x600\", or \"off\"",
            size(&mut system.window_size),
        ),
        field(
            "per_row",
            "Windows in a row",
            maybe(&mut system.per_row, "auto", 1..=20),
        ),
        field(
            "gap",
            "Pixels between windows",
            whole(&mut system.gap, 0..=200),
        ),
        field("order", "", choice(&mut system.order, ORDERS)),
        flag(
            "name_in_title",
            "The username in the window title",
            &mut system.name_in_title,
        ),
        flag(
            "hide_window_buttons",
            "Minimise and maximise of the clients",
            &mut system.hide_window_buttons,
        ),
        flag(
            "hotkeys",
            "The two below, from any program",
            &mut system.hotkeys,
        ),
        field(
            "close_hotkey",
            "Close the client in front",
            hotkey(&mut system.close_hotkey),
        ),
        field(
            "arrange_hotkey",
            "Arrange windows",
            hotkey(&mut system.arrange_hotkey),
        ),
        field(
            "cpu_limit",
            "Processors for each client",
            maybe(&mut system.cpu_limit, "off", 1..=256),
        ),
        flag("mute", "Mute clients", &mut system.mute),
    ];
    let notifications = vec![
        flag("toast", "Windows notifications", &mut notifications.toast),
        flag(
            "discord",
            "Needs the webhook saved in Notifications",
            &mut notifications.discord,
        ),
        flag("on_disconnect", "", &mut notifications.on_disconnect),
        flag(
            "on_session_expired",
            "",
            &mut notifications.on_session_expired,
        ),
        flag("on_launch_failed", "", &mut notifications.on_launch_failed),
        flag(
            "on_watcher_closed",
            "",
            &mut notifications.on_watcher_closed,
        ),
        flag(
            "on_rejoin_gave_up",
            "",
            &mut notifications.on_rejoin_gave_up,
        ),
        flag("on_rotation", "", &mut notifications.on_rotation),
        flag(
            "on_group_finished",
            "",
            &mut notifications.on_group_finished,
        ),
        flag("on_goal_met", "", &mut notifications.on_goal_met),
        flag(
            "on_security_check",
            "",
            &mut notifications.on_security_check,
        ),
        field(
            "status_every",
            "Minutes between status posts to Discord",
            maybe(&mut system.status_every, "off", 1..=1440),
        ),
    ];
    let captcha = vec![
        flag(
            "solve_pow",
            "Proof-of-work puzzles, on this PC",
            &mut captcha.solve_pow,
        ),
        flag(
            "solve_captcha",
            "Ask your solver",
            &mut captcha.solve_captcha,
        ),
        field(
            "max_calls",
            "Checks to answer per launch",
            whole(&mut captcha.max_calls, 1..=5),
        ),
    ];
    let proxies = vec![
        field("source", "", choice(&mut proxies.source, SOURCES)),
        field("mode", "", choice(&mut proxies.mode, MODES)),
        flag(
            "allow_direct_fallback",
            "Go directly when no proxy works",
            &mut proxies.allow_direct_fallback,
        ),
        field(
            "webshare_country",
            "Two letters, or empty",
            Slot::Text {
                value: country.clone(),
                set: Box::new(move |text| {
                    if !ProxySettings::usable_country(text) {
                        return Err("Write two letters like \"us\", or \"\".".to_owned());
                    }
                    text.clone_into(country);
                    Ok(())
                }),
            },
        ),
    ];
    let colours = vec![
        field("background", "", colour(&mut theme.background)),
        field("surface", "Fields and dialogs", colour(&mut theme.surface)),
        field("text", "", colour(&mut theme.text)),
        field("accent", "", colour(&mut theme.accent)),
        field("border", "", colour(&mut theme.border)),
    ];
    vec![
        ("general", general),
        ("launch", launch),
        ("watch", watch),
        ("windows", windows),
        ("notifications", notifications),
        (
            "api",
            vec![
                field(
                    "port",
                    "Of the local API",
                    whole(&mut api.port, 1024..=65535),
                ),
                flag(
                    "legacy_routes",
                    "The original app's addresses",
                    &mut api.legacy_routes,
                ),
            ],
        ),
        (
            "memory",
            vec![field(
                "interval",
                "Seconds between looks for messages",
                time(&mut memory.interval, 1, 5..=600),
            )],
        ),
        ("captcha", captcha),
        ("proxies", proxies),
        ("theme", colours),
    ]
}

/// A group's settings, with the switch of Fit to screen beside its numbers.
struct Group {
    config: GroupConfig,
    fitted: bool,
    fit: FitScreen,
}

impl Group {
    fn new(config: GroupConfig) -> Self {
        Self {
            fitted: config.fit.is_some(),
            fit: config.fit.unwrap_or_default(),
            config,
        }
    }

    fn done(self) -> GroupConfig {
        GroupConfig {
            fit: self.fitted.then_some(self.fit),
            ..self.config
        }
    }

    fn fields<'a>(&'a mut self, pools: &'a [ServerPool], names: &'a [String]) -> Vec<Field<'a>> {
        let config = &mut self.config;
        let (this, rotation, rejoin) = (&config.group, &mut config.rotation, &mut config.relaunch);
        let (place, pool, monitor) = (
            &mut config.default_place,
            &mut config.pool,
            &mut self.fit.monitor,
        );
        let (keys, source, done) = (
            &mut config.hotkey,
            &mut rotation.source_group,
            &mut rotation.done_group,
        );
        let largest = i64::MAX.unsigned_abs();
        let any = u64::from(u32::MAX);
        vec![
            field(
                "default_place",
                "Place ID for accounts without a game",
                Slot::Number {
                    value: place.map(|p| p.0),
                    none: Some("none"),
                    range: 1..=largest,
                    set: Box::new(move |n| *place = n.map(PlaceId)),
                },
            ),
            field(
                "server_joining",
                "How accounts share the pool",
                choice(&mut config.mode, JOINING),
            ),
            field(
                "server_pool",
                "Name of a pool, or empty",
                Slot::Text {
                    value: pools
                        .iter()
                        .find(|p| Some(p.id) == *pool)
                        .map_or_else(String::new, |p| p.name.clone()),
                    set: Box::new(move |text| {
                        if text.is_empty() {
                            *pool = None;
                            return Ok(());
                        }
                        let mut same = pools.iter().filter(|p| p.name == text);
                        let found = same
                            .next()
                            .ok_or("There is no server pool with that name.")?;
                        if same.next().is_some() {
                            return Err(
                                "Several pools have that name. Rename one first.".to_owned()
                            );
                        }
                        *pool = Some(found.id);
                        Ok(())
                    }),
                },
            ),
            field(
                "server_strategy",
                "How a public server is picked",
                choice(&mut config.server_strategy, STRATEGIES),
            ),
            field(
                "server_region",
                "Only servers in this region. Empty is anywhere",
                Slot::Text {
                    value: config.server_region.clone(),
                    set: Box::new(|text| {
                        text.trim().clone_into(&mut config.server_region);
                        Ok(())
                    }),
                },
            ),
            flag(
                "rejoin",
                "Relaunch accounts that drop out",
                &mut rejoin.enabled,
            ),
            field(
                "rejoin_attempts",
                "",
                whole(&mut rejoin.max_attempts, 0..=any),
            ),
            field(
                "rejoin_wait",
                "Seconds before an attempt",
                time(&mut rejoin.cooldown, 1, 0..=any),
            ),
            field(
                "rejoin_reset",
                "Minutes connected that forget attempts",
                time(&mut rejoin.reset_after, 60, 0..=any),
            ),
            field(
                "quiet_hours",
                "No rejoins, like \"23:00-07:00\", or \"off\"",
                quiet_hours(&mut rejoin.quiet_hours),
            ),
            flag(
                "rotate",
                "Start the next account when one is done",
                &mut rotation.enabled,
            ),
            field(
                "rotate_from",
                "Group of the replacements. Empty is this one",
                Slot::Text {
                    value: source.clone().filter(|s| s != this).unwrap_or_default(),
                    set: Box::new(move |text| {
                        if !text.is_empty() && !names.iter().any(|name| name == text) {
                            return Err("There is no group with that name.".to_owned());
                        }
                        *source = (!text.is_empty() && text != this).then(|| text.to_owned());
                        Ok(())
                    }),
                },
            ),
            field(
                "done_group",
                "Where finished accounts go. Empty is nowhere",
                Slot::Text {
                    value: done.clone().unwrap_or_default(),
                    set: Box::new(move |text| {
                        if text == this && !text.is_empty() {
                            return Err("The done group must be another group.".to_owned());
                        }
                        if !text.is_empty() && !good_name(text) {
                            return Err("A group name has at most 50 characters.".to_owned());
                        }
                        *done = (!text.is_empty()).then(|| text.to_owned());
                        Ok(())
                    }),
                },
            ),
            flag(
                "split_processors",
                "Share this PC's processors evenly among the group's clients",
                &mut config.split_processors,
            ),
            field(
                "fps_cap",
                "Frame rate cap for the group's clients without one, 5 to 240",
                maybe(&mut config.fps_cap, "off", 5..=240),
            ),
            flag(
                "arrange_after_launch",
                "Tile its windows once it is launched",
                &mut config.arrange_after_launch,
            ),
            flag(
                "fit_to_screen",
                "Size its windows so that all fit",
                &mut self.fitted,
            ),
            field(
                "fit_per_row",
                "Square windows side by side",
                maybe(&mut self.fit.per_row, "auto", 1..=6),
            ),
            field(
                "fit_monitor",
                "1 is the primary",
                Slot::Number {
                    value: monitor.map(|at| at as u64 + 1),
                    none: Some("all"),
                    range: 1..=16,
                    set: Box::new(move |n| *monitor = n.and_then(|n| usize::try_from(n - 1).ok())),
                },
            ),
            field(
                "hotkey",
                "Launches the group. Empty is none",
                Slot::Text {
                    value: keys.clone().unwrap_or_default(),
                    set: Box::new(move |text| {
                        check_hotkey(text)?;
                        *keys = (!text.is_empty()).then(|| text.to_owned());
                        Ok(())
                    }),
                },
            ),
        ]
    }
}

/// The values a text was made with, by section and key. Only what differs from
/// them counts as typed, so a change made elsewhere meanwhile is not undone.
#[derive(Default)]
pub(crate) struct Base(HashMap<(String, &'static str), Typed>);

/// What the text is made from.
#[derive(Clone, Copy)]
pub(crate) struct Now<'a> {
    pub settings: &'a Settings,
    pub grouping: &'a Grouping,
    /// Every group there is.
    pub names: &'a [String],
}

fn write(out: &mut String, base: &mut Base, section: &str, heading: &str, fields: &[Field<'_>]) {
    out.push_str(&format!("\n[{heading}]\n"));
    for Field { key, about, slot } in fields {
        let value = slot.value();
        let line = format!("{key} = {value}");
        let choices = slot.choices().map(|words| {
            let mut letters = words.chars();
            let first = letters.next().map(|c| c.to_ascii_uppercase());
            first.into_iter().chain(letters).collect::<String>()
        });
        let about = Some((*about).to_owned()).filter(|a| !a.is_empty());
        let words: Vec<String> = about.into_iter().chain(choices).collect();
        if words.is_empty() {
            out.push_str(&line);
        } else {
            let words = words.join(". ");
            out.push_str(&format!("{line:<COMMENTS_AT$} # {words}."));
        }
        out.push('\n');
        base.0.insert((section.to_owned(), key), value);
    }
}

pub(crate) fn render(now: Now<'_>) -> (String, Base) {
    let (mut out, mut base) = (HEADER.to_owned(), Base::default());
    for (section, fields) in sections(&mut now.settings.clone()) {
        write(&mut out, &mut base, section, section, &fields);
    }
    for name in now.names {
        let mut group = Group::new(now.grouping.config_or_default(name));
        let fields = group.fields(&now.grouping.pools, now.names);
        let heading = format!("{GROUPS}.{}", quote(name));
        write(&mut out, &mut base, &heading, &heading, &fields);
    }
    (out, base)
}

/// What a text asks for. Not to be saved while a problem is an error.
pub(crate) struct Checked {
    pub settings: Settings,
    pub groups: Vec<GroupConfig>,
    pub problems: Vec<Problem>,
}

impl Checked {
    pub fn good(&self) -> bool {
        self.problems.iter().all(|p| p.tone != Tone::Error)
    }
}

struct Reader<'a> {
    base: &'a Base,
    problems: Vec<Problem>,
    /// Where the value of a key is.
    places: HashMap<(String, &'static str), Range<usize>>,
}

impl Reader<'_> {
    fn error(&mut self, range: Range<usize>, message: impl Into<String>) {
        self.problems.push(Problem {
            range,
            tone: Tone::Error,
            message: message.into(),
        });
    }

    fn place(&self, section: &str, key: &'static str) -> Range<usize> {
        let found = self.places.get(&(section.to_owned(), key));
        found.cloned().unwrap_or(0..0)
    }

    fn read(&mut self, section: &str, table: &DeTable<'_>, fields: &mut [Field<'_>]) {
        for (key, value) in table {
            let name = key.get_ref().as_ref();
            let Some(field) = fields.iter_mut().find(|f| f.key == name) else {
                self.error(key.span(), format!("There is no setting {name} here."));
                continue;
            };
            let at = (section.to_owned(), field.key);
            let typed = Typed::of(value.get_ref());
            if self.base.0.get(&at) != Some(&typed)
                && let Err(why) = field.slot.put(typed)
            {
                self.error(value.span(), why);
            }
            self.places.insert(at, value.span());
        }
    }
}

pub(crate) fn check(text: &str, base: &Base, now: Now<'_>) -> Checked {
    let mut settings = now.settings.clone();
    let mut groups = Vec::new();
    let mut reader = Reader {
        base,
        problems: Vec::new(),
        places: HashMap::new(),
    };
    let (table, errors) = DeTable::parse_recoverable(text);
    for error in &errors {
        let message = error.message().trim();
        let mut letters = message.chars();
        let first = letters.next().map(|c| c.to_ascii_uppercase());
        let words: String = first.into_iter().chain(letters).collect();
        reader.error(error.span().unwrap_or(0..0), format!("{words}."));
    }
    // What the parser made of a broken text would only add confusing problems.
    if errors.is_empty() {
        let mut known = sections(&mut settings);
        for (key, value) in table.get_ref() {
            let name = key.get_ref().as_ref();
            let known = known.iter_mut().find(|(section, _)| *section == name);
            match (value.get_ref().as_table(), known) {
                (Some(table), Some((section, fields))) => reader.read(section, table, fields),
                (Some(table), None) if name == GROUPS => {
                    groups = read_groups(&mut reader, table, now);
                }
                _ => reader.error(key.span(), format!("There is no section [{name}].")),
            }
        }
    }
    settings.theme.dark = theme::Palette::new(&settings.theme).dark;
    clashes(&mut reader, &settings, &groups, now);
    let mut problems = reader.problems;
    problems.sort_by_key(|p| p.range.start);
    Checked {
        settings,
        groups,
        problems,
    }
}

fn read_groups(reader: &mut Reader<'_>, table: &DeTable<'_>, now: Now<'_>) -> Vec<GroupConfig> {
    let mut groups = Vec::new();
    for (key, value) in table {
        let name = key.get_ref().as_ref();
        let Some(table) = value.get_ref().as_table() else {
            reader.error(key.span(), "Write a group as [groups.\"Its name\"].");
            continue;
        };
        if !now.names.iter().any(|known| known == name) {
            let why = "There is no group with that name. Make it on the Groups page first.";
            reader.error(key.span(), why);
            continue;
        }
        let section = format!("{GROUPS}.{}", quote(name));
        let mut group = Group::new(now.grouping.config_or_default(name));
        let mut fields = group.fields(&now.grouping.pools, now.names);
        reader.read(&section, table, &mut fields);
        drop(fields);
        let config = group.done();
        let rotation = &config.rotation;
        if rotation.done_group.is_some() && rotation.done_group == rotation.source_group {
            let why = "Finished accounts cannot go to the group replacements come from.";
            reader.error(reader.place(&section, "done_group"), why);
        }
        groups.push(config);
    }
    groups
}

/// Hotkeys that are asked for twice.
fn clashes(reader: &mut Reader<'_>, settings: &Settings, groups: &[GroupConfig], now: Now<'_>) {
    let mut all = now.grouping.configs.clone();
    all.retain(|c| groups.iter().all(|g| g.group != c.group));
    all.extend_from_slice(groups);
    let keys = |c: &GroupConfig| c.hotkey.as_deref().and_then(hotkeys::parse);
    for group in groups {
        let other = |c: &&GroupConfig| c.group != group.group && keys(c) == keys(group);
        if keys(group).is_some() && all.iter().any(|c| other(&c)) {
            let section = format!("{GROUPS}.{}", quote(&group.group));
            let place = reader.place(&section, "hotkey");
            reader.error(place, "Another group has the same hotkey.");
        }
    }
    if settings.system.hotkeys
        && let Some(message) = system::problem(&settings.system, &all)
    {
        reader.problems.push(Problem {
            range: reader.place("windows", "hotkeys"),
            tone: Tone::Warning,
            message,
        });
    }
}

#[cfg(test)]
mod tests;
