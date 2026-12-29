//! Tells the user about disconnects and expired sessions outside the window.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use ram_core::instance::ConnectionState;
use ram_core::memory::Marker;
use ram_core::settings::NotificationSettings;
use ram_core::traits::VaultData;
use ram_core::{Account, AccountId, Event, SecretString, SessionHealth, Severity, StateKind};
use ram_watch::logs::CLIENT_LEFT;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;

use crate::notify_more::{Happened, Repeats};
use crate::{Engine, store};

/// What became of one post of an error report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Sent,
    /// The server or the connection failed; worth another try.
    Retry,
    /// The address is not allowed, or the server said no.
    Refused,
}

#[async_trait]
pub trait Notifier: Send + Sync {
    fn toast(&self, title: &str, body: &str);
    /// Posts to a Discord webhook; `false` when that failed. The address is a
    /// secret, and `text` holds names users chose, so mentions must be off.
    async fn webhook(&self, url: &SecretString, text: &str) -> bool;
    /// Posts the JSON `body` to the completion webhook; `false` when that
    /// failed. The address is a secret and may be anything the user typed: it
    /// must be `https` and on the internet, not on this PC or its network.
    async fn completion(&self, _url: &SecretString, _body: &str) -> bool {
        false
    }
    /// Posts the JSON `body` to the condition endpoint, under the same rules as
    /// [`Self::completion`]. `None` when no usable answer came.
    async fn condition(&self, _url: &SecretString, _body: &str) -> Option<bool> {
        None
    }
    /// Posts the error report `body` once, under the same rules as
    /// [`Self::completion`], with `token` as a bearer token.
    async fn report(
        &self,
        _url: &SecretString,
        _token: Option<&SecretString>,
        _body: &str,
    ) -> Delivery {
        Delivery::Refused
    }
    /// Posts `body`, which holds a cookie, to the user's captcha solver under
    /// the same rules as [`Self::completion`], with `token` as a bearer token,
    /// and returns its reply. `None` when no usable answer came.
    async fn solve(
        &self,
        _url: &SecretString,
        _token: Option<&SecretString>,
        _body: &SecretString,
    ) -> Option<String> {
        None
    }
}

impl Engine {
    /// Starts sending notifications, as far as the settings ask for them.
    pub fn notify_with(self: &Arc<Self>, notifier: Arc<dyn Notifier>) {
        // Set once: the webhooks of the schedules use it too.
        let _ = self.scheduled.notifier.set(Arc::clone(&notifier));
        tokio::spawn(crate::status_post::run(
            Arc::downgrade(self),
            Arc::clone(&notifier),
        ));
        let happened = self.history_state.happened.subscribe();
        tokio::spawn(run(Arc::downgrade(self), self.events(), happened, notifier));
    }

    pub(crate) fn public_name(&self, id: AccountId) -> String {
        let name = self
            .store
            .read(|data| Some(shown_name(data, &store::find(data, id)?.account)));
        name.ok()
            .flatten()
            .unwrap_or_else(|| "An account".to_owned())
    }

    async fn notify(&self, notifier: &dyn Notifier, how: &NotificationSettings, news: &News) {
        let title = self.public_name(news.account);
        self.send_out(notifier, how, &title, &news.text).await;
    }

    async fn send_out(
        &self,
        notifier: &dyn Notifier,
        how: &NotificationSettings,
        title: &str,
        text: &str,
    ) {
        if how.toast {
            notifier.toast(title, text);
        }
        if !how.discord {
            return;
        }
        let url = self.store.read(|data| data.secrets.discord_webhook.clone());
        if let Ok(Some(url)) = url
            && !notifier.webhook(&url, &format!("{title}: {text}")).await
        {
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: "A Discord notification could not be sent.".to_owned(),
                next_step: Some("Check the webhook address in the settings.".to_owned()),
            });
        }
    }
}

