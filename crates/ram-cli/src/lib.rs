//! The `suigin` command line. See `docs/cli.md`.
//!
//! The account file is opened directly when it is free. While Suigin holds it,
//! the same commands go through the app's local API.

mod api;
mod direct;
mod failure;
mod mcp;
mod names;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::future::Future;
use std::io::Write;
use std::pin::Pin;
use std::sync::Arc;

use clap::error::ErrorKind;
use clap::{ArgGroup, Args, Parser, Subcommand};
use ram_core::traits::VaultKey;
use ram_core::{AccountId, SecretString, StatusCounts, VaultError};
use ram_engine::{Engine, EngineError};
use ram_server::{AccountView, GroupView, LaunchSpec};
use serde::Serialize;
use uuid::Uuid;

pub use failure::{Exit, Failure};

/// Start Roblox accounts from the command line.
#[derive(Parser)]
#[command(name = "suigin", version)]
struct Cli {
    /// Print one JSON object instead of text.
    #[arg(long, global = true)]
    json: bool,
    /// Read the vault password from the first line of standard input.
    #[arg(long, global = true)]
    password_stdin: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List accounts.
    List,
    /// Count accounts and clients. No names.
    Status,
    /// Start one account.
    Launch(Launch),
    /// Mark an account as finished.
    Done {
        /// Alias, username or user ID.
        account: String,
    },
    /// Take the finished mark away.
    Undone {
        /// Alias, username or user ID.
        account: String,
    },
    /// Groups of accounts.
    #[command(subcommand)]
    Group(GroupCommand),
    /// Serve an AI assistant over MCP, on standard input and output.
    ///
    /// Started by the assistant's program, not by hand. It works through the
    /// open app's local API, with the token in SUIGIN_API_TOKEN. Allow only
    /// "List accounts" (read-only) unless the assistant should start and
    /// close games.
    Mcp,
}

#[derive(Args)]
#[command(group(ArgGroup::new("where").required(true).args(["place", "follow"])))]
struct Launch {
    /// Alias, username or user ID.
    account: String,
    /// Place ID of the game.
    #[arg(long)]
    place: Option<u64>,
    /// ID of one server.
    #[arg(long, requires = "place", conflicts_with = "private_server")]
    job: Option<Uuid>,
    /// Private server link.
    #[arg(long, requires = "place")]
    private_server: Option<String>,
    /// Join this user instead: a username, or a user ID.
    #[arg(long)]
    follow: Option<String>,
}

#[derive(Subcommand)]
enum GroupCommand {
    /// List groups.
    List,
    /// Start every account of a group that can be started.
    Launch { name: String },
}

/// What the command line takes from the computer it runs on.
pub struct Host {
    /// Builds the engine. The argument says whether it has to start clients.
    pub engine: Box<dyn Fn(bool) -> Result<Arc<Engine>, Failure>>,
    /// `SUIGIN_API_TOKEN`.
    pub token: Option<SecretString>,
    /// `SUIGIN_API_PORT`.
    pub port: Option<String>,
    /// Asks for the vault password. The argument is `--password-stdin`.
    pub password: Box<dyn Fn(bool) -> Result<SecretString, Failure>>,
    /// Resolves on Ctrl+C.
    pub interrupt: Pin<Box<dyn Future<Output = ()>>>,
}

pub(crate) struct Output<'a> {
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    json: bool,
}

// A closed pipe is not worth failing a launch for, so write errors are dropped.
impl Output<'_> {
    pub fn line(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
    }

    pub fn note(&mut self, text: &str) {
        let _ = writeln!(self.err, "{text}");
    }

    /// JSON to stdout with `--json`, the text otherwise.
    pub fn show(&mut self, value: &impl Serialize, text: impl FnOnce() -> String) {
        if self.json {
            let value = serde_json::to_string(value).unwrap_or_default();
            self.line(&value);
        } else {
            let text = text();
            if !text.is_empty() {
                self.line(&text);
            }
        }
    }

    fn failure(&mut self, failure: &Failure) {
        if self.json {
            let value = serde_json::json!({ "error": {
                "code": failure.code,
                "message": failure.message,
                "next_step": failure.next_step,
            }});
            self.note(&value.to_string());
        } else {
            self.note(&format!("{} {}", failure.message, failure.next_step));
        }
    }
}

