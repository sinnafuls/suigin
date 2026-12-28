//! Posting error reports to the address the user saved. What is in them is put
//! together by the app. Nothing here logs: it would end up in the next report.

use std::time::Duration;

use ram_core::{ApiError, SecretString};

use crate::{Delivery, Engine, EngineError};

/// Waits before the second, third and fourth try.
pub(crate) const BACKOFF: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];

impl Engine {
    /// Whether an address and a token are saved. Neither is handed out.
    pub fn has_report_secrets(&self) -> Result<(bool, bool), EngineError> {
        self.store.read(|data| {
            let secrets = &data.secrets;
            (
                secrets.error_report_url.is_some(),
                secrets.error_report_token.is_some(),
            )
        })
    }

    /// Saves or removes where error reports go.
    pub async fn set_report_address(&self, url: Option<SecretString>) -> Result<(), EngineError> {
        if url
            .as_ref()
            .is_some_and(|url| !url.expose().starts_with("https://"))
        {
            return Err(ApiError::InvalidInput("The address must start with https://.").into());
        }
        self.change(|data| data.secrets.error_report_url = url)
            .await
    }

    pub async fn set_report_token(&self, token: Option<SecretString>) -> Result<(), EngineError> {
        self.change(|data| data.secrets.error_report_token = token)
            .await
    }

    /// Posts `body`, and again after a failure that may pass, three more times
    /// at most. Nothing is sent once reporting is off or the vault is locked.
    pub async fn send_report(&self, body: &str) -> bool {
        let Some(notifier) = self.scheduled.notifier.get() else {
            return false;
        };
        let mut waits = BACKOFF.into_iter();
        loop {
            let found = self.store.read(|data| {
                let secrets = &data.secrets;
                let url = secrets.error_report_url.clone()?;
                data.settings
                    .reports
                    .on()
                    .then(|| (url, secrets.error_report_token.clone()))
            });
            let Ok(Some((url, token))) = found else {
                return false;
            };
            match notifier.report(&url, token.as_ref(), body).await {
                Delivery::Sent => return true,
                Delivery::Refused => return false,
                Delivery::Retry => {}
            }
            let Some(wait) = waits.next() else {
                return false;
            };
            tokio::time::sleep(wait).await;
        }
    }
}
