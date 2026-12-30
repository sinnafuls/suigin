//! State of the dialogs. The actions on it are in `app` and `quick_login`.

use std::path::PathBuf;

use ram_core::roblox::NewLogin;
use ram_core::traits::{Backup, ImportPreview};
use ram_core::{AccountId, Explanation, SecretString};
use ram_engine::ImportSummary;
use zeroize::Zeroize;

use crate::browser::BrowserSignIn;
use crate::browser_at::BrowserAt;
use crate::clipboard::SecretKind;
use crate::paste::CookieLine;
use crate::protect::Held;
use crate::quick_login::{AddAccount, QuickLogin};
use crate::refused::Anyway;
use crate::signin_list::LoginWindow;
use crate::view::batch::BatchDialog;
use crate::view::{
    GameDialog, GroupDialog, PaletteState, ScheduleDialog, ScriptDialog, ToolDialog, Transfer,
};

/// The text of a password or cookie field. Wiped when dropped.
#[derive(Default)]
pub(crate) struct SecretInput(pub String);

impl SecretInput {
    /// Moves the text out, leaving the field empty.
    pub fn take(&mut self) -> SecretString {
        SecretString::new(std::mem::take(&mut self.0))
    }

    pub fn clear(&mut self) {
        self.0.zeroize();
    }
}

impl Drop for SecretInput {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Choosing how the account file is protected, or unlocking it.
#[derive(Default)]
pub(crate) struct Gate {
    pub use_password: bool,
    pub password: SecretInput,
    pub confirm: SecretInput,
    pub busy: bool,
    pub error: Option<Explanation>,
    pub wrong_password: bool,
    /// The password field was given the keyboard once.
    pub focused: bool,
}

#[derive(Default)]
pub(crate) struct CookieEntry {
    /// `None` adds an account; otherwise it signs this one in again.
    pub account: Option<AccountId>,
    pub serial: u64,
    pub cookie: SecretInput,
    /// Several cookies being added one by one.
    pub lines: Vec<CookieLine>,
    /// The lines were shown and the user started them.
    pub started: bool,
    /// The sign-in window of a `username:password` line.
    pub window: Option<LoginWindow>,
    /// Who signed in, when it was not the user the line names.
    pub other: Option<NewLogin>,
    pub busy: bool,
    pub error: Option<Explanation>,
    /// Cookies Roblox refused.
    pub anyway: Anyway,
}

pub(crate) enum ImportStep {
    Choose,
    Reading,
    Preview(Box<ImportPreview>),
    Adding,
    Done(ImportSummary),
}

pub(crate) struct Import {
    pub serial: u64,
    pub path: String,
    pub password: SecretInput,
    pub needs_password: bool,
    pub with_settings: bool,
    pub step: ImportStep,
    pub error: Option<Explanation>,
    /// When the reading of the file was first drawn.
    pub reading_since: Option<f64>,
}

impl Import {
    pub fn new(serial: u64) -> Self {
        Self {
            serial,
            path: String::new(),
            password: SecretInput::default(),
            needs_password: false,
            with_settings: false,
            step: ImportStep::Choose,
            error: None,
            reading_since: None,
        }
    }

