//! Windows notifications and the Discord webhook, for [`ram_engine::Notifier`].

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use ram_core::SecretString;
use ram_engine::{Delivery, Notifier};
use reqwest::Url;
use reqwest::header::CONTENT_TYPE;
use reqwest::redirect::Policy;

use super::shell::Desktop;

const TIME_LIMIT: Duration = Duration::from_secs(10);
/// Discord's limit for one message.
const LONGEST: usize = 2000;

pub(crate) struct Outside {
    desktop: Arc<dyn Desktop>,
    /// `None` when it could not be built, which makes every post fail.
    http: Option<reqwest::Client>,
    /// Posts go here instead of to Discord.
    #[cfg(test)]
    pub test_origin: Option<Url>,
}

impl Outside {
    pub fn new(desktop: Arc<dyn Desktop>) -> Self {
        Self {
            desktop,
            // A redirect could send the message, and the address, elsewhere.
            http: reqwest::Client::builder()
                .redirect(Policy::none())
                .timeout(TIME_LIMIT)
                .build()
                .ok(),
            #[cfg(test)]
            test_origin: None,
        }
    }

    /// Only an `https` webhook on discord.com itself.
    fn target(&self, address: &str) -> Option<Url> {
        let url = Url::parse(address).ok()?;
        let allowed = url.scheme() == "https"
            && url.host_str() == Some("discord.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path().starts_with("/api/webhooks/");
        if !allowed {
            return None;
        }
        #[cfg(test)]
        if let Some(origin) = &self.test_origin {
            return origin.join(url.path()).ok();
        }
        Some(url)
    }
}

#[async_trait]
impl Notifier for Outside {
    fn toast(&self, title: &str, body: &str) {
        self.desktop.notify(title, body);
    }

    async fn completion(&self, url: &SecretString, body: &str) -> bool {
        super::completion::Completion::default()
            .send(url, body)
            .await
    }

    async fn condition(&self, url: &SecretString, body: &str) -> Option<bool> {
        super::completion::Completion::default()
            .condition(url, body)
            .await
    }

    async fn report(
        &self,
        url: &SecretString,
        token: Option<&SecretString>,
        body: &str,
    ) -> Delivery {
        super::completion::Completion::default()
            .report(url, token, body)
            .await
    }

    async fn solve(
        &self,
        url: &SecretString,
        token: Option<&SecretString>,
        body: &SecretString,
    ) -> Option<String> {
        super::completion::Completion::default()
            .solve(url, token, body)
            .await
    }

    async fn webhook(&self, url: &SecretString, text: &str) -> bool {
        let (Some(http), Some(url)) = (&self.http, self.target(url.expose())) else {
            return false;
        };
        let content: String = text.chars().take(LONGEST).collect();
        let body = serde_json::json!({
            "content": content,
            "allowed_mentions": { "parse": [] },
        });
        let request = http
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .body(body.to_string());
        // The error is dropped, because it quotes the address.
        matches!(request.send().await, Ok(reply) if reply.status().is_success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::shell::tests::FakeDesktop;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const HOOK: &str = "https://discord.com/api/webhooks/1/FAKE-HOOK";

    #[test]
    fn only_discord_itself_is_posted_to() {
        let outside = Outside::new(Arc::new(FakeDesktop::default()));
        assert!(outside.target(HOOK).is_some());
        for bad in [
            "http://discord.com/api/webhooks/1/FAKE",
            "https://discord.com.example/api/webhooks/1/FAKE",
            "https://example.com/api/webhooks/1/FAKE",
            "https://discord.com:444/api/webhooks/1/FAKE",
            "https://user@discord.com/api/webhooks/1/FAKE",
            "https://discord.com/api/webhooks/../users",
            "not an address",
        ] {
            assert!(outside.target(bad).is_none(), "{bad}");
        }
    }

    #[tokio::test]
    async fn mentions_are_off_and_redirects_are_not_followed() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/webhooks/1/FAKE-HOOK"))
            .respond_with(ResponseTemplate::new(204))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("location", format!("{}/elsewhere", server.uri())),
            )
            .mount(&server)
            .await;
        let mut outside = Outside::new(Arc::new(FakeDesktop::default()));
        outside.test_origin = Some(Url::parse(&server.uri()).unwrap());
        let url = SecretString::from(HOOK);

        assert!(outside.webhook(&url, "@everyone left").await);
        assert!(!outside.webhook(&url, "again").await);

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 2, "the redirect was followed");
        let sent: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(sent["content"], "@everyone left");
        assert_eq!(sent["allowed_mentions"], serde_json::json!({ "parse": [] }));
    }
}
