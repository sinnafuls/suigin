//! Requests with a size limit, a time limit and a fixed set of hosts.

use std::time::Duration;

use ram_core::error::NetworkFailure;
use reqwest::header::{ACCEPT, HeaderMap, RETRY_AFTER};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode, Url};

use crate::UpdateError;

/// The hosts GitHub serves releases and their files from.
const HOSTS: [&str; 5] = [
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];
const MAX_REDIRECTS: usize = 5;
/// Fixed: it names the program, not the version or the user.
const USER_AGENT: &str = "suigin-updater";

#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    /// For the release list.
    pub reply: Duration,
    /// For one whole file.
    pub file: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            reply: Duration::from_secs(30),
            file: Duration::from_secs(10 * 60),
        }
    }
}

pub(crate) struct Http {
    client: Client,
    limits: Limits,
}

/// `test_origin` is the mock server's address. It is `None` in the app.
fn allowed(url: &Url, test_origin: Option<&Url>) -> bool {
    let github = url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|host| HOSTS.contains(&host));
    github || test_origin.is_some_and(|test| test.origin() == url.origin())
}

impl Http {
    pub(crate) fn new(limits: Limits, test_origin: Option<Url>) -> Result<Self, UpdateError> {
        let redirects = Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS
                || !allowed(attempt.url(), test_origin.as_ref())
            {
                attempt.error("redirect refused")
            } else {
                attempt.follow()
            }
        });
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .redirect(redirects)
            .referer(false)
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(failure)?;
        Ok(Self { client, limits })
    }

    pub(crate) async fn reply(&self, url: Url, limit: u64) -> Result<Vec<u8>, UpdateError> {
        let request = self
            .client
            .get(url)
            .header(ACCEPT, "application/vnd.github+json")
            .timeout(self.limits.reply);
        read(request.send().await.map_err(failure)?, limit).await
    }

    pub(crate) async fn file(&self, url: Url, limit: u64) -> Result<Vec<u8>, UpdateError> {
        let request = self.client.get(url).timeout(self.limits.file);
        read(request.send().await.map_err(failure)?, limit).await
    }
}

async fn read(mut response: Response, limit: u64) -> Result<Vec<u8>, UpdateError> {
    let status = response.status();
    if status != StatusCode::OK {
        return Err(refusal(status, response.headers()));
    }
    if response.content_length().is_some_and(|size| size > limit) {
        return Err(UpdateError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failure)? {
        if body.len() as u64 + chunk.len() as u64 > limit {
            return Err(UpdateError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn refusal(status: StatusCode, headers: &HeaderMap) -> UpdateError {
    let number = |name: &str| headers.get(name)?.to_str().ok()?.parse::<u64>().ok();
    // GitHub reports its hourly limit as 403.
    let limited = status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN && number("x-ratelimit-remaining") == Some(0));
    if limited {
        UpdateError::RateLimited {
            retry_after: number(RETRY_AFTER.as_str()).map(Duration::from_secs),
        }
    } else if status == StatusCode::NOT_FOUND {
        UpdateError::NotFound
    } else {
        UpdateError::Server(status.as_u16())
    }
}

/// The client library's error can quote a signed download address, so only its
/// kind is kept.
fn failure(error: reqwest::Error) -> UpdateError {
    if error.is_redirect() {
        UpdateError::RedirectRefused
    } else if error.is_timeout() {
        UpdateError::Network(NetworkFailure::Timeout)
    } else if error.is_connect() {
        UpdateError::Network(NetworkFailure::Connect)
    } else {
        UpdateError::Network(NetworkFailure::Interrupted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_githubs_own_hosts_over_https() {
        let ok = |url: &str| Url::parse(url).is_ok_and(|url| allowed(&url, None));
        assert!(ok("https://release-assets.githubusercontent.com/a?sig=x"));
        assert!(ok("https://github.com/a"));
        for bad in [
            "http://github.com/a",
            "https://github.com.evil.example/a",
            "https://evil.example/a",
            "https://raw.githubusercontent.com/a",
            "https://github.com:8443/a",
            "http://127.0.0.1/a",
        ] {
            assert!(!ok(bad), "{bad}");
        }
    }
}
