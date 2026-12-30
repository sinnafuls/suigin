//! Finding a setting: the index, the box above the tabs and the mark on the row
//! that was chosen.

use std::time::Duration;

use eframe::egui::{self, Align, Id, Key, Rect, Stroke, StrokeKind, Ui, accesskit::Role};

use crate::app::{App, Tab};
use crate::theme::{self, Type};
use crate::widgets::{self, Item};

/// How long the chosen row stays marked, in seconds.
const MARKED: f64 = 2.5;

/// One row of a settings page. Static text only, never a value.
pub(crate) struct Entry {
    pub tab: Tab,
    /// The title of the row, exactly as drawn.
    pub label: &'static str,
    about: &'static str,
    /// Other words people may type.
    keywords: &'static str,
}

const fn e(tab: Tab, label: &'static str, about: &'static str, keywords: &'static str) -> Entry {
    Entry {
        tab,
        label,
        about,
        keywords,
    }
}

/// One line for every row: tab, title, description, keywords.
#[rustfmt::skip]
pub(crate) static INDEX: &[Entry] = &[
    e(Tab::General, "Show groups", "", "account list"),
    e(Tab::General, "Hide usernames, display names and user IDs", "For streams and screenshots.", "streamer privacy names"),
    e(Tab::General, "Mark accounts not used for a while", "A clock beside the last use.", "aging old idle days"),
    e(Tab::General, "Show pictures", "Faces and game icons, loaded from Roblox.", "images avatars"),
    e(Tab::General, "Show who is online or in a game", "", "presence status"),
    e(Tab::General, "Check every", "", "presence interval"),
    e(Tab::General, "Start with Windows", "Only for your Windows user.", "autostart startup boot"),
    e(Tab::General, "Minimize to tray", "An icon by the clock. Minimizing hides the window there.", "minimise background"),
    e(Tab::General, "Check for updates", "Once a day. Nothing is installed without your press.", "new version automatic"),
    e(Tab::General, "Recent games to keep", "", "history"),
    e(Tab::General, "Save passwords", "When you paste one or change it here. Encrypted with your accounts.", "credentials"),
    e(Tab::General, "Show where servers are", "A Show regions button on the server list. Sends server IP addresses to the service below.", "region country location"),
    e(Tab::General, "Lookup address", "An https address with <ip> in it. There is no default.", "region service url"),
    e(Tab::General, "Region format", "<name> stands for a field of the service's reply.", "location"),
    e(Tab::General, "Renew old sign-ins by itself", "Signs old accounts out everywhere else when it renews them.", "cookie refresh session expired"),
    e(Tab::General, "Check all sign-ins", "Asks Roblox about every account, a few at a time.", "session cookie health valid"),
    e(Tab::General, "Double-click launches", "Instead of editing the alias.", "mouse start"),
    e(Tab::General, "Keep an activity history", "Launches, disconnects and the like, for 14 days. Shown under Running.", "log events"),
    e(Tab::General, "Keep the PC awake", "While a client is open, a timed switch is on or launches wait.", "sleep standby power"),
    e(Tab::General, "Keep the screen on too", "", "sleep display monitor power"),
    e(Tab::General, "Call a sign-in old", "A session check says so after this long without a new one.", "stale cookie age"),

    e(Tab::Launching, "Wait between launches", "", "delay queue seconds"),
    e(Tab::Launching, "Longest wait", "When Roblox asks to slow down.", "rate limit delay"),
    e(Tab::Launching, "Close the account's previous client", "", "relaunch duplicate"),
    e(Tab::Launching, "Time between launches of one account", "An earlier launch waits.", "cooldown gap"),
    e(Tab::Launching, "Suspend a client after launch", "Freezes it from outside, then resumes it.", "freeze pause"),
    e(Tab::Launching, "Check for experience bans (beta)", "Asks Roblox before a launch, at most every ten minutes an account.", "banned game"),
    e(Tab::Launching, "Frame rate cap", "", "fps limit performance"),
    e(Tab::Launching, "Custom client settings", "A file of client settings.", "fast flags fflags json"),
    e(Tab::Launching, "Server when none is set", "", "shuffle random smallest"),
    e(Tab::Launching, "Pages of servers to read", "More pages give more servers to pick from, and take longer.", "shuffle"),
    e(Tab::Launching, "Start through", "The registered handler may be a bootstrapper you installed.", "protocol bloxstrap"),
    e(Tab::Launching, "Start a client of your choice", "Off. The installed client is started.", "custom roblox path exe"),
    e(Tab::Launching, "Client program", "A RobloxPlayerBeta.exe on this PC. None chosen.", "custom roblox path exe"),
    e(Tab::Launching, "Start it while clients run", "A frame rate unlocker of another maker.", "fps unlocker"),
    e(Tab::Launching, "Its folder", "", "fps unlocker path"),
    e(Tab::Launching, "Program name", "An .exe in that folder.", "fps unlocker exe"),

    e(Tab::MultiInstance, "Allow several Roblox clients at once", "Accounts can be launched together.", "multiple instances multiroblox"),
    e(Tab::MultiInstance, "Event name", "Holds the name ROBLOX_singletonEvent, which current tools use.", "method singleton"),
    e(Tab::MultiInstance, "Mutex name", "Holds the name ROBLOX_singletonMutex, as the original app did.", "method singleton"),
    e(Tab::MultiInstance, "Both", "Holds both names.", "method singleton"),
    e(Tab::MultiInstance, "Program", "For a multi-instance program of another maker.", "helper"),
    e(Tab::MultiInstance, "State", "Whether the helper program runs.", "helper start"),
    e(Tab::MultiInstance, "Hold the client cookie file open", "Meant to avoid error 773 when several accounts teleport.", "teleport"),

    e(Tab::Watcher, "Close clients by these rules", "Whether an account is relaunched is set on the account.", "watcher enable"),
    e(Tab::Watcher, "It returns to the home screen", "", "close kicked menu"),
    e(Tab::Watcher, "It is disconnected for", "", "close connection lost"),
    e(Tab::Watcher, "It uses less memory than", "Usually means it has frozen.", "close ram low"),
    e(Tab::Watcher, "Its window title is not", "", "close name"),
    e(Tab::Watcher, "There are more clients than", "The newest are closed.", "close limit instances maximum"),
    e(Tab::Watcher, "Its window stops responding", "For 30 seconds.", "close hung frozen crash"),
    e(Tab::Watcher, "It has not joined a game after", "Only clients started here, once their log is found.", "close stuck loading"),
    e(Tab::Watcher, "The PC's memory is this full", "Closes the client that uses the most.", "ram load"),
    e(Tab::Watcher, "Wait between memory closes", "", "ram cooldown"),
    e(Tab::Watcher, "Restart each client every", "Joins the same game again. Accounts can differ.", "timer hours rejoin"),
    e(Tab::Watcher, "Close clients after a time", "They are not relaunched.", "timer timed close"),
    e(Tab::Watcher, "Close after", "", "timer timed close minutes"),
    e(Tab::Watcher, "Close all of them together", "Otherwise each after its own time.", "timer timed close"),
    e(Tab::Watcher, "Minimise all clients every", "", "minimize windows"),
    e(Tab::Watcher, "Ignore clients already running at start", "The rules leave them open.", "existing"),
    e(Tab::Watcher, "Remember window positions", "", "location size"),
    e(Tab::Watcher, "Look at clients every", "", "scan interval"),
    e(Tab::Watcher, "Look for messages in clients", "A client that shows a ban or security check message is closed.", "memory scan"),
    e(Tab::Watcher, "Look every", "", "memory scan interval"),
    e(Tab::Watcher, "Also close on these messages, one per line", "Exact text.", "memory scan custom"),

    e(Tab::Windows, "Give new windows one size", "Once, when a client starts. A saved position wins over it. Arrange windows moves every window.", "width height resolution"),
    e(Tab::Windows, "Windows in a row", "Otherwise by how many there are.", "arrange grid columns"),
    e(Tab::Windows, "Gap between windows", "", "arrange grid spacing"),
    e(Tab::Windows, "Order", "", "arrange sort"),
    e(Tab::Windows, "Show the username in the window title", "The alias instead while usernames are hidden.", "name"),
    e(Tab::Windows, "Hide minimise and maximise buttons", "On client windows, so that a click does not undo the arrangement.", "minimize"),
    e(Tab::Windows, "Global hotkeys", "They work while another program is in front.", "keyboard shortcuts"),
    e(Tab::Windows, "Close the client in front", "Does nothing unless a Roblox client is in front.", "hotkey shortcut"),
    e(Tab::Windows, "Arrange windows now", "", "hotkey shortcut tile"),
    e(Tab::Windows, "Limit its processors", "Spread across cores and clients. Accounts can differ.", "cpu affinity performance"),
    e(Tab::Windows, "Mute clients", "Only their own sound, never the PC's. Accounts can differ.", "audio volume silence"),

    e(Tab::Notifications, "An account disconnects", "", "tell alert"),
    e(Tab::Notifications, "A sign-in expires", "", "tell alert cookie session"),
    e(Tab::Notifications, "A launch fails", "", "tell alert error"),
    e(Tab::Notifications, "The watcher closes a client", "", "tell alert rule"),
    e(Tab::Notifications, "Rejoining gives up", "", "tell alert relaunch"),
    e(Tab::Notifications, "An account hands over to another", "", "tell alert rotation switch"),
    e(Tab::Notifications, "A goal is met", "", "tell alert done"),
    e(Tab::Notifications, "A group is finished", "", "tell alert done"),
    e(Tab::Notifications, "An account needs a security check", "Also sent with expired sign-ins.", "tell alert captcha"),
    e(Tab::Notifications, "Windows notifications", "", "toast popup"),
    e(Tab::Notifications, "Discord messages", "", "webhook"),
    e(Tab::Notifications, "Post a status to Discord", "CPU, memory and counts, without names. Only when something changed.", "webhook report"),
    e(Tab::Notifications, "Webhook address", "", "discord url"),
    e(Tab::Notifications, "New webhook address", "", "discord url replace"),
    e(Tab::Notifications, "Saved address", "Told when an account is switched or marked as done.", "completion webhook"),
    e(Tab::Notifications, "Completion webhook address", "", "done url"),

    e(Tab::Captcha, "Answer checks by itself", "A launch that meets a check tries to answer it.", "security challenge captcha"),
    e(Tab::Captcha, "Solve proof-of-work puzzles", "On this PC. Takes some seconds of one processor core.", "pow challenge"),
    e(Tab::Captcha, "Ask your solver about captchas", "Needs the third-party solver below.", "challenge"),
    e(Tab::Captcha, "Checks to answer per launch", "", "captcha limit"),
    e(Tab::Captcha, "Use a third-party solver", "Sends the account's full cookie to the operator of the address. Only https addresses on the internet are used.", "captcha omocaptcha"),
    e(Tab::Captcha, "Solver address", "", "captcha url"),
    e(Tab::Captcha, "Solver token (optional)", "", "captcha key"),
    e(Tab::Captcha, "Status report address (optional)", "", "captcha url"),

    e(Tab::Proxies, "Check sessions through proxies", "Session checks go through your proxies.", "proxy"),
    e(Tab::Proxies, "Go directly when no proxy works", "Otherwise the check fails. Roblox then sees your own address.", "proxy fallback"),
    e(Tab::Proxies, "My list", "A list of proxy addresses you paste.", "proxy source"),
    e(Tab::Proxies, "WebShare residential", "One exit per account, from your WebShare plan.", "proxy source"),
    e(Tab::Proxies, "In turn", "Each check takes the next proxy.", "round robin rotation"),
    e(Tab::Proxies, "At random", "Each check picks one.", "proxy rotation"),
    e(Tab::Proxies, "One per account", "An account keeps its proxy while Suigin runs.", "sticky"),
    e(Tab::Proxies, "New list", "host:port or socks5://user:password@host:port, one per line", "proxy paste"),
    e(Tab::Proxies, "Exit country", "Two-letter exit country.", "webshare proxy"),
    e(Tab::Proxies, "WebShare API key", "", "proxy token"),

    e(Tab::Privacy, "Clean accounts out of Roblox's files", "Before a launch, after the last client closes and when Suigin is unlocked.", "cookies appstorage traces"),
    e(Tab::Privacy, "Also reset Roblox's install IDs", "The client makes new ones.", "tracking"),
    e(Tab::Privacy, "Close Roblox's tray process for it", "Only when no client is open.", "cleaning"),
    e(Tab::Privacy, "Status", "Whether Roblox's local files were cleaned.", "clean now"),
    e(Tab::Privacy, "Empty browser for each sign-in", "Deleted afterwards. Roblox may show its security check more often.", "fresh profile"),
    e(Tab::Privacy, "Clear an account's browser when its window closes", "Otherwise each account keeps its own, separate from the others.", "profile cookies"),
    e(Tab::Privacy, "Shared sign-in browser", "Cookies and files of the window you sign in with.", "clear profile"),
    e(Tab::Privacy, "Leftover profiles", "Browser profiles of accounts that are no longer here.", "delete"),

    e(Tab::Scripts, "Installed hosts", "Volt, Seliware, Wave and Potassium in your local app data.", "executor script host"),
    e(Tab::Scripts, "Host folder", "", "executor another"),
    e(Tab::Scripts, "Program to start (optional)", "", "executor exe"),
    e(Tab::Scripts, "Heartbeat", "Writes a small file every few seconds. A stale one is shown and closes nothing.", "script alive"),
    e(Tab::Scripts, "Stats writer", "Writes the numbers that goals on the Schedules page are checked against.", "script goals"),
    e(Tab::Scripts, "Tracker", "Runs code from the internet in every client.", "remote loader script"),
    e(Tab::Scripts, "Tracker address", "", "remote loader url"),
    e(Tab::Scripts, "Tracker identity (optional, not a secret)", "", "remote loader"),
    e(Tab::Scripts, "Game change", "Runs code from the internet in every client.", "remote loader script"),
    e(Tab::Scripts, "Game change address", "", "remote loader url"),
    e(Tab::Scripts, "Run scripts in your accounts' clients", "Off. The Scripts page keeps your scripts, and no client runs them.", "autoexec per-account executor luau"),
    e(Tab::Scripts, "Scripts page", "Write a script, then choose the accounts whose client runs it.", "library editor luau"),

    e(Tab::LocalApi, "Let other programs control this app", "Only programs on this PC could connect.", "local api http enable mcp"),
    e(Tab::LocalApi, "Port", "", "api"),
    e(Tab::LocalApi, "Also accept the original app's addresses", "The token is still required.", "legacy api"),
    e(Tab::LocalApi, "Token", "Programs must send this with every request.", "api access token copy mcp"),
    e(Tab::LocalApi, "List accounts", "What programs may do.", "api permission scope read"),
    e(Tab::LocalApi, "Change account details", "What programs may do.", "api permission scope edit"),
    e(Tab::LocalApi, "Start games", "What programs may do.", "api permission scope launch"),
    e(Tab::LocalApi, "Act on accounts, such as blocking users", "What programs may do.", "api permission scope"),
    e(Tab::LocalApi, "Add accounts", "What programs may do.", "api permission scope import"),
    e(Tab::LocalApi, "Read cookies (full sign-ins)", "What programs may do.", "api permission scope"),

    e(Tab::Remote, "Accept remote commands", "Lets your own server send commands to this app.", "remote control"),
    e(Tab::Remote, "Server address", "https:// or wss://. Changing it turns the channel off.", "remote url endpoint"),
    e(Tab::Remote, "HTTP long-poll", "Asks the server for the next command.", "transport"),
    e(Tab::Remote, "WebSocket", "Keeps one connection to /ws/realtime.", "transport"),
    e(Tab::Remote, "Socket.IO", "For a Socket.IO server.", "transport"),
    e(Tab::Remote, "New token", "", "remote secret"),
    e(Tab::Remote, "Manage accounts and clients", "Add, remove, check and switch accounts; close all clients.", "remote permission"),
    e(Tab::Remote, "Change a few settings", "Launch delay, shuffling, hidden names and notifications.", "remote permission"),
    e(Tab::Remote, "Write scripts", "Into your approved script hosts. They run signed in as your accounts.", "remote permission"),
    e(Tab::Remote, "Read cookies (full sign-ins)", "Only of accounts the server names.", "remote permission"),
    e(Tab::Remote, "Let the server restart or shut down this PC", "With 60 seconds of notice.", "power reboot"),
    e(Tab::Remote, "SuiginService", "Lets an administrator start and stop this app.", "windows service install"),
    e(Tab::Remote, "UAC never notify", "Danger: Windows stops asking before programs take full control.", "administrator"),

    e(Tab::Themes, "Background", "", "theme colour color"),
    e(Tab::Themes, "Fields and dialogs", "", "theme colour color surface"),
    e(Tab::Themes, "Text", "", "theme colour color font"),
    e(Tab::Themes, "Accent", "", "theme colour color highlight"),
    e(Tab::Themes, "Borders", "", "theme colour color lines"),

    e(Tab::Config, "Config", "The settings as text, in an editor.", "toml file"),
    e(Tab::Backups, "Backups", "The previous version of the account file is kept every time it is saved.", "restore"),
    e(Tab::Password, "Windows sign-in", "Opens without asking, only for your Windows user on this PC.", "protection encryption"),
    e(Tab::Password, "A password", "Asked for each time. The file can move to another PC.", "protection encryption change"),

    e(Tab::About, "Updates", "Look for a new version and install it.", "upgrade"),
    e(Tab::About, "Processor", "Read here only.", "this pc cpu"),
    e(Tab::About, "Memory", "Read here only.", "this pc ram"),
    e(Tab::About, "Windows", "Read here only.", "this pc version build"),
    e(Tab::About, "Graphics card", "Read here only.", "this pc gpu"),
    e(Tab::About, "Mainboard", "Read here only.", "this pc motherboard"),
    e(Tab::About, "First disk", "Read here only.", "this pc drive"),
    e(Tab::About, "Read here only. Not saved or sent.", "", "copy pc details hardware"),
    e(Tab::About, "Error report", "A text to read, then copy or save and send yourself.", "bug crash log"),
    e(Tab::About, "Send reports by itself", "Reports leave this PC.", "error automatic"),
    e(Tab::About, "Report address (https)", "", "error url"),
    e(Tab::About, "Report token (optional)", "", "error key"),
    e(Tab::About, "Based on Roblox Account Manager by ic3w0lf22", "", "credits original"),
    e(Tab::About, "Licence: GPL-3.0", "Free software, without any warranty.", "license credits"),
    e(Tab::About, "Source code", "", "github repository"),
];