/// How far one launch got.
#[derive(Clone, Serialize)]
pub(crate) struct Launched {
    pub account: AccountId,
    /// `started`, `queued` (handed to the app), `failed` or `cancelled`.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Launches {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// How many the app took, which need not be all of the group. Its API
    /// does not say which, so `launches` is then empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued: Option<u64>,
    pub launches: Vec<Launched>,
}

/// Runs one command and returns the exit code.
pub async fn run(
    arguments: Vec<OsString>,
    mut host: Host,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let cli = match Cli::try_parse_from(&arguments) {
        Ok(cli) => cli,
        Err(error) => return usage(&arguments, &error, out, err),
    };
    let mut output = Output {
        out,
        err,
        json: cli.json,
    };
    match execute(cli, &mut host, &mut output).await {
        Ok(()) => Exit::Success as u8,
        Err(failure) => {
            output.failure(&failure);
            failure.exit as u8
        }
    }
}

fn usage(
    arguments: &[OsString],
    error: &clap::Error,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    if matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        let _ = write!(out, "{error}");
        return Exit::Success as u8;
    }
    // The usual message could repeat what was typed, so it is replaced.
    let secret = arguments.iter().any(|argument| {
        let argument = argument.to_string_lossy().to_ascii_lowercase();
        let name = argument.split('=').next().unwrap_or_default();
        matches!(name, "--password" | "--token" | "--cookie" | "-p")
    });
    if secret {
        let _ = writeln!(
            err,
            "Passwords, tokens and cookies are never taken on the command line. \
             Use --password-stdin, or set SUIGIN_API_TOKEN."
        );
    } else {
        let _ = write!(err, "{error}");
    }
    Exit::Usage as u8
}

/// Where a command goes: the account file we opened, or the running app.
enum Backend {
    Direct(Arc<Engine>),
    App(api::Api),
}

async fn connect(cli: &Cli, host: &Host, clients: bool) -> Result<Backend, Failure> {
    let engine = (host.engine)(clients)?;
    let needs_password = match engine.vault_needs_password().await {
        Ok(Some(needs_password)) => needs_password,
        Ok(None) => return Err(Failure::no_vault()),
        Err(EngineError::Vault(VaultError::InUse)) => {
            let api = api::Api::new(host.token.clone(), host.port.as_deref())?;
            return Ok(Backend::App(api));
        }
        Err(error) => return Err(error.into()),
    };
    let key = if needs_password {
        VaultKey::Password((host.password)(cli.password_stdin)?)
    } else {
        VaultKey::WindowsUser
    };
    match engine.unlock(key).await {
        Ok(()) => Ok(Backend::Direct(engine)),
        Err(error) => Err(error.into()),
    }
}

impl Backend {
    async fn accounts(&self) -> Result<Vec<AccountView>, Failure> {
        match self {
            Self::Direct(engine) => Ok(engine.accounts()?.iter().map(AccountView::from).collect()),
            Self::App(api) => api.accounts().await,
        }
    }

    async fn groups(&self) -> Result<Vec<GroupView>, Failure> {
        match self {
            Self::Direct(engine) => Ok(GroupView::list(engine.groups()?, &engine.accounts()?)),
            Self::App(api) => api.groups().await,
        }
    }
}

