//! WebShare residential configuration. Used for session checks only.
//!
//! The address, header and reply fields are those `rbx-gen` uses against a real
//! account (`rbx-gen/src/proxy.rs`). They are not confirmed by Roblox or by a
//! test with a live WebShare account here.

use std::collections::BTreeMap;

use async_trait::async_trait;
use ram_core::error::{ApiError, NetworkFailure};
use ram_core::proxy::usable_webshare_credentials;
use ram_core::secret::{RedactedBody, SecretString};
use ram_core::traits::{WebShareApi, WebShareConfig};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::Deserialize;

use crate::http::RobloxClient;

const LARGEST_CONFIG: usize = 64 * 1024;

#[derive(Deserialize)]
struct WireConfig {
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    available_countries: BTreeMap<String, u64>,
}

#[async_trait]
impl WebShareApi for RobloxClient {
    async fn config(&self, key: &SecretString) -> Result<WebShareConfig, ApiError> {
        let url = self
            .webshare_config_url()
            .ok_or(ApiError::InvalidInput("The WebShare address is not a URL."))?;
        let mut auth = HeaderValue::from_str(&format!("Token {}", key.expose()))
            .map_err(|_| ApiError::InvalidInput("That WebShare API key cannot be sent."))?;
        auth.set_sensitive(true);
        let failed = |error: reqwest::Error| {
            ApiError::Network(if error.is_timeout() {
                NetworkFailure::Timeout
            } else if error.is_connect() {
                NetworkFailure::Connect
            } else {
                NetworkFailure::Interrupted
            })
        };
        let mut response = self
            .raw_http()
            .get(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(failed)?;
        let status = response.status().as_u16();
        match status {
            200 => {}
            // The key or the plan was refused. Never quote the key.
            401 | 403 => {
                return Err(ApiError::InvalidInput(
                    "WebShare did not accept that API key.",
                ));
            }
            429 => {
                return Err(ApiError::RateLimited { retry_after: None });
            }
            status => {
                return Err(ApiError::Unexpected {
                    status,
                    body: RedactedBody::new("", &[key.expose().as_str()]),
                });
            }
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if body.len() + chunk.len() > LARGEST_CONFIG {
                return Err(ApiError::Malformed {
                    what: "WebShare config",
                });
            }
            body.extend_from_slice(&chunk);
        }
        let wire: WireConfig = serde_json::from_slice(&body).map_err(|_| ApiError::Malformed {
            what: "WebShare config",
        })?;
        let username = wire.username.unwrap_or_default();
        let password = wire.password.unwrap_or_default();
        if !usable_webshare_credentials(&username, &password) {
            return Err(ApiError::Malformed {
                what: "WebShare config",
            });
        }
        let mut countries: Vec<String> = wire
            .available_countries
            .keys()
            .filter(|code| code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()))
            .map(|code| code.to_ascii_lowercase())
            .collect();
        countries.sort();
        countries.dedup();
        Ok(WebShareConfig {
            username,
            password: SecretString::new(password),
            countries,
        })
    }
}
