//! The one path every request takes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ram_core::account::{AccountId, Credential};
use ram_core::challenge::{Challenge, ChallengePass};
use ram_core::error::{ApiError, NetworkFailure};
use ram_core::proxy::MAX_PROXIES;
use ram_core::secret::{RedactedBody, SecretString};
use ram_core::traits::CookieSink;
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode, Url};
use serde::de::DeserializeOwned;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;

use crate::endpoints::{Endpoints, Host, Route};

const TIMEOUT: Duration = Duration::from_secs(30);
/// Where thumbnail addresses point (assumed).
const PICTURE_HOSTS: &str = ".rbxcdn.com";
const LARGEST_PICTURE: usize = 2 * 1024 * 1024;
/// Far above any real reply.
const LARGEST_REPLY: usize = 16 * 1024 * 1024;
const COOKIE_PREFIX: &str = ".ROBLOSECURITY=";
const CSRF_HEADER: &str = "x-csrf-token";
const CHALLENGE_ID: &str = "rblx-challenge-id";
const CHALLENGE_TYPE: &str = "rblx-challenge-type";
const CHALLENGE_METADATA: &str = "rblx-challenge-metadata";

/// The Roblox web client. See [`ram_core::traits::RobloxApi`].
pub struct RobloxClient {
    http: reqwest::Client,
    endpoints: Endpoints,
    sink: Arc<dyn CookieSink>,
    csrf: Mutex<HashMap<(Option<AccountId>, Host), SecretString>>,
    /// Seconds Roblox's clock is ahead of this PC's, from the last reply.
    ahead: AtomicI64,
    timeout: Duration,
    /// A client for each proxy address used so far.
    proxied: Mutex<Vec<(SecretString, reqwest::Client)>>,
}

/// Who a request is made as. A rotated cookie replaces `cookie`, so that later
/// steps of the same operation use it.
pub(crate) struct Actor {
    account: Option<AccountId>,
    pub cookie: Option<SecretString>,
    /// Cookies this one replaced: they were sent, so errors must not show them.
    replaced: Vec<SecretString>,
    pub rotated: bool,
    /// Asks through this client, which has a proxy, instead of the usual one.
    pub via: Option<reqwest::Client>,
}

impl Actor {
    pub(crate) fn anonymous() -> Self {
        Self {
            account: None,
            cookie: None,
            replaced: Vec::new(),
            rotated: false,
            via: None,
        }
    }

    /// A cookie we do not yet know the account of.
    pub(crate) fn unknown(cookie: SecretString) -> Self {
        Self {
            cookie: Some(cookie),
            ..Self::anonymous()
        }
    }

    pub(crate) fn of(who: &Credential) -> Self {
        Self {
            account: Some(who.account),
            ..Self::unknown(who.cookie.clone())
        }
    }

    pub(crate) fn maybe(who: Option<&Credential>) -> Self {
        who.map_or_else(Self::anonymous, Self::of)
    }
}

pub(crate) enum Body<'a> {
    Empty,
    Json(Value),
    Form(Vec<(&'static str, &'a str)>),
}

pub(crate) struct Call<'a> {
    route: Route,
    ids: Vec<(&'static str, u64)>,
    query: Vec<(&'static str, String)>,
    body: Body<'a>,
    referer: Option<&'static str>,
    origin: Option<&'static str>,
    agent: Option<&'static str>,
    pass: Option<&'a ChallengePass>,
    /// Values in this request that must never appear in an error.
    secrets: Vec<&'a str>,
}

impl<'a> Call<'a> {
    pub(crate) fn new(route: Route) -> Self {
        Self {
            route,
            ids: Vec::new(),
            query: Vec::new(),
            body: Body::Empty,
            referer: None,
            origin: None,
            agent: None,
            pass: None,
            secrets: Vec::new(),
        }
    }

    pub(crate) fn id(mut self, name: &'static str, value: u64) -> Self {
        self.ids.push((name, value));
        self
    }

    pub(crate) fn query(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.query.push((name, value.into()));
        self
    }

    pub(crate) fn json(mut self, body: Value) -> Self {
        self.body = Body::Json(body);
        self
    }

    pub(crate) fn form(mut self, fields: Vec<(&'static str, &'a str)>) -> Self {
        self.body = Body::Form(fields);
        self
    }

    pub(crate) fn referer(mut self, referer: &'static str) -> Self {
        self.referer = Some(referer);
        self
    }

    pub(crate) fn origin(mut self, origin: &'static str) -> Self {
        self.origin = Some(origin);
        self
    }

    pub(crate) fn agent(mut self, agent: &'static str) -> Self {
        self.agent = Some(agent);
        self
    }

    /// Sends a completed challenge along.
    pub(crate) fn pass(mut self, pass: Option<&'a ChallengePass>) -> Self {
        self.pass = pass;
        if let Some(pass) = pass {
            self.secrets.push(pass.id.expose());
            self.secrets.push(pass.metadata.expose());
        }
        self
    }

    pub(crate) fn secret(mut self, value: &'a str) -> Self {
        self.secrets.push(value);
        self
    }
}

/// Any response, whatever its status.
pub(crate) struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
    pub url: Url,
}