pub(crate) fn tab_name(tab: Tab) -> &'static str {
    let found = Tab::ALL.iter().find(|(each, _)| *each == tab);
    found.map_or("", |t| t.1)
}

/// The rows that hold every word typed, those with it in their title first.
pub(crate) fn find(query: &str) -> Vec<&'static Entry> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let holds = |text: &str| {
        let text = text.to_lowercase();
        words.iter().all(|word| text.contains(word))
    };
    let mut found: Vec<_> = INDEX
        .iter()
        .filter(|e| {
            let all = [e.label, e.about, e.keywords, tab_name(e.tab)].join("\n");
            holds(&all)
        })
        .collect();
    found.sort_by_key(|e| !holds(e.label));
    found
}

#[derive(Default)]
pub(crate) struct SearchState {
    pub query: String,
    /// The row to mark when its page is next drawn.
    go: Option<&'static Entry>,
}

impl App {
    /// Opens the tab of a setting, scrolls to its row and marks it.
    pub(crate) fn show_setting(&mut self, entry: &'static Entry) {
        // Opening the page empties the search.
        self.open_settings(entry.tab);
        self.settings_search.go = Some(entry);
    }
}

/// The box above the tabs. Enter takes the first match.
pub(super) fn field(app: &mut App, ui: &mut Ui) {
    let edit = egui::TextEdit::singleline(&mut app.settings_search.query)
        .hint_text("Search")
        .desired_width(f32::INFINITY);
    let field = widgets::field(ui, edit);
    field.widget_info(|| egui::WidgetInfo::labeled(Role::TextInput, true, "Search settings"));
    let pressed = |key| field.lost_focus() && ui.input(|i| i.key_pressed(key));
    if pressed(Key::Escape) {
        app.settings_search.query.clear();
    } else if pressed(Key::Enter)
        && let Some(&first) = find(&app.settings_search.query).first()
    {
        app.show_setting(first);
    }
    ui.add_space(6.0);
}