/// The account's name as messages may show it.
pub(crate) fn shown_name(data: &VaultData, account: &Account) -> String {
    if data.settings.general.hide_usernames && account.alias.is_empty() {
        "An account".to_owned()
    } else {
        account.label().to_owned()
    }
}

struct News {
    account: AccountId,
    text: String,
    /// Otherwise about the account's sign-in.
    disconnect: bool,
    /// Also wanted by those who asked for security checks alone.
    security: bool,
}

/// Turns events into news, once per incident.
#[derive(Default)]
struct Reporter {
    told: HashSet<ram_core::instance::ProcessKey>,
    health: HashMap<AccountId, SessionHealth>,
}

impl Reporter {
    fn hear(&mut self, event: Event) -> Option<News> {
        match event {
            Event::Instance { instance } => {
                let account = instance.account?;
                let text = match instance.connection {
                    ConnectionState::InGame => {
                        self.told.remove(&instance.process);
                        return None;
                    }
                    ConnectionState::Disconnected { code, reason } if code != Some(CLIENT_LEFT) => {
                        reason
                    }
                    ConnectionState::Exited { crashed: true } => {
                        "The client closed unexpectedly".to_owned()
                    }
                    _ => return None,
                };
                self.told.insert(instance.process).then_some(News {
                    account,
                    text,
                    disconnect: true,
                    security: false,
                })
            }
            Event::InstanceGone { process, .. } => {
                self.told.remove(&process);
                None
            }
            Event::Health { account, health } => {
                let before = self.health.insert(account, health);
                let news = health == SessionHealth::Expired && before != Some(health);
                news.then(|| News {
                    account,
                    text: "The session has expired. Sign in again.".to_owned(),
                    disconnect: false,
                    security: false,
                })
            }
            // A security check is said by the state change that comes with it.
            Event::MemoryMarker { account, marker } if marker != Marker::Challenge => Some(News {
                account,
                text: if marker == Marker::Banned {
                    "The client showed a ban message and was closed."
                } else {
                    "The client showed one of your error messages and was closed."
                }
                .to_owned(),
                disconnect: true,
                security: false,
            }),
            // Sent only when the state changes, so this is said once.
            Event::AccountState { account, state }
                if state.kind == StateKind::NeedsSecurityCheck =>
            {
                Some(News {
                    account,
                    text: "Roblox asks for a security check. Open the account's browser."
                        .to_owned(),
                    disconnect: false,
                    security: true,
                })
            }
            _ => None,
        }
    }
}

/// Runs until the engine is dropped, which closes the channels.
async fn run(
    engine: Weak<Engine>,
    mut events: Receiver<Event>,
    mut happened: Receiver<Happened>,
    notifier: Arc<dyn Notifier>,
) {
    let mut reporter = Reporter::default();
    let mut repeats = Repeats::default();
    loop {
        let heard = tokio::select! {
            event = events.recv() => event.map(Ok),
            happened = happened.recv() => happened.map(Err),
        };
        let heard = match heard {
            Ok(heard) => heard,
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        };
        let heard = match heard {
            Ok(event) => match reporter.hear(event) {
                Some(news) => Ok(news),
                None => continue,
            },
            Err(happened) => Err(happened),
        };
        let Some(engine) = engine.upgrade() else {
            return;
        };
        let Ok(settings) = engine.settings() else {
            continue;
        };
        let how = settings.notifications;
        match heard {
            Ok(news) => {
                let wanted = if news.disconnect {
                    how.on_disconnect
                } else {
                    how.on_session_expired || news.security && how.on_security_check
                };
                if wanted {
                    engine.notify(&*notifier, &how, &news).await;
                }
            }
            Err(happened) => {
                let Some((account, text)) = engine.words_for(&happened, &how) else {
                    continue;
                };
                if repeats.lets_through(account, &text, engine.clock.steady()) {
                    let title =
                        account.map_or_else(|| "Suigin".to_owned(), |id| engine.public_name(id));
                    engine.send_out(&*notifier, &how, &title, &text).await;
                }
            }
        }
    }
}