async fn execute(cli: Cli, host: &mut Host, output: &mut Output<'_>) -> Result<(), Failure> {
    // Never opens the account file: the app's permissions have to apply.
    if let Command::Mcp = cli.command {
        return mcp::stdio(host).await;
    }
    let clients = matches!(
        cli.command,
        Command::Launch(_) | Command::Group(GroupCommand::Launch { .. })
    );
    let backend = connect(&cli, host, clients).await?;
    match &cli.command {
        Command::List => {
            let accounts = backend.accounts().await?;
            output.show(&serde_json::json!({ "accounts": accounts }), || {
                account_table(&accounts)
            });
            Ok(())
        }
        Command::Status => {
            let counts = match &backend {
                // The app is not running, and this command watches nothing.
                Backend::Direct(engine) => StatusCounts {
                    clients: None,
                    uptime_secs: None,
                    ..engine.status()?
                },
                Backend::App(api) => api.status().await?,
            };
            output.show(&counts, || counts.line());
            Ok(())
        }
        Command::Group(GroupCommand::List) => {
            let groups = backend.groups().await?;
            output.show(&serde_json::json!({ "groups": groups }), || {
                let line = |g: &GroupView| format!("{}\t{} account(s)", g.name, g.accounts.len());
                groups.iter().map(line).collect::<Vec<_>>().join("\n")
            });
            Ok(())
        }
        Command::Launch(launch) => start_one(&backend, launch, host, output).await,
        // Answered above.
        Command::Mcp => Ok(()),
        Command::Done { account } => mark(&backend, account, true, output).await,
        Command::Undone { account } => mark(&backend, account, false, output).await,
        Command::Group(GroupCommand::Launch { name }) => {
            let groups = backend.groups().await?;
            let group = names::group(&groups, name)?;
            if group.accounts.is_empty() {
                return Err(Failure::new(
                    Exit::NotFound,
                    "empty_group",
                    "That group has no accounts.",
                    "Add accounts to the group in Suigin.",
                ));
            }
            match &backend {
                Backend::Direct(engine) => {
                    direct::group(engine, &group.name, &mut host.interrupt, output).await
                }
                Backend::App(api) => api.launch_group(group, output).await,
            }
        }
    }
}

async fn start_one(
    backend: &Backend,
    launch: &Launch,
    host: &mut Host,
    output: &mut Output<'_>,
) -> Result<(), Failure> {
    let accounts = backend.accounts().await?;
    let account = names::account(&accounts, &launch.account)?;
    // The group in `Launch` makes exactly one of the two present.
    let (spec, follow) = match (&launch.follow, launch.place) {
        (Some(user), _) => (None, Some(user.as_str())),
        (None, place) => {
            let spec = LaunchSpec {
                place: place.unwrap_or_default(),
                job: launch.job,
                private_server: launch.private_server.clone(),
            };
            (Some(spec), None)
        }
    };
    match backend {
        Backend::Direct(engine) => {
            let target = direct::target(engine, spec.as_ref(), follow).await?;
            direct::launch(engine, account.id, target, &mut host.interrupt, output).await
        }
        Backend::App(api) => api.launch(account.id, spec.as_ref(), follow, output).await,
    }
}

async fn mark(
    backend: &Backend,
    name: &str,
    done: bool,
    output: &mut Output<'_>,
) -> Result<(), Failure> {
    let accounts = backend.accounts().await?;
    let account = names::account(&accounts, name)?;
    match backend {
        Backend::Direct(engine) => engine.set_done(&[account.id], done).await?,
        Backend::App(api) => api.set_done(account.id, done).await?,
    }
    let report = serde_json::json!({ "account": account.id, "done": done });
    output.show(&report, || {
        let word = if done { "done" } else { "not done" };
        format!("{}: marked as {word}", account.username)
    });
    Ok(())
}

fn account_table(accounts: &[AccountView]) -> String {
    if accounts.is_empty() {
        return "There are no accounts yet.".to_owned();
    }
    let mut lines = vec!["USERNAME\tALIAS\tUSER ID\tGROUP".to_owned()];
    lines.extend(
        accounts
            .iter()
            .map(|a| format!("{}\t{}\t{}\t{}", a.username, a.alias, a.user_id.0, a.group)),
    );
    lines.join("\n")
}
