//! The completion webhook, condition endpoint, captcha solver and status
//! and error reports. The user types any `https` address, so it must not
//! be possible to aim it at this PC or its network: the name is resolved here,
//! every address is checked, and the connection goes to the checked ones only.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use ram_core::SecretString;
use ram_engine::Delivery;
use reqwest::Url;
use reqwest::header::CONTENT_TYPE;
use reqwest::redirect::Policy;

const TIME_LIMIT: Duration = Duration::from_secs(10);
/// A captcha solver may take this long to answer.
const SOLVE_LIMIT: Duration = Duration::from_secs(120);
/// The longest reply of the condition endpoint that is read.
const MOST_REPLY: usize = 4096;

#[derive(Default)]
pub(crate) struct Completion {
    /// What a name resolves to, instead of asking Windows.
    #[cfg(test)]
    pub answers: Option<Vec<IpAddr>>,
    /// Posts go here instead, after every check has passed.
    #[cfg(test)]
    pub test_origin: Option<Url>,
    /// Replaces the time limit of a request.
    #[cfg(test)]
    pub limit: Option<Duration>,
}

/// Whether an address is on the internet, so neither loopback, private,
/// link-local nor otherwise special.
pub(crate) fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => public_v4(v4),
            None => public_v6(v6),
        },
    }
}

fn public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    let special = address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_documentation()
        || a == 0
        // Carrier-grade NAT, protocol assignments, benchmarking.
        || a == 100 && (64..128).contains(&b)
        || a == 192 && b == 0 && c == 0
        || a == 198 && (b == 18 || b == 19)
        // Multicast, reserved and broadcast.
        || a >= 224;
    !special
}

/// Only global unicast, without the ranges that carry an IPv4 address inside.
fn public_v6(address: Ipv6Addr) -> bool {
    let [first, second, ..] = address.segments();
    let global = first & 0xe000 == 0x2000;
    let tunnelled = first == 0x2002 || first == 0x2001 && second == 0;
    let documentation = first == 0x2001 && second == 0x0db8;
    global && !tunnelled && !documentation
}

impl Completion {
    async fn resolve(&self, host: &str, port: u16) -> Vec<IpAddr> {
        #[cfg(test)]
        if let Some(answers) = &self.answers {
            return answers.clone();
        }
        let found = tokio::time::timeout(TIME_LIMIT, tokio::net::lookup_host((host, port))).await;
        match found {
            Ok(Ok(all)) => all.map(|a| a.ip()).collect(),
            _ => Vec::new(),
        }
    }

    /// The address to post to and where its name may lead, or `None` when it
    /// is refused.
    async fn checked(&self, address: &str) -> Option<(Url, String, Vec<SocketAddr>)> {
        let url = Url::parse(address).ok()?;
        if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let host = url.host_str()?.to_owned();
        let port = url.port_or_known_default()?;
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let found = match bare.parse::<IpAddr>() {
            Ok(address) => vec![address],
            Err(_) => self.resolve(bare, port).await,
        };
        if found.is_empty() || !found.iter().all(|&a| public(a)) {
            return None;
        }
        let pinned = found
            .into_iter()
            .map(|a| SocketAddr::new(a, port))
            .collect();
        Some((url, host, pinned))
    }

    /// A client that reaches the checked addresses only, and where to post.
    async fn client(
        &self,
        address: &SecretString,
        limit: Duration,
    ) -> Option<(reqwest::Client, Url)> {
        let (url, host, pinned) = self.checked(address.expose()).await?;
        #[cfg(test)]
        let url = match &self.test_origin {
            Some(origin) => match origin.join(url.path()) {
                Ok(url) => url,
                Err(_) => return None,
            },
            None => url,
        };
        #[cfg(test)]
        let limit = self.limit.unwrap_or(limit);
        // No proxy: it would resolve the name itself, past the check. A
        // redirect could lead anywhere.
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .user_agent(concat!("suigin/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(TIME_LIMIT)
            .timeout(limit)
            .resolve_to_addrs(&host, &pinned)
            .build()
            .ok()?;
        Some((http, url))
    }

    /// The condition endpoint's `{"met": true}` or `false`. `None` for anything
    /// else, a long reply included.
    pub async fn condition(&self, address: &SecretString, body: &str) -> Option<bool> {
        let (http, url) = self.client(address, TIME_LIMIT).await?;
        let request = http
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_owned());
        let reply = request.send().await.ok()?;
        if !reply.status().is_success() {
            return None;
        }
        let answer = short_body(reply).await?;
        serde_json::from_slice::<serde_json::Value>(&answer).ok()?["met"].as_bool()
    }

    /// Posts a body holding a cookie to the captcha solver, once more after a
    /// server error, and returns a short successful reply. Nothing is logged.
    pub async fn solve(
        &self,
        address: &SecretString,
        token: Option<&SecretString>,
        body: &SecretString,
    ) -> Option<String> {
        let (http, url) = self.client(address, SOLVE_LIMIT).await?;
        for _ in 0..2 {
            let mut request = http
                .post(url.clone())
                .header(CONTENT_TYPE, "application/json")
                .body(body.expose().clone());
            if let Some(token) = token {
                request = request.bearer_auth(token.expose());
            }
            let reply = request.send().await.ok()?;
            if reply.status().is_success() {
                return String::from_utf8(short_body(reply).await?).ok();
            }
            if !reply.status().is_server_error() {
                break;
            }
        }
        None
    }

    /// Posts an error report once. The caller retries. Nothing is logged: it
    /// would be in the next report.
    pub async fn report(
        &self,
        address: &SecretString,
        token: Option<&SecretString>,
        body: &str,
    ) -> Delivery {
        let Some((http, url)) = self.client(address, TIME_LIMIT).await else {
            return Delivery::Refused;
        };
        let mut request = http
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_owned());
        if let Some(token) = token {
            request = request.bearer_auth(token.expose());
        }
        match request.send().await {
            Ok(reply) if reply.status().is_success() => Delivery::Sent,
            Ok(reply) if reply.status().is_server_error() || reply.status().as_u16() == 429 => {
                Delivery::Retry
            }
            Ok(_) => Delivery::Refused,
            Err(_) => Delivery::Retry,
        }
    }

    /// Posts `body`, once more after a server error. Nothing is logged: errors
    /// quote the address.
    pub async fn send(&self, address: &SecretString, body: &str) -> bool {
        let Some((http, url)) = self.client(address, TIME_LIMIT).await else {
            return false;
        };
        for _ in 0..2 {
            let request = http
                .post(url.clone())
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_owned());
            match request.send().await {
                Ok(reply) if reply.status().is_success() => return true,
                Ok(reply) if reply.status().is_server_error() => {}
                _ => return false,
            }
        }
        false
    }
}

/// The body, or `None` when it is longer than [`MOST_REPLY`].
async fn short_body(mut reply: reqwest::Response) -> Option<Vec<u8>> {
    let mut answer = Vec::new();
    while let Some(part) = reply.chunk().await.ok()? {
        if answer.len() + part.len() > MOST_REPLY {
            return None;
        }
        answer.extend_from_slice(&part);
    }
    Some(answer)
}

#[cfg(test)]
#[path = "completion_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "condition_tests.rs"]
mod condition_tests;
