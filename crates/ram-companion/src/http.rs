//! HTTP long-poll: pull a command, post its result, say every 18 s that this PC
//! is there.

use std::time::Duration;

use async_trait::async_trait;
use ram_core::SecretString;
use ram_core::remote::{Command, Reply, usable_id};
use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::{Client, Response, StatusCode, Url};
use tokio::time::Instant;

use crate::{ChannelError, CommandChannel, HEARTBEAT, LARGEST_MESSAGE, address};

/// The header that carries the token.
pub(crate) const TOKEN_HEADER: &str = "x-suigin-dev";
/// How long the server is asked to hold a pull open.
const HOLD: &str = "25";
const PULL_TIMEOUT: Duration = Duration::from_secs(40);
const TIMEOUT: Duration = Duration::from_secs(20);

pub(crate) struct LongPoll {
    client: Client,
    base: Url,
    version: String,
    beat_at: Instant,
}

fn checked(response: Result<Response, reqwest::Error>) -> Result<Response, ChannelError> {
    let response = response.map_err(|_| ChannelError::Unreachable)?;
    match response.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ChannelError::Refused),
        status if status.is_success() => Ok(response),
        _ => Err(ChannelError::Protocol),
    }
}

/// The body, refused once it is larger than a message may be.
async fn body(mut response: Response) -> Result<Vec<u8>, ChannelError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ChannelError::Lost)? {
        if bytes.len() + chunk.len() > LARGEST_MESSAGE {
            return Err(ChannelError::Protocol);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// One pull. `None` when the server had nothing to say.
async fn pull(client: Client, url: Url) -> Result<Option<Command>, ChannelError> {
    let response = checked(client.get(url).timeout(PULL_TIMEOUT).send().await)?;
    if response.status() == StatusCode::NO_CONTENT {
        return Ok(None);
    }
    let bytes = zeroize::Zeroizing::new(body(response).await?);
    if bytes.is_empty() {
        return Ok(None);
    }
    let command: Command = serde_json::from_slice(&bytes).map_err(|_| ChannelError::Protocol)?;
    if !usable_id(&command.command_id) {
        return Err(ChannelError::Protocol);
    }
    Ok(Some(command))
}

impl LongPoll {
    /// Sends a first heartbeat, so that a refused token is known at once.
    pub async fn connect(
        base: &Url,
        token: &SecretString,
        version: &str,
    ) -> Result<Self, ChannelError> {
        let mut value = HeaderValue::from_str(token.expose()).map_err(|_| ChannelError::Refused)?;
        value.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(TOKEN_HEADER, value);
        let mut builder = Client::builder()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none());
        // Plain http is only ever loopback: no proxy gets to see the token.
        if base.scheme() == "http" {
            builder = builder.no_proxy();
        }
        let client = builder.build().map_err(|_| ChannelError::Unreachable)?;
        let mut channel = Self {
            client,
            base: base.clone(),
            version: version.to_owned(),
            beat_at: Instant::now(),
        };
        channel.beat().await?;
        Ok(channel)
    }

    async fn post(&self, url: Url, json: Vec<u8>) -> Result<(), ChannelError> {
        let request = self
            .client
            .post(url)
            .header("content-type", "application/json")
            .timeout(TIMEOUT)
            .body(json);
        checked(request.send().await).map(drop)
    }

    async fn beat(&mut self) -> Result<(), ChannelError> {
        let url = address(&self.base, &["clients", "heartbeat"], false)?;
        let json = serde_json::json!({ "version": self.version }).to_string();
        self.post(url, json.into_bytes()).await?;
        self.beat_at = Instant::now() + HEARTBEAT;
        Ok(())
    }
}

#[async_trait]
impl CommandChannel for LongPoll {
    async fn next(&mut self) -> Result<Command, ChannelError> {
        let mut url = address(&self.base, &["commands", "pull"], false)?;
        url.query_pairs_mut().append_pair("wait", HOLD);
        loop {
            let pulling = pull(self.client.clone(), url.clone());
            tokio::pin!(pulling);
            // The pull stays open while heartbeats are due.
            let found = loop {
                tokio::select! {
                    found = &mut pulling => break found?,
                    () = tokio::time::sleep_until(self.beat_at) => self.beat().await?,
                }
            };
            if let Some(command) = found {
                return Ok(command);
            }
            // A server that answers at once is not asked in a tight loop.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }

    async fn reply(&mut self, reply: &Reply) -> Result<(), ChannelError> {
        let url = address(
            &self.base,
            &["commands", &reply.command_id, "result"],
            false,
        )?;
        let json = serde_json::to_vec(reply).map_err(|_| ChannelError::Protocol)?;
        self.post(url, json).await
    }
}
