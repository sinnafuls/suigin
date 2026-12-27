//! The original app's routes, in its reply shapes, for old scripts. Offered
//! only when `legacy_routes` is on, behind the same token and scopes as `/v1`.

use std::sync::Arc;

use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use ram_core::roblox::{JoinProbe, ServerOrder};
use ram_core::settings::{ApiScope, LocalApiSettings};
use ram_core::{Account, AccountId, JobId, JoinTarget, PlaceId, SecretString, UserId};
use ram_engine::EngineError;
use serde_json::json;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::reply::{self, Body, Refusal};
use crate::view::LaunchSpec;
use crate::{Shared, serve, v1};

type Answer = Result<Response<Body>, Refusal>;

/// How many servers `SetRecommendedServer` tries, as the original.
const RECOMMENDED_TRIES: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Old {
    Running,
    Favicon,
    GetAccounts,
    GetAccountsJson,
    ImportCookie,
    GetCookie,
    LaunchAccount,
    FollowUser,
    GetAlias,
    GetDescription,
    BlockUser,
    UnblockUser,
    GetBlockedList,
    UnblockEveryone,
    SetServer,
    SetRecommendedServer,
    GetField,
    SetField,
    RemoveField,
    SetAlias,
    SetDescription,
    AppendDescription,
}

const NAMES: [(&str, Old); 22] = [
    ("Running", Old::Running),
    ("favicon.ico", Old::Favicon),
    ("GetAccounts", Old::GetAccounts),
    ("GetAccountsJson", Old::GetAccountsJson),
    ("ImportCookie", Old::ImportCookie),
    ("GetCookie", Old::GetCookie),
    ("LaunchAccount", Old::LaunchAccount),
    ("FollowUser", Old::FollowUser),
    ("GetAlias", Old::GetAlias),
    ("GetDescription", Old::GetDescription),
    ("BlockUser", Old::BlockUser),
    ("UnblockUser", Old::UnblockUser),
    ("GetBlockedList", Old::GetBlockedList),
    ("UnblockEveryone", Old::UnblockEveryone),
    ("SetServer", Old::SetServer),
    ("SetRecommendedServer", Old::SetRecommendedServer),
    ("GetField", Old::GetField),
    ("SetField", Old::SetField),
    ("RemoveField", Old::RemoveField),
    ("SetAlias", Old::SetAlias),
    ("SetDescription", Old::SetDescription),
    ("AppendDescription", Old::AppendDescription),
];

impl Old {
    fn scope(self) -> Option<ApiScope> {
        Some(match self {
            Self::Running | Self::Favicon => return None,
            Self::GetAccounts
            | Self::GetAccountsJson
            | Self::GetAlias
            | Self::GetDescription
            | Self::GetField => ApiScope::ReadAccounts,
            Self::ImportCookie => ApiScope::ImportAccounts,
            Self::GetCookie => ApiScope::ReadCookies,
            Self::LaunchAccount | Self::FollowUser => ApiScope::Launch,
            Self::BlockUser
            | Self::UnblockUser
            | Self::GetBlockedList
            | Self::UnblockEveryone
            | Self::SetServer
            | Self::SetRecommendedServer => ApiScope::AccountActions,
            Self::SetField
            | Self::RemoveField
            | Self::SetAlias
            | Self::SetDescription
            | Self::AppendDescription => ApiScope::EditAccounts,
        })
    }

    /// POST for whatever changes state or carries a secret.
    fn takes(self, method: &Method) -> bool {
        let reads = matches!(
            self,
            Self::Running
                | Self::Favicon
                | Self::GetAccounts
                | Self::GetAccountsJson
                | Self::GetAlias
                | Self::GetDescription
                | Self::GetField
                | Self::GetBlockedList
        );
        *method == Method::POST || (reads && *method == Method::GET)
    }
}

/// A request for one of the old addresses.
pub(crate) struct Call {
    /// The `/v2/` prefix wraps replies.
    v2: bool,
    route: Old,
    query: Vec<(String, String)>,
}

/// The account named as the original did: by username or user ID.
fn find(shared: &Shared, name: &str) -> Option<Account> {
    let accounts = shared.engine.accounts().ok()?;
    accounts
        .into_iter()
        .find(|a| a.username == name || a.user_id.to_string() == name)
}