/// Takes the place of the page while something is typed. False when nothing is.
pub(super) fn results(app: &mut App, ui: &mut Ui) -> bool {
    if app.settings_search.query.trim().is_empty() {
        return false;
    }
    let found = find(&app.settings_search.query);
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt("settings results")
        .auto_shrink(false)
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(24, 16))
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(640.0));
                    ui.label(Type::Dialog.text("Search"));
                    if found.is_empty() {
                        widgets::hint(ui, "No setting matches.");
                    }
                    for entry in &found {
                        let item = Item::new(entry.label).end(tab_name(entry.tab));
                        if widgets::menu_item(ui, item).clicked() {
                            chosen = Some(*entry);
                        }
                    }
                });
        });
    if let Some(entry) = chosen {
        app.show_setting(entry);
    }
    true
}

#[derive(Clone, Copy)]
struct Mark {
    tab: Tab,
    label: &'static str,
    until: f64,
    /// Frames still to scroll in: the rows above settle in the first ones.
    scrolls: u8,
}

fn mark_id() -> Id {
    Id::unique("found setting")
}

/// Call before the page is drawn.
pub(super) fn begin(app: &mut App, ui: &Ui) {
    let id = mark_id();
    if let Some(entry) = app.settings_search.go.take() {
        let mark = Mark {
            tab: entry.tab,
            label: entry.label,
            until: ui.input(|i| i.time) + MARKED,
            scrolls: 3,
        };
        ui.data_mut(|d| d.insert_temp(id, mark));
    }
    let other = |m: Mark| m.tab != app.settings_tab;
    if ui.data(|d| d.get_temp::<Mark>(id)).is_some_and(other) {
        ui.data_mut(|d| d.remove::<Mark>(id));
    }
}

