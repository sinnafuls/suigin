//! The JSON routes.

use std::collections::BTreeMap;
use std::sync::Arc;

use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use ram_core::account::{DEFAULT_GROUP, MAX_ALIAS_CHARS, MAX_DESCRIPTION_CHARS};
use ram_core::instance::ProcessKey;
use ram_core::settings::{ApiScope, LocalApiSettings};
use ram_core::{Account, AccountId, JoinTarget, SecretString, StateKind, UserId, WatchError};
use ram_engine::{Engine, EngineError};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use uuid::Uuid;

use crate::reply::{self, Body, Refusal};
use crate::view::{AccountView, GroupView, LaunchSpec};
use crate::{Shared, events, serve};

type Answer = Result<Response<Body>, Refusal>;

enum Route {
    Accounts,
    Account(AccountId),
    Edit(AccountId),
    Done(AccountId),
    ReportDone,
    Cookie(AccountId),
    Blocked(AccountId),
    Block(AccountId, bool),
    Import,
    Launch,
    Follow,
    Queue,
    Status,
    Clients,
    Close,
    Groups,
    LaunchGroup,
    Events,
}

impl Route {
    fn scope(&self) -> ApiScope {
        match self {
            Self::Accounts
            | Self::Account(_)
            | Self::Status
            | Self::Clients
            | Self::Groups
            | Self::Events => ApiScope::ReadAccounts,
            Self::Edit(_) | Self::Done(_) | Self::ReportDone => ApiScope::EditAccounts,
            Self::Launch | Self::Follow | Self::Queue | Self::Close | Self::LaunchGroup => {
                ApiScope::Launch
            }
            Self::Blocked(_) | Self::Block(..) => ApiScope::AccountActions,
            Self::Import => ApiScope::ImportAccounts,
            Self::Cookie(_) => ApiScope::ReadCookies,
        }
    }

    fn find(method: &Method, path: &str) -> Result<Self, Refusal> {
        let get = Method::GET;
        let post = Method::POST;
        let id = |text: &str| {
            let id = Uuid::parse_str(text).map_err(|_| Refusal::not_found());
            id.map(AccountId)
        };
        let parts: Vec<&str> = path.split('/').skip(1).collect();
        let (wanted, route) = match parts.as_slice() {
            ["v1", "accounts"] => (get, Self::Accounts),
            ["v1", "accounts", "done"] => (post, Self::ReportDone),
            ["v1", "accounts", account] if *method == Method::PATCH => {
                (Method::PATCH, Self::Edit(id(account)?))
            }
            ["v1", "accounts", account] => (get, Self::Account(id(account)?)),
            ["v1", "accounts", account, "done"] => (post, Self::Done(id(account)?)),
            ["v1", "accounts", account, "cookie"] => (post, Self::Cookie(id(account)?)),
            ["v1", "accounts", account, "blocked"] => (get, Self::Blocked(id(account)?)),
            ["v1", "accounts", account, "block"] => (post, Self::Block(id(account)?, true)),
            ["v1", "accounts", account, "unblock"] => (post, Self::Block(id(account)?, false)),
            ["v1", "import"] => (post, Self::Import),
            ["v1", "launch"] => (post, Self::Launch),
            ["v1", "follow"] => (post, Self::Follow),
            ["v1", "queue"] => (post, Self::Queue),
            ["v1", "status"] => (get, Self::Status),
            ["v1", "clients"] => (get, Self::Clients),
            ["v1", "clients", "close"] => (post, Self::Close),
            ["v1", "groups"] => (get, Self::Groups),
            ["v1", "groups", "launch"] => (post, Self::LaunchGroup),
            ["v1", "events"] => (get, Self::Events),
            _ => return Err(Refusal::not_found()),
        };
        if *method != wanted {
            return Err(Refusal::wrong_method());
        }
        Ok(route)
    }
}

/// `Some` when the address is the cookie route, with the account it names.
pub(crate) fn cookie_attempt(path: &str) -> Option<Option<AccountId>> {
    let account = path
        .strip_prefix("/v1/accounts/")?
        .strip_suffix("/cookie")?;
    Some(Uuid::parse_str(account).ok().map(AccountId))
}

fn ok(value: &serde_json::Value) -> Answer {
    Ok(reply::json(StatusCode::OK, value))
}