impl Reply {
    pub(crate) fn json<T: DeserializeOwned>(&self, what: &'static str) -> Result<T, ApiError> {
        serde_json::from_str(&self.body).map_err(|_| ApiError::Malformed { what })
    }

    /// The error texts, in any of the shapes Roblox uses: a bare string,
    /// `message`, or `errors[].message`.
    pub(crate) fn messages(&self) -> Vec<String> {
        let Ok(json) = serde_json::from_str::<Value>(&self.body) else {
            return vec![self.body.trim().to_owned()];
        };
        let mut out = Vec::new();
        let errors = json.get("errors").and_then(Value::as_array);
        for item in std::iter::once(&json).chain(errors.into_iter().flatten()) {
            let text = item.as_str().or_else(|| item.get("message")?.as_str());
            out.extend(text.map(str::to_owned));
        }
        out
    }

    pub(crate) fn is_challenge(&self) -> bool {
        self.headers.contains_key(CHALLENGE_ID) || self.headers.contains_key(CHALLENGE_TYPE)
    }

    /// The challenge of this reply. A type that could carry anything but a
    /// plain name is dropped.
    pub(crate) fn challenge(&self) -> Option<Challenge> {
        let text = |name| self.headers.get(name).and_then(|v| v.to_str().ok());
        self.is_challenge().then(|| Challenge {
            id: text(CHALLENGE_ID).unwrap_or_default().into(),
            kind: safe_kind(text(CHALLENGE_TYPE).unwrap_or_default()),
            metadata: text(CHALLENGE_METADATA).unwrap_or_default().into(),
        })
    }
}

/// How long a proxy gets to connect.
const PROXY_CONNECT: Duration = Duration::from_secs(10);