/// Every row with a title reports here once it is drawn.
pub(crate) fn row(ui: &Ui, title: &str, about: &str, rect: Rect) {
    #[cfg(test)]
    ui.data_mut(|d| {
        let drawn = d.get_temp_mut_or_default::<Drawn>(Id::unique(DRAWN));
        drawn.insert((title.to_owned(), about.to_owned()));
    });
    #[cfg(not(test))]
    let _ = about;
    let id = mark_id();
    let Some(mut mark) = ui.data(|d| d.get_temp::<Mark>(id)) else {
        return;
    };
    if mark.label != title {
        return;
    }
    let left = mark.until - ui.input(|i| i.time);
    if left <= 0.0 {
        ui.data_mut(|d| d.remove::<Mark>(id));
        return;
    }
    if mark.scrolls > 0 {
        ui.scroll_to_rect(rect, Some(Align::Center));
        mark.scrolls -= 1;
        ui.data_mut(|d| d.insert_temp(id, mark));
        ui.ctx().request_repaint();
    }
    let accent = widgets::palette(ui).accent;
    ui.painter().rect(
        rect.shrink(1.0),
        theme::RADIUS_CONTROL,
        accent.gamma_multiply(0.12),
        Stroke::new(2.0, accent),
        StrokeKind::Inside,
    );
    ui.ctx()
        .request_repaint_after(Duration::from_secs_f64(left));
}

/// Titles and descriptions of the rows drawn, for the test of the index.
#[cfg(test)]
pub(crate) type Drawn = std::collections::BTreeSet<(String, String)>;
#[cfg(test)]
pub(crate) const DRAWN: &str = "settings rows drawn";