    pub fn file(&self) -> Option<PathBuf> {
        let path = self.path.trim().trim_matches('"');
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}

pub(crate) struct Restore {
    pub serial: u64,
    pub backup: Backup,
    pub password: SecretInput,
    pub busy: bool,
    pub error: Option<Explanation>,
}

/// Settings that need a notice before they are turned on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Risk {
    MultiInstance,
    CookieFile,
    LocalApi,
    ReadCookies,
    AutoRefresh,
    Regions,
    RemoveFinished,
    Tracker,
    GameChange,
    Captcha,
    /// The third-party captcha solver.
    Solver,
    MemoryScan,
    Proxies,
    Unlocker,
    /// A Roblox client the user picked.
    ClientPath,
    Reports,
    Remote,
    RemoteScripts,
    RemoteCookies,
    RemotePower,
    /// Cleaning Roblox's local files.
    Privacy,
    InstallIds,
    CloseTray,
    KeepAwake,
    /// A script of the library in its accounts' clients.
    AccountScripts,
}

impl Risk {
    pub fn title(self) -> &'static str {
        match self {
            Self::MultiInstance => "Run more than one Roblox client?",
            Self::CookieFile => "Hold the client cookie file open?",
            Self::LocalApi => "Turn on the local API?",
            Self::ReadCookies => "Let the local API read cookies?",
            Self::AutoRefresh => "Renew old sign-ins by itself?",
            Self::Regions => "Show where servers are?",
            Self::RemoveFinished => "Remove finished accounts by itself?",
            Self::Tracker => "Run the tracker's code?",
            Self::GameChange => "Run the game change code?",
            Self::Captcha => "Answer security checks by itself?",
            Self::Solver => "Send cookies to your solver?",
            Self::MemoryScan => "Read the memory of clients?",
            Self::Proxies => "Check sessions through proxies?",
            Self::Unlocker => "Start an FPS unlocker of another maker?",
            Self::ClientPath => "Start your own Roblox client?",
            Self::Reports => "Send error reports to your address?",
            Self::Remote => "Let a server send commands to this app?",
            Self::RemoteScripts => "Let the server write scripts?",
            Self::RemoteCookies => "Let the server read cookies?",
            Self::RemotePower => "Let the server restart this PC?",
            Self::Privacy => "Clean accounts out of Roblox's files?",
            Self::InstallIds => "Reset Roblox's install IDs?",
            Self::CloseTray => "Close Roblox's tray process?",
            Self::KeepAwake => "Keep this PC from sleeping?",
            Self::AccountScripts => "Run scripts in your accounts' clients?",
        }
    }