/// No cookie jar, no automatic redirects and no automatic retries: each of
/// those could send a cookie or repeat a write behind our back.
fn builder(timeout: Duration) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(concat!("suigin/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .referer(false)
        .timeout(timeout)
}

impl RobloxClient {
    /// The client that goes through `proxy`, made once. The error of a failed
    /// one is dropped: it could quote the address.
    pub(crate) fn through(&self, proxy: &SecretString) -> Option<reqwest::Client> {
        let mut made = self.proxied.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, client)) = made.iter().find(|(url, _)| url.expose() == proxy.expose()) {
            return Some(client.clone());
        }
        let through = reqwest::Proxy::all(proxy.expose().as_str()).ok()?;
        let client = builder(self.timeout)
            .proxy(through)
            .connect_timeout(PROXY_CONNECT.min(self.timeout))
            .build()
            .ok()?;
        // Old entries are of lists that were replaced.
        if made.len() >= MAX_PROXIES {
            made.clear();
        }
        made.push((proxy.clone(), client.clone()));
        Some(client)
    }

    pub fn new(endpoints: Endpoints, sink: Arc<dyn CookieSink>) -> Result<Self, ApiError> {
        Self::with_timeout(endpoints, sink, TIMEOUT)
    }

    pub(crate) fn with_timeout(
        endpoints: Endpoints,
        sink: Arc<dyn CookieSink>,
        timeout: Duration,
    ) -> Result<Self, ApiError> {
        if let Some(url) = endpoints.test_server()
            && Url::parse(url).is_err()
        {
            return Err(ApiError::InvalidInput("The server address is not a URL."));
        }
        let mut builder = builder(timeout);
        if endpoints.test_server().is_some() {
            builder = builder.no_proxy();
        }
        Ok(Self {
            http: builder
                .build()
                .map_err(|_| ApiError::Network(NetworkFailure::Connect))?,
            endpoints,
            sink,
            csrf: Mutex::default(),
            ahead: AtomicI64::new(0),
            timeout,
            proxied: Mutex::default(),
        })
    }

    /// The WebShare proxy config address. With a test server configured it is
    /// that server, so tests never touch WebShare.
    pub(crate) fn webshare_config_url(&self) -> Option<Url> {
        let base = self
            .endpoints
            .test_server()
            .unwrap_or("https://proxy.webshare.io");
        let mut url = Url::parse(base).ok()?;
        url.set_path("/api/v2/proxy/config/");
        Some(url)
    }

    pub(crate) fn raw_http(&self) -> &reqwest::Client {
        &self.http
    }

    /// How far Roblox's clock is ahead of this PC's, for comparing with times
    /// Roblox states. Zero until a reply says.
    pub(crate) fn server_ahead(&self) -> time::Duration {
        time::Duration::seconds(self.ahead.load(Ordering::Relaxed))
    }

    /// Reads the `Date` of a reply. No request is made for it.
    fn note_server_time(&self, headers: &HeaderMap) {
        let stated = headers
            .get(header::DATE)
            .and_then(|v| v.to_str().ok())
            .and_then(|text| OffsetDateTime::parse(text, &Rfc2822).ok());
        if let Some(stated) = stated {
            let ahead = (stated - OffsetDateTime::now_utc()).whole_seconds();
            self.ahead.store(ahead, Ordering::Relaxed);
        }
    }

    /// Whether a cookie may be sent to this URL.
    pub(crate) fn trusts(&self, url: &Url) -> bool {
        match self.endpoints.test_server() {
            Some(server) => Url::parse(server).is_ok_and(|s| s.origin() == url.origin()),
            None => {
                url.scheme() == "https"
                    && url
                        .host_str()
                        .is_some_and(|h| h == "roblox.com" || h.ends_with(".roblox.com"))
            }
        }
    }

    /// Sends a call and returns the reply, whatever its status.
    pub(crate) async fn send(&self, actor: &mut Actor, call: &Call<'_>) -> Result<Reply, ApiError> {
        let mut url = call
            .route
            .url(&self.endpoints, &call.ids)
            .ok_or(ApiError::InvalidInput("The server address is not a URL."))?;
        if !call.query.is_empty() {
            url.query_pairs_mut().extend_pairs(&call.query);
        }
        self.send_to(actor, call, url).await
    }

    /// Like [`Self::send`], with the URL given: used to follow a redirect.
    pub(crate) async fn send_to(
        &self,
        actor: &mut Actor,
        call: &Call<'_>,
        url: Url,
    ) -> Result<Reply, ApiError> {
        let key = (actor.account, call.route.host);
        let writes = call.route.method != Method::GET;
        let mut csrf_retried = false;
        let mut connection_retried = false;
        loop {
            let token = writes.then(|| self.cached_token(key)).flatten();
            let reply = match self
                .exchange(actor, call, url.clone(), token.as_ref())
                .await
            {
                Ok(reply) => reply,
                Err(failure) => {
                    // Only a GET is safe to repeat: a write may have arrived.
                    let repeatable = matches!(
                        failure,
                        ApiError::Network(kind) if kind != NetworkFailure::Timeout
                    );
                    if !writes && !connection_retried && repeatable {
                        connection_retried = true;
                        continue;
                    }
                    return Err(failure);
                }
            };
            if writes
                && !csrf_retried
                && reply.status == StatusCode::FORBIDDEN
                && !reply.is_challenge()
            {
                let fresh = reply
                    .headers
                    .get(CSRF_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .filter(|v| token.as_ref().is_none_or(|old| old.expose() != v));
                if let Some(fresh) = fresh {
                    self.csrf
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(key, fresh.into());
                    csrf_retried = true;
                    continue;
                }
            }
            return Ok(reply);
        }
    }

    fn cached_token(&self, key: (Option<AccountId>, Host)) -> Option<SecretString> {
        self.csrf
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned()
    }

    async fn exchange(
        &self,
        actor: &mut Actor,
        call: &Call<'_>,
        url: Url,
        token: Option<&SecretString>,
    ) -> Result<Reply, ApiError> {
        let method = call.route.method.clone();
        let path = call.route.path;
        let http = actor.via.as_ref().unwrap_or(&self.http);
        let mut request = http.request(method.clone(), url.clone());
        if let Some(cookie) = actor.cookie.as_ref().filter(|_| self.trusts(&url))
            && let Some(value) = sensitive(&format!("{COOKIE_PREFIX}{}", cookie.expose()))
        {
            request = request.header(header::COOKIE, value);
        }
        if let Some(value) = token.and_then(|t| sensitive(t.expose())) {
            request = request.header(CSRF_HEADER, value);
        }
        if let Some(referer) = call.referer {
            request = request.header(header::REFERER, referer);
        }
        if let Some(origin) = call.origin {
            request = request.header(header::ORIGIN, origin);
        }
        if let Some(agent) = call.agent {
            request = request.header(header::USER_AGENT, agent);
        }
        if let Some(pass) = call.pass {
            let metadata = pass.metadata.expose();
            for (name, value) in [
                (CHALLENGE_ID, pass.id.expose().as_str()),
                (CHALLENGE_TYPE, pass.kind.as_str()),
                (CHALLENGE_METADATA, metadata.as_str()),
            ] {
                if let Some(value) = sensitive(value) {
                    request = request.header(name, value);
                }
            }
        }
        request = match &call.body {
            Body::Empty => request,
            Body::Json(json) => request
                .header(header::CONTENT_TYPE, "application/json")
                .body(json.to_string()),
            Body::Form(fields) => request.form(fields),
        };

        let failed = |error: reqwest::Error| {
            // The error itself can hold the full URL, so only its kind is kept.
            let failure = if error.is_timeout() {
                NetworkFailure::Timeout
            } else if error.is_connect() {
                NetworkFailure::Connect
            } else {
                NetworkFailure::Interrupted
            };
            tracing::warn!(%method, path, %failure, "request failed");
            ApiError::Network(failure)
        };
        let mut response = request.send().await.map_err(failed)?;
        let status = response.status();
        let headers = response.headers().clone();
        tracing::debug!(%method, path, status = status.as_u16(), "roblox");
        // The proxy refused, not Roblox.
        if actor.via.is_some() && status == StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            tracing::warn!(%method, path, "the proxy refused the request");
            return Err(ApiError::Network(NetworkFailure::Connect));
        }
        // Before reading the body: the old cookie may already be dead.
        self.rotate(actor, &headers);
        self.note_server_time(&headers);
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > LARGEST_REPLY {
                return Err(ApiError::Malformed { what: "reply" });
            }
            body.extend_from_slice(&chunk);
        }
        let body = String::from_utf8_lossy(&body).into_owned();
        Ok(Reply {
            status,
            headers,
            body,
            url,
        })
    }

    fn rotate(&self, actor: &mut Actor, headers: &HeaderMap) {
        let fresh = headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok()?.strip_prefix(COOKIE_PREFIX))
            .filter_map(|v| v.split(';').next())
            .rfind(|v| !v.is_empty());
        let Some(fresh) = fresh else { return };
        if actor.cookie.as_ref().is_some_and(|c| c.expose() == fresh) {
            return;
        }
        let fresh = SecretString::from(fresh);
        if let (Some(account), Some(sent)) = (actor.account, &actor.cookie) {
            self.sink.cookie_rotated(account, sent, fresh.clone());
        }
        actor.replaced.extend(actor.cookie.replace(fresh));
        actor.rotated = true;
    }

    /// Fetches a picture. No cookie is involved, and only Roblox's picture
    /// servers are asked: the address came out of a reply.
    pub(crate) async fn download(&self, url: &str) -> Result<Vec<u8>, ApiError> {
        let refused = ApiError::InvalidInput("That is not the address of a Roblox picture.");
        let url = Url::parse(url).map_err(|_| refused.clone())?;
        let allowed = match self.endpoints.test_server() {
            Some(_) => self.trusts(&url),
            None => {
                url.scheme() == "https"
                    && url.host_str().is_some_and(|h| h.ends_with(PICTURE_HOSTS))
            }
        };
        if !allowed {
            return Err(refused);
        }
        let failed = |error: reqwest::Error| {
            ApiError::Network(if error.is_timeout() {
                NetworkFailure::Timeout
            } else if error.is_connect() {
                NetworkFailure::Connect
            } else {
                NetworkFailure::Interrupted
            })
        };
        let mut response = self.http.get(url).send().await.map_err(failed)?;
        match response.status().as_u16() {
            200 => {}
            404 => return Err(ApiError::NotFound),
            429 => {
                return Err(ApiError::RateLimited {
                    retry_after: seconds(response.headers(), "retry-after"),
                });
            }
            status => {
                return Err(ApiError::Unexpected {
                    status,
                    body: RedactedBody::new("", &[]),
                });
            }
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if bytes.len() + chunk.len() > LARGEST_PICTURE {
                return Err(ApiError::Malformed { what: "picture" });
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }

    /// The error a non-success reply stands for.
    pub(crate) fn failure(&self, reply: &Reply, actor: &Actor, call: &Call<'_>) -> ApiError {
        if let Some(challenge) = reply.challenge() {
            // Only the launch path answers one, and only if the user asked.
            return challenged(&challenge);
        }
        match reply.status.as_u16() {
            // Without a cookie it says nothing about any account.
            401 if actor.cookie.is_some() => ApiError::SessionExpired,
            403 if reply
                .messages()
                .iter()
                .any(|m| m.to_ascii_lowercase().contains("moderat")) =>
            {
                ApiError::Moderated
            }
            429 => ApiError::RateLimited {
                retry_after: seconds(&reply.headers, "retry-after")
                    .or_else(|| seconds(&reply.headers, "x-ratelimit-reset")),
            },
            status => {
                let token = self.cached_token((actor.account, call.route.host));
                let mut secrets = call.secrets.clone();
                let cookies = actor.cookie.iter().chain(&actor.replaced);
                secrets.extend(cookies.map(|c| c.expose().as_str()));
                secrets.extend(token.as_ref().map(|t| t.expose().as_str()));
                ApiError::Unexpected {
                    status,
                    body: RedactedBody::new(&reply.body, &secrets),
                }
            }
        }
    }

    /// Sends a call that must succeed.
    pub(crate) async fn ok(&self, actor: &mut Actor, call: Call<'_>) -> Result<Reply, ApiError> {
        let reply = self.send(actor, &call).await?;
        if reply.status.is_success() {
            Ok(reply)
        } else {
            Err(self.failure(&reply, actor, &call))
        }
    }

    /// Sends a call that must succeed with JSON of this shape.
    pub(crate) async fn fetch<T: DeserializeOwned>(
        &self,
        actor: &mut Actor,
        call: Call<'_>,
        what: &'static str,
    ) -> Result<T, ApiError> {
        self.ok(actor, call).await?.json(what)
    }
}

pub(crate) fn safe_kind(kind: &str) -> String {
    let plain = kind.len() <= 40 && kind.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if plain { kind } else { "" }.to_owned()
}

pub(crate) fn challenged(challenge: &Challenge) -> ApiError {
    ApiError::ChallengeRequired {
        kind: Some(challenge.kind.clone()).filter(|kind| !kind.is_empty()),
    }
}

/// Metadata from a reply body, in the form the header carries it.
pub(crate) fn header_form(json: &str) -> SecretString {
    SecretString::new(STANDARD.encode(json))
}

fn sensitive(value: &str) -> Option<HeaderValue> {
    let mut value = HeaderValue::from_str(value).ok()?;
    value.set_sensitive(true);
    Some(value)
}

fn seconds(headers: &HeaderMap, name: &str) -> Option<Duration> {
    let value = headers.get(name)?.to_str().ok()?;
    let first = value.split(',').next()?.trim();
    first.parse().ok().map(Duration::from_secs)
}