impl Call {
    pub fn parse(path: &str, query: &str) -> Option<Self> {
        let (v2, name) = match path.strip_prefix("/v2/") {
            Some(name) => (true, name),
            None => (false, path.strip_prefix('/')?),
        };
        let route = NAMES.iter().find(|(known, _)| *known == name)?.1;
        let query = form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
        Some(Self { v2, route, query })
    }

    /// A parameter that is present and not empty. Names ignore case, as in the
    /// original.
    fn get(&self, name: &str) -> Option<&str> {
        let found = self
            .query
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name));
        found
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    }

    fn need(&self, name: &str, message: &'static str) -> Result<&str, Refusal> {
        self.get(name).ok_or_else(|| Refusal::invalid(message))
    }

    pub fn cookie_attempt(&self, shared: &Shared) -> Option<Option<AccountId>> {
        (self.route == Old::GetCookie).then(|| {
            let account = find(shared, self.get("Account")?)?;
            Some(account.id)
        })
    }

    pub fn asks_list_for_cookies(&self) -> bool {
        self.route == Old::GetAccountsJson && self.get("IncludeCookies") == Some("true")
    }

    /// The original's `Reply`: `plain` replaces the message outside `/v2/`.
    fn reply(&self, status: StatusCode, message: &str, plain: Option<&str>) -> Response<Body> {
        if self.v2 {
            let success = status.is_success();
            reply::json(status, &json!({ "Success": success, "Message": message }))
        } else {
            reply::text(status, plain.unwrap_or(message).to_owned())
        }
    }

    fn done(&self, message: &str) -> Answer {
        Ok(self.reply(StatusCode::OK, message, None))
    }

    fn failed(&self, message: &str, plain: Option<&str>) -> Answer {
        Ok(self.reply(StatusCode::BAD_REQUEST, message, plain))
    }

    pub fn refused(&self, refusal: &Refusal) -> Response<Body> {
        let plain = match refusal.code {
            "invalid_account" => Some("Invalid Account"),
            "invalid_place" => Some("Invalid PlaceId"),
            _ => None,
        };
        let response = self.reply(refusal.status, &refusal.message, plain);
        refusal.with_headers(response)
    }

    fn account(&self, shared: &Shared) -> Result<Account, Refusal> {
        let invalid = |message| {
            Refusal::new(
                StatusCode::BAD_REQUEST,
                "invalid_account",
                message,
                "Name an account by its username or user ID.",
            )
        };
        let name = self
            .get("Account")
            .ok_or_else(|| invalid("Empty Account"))?;
        find(shared, name).ok_or_else(|| invalid("Invalid Account"))
    }

    fn place(&self) -> Result<u64, Refusal> {
        let place = self.get("PlaceId").and_then(|text| text.parse().ok());
        place.filter(|place| *place != 0).ok_or_else(|| {
            Refusal::new(
                StatusCode::BAD_REQUEST,
                "invalid_place",
                "Invalid PlaceId provided",
                "Give the PlaceId as a number.",
            )
        })
    }

    pub async fn run(
        &self,
        shared: &Arc<Shared>,
        settings: &LocalApiSettings,
        request: Request<Incoming>,
    ) -> Answer {
        if !self.route.takes(request.method()) {
            return Err(Refusal::wrong_method());
        }
        if let Some(scope) = self.route.scope() {
            serve::require(settings, scope)?;
        }
        if self.get("Cookie").is_some() {
            return Err(Refusal::invalid(
                "A cookie goes in the body, never in the address.",
            ));
        }
        let body = serve::read_body(request.into_body(), shared).await?;
        let text = Zeroizing::new(
            String::from_utf8(body.to_vec())
                .map_err(|_| Refusal::invalid("The body is not text."))?,
        );
        match self.route {
            Old::Running => Ok(self.reply(StatusCode::OK, "Suigin is running", Some("true"))),
            Old::Favicon => Ok(reply::text(StatusCode::OK, String::new())),
            Old::GetAccounts => self.names(shared),
            Old::GetAccountsJson => self.list(shared),
            Old::ImportCookie => self.import(shared, &text).await,
            _ => {
                let account = self.account(shared)?;
                self.on_account(shared, account, &text).await
            }
        }
    }

    fn group(&self, shared: &Shared) -> Result<Vec<Account>, Refusal> {
        let mut accounts = shared.engine.accounts()?;
        if let Some(group) = self.get("Group") {
            accounts.retain(|a| a.group == group);
        }
        Ok(accounts)
    }

    fn names(&self, shared: &Shared) -> Answer {
        let names: Vec<_> = self
            .group(shared)?
            .into_iter()
            .map(|a| a.username)
            .collect();
        self.done(&names.join(","))
    }

    fn list(&self, shared: &Shared) -> Answer {
        let accounts = self.group(shared)?;
        let rows: Vec<_> = accounts
            .iter()
            .map(|a| {
                let last = a
                    .last_used
                    .map_or(0.0, |at| at.unix_timestamp_nanos() as f64 / 1e9);
                json!({
                    "Username": a.username,
                    "UserID": a.user_id,
                    "Alias": a.alias,
                    "Description": a.description,
                    "Group": a.group,
                    "CSRFToken": null,
                    "LastUsed": last,
                    "Cookie": null,
                    "Fields": a.fields,
                })
            })
            .collect();
        self.done(&serde_json::Value::from(rows).to_string())
    }

    async fn import(&self, shared: &Shared, cookie: &str) -> Answer {
        let cookie = cookie.trim();
        let added = !cookie.is_empty()
            && shared
                .engine
                .add_by_cookie(SecretString::new(cookie.to_owned()))
                .await
                .is_ok();
        if added {
            Ok(self.reply(StatusCode::OK, "Cookie successfully imported", Some("true")))
        } else {
            self.failed(
                "[ImportCookie] An error was encountered importing the cookie",
                Some("false"),
            )
        }
    }

    async fn on_account(&self, shared: &Arc<Shared>, account: Account, body: &str) -> Answer {
        let engine = &shared.engine;
        let id = account.id;
        let name = self.get("Account").unwrap_or_default();
        match self.route {
            Old::GetCookie => self.done(engine.reveal_cookie(id)?.expose()),
            Old::GetAlias => self.done(&account.alias),
            Old::GetDescription => self.done(&account.description),
            Old::LaunchAccount => {
                let place = self.place()?;
                let target = self.destination(place, body)?;
                engine.launch(vec![(id, target)])?;
                self.done(&format!("Launched {name} to {place}"))
            }
            Old::FollowUser => {
                let wanted = self.need("Username", "Invalid Username Parameter")?;
                let found = engine.api().find_user(wanted).await;
                let user = found.map_err(EngineError::from)?.id;
                engine.launch(vec![(id, JoinTarget::FollowUser { user })])?;
                self.done(&format!("Joining {wanted}'s game on {name}"))
            }
            Old::BlockUser | Old::UnblockUser => {
                let user = self.need("UserId", "A UserId is needed.")?;
                let user = user
                    .parse()
                    .map_err(|_| Refusal::invalid("The UserId is not a number."))?;
                let blocked = self.route == Old::BlockUser;
                engine.set_blocked(id, UserId(user), blocked).await?;
                self.done("{}")
            }
            Old::GetBlockedList => {
                let users = engine.blocked_users(id).await?;
                let users: Vec<_> = users
                    .iter()
                    .map(|u| json!({"userId": u.id, "name": u.name, "displayName": u.display_name}))
                    .collect();
                self.done(&json!({ "blockedUsers": users }).to_string())
            }
            Old::UnblockEveryone => {
                let users = engine.blocked_users(id).await?;
                let engine = Arc::clone(engine);
                tokio::spawn(async move {
                    for user in users {
                        if let Err(error) = engine.set_blocked(id, user.id, false).await {
                            tracing::warn!(account = %id, %error, "unblocking stopped early");
                            return;
                        }
                    }
                });
                self.done("Unblocking Everyone")
            }
            Old::SetServer => {
                let place = PlaceId(self.place()?);
                let job = self.need("JobId", "A JobId is needed.")?;
                let job = Uuid::parse_str(job)
                    .map_err(|_| Refusal::invalid("The JobId is not a server ID."))?;
                let probe = engine.probe_server(id, place, JobId(job)).await?;
                match probe {
                    JoinProbe::Reachable { .. } => self.done("Success"),
                    JoinProbe::Full => self.failed("Failed: the server is full", None),
                    JoinProbe::Gone => self.failed("Failed: the server is gone", None),
                    JoinProbe::NoAccess => self.failed("Failed: no access", None),
                    JoinProbe::Other { status } => {
                        self.failed(&format!("Failed: status {status}"), None)
                    }
                }
            }
            Old::SetRecommendedServer => {
                let place = PlaceId(self.place()?);
                let order = ServerOrder::FewestPlayersFirst;
                let page = engine.servers(Some(id), place, order, None).await?;
                let open = page.items.iter().filter(|s| s.playing < s.max_players);
                for server in open.take(RECOMMENDED_TRIES) {
                    let probe = engine.probe_server(id, place, server.job).await?;
                    if matches!(probe, JoinProbe::Reachable { .. }) {
                        return self.done("Success");
                    }
                }
                self.failed("Too many failed attempts", None)
            }
            Old::GetField => {
                let field = self.need("Field", "A Field is needed.")?;
                let value = account.fields.get(field).map_or("", String::as_str);
                self.done(value)
            }
            Old::SetField => {
                let field = self.need("Field", "A Field is needed.")?.to_owned();
                let value = self.need("Value", "A Value is needed.")?.to_owned();
                let message = format!("Set Field {field} to {value} for {}", account.username);
                engine
                    .edit_account(id, |a| {
                        a.fields.insert(field, value);
                    })
                    .await?;
                self.done(&message)
            }
            Old::RemoveField => {
                let field = self.need("Field", "A Field is needed.")?.to_owned();
                let message = format!("Removed Field {field} from {}", account.username);
                engine
                    .edit_account(id, |a| {
                        a.fields.remove(&field);
                    })
                    .await?;
                self.done(&message)
            }
            Old::SetAlias | Old::SetDescription | Old::AppendDescription => {
                self.set_text(shared, account, body).await
            }
            // Handled before an account is looked up.
            Old::Running
            | Old::Favicon
            | Old::GetAccounts
            | Old::GetAccountsJson
            | Old::ImportCookie => Err(Refusal::not_found()),
        }
    }

    async fn set_text(&self, shared: &Shared, account: Account, body: &str) -> Answer {
        if body.is_empty() {
            return Err(Refusal::invalid("The body is empty."));
        }
        let route = self.route;
        let (done, text) = match route {
            Old::SetAlias => {
                v1::check_alias(Some(body))?;
                ("Set Alias of", body.to_owned())
            }
            Old::SetDescription => {
                v1::check_description(Some(body))?;
                ("Set Description of", body.to_owned())
            }
            _ => {
                let joined = format!("{}{body}", account.description);
                v1::check_description(Some(&joined))?;
                ("Appended Description of", joined)
            }
        };
        let verb = if route == Old::AppendDescription {
            "with"
        } else {
            "to"
        };
        let message = format!("{done} {} {verb} {body}", account.username);
        shared
            .engine
            .edit_account(account.id, |a| {
                if route == Old::SetAlias {
                    a.alias = text;
                } else {
                    a.description = text;
                }
            })
            .await?;
        self.done(&message)
    }

    /// Where `LaunchAccount` goes. A private server link is a secret, so it
    /// comes in the body.
    fn destination(&self, place: u64, body: &str) -> Result<JoinTarget, Refusal> {
        let job = self.get("JobId");
        if self.get("FollowUser") == Some("true") {
            // As in the original, the PlaceId is then the user to follow.
            return Ok(JoinTarget::FollowUser {
                user: UserId(place),
            });
        }
        let private = self.get("JoinVIP") == Some("true");
        if job.is_some_and(|job| private || job.contains("privateServerLinkCode")) {
            return Err(Refusal::invalid(
                "Send a private server link in the body, with JoinVIP=true.",
            ));
        }
        let job = job
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| Refusal::invalid("The JobId is not a server ID."))?;
        let spec = LaunchSpec {
            place,
            job,
            private_server: private.then(|| body.to_owned()),
        };
        spec.target().map_err(Refusal::invalid)
    }
}