    /// What it does, and what can go wrong.
    pub fn notice(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::MultiInstance => (
                "Lets you keep more than one account in a game at the same time on this PC. \
                 The app only holds a named Windows object from its own process. It never \
                 changes, reads or closes Roblox. If Roblox is already running, including its \
                 tray icon, you have to close it yourself first.",
                &[
                    "DevForum posts of 2025-07-30 say: \u{201c}Multi-instance is considered an \
                     exploit, but we don\u{2019}t ban for it (this doesn\u{2019}t mean that \
                     won\u{2019}t change in the future).\u{201d}",
                    "We have not confirmed that the poster is Roblox staff.",
                    "It may stop working with any Roblox update, and your accounts are at your \
                     own risk. It has not yet been confirmed to work on current builds.",
                ],
            ),
            Self::CookieFile => (
                "While held, Roblox clients cannot write their RobloxCookies.dat file. This is \
                 meant to avoid error 773 when several accounts teleport. The app never reads, \
                 moves or edits the file.",
                &[
                    "Its side effects are not known. Roblox may behave differently or forget \
                     sign-ins made in the client.",
                ],
            ),
            Self::LocalApi => (
                "Lets a tool on this PC that has the API token act on your accounts, within \
                 the permissions you give.",
                &[
                    "Any other program on this PC that gets hold of the token can do the same.",
                    "Only turn this on if you run a tool that needs it.",
                ],
            ),
            Self::AutoRefresh => (
                "An account that was not used or renewed for 20 days gets a new cookie, one \
                 account at a time, while the app is open and unlocked.",
                &[
                    "The only known way is to sign out every other session: that account is \
                     signed out on every other device, including your phone and browser.",
                    "It has not yet been confirmed to work on live Roblox. A sign-in could be \
                     lost, so keep a way to sign in again.",
                ],
            ),
            Self::Captcha => (
                "When Roblox asks for a check while an account is being launched, Suigin tries \
                 to answer a proof-of-work puzzle itself. Anything it cannot answer still stops \
                 and asks you.",
                &[
                    "Roblox put the check there to stop automated use. Answering it can get \
                     accounts restricted or banned.",
                    "It was built from public reverse engineering and has not been confirmed \
                     to work on live Roblox.",
                    "A paid solver you configure can spend your credit.",
                ],
            ),
            Self::Solver => (
                "For a captcha, Suigin sends the account's username and its full cookie to the \
                 address you save.",
                &[
                    "Whoever runs that address can sign in as the account and take it over.",
                    "A service that charges per solve spends your credit.",
                ],
            ),
            Self::MemoryScan => (
                "Every few seconds Suigin reads part of the memory of each client it knows \
                 the account of, looking for a ban message, a security check message and your \
                 own messages. A client that shows one is closed and its schedule stops. \
                 Nothing in Roblox is written or changed.",
                &[
                    "Reading another program\u{2019}s memory is what cheat tools do. Roblox or \
                     your antivirus may treat it that way, and accounts are at your own risk.",
                    "It has not been confirmed to work on live Roblox. A message can be missed, \
                     and a game or a chat message that shows the same words would close its client.",
                ],
            ),
            Self::Remote => (
                "While the app is open, it connects to the server below, which sees the list \
                 of your accounts and does what you allow on this page.",
                &[
                    "Whoever controls the server, or gets hold of its token, can use every \
                     permission you give. With the wrong ones that is full access to your \
                     accounts.",
                    "Only use a server you run yourself or trust completely.",
                ],
            ),
            Self::RemoteScripts => (
                "Lets the server put scripts into your approved script hosts, and remove them.",
                &[
                    "A script runs signed in as your account. Whoever writes it can act as you \
                     in the game, and the script host may let it reach further.",
                    "Running scripts is against Roblox's rules and can get accounts banned.",
                ],
            ),
            Self::RemoteCookies => (
                "Lets the server read the cookie of the accounts it names. Every use is \
                 recorded in the log.",
                &[
                    "A cookie is a full sign-in. The server, and anyone with its token, could \
                     take over your accounts, and no password or two-step code would stop it.",
                    "Leave this off unless you are certain.",
                ],
            ),
            Self::RemotePower => (
                "Lets the server restart or shut down this PC. Windows gives 60 seconds of \
                 notice, in which you can cancel.",
                &["Programs are closed by force. Unsaved work in any of them is lost."],
            ),
            Self::ClientPath => (
                "Launches start the program you chose instead of the Roblox client found on \
                 this PC.",
                &[
                    "Suigin checks only its file name and that it is on this PC, not what it \
                     is or does.",
                    "It is given the launch ticket, which signs in as the account.",
                ],
            ),
            Self::Unlocker => (
                "While clients run, Suigin starts the program you choose if it is not running. \
                 It passes no frame rate or other argument and never closes it.",
                &[
                    "The program is not part of Suigin and Suigin does not check what it does. \
                     It may change Roblox\u{2019}s memory: that Suigin never writes there says \
                     nothing about it.",
                    "Roblox may treat that as cheating. Your accounts are at your own risk.",
                ],
            ),
            Self::Reports => (
                "Every 30 seconds, new warnings and errors are sent to the address you save: \
                 the Suigin version, the Windows build and, for each entry, its time, level and \
                 place in the code, with a few fixed sentences.",
                &[
                    "These reports leave this PC. Whoever runs the address also sees your IP \
                     address and when you use Suigin.",
                    "No account, cookie, password, path or PC detail is put in them.",
                ],
            ),
            Self::Proxies => (
                "Session checks are sent through the proxies you list or a WebShare residential \
                 exit instead of directly.",
                &[
                    "A session check carries the account\u{2019}s cookie. It is encrypted to \
                     Roblox, but whoever runs a proxy sees your traffic pass and can block or \
                     record it. Use only proxies you trust.",
                    "Your password for an http proxy crosses to it unencrypted.",
                    "Roblox sees each account come from another address, which may itself \
                     prompt a security check.",
                ],
            ),
            Self::Privacy => (
                "Empties RobloxCookies.dat and takes account names, IDs and other account \
                 entries out of appStorage.json, both in Roblox\u{2019}s LocalStorage folder. \
                 No other Roblox file is touched, and nothing while a client or Roblox Studio is open.",
                &[
                    "Roblox started from its website or its icon asks you to sign in again.",
                    "Roblox does not document these files. A wrong edit could reset settings \
                     the client keeps there. It has not been confirmed on live Roblox.",
                    "It does not hide your accounts from Roblox and does not prevent bans.",
                ],
            ),
            Self::InstallIds => (
                "Each cleanup also removes AppInstallationId, BrowserTrackerId, \
                 WinInstallerDiceRoll and WinPreExpDiceRoll from appStorage.json.",
                &[
                    "Roblox may treat this PC as a new one and ask for a security check.",
                    "It does not hide this PC: Roblox has other ways to know it.",
                ],
            ),
            Self::KeepAwake => (
                "Asks Windows to stay awake while a client is open, a timed switch is on or \
                 launches are waiting, and takes the request back when none of that is so.",
                &[
                    "A laptop on battery drains, and a closed one in a bag can get hot.",
                    "The PC stays on, unattended, for as long as that work lasts.",
                    "The lid, the power button and a chosen Sleep still do what Windows is set to.",
                ],
            ),
            Self::AccountScripts => (
                "For each account you give a script to, Suigin writes a small file into the \
                 autoexec folder of the script host you approved. It runs your script only in \
                 that account's client. Every client loads it, and those of other accounts do \
                 nothing.",
                &[
                    "A script runs signed in as the account. One you did not write can do \
                     anything that account can.",
                    "Running scripts is against Roblox's rules and can get accounts banned.",
                    "Suigin writes only files named suigin-account-*.lua, and an executor that \
                     reads .luau only may not run them. This has not been tested on live \
                     Roblox.",
                ],
            ),
            Self::CloseTray => (
                "When only Roblox\u{2019}s idle tray process is in the way of a cleanup, \
                 Suigin ends it. Never while a client is open.",
                &[
                    "It is ended by force, not asked to quit.",
                    "Whatever Roblox does from its tray icon stops until you start it again.",
                ],
            ),
            Self::Regions => (
                "Adds a Show regions button to the server list on the Games page, and lets a \
                 group ask for a region. Nothing is asked until you press the button or launch \
                 such a group.",
                &[
                    "Roblox is asked about each listed server as the chosen account, or as the \
                     account being launched, as if it were about to join.",
                    "The IP address of each game server is sent to the lookup service you \
                     enter. No cookie or account data is sent, but the service sees your IP \
                     address.",
                ],
            ),
            Self::RemoveFinished => (
                "An account marked as done, including those marked already, is removed from \
                 Suigin after its client is closed. A backup is made and read back first. You \
                 are not asked again for each account.",
                &[
                    "Backups still contain the removed accounts until they rotate out.",
                    "Their browser profiles are deleted and cannot be brought back.",
                ],
            ),
            Self::Tracker | Self::GameChange => (
                "Every client your script host starts downloads the code at this address and \
                 runs it, signed in as the account.",
                &[
                    "The code is not pinned: whoever controls the address can change it at any \
                     time, and Suigin cannot check it.",
                    "It can do anything the signed-in client can, including spending or giving \
                     away what the account owns.",
                ],
            ),
            Self::ReadCookies => (
                "Lets a tool with the API token read the cookie of an account. Every use is \
                 recorded in the log.",
                &[
                    "A cookie is a full sign-in. Any program with the API token could take over \
                     your accounts, and no password or two-step code would stop it.",
                    "Leave this off unless you are certain.",
                ],
            ),
        }
    }
}

pub(crate) enum Dialog {
    /// An account export or its import.
    Transfer(Transfer),
    QuickLogin(QuickLogin),
    AddAccount(AddAccount),
    Cookie(CookieEntry),
    Import(Import),
    Remove(Vec<AccountId>),
    SignOutOthers(AccountId),
    SortByName,
    Restore(Restore),
    Risk(Risk),
    ExitFailed(Explanation),
    /// The config page has changes, and the app is to close.
    ConfigUnsaved,
    CloseAll,
    /// Asks before an action on a selection with a protected account.
    Protected(Held),
    Batch(BatchDialog),
    ClearHistory,
    Game(GameDialog),
    Tool(ToolDialog),
    Schedule(ScheduleDialog),
    Groups(GroupDialog),
    Scripts(ScriptDialog),
    Browser(BrowserSignIn),
    BrowserAt(BrowserAt),
    /// Asks before a password or cookie is copied.
    Secret(AccountId, SecretKind),
    Palette(PaletteState),
    /// The error report, as it would be copied or saved.
    Report(String),
}
