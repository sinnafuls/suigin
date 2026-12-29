//! The same commands through the running app's local API.

use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use ram_core::{AccountId, SecretString, StatusCounts};
use ram_server::{AccountView, GroupView, LaunchSpec};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::net::TcpStream;

use crate::{Exit, Failure, Launched, Launches, Output};

const DEFAULT_PORT: u16 = 7963;
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REPLY: usize = 16 * 1024 * 1024;

const HOW_TO: &str = "Either close Suigin, or in Suigin open Settings, Local API: turn on the \
    local API, allow \"List accounts\" (and \"Start games\" to launch, \"Change account details\" to mark as done, with \"Start games\" too while a timed switch or automatic removal is on), make a token, and set it \
    in the SUIGIN_API_TOKEN environment variable. Set SUIGIN_API_PORT if the port is not 7963.";

pub(crate) struct Api {
    port: u16,
    token: SecretString,
}

fn no_answer() -> Failure {
    Failure::new(
        Exit::Refused,
        "api_unreachable",
        "Suigin has the account file open and its local API does not answer.",
        HOW_TO,
    )
}

fn bad_reply() -> Failure {
    Failure::new(
        Exit::Failed,
        "bad_reply",
        "The answer on the API port is not from Suigin's local API.",
        "Check SUIGIN_API_PORT.",
    )
}

impl Api {
    pub fn new(token: Option<SecretString>, port: Option<&str>) -> Result<Self, Failure> {
        let token = token.filter(|t| !t.expose().is_empty()).ok_or_else(|| {
            Failure::new(
                Exit::Refused,
                "no_api_token",
                "Suigin is running and has the account file open.",
                HOW_TO,
            )
        })?;
        let port = match port.filter(|p| !p.is_empty()) {
            None => DEFAULT_PORT,
            Some(text) => text.parse().map_err(|_| {
                Failure::new(
                    Exit::Usage,
                    "bad_port",
                    "SUIGIN_API_PORT is not a port number.",
                    "Set it to the port shown in Suigin's Local API settings.",
                )
            })?,
        };
        Ok(Self { port, token })
    }

    /// Whether `text` repeats the token.
    pub(crate) fn holds_token(&self, text: &str) -> bool {
        text.contains(self.token.expose().as_str())
    }

    /// POST with a body, GET without.
    pub(crate) async fn call(&self, path: &str, body: Option<Value>) -> Result<Value, Failure> {
        let method = if body.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        self.request(method, path, body).await
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Failure> {
        tokio::time::timeout(TIMEOUT, self.send(method, path, body))
            .await
            .map_err(|_| no_answer())?
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Failure> {
        let stream = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .map_err(|_| no_answer())?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| no_answer())?;
        tokio::spawn(connection);
        let mut bearer = HeaderValue::from_str(&format!("Bearer {}", self.token.expose()))
            .map_err(|_| {
                Failure::new(
                    Exit::Refused,
                    "unauthorized",
                    "SUIGIN_API_TOKEN holds characters no token has.",
                    HOW_TO,
                )
            })?;
        bearer.set_sensitive(true);
        let body = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, format!("127.0.0.1:{}", self.port))
            .header(header::AUTHORIZATION, bearer)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(body))
            .map_err(|_| bad_reply())?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| no_answer())?;
        let status = response.status();
        let body = Limited::new(response.into_body(), MAX_REPLY)
            .collect()
            .await
            .map_err(|_| bad_reply())?
            .to_bytes();
        let value: Value = serde_json::from_slice(&body).map_err(|_| bad_reply())?;
        if status.is_success() {
            Ok(value)
        } else {
            Err(refusal(status, &value))
        }
    }

    async fn list<T: DeserializeOwned>(&self, path: &str, key: &str) -> Result<Vec<T>, Failure> {
        let mut value = self.call(path, None).await?;
        serde_json::from_value(value[key].take()).map_err(|_| bad_reply())
    }

    pub async fn accounts(&self) -> Result<Vec<AccountView>, Failure> {
        self.list("/v1/accounts", "accounts").await
    }

    pub async fn status(&self) -> Result<StatusCounts, Failure> {
        let value = self.call("/v1/status", None).await?;
        serde_json::from_value(value).map_err(|_| bad_reply())
    }

    pub async fn groups(&self) -> Result<Vec<GroupView>, Failure> {
        self.list("/v1/groups", "groups").await
    }

    pub async fn set_done(&self, account: AccountId, done: bool) -> Result<(), Failure> {
        let path = format!("/v1/accounts/{account}/done");
        let body = json!({ "done": done });
        self.call(&path, Some(body)).await?;
        Ok(())
    }

    pub async fn launch(
        &self,
        account: AccountId,
        spec: Option<&LaunchSpec>,
        follow: Option<&str>,
        output: &mut Output<'_>,
    ) -> Result<(), Failure> {
        let (path, body) = match follow {
            Some(user) => {
                let body = match user.parse::<u64>() {
                    Ok(id) => json!({ "account": account, "user_id": id }),
                    Err(_) => json!({ "account": account, "username": user }),
                };
                ("/v1/follow", body)
            }
            None => {
                let spec = spec.cloned().unwrap_or_default();
                let body = json!({
                    "account": account,
                    "place": spec.place,
                    "job": spec.job,
                    "private_server": spec.private_server,
                });
                ("/v1/launch", body)
            }
        };
        let reply = self.call(path, Some(body)).await?;
        let report = Launches {
            group: None,
            queued: None,
            launches: vec![queued(account)],
        };
        output.show(&report, || {
            if reply["queued"] == 0 {
                "Suigin is already starting that account.".to_owned()
            } else {
                "Handed to Suigin, which is starting the account.".to_owned()
            }
        });
        Ok(())
    }

    pub async fn launch_group(
        &self,
        group: &GroupView,
        output: &mut Output<'_>,
    ) -> Result<(), Failure> {
        let body = json!({ "group": group.name });
        let reply = self.call("/v1/groups/launch", Some(body)).await?;
        let count = reply["queued"].as_u64().ok_or_else(bad_reply)?;
        let all = count == group.accounts.len() as u64;
        let members = group.accounts.iter().filter(|_| all);
        // 0 is not a failure: all of the group may be running already.
        let report = Launches {
            group: Some(group.name.clone()),
            queued: Some(count),
            launches: members.map(|&id| queued(id)).collect(),
        };
        output.show(&report, || {
            format!("Handed to Suigin, which is starting {count} account(s).")
        });
        Ok(())
    }
}

fn queued(account: AccountId) -> Launched {
    Launched {
        account,
        status: "queued",
        message: None,
        next_step: None,
    }
}

/// The API's own error, with the exit code that fits its status.
fn refusal(status: StatusCode, value: &Value) -> Failure {
    let error = &value["error"];
    let (Some(code), Some(message), Some(next_step)) = (
        error["code"].as_str(),
        error["message"].as_str(),
        error["next_step"].as_str(),
    ) else {
        return bad_reply();
    };
    let exit = match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Exit::Refused,
        StatusCode::NOT_FOUND => Exit::NotFound,
        _ if matches!(code, "unsupported" | "needs_multi_instance") => Exit::Refused,
        _ => Exit::Failed,
    };
    Failure::new(exit, code, message, next_step)
}