/// The parser's message could quote a secret from the body, so it is dropped.
fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Refusal> {
    serde_json::from_slice(body)
        .map_err(|_| Refusal::invalid("The body is not the JSON this address expects."))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditBody {
    alias: Option<String>,
    description: Option<String>,
    group: Option<String>,
    /// A `null` value removes the field.
    fields: Option<BTreeMap<String, Option<String>>>,
}

impl EditBody {
    fn check(&self) -> Result<(), Refusal> {
        check_alias(self.alias.as_deref())?;
        check_description(self.description.as_deref())?;
        let mut names = self.fields.iter().flat_map(BTreeMap::keys);
        if names.any(|name| name.trim().is_empty()) {
            return Err(Refusal::invalid("A custom field needs a name."));
        }
        Ok(())
    }

    fn apply(self, account: &mut Account) {
        if let Some(alias) = self.alias {
            account.alias = alias;
        }
        if let Some(description) = self.description {
            account.description = description;
        }
        if let Some(group) = self.group {
            let group = group.trim();
            let group = if group.is_empty() {
                DEFAULT_GROUP
            } else {
                group
            };
            account.list_under(group.to_owned());
        }
        for (name, value) in self.fields.into_iter().flatten() {
            match value {
                Some(value) => account.fields.insert(name.trim().to_owned(), value),
                None => account.fields.remove(name.trim()),
            };
        }
    }
}

pub(crate) fn check_alias(alias: Option<&str>) -> Result<(), Refusal> {
    if alias.is_some_and(|text| text.chars().count() > MAX_ALIAS_CHARS) {
        return Err(Refusal::invalid("The alias is too long."));
    }
    Ok(())
}

pub(crate) fn check_description(description: Option<&str>) -> Result<(), Refusal> {
    if description.is_some_and(|text| text.chars().count() > MAX_DESCRIPTION_CHARS) {
        return Err(Refusal::invalid("The description is too long."));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DoneBody {
    done: bool,
}

#[derive(Deserialize)]
struct ReportBody {
    user_id: Option<u64>,
    username: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchBody {
    account: AccountId,
    place: u64,
    job: Option<Uuid>,
    private_server: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupBody {
    group: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FollowBody {
    account: AccountId,
    user_id: Option<u64>,
    username: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum QueueBody {
    Pause,
    Resume,
    Cancel { account: AccountId },
    CancelAll,
    RetryFailed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseBody {
    pid: u32,
    started: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserBody {
    user_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportBody {
    cookie: String,
}

/// The one account an executor script names.
fn reported(accounts: Vec<Account>, body: ReportBody) -> Result<AccountId, Refusal> {
    let found: Vec<AccountId> = match (body.user_id, body.username) {
        (Some(user), None) if user > 0 => {
            let same = accounts.iter().filter(|a| a.user_id.0 == user);
            same.map(|a| a.id).collect()
        }
        (None, Some(name)) if !name.is_empty() => {
            let same = accounts
                .iter()
                .filter(|a| a.username.eq_ignore_ascii_case(&name));
            same.map(|a| a.id).collect()
        }
        _ => return Err(Refusal::invalid("Give either `user_id` or `username`.")),
    };
    match found[..] {
        [id] => Ok(id),
        [] => Err(EngineError::NoSuchAccount.into()),
        _ => Err(Refusal::invalid(
            "Several accounts have that name. Give `user_id`.",
        )),
    }
}

pub(crate) fn account(shared: &Shared, id: AccountId) -> Result<Account, Refusal> {
    let mut accounts = shared.engine.accounts()?.into_iter();
    let found = accounts.find(|account| account.id == id);
    Ok(found.ok_or(EngineError::NoSuchAccount)?)
}

/// [`Engine::launch_group`], refusing a name no group has. The engine alone
/// would queue nothing and report no failure.
pub(crate) fn launch_group(engine: &Arc<Engine>, group: &str) -> Result<usize, EngineError> {
    if !engine.groups()?.iter().any(|name| name == group) {
        return Err(EngineError::NoSuchGroup);
    }
    engine.launch_group(group)
}

pub(crate) async fn run(
    shared: &Arc<Shared>,
    settings: &LocalApiSettings,
    request: Request<Incoming>,
) -> Answer {
    let route = Route::find(request.method(), request.uri().path())?;
    serve::require(settings, route.scope())?;
    let body = serve::read_body(request.into_body(), shared).await?;
    let engine = &shared.engine;
    match route {
        Route::Accounts => {
            let accounts = engine.accounts()?;
            let views: Vec<_> = accounts.iter().map(AccountView::from).collect();
            ok(&json!({ "accounts": views }))
        }
        Route::Account(id) => {
            let view = AccountView::from(&account(shared, id)?);
            Ok(reply::json(StatusCode::OK, &view))
        }
        Route::Edit(id) => {
            let edit: EditBody = parse(&body)?;
            edit.check()?;
            engine
                .edit_account(id, |account| edit.apply(account))
                .await?;
            ok(&json!({}))
        }
        Route::Done(id) => {
            let body: DoneBody = parse(&body)?;
            account(shared, id)?;
            // A mark can then close a client, start another or remove the
            // account.
            if engine.done_acts_on_clients(id)? {
                serve::require(settings, ApiScope::Launch)?;
            }
            engine.set_done(&[id], body.done).await?;
            ok(&json!({}))
        }
        Route::ReportDone => {
            let body: ReportBody = parse(&body)?;
            let id = reported(engine.accounts()?, body)?;
            if engine.done_acts_on_clients(id)? {
                serve::require(settings, ApiScope::Launch)?;
            }
            engine.set_done(&[id], true).await?;
            // An account Roblox stopped keeps the state that says why.
            let done = account(shared, id)?.state.kind == StateKind::Done;
            ok(&json!({ "account": id, "done": done }))
        }
        Route::Cookie(id) => {
            let cookie = engine.reveal_cookie(id)?;
            ok(&json!({ "cookie": cookie.expose() }))
        }
        Route::Blocked(id) => {
            let users = engine.blocked_users(id).await?;
            ok(&json!({ "users": users }))
        }
        Route::Block(id, blocked) => {
            let body: UserBody = parse(&body)?;
            let user = UserId(body.user_id);
            engine.set_blocked(id, user, blocked).await?;
            ok(&json!({}))
        }
        Route::Import => {
            let body: ImportBody = parse(&body)?;
            let cookie = SecretString::new(body.cookie);
            let id = engine.add_by_cookie(cookie).await?;
            ok(&json!({ "id": id }))
        }
        Route::Launch => {
            let body: LaunchBody = parse(&body)?;
            account(shared, body.account)?;
            let spec = LaunchSpec {
                place: body.place,
                job: body.job,
                private_server: body.private_server,
            };
            let target = spec.target().map_err(Refusal::invalid)?;
            let queued = engine.launch(vec![(body.account, target)])?;
            ok(&json!({ "queued": queued }))
        }
        Route::Follow => {
            let body: FollowBody = parse(&body)?;
            account(shared, body.account)?;
            let user = match (body.user_id, body.username) {
                (Some(id), None) => UserId(id),
                (None, Some(name)) => {
                    let found = engine.api().find_user(&name).await;
                    found.map_err(EngineError::from)?.id
                }
                _ => return Err(Refusal::invalid("Give either `user_id` or `username`.")),
            };
            let target = JoinTarget::FollowUser { user };
            let queued = engine.launch(vec![(body.account, target)])?;
            ok(&json!({ "queued": queued, "user_id": user }))
        }
        Route::Queue => match parse(&body)? {
            QueueBody::Pause => {
                engine.set_queue_paused(true)?;
                ok(&json!({}))
            }
            QueueBody::Resume => {
                engine.set_queue_paused(false)?;
                ok(&json!({}))
            }
            QueueBody::Cancel { account } => {
                let cancelled = engine.cancel_launch(account)?;
                ok(&json!({ "cancelled": cancelled }))
            }
            QueueBody::CancelAll => {
                engine.cancel_all_launches()?;
                ok(&json!({}))
            }
            QueueBody::RetryFailed => {
                let queued = engine.retry_failed_launches()?;
                ok(&json!({ "queued": queued }))
            }
        },
        Route::Status => Ok(reply::json(StatusCode::OK, &engine.status()?)),
        Route::Clients => ok(&json!({ "clients": engine.instances()? })),
        Route::Close => {
            let body: CloseBody = parse(&body)?;
            let process = ProcessKey {
                pid: body.pid,
                started: body.started,
            };
            // Only a client the engine lists, never any other process.
            if !engine.instances()?.iter().any(|c| c.process == process) {
                return Err(EngineError::from(WatchError::Gone).into());
            }
            engine.close_client(process).await?;
            ok(&json!({}))
        }
        Route::Groups => {
            let views = GroupView::list(engine.groups()?, &engine.accounts()?);
            ok(&json!({ "groups": views }))
        }
        Route::LaunchGroup => {
            let body: GroupBody = parse(&body)?;
            let queued = launch_group(engine, &body.group)?;
            ok(&json!({ "queued": queued }))
        }
        Route::Events => events::stream(shared),
    }
}
