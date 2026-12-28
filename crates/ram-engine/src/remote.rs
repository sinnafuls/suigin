//! What only the remote command channel needs from the engine.

use std::path::PathBuf;

use ram_core::settings::Settings;
use ram_core::{ApiError, Event, SecretString, Severity};
use ram_watch::workspace;

use crate::{Engine, EngineError};

/// In how many folders a remote script was written or removed, and in how many
/// that could not be done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptChange {
    pub done: usize,
    pub failed: usize,
    /// Why the last of the failed ones did.
    pub why: Option<&'static str>,
}

fn refused(why: &'static str) -> EngineError {
    ApiError::InvalidInput(why).into()
}

impl Engine {
    /// Changes settings in place, so that nothing saved meanwhile is undone.
    pub async fn change_settings(
        &self,
        change: impl FnOnce(&mut Settings),
    ) -> Result<(), EngineError> {
        self.change(|data| change(&mut data.settings)).await
    }

    /// The token saved for `endpoint`. A token saved for another address is not
    /// given out, so that no server is ever sent another one's.
    pub fn remote_token(&self, endpoint: &str) -> Result<Option<SecretString>, EngineError> {
        self.store.read(|data| {
            let secrets = &data.secrets;
            let same = secrets.companion_endpoint.as_deref() == Some(endpoint);
            secrets.companion_token.clone().filter(|_| same)
        })
    }

    /// `None` removes it. It is what signs this PC in to the server at
    /// `endpoint`.
    pub async fn set_remote_token(
        &self,
        token: Option<SecretString>,
        endpoint: &str,
    ) -> Result<(), EngineError> {
        let printable = |t: &SecretString| {
            let text = t.expose();
            (16..=512).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic())
        };
        if token.as_ref().is_some_and(|t| !printable(t)) {
            return Err(refused("A token is 16 to 512 characters without spaces."));
        }
        let endpoint = token.is_some().then(|| endpoint.to_owned());
        self.change(|data| {
            data.secrets.companion_token = token;
            data.secrets.companion_endpoint = endpoint;
        })
        .await
    }

    /// Writes, or removes, `suigin-remote-<name>.lua` in the auto-execute
    /// folders of every approved script host. One folder failing does not stop
    /// the others.
    pub async fn remote_script(
        &self,
        name: String,
        text: Option<String>,
    ) -> Result<ScriptChange, EngineError> {
        let hosts = self.settings()?.scripts.hosts;
        let folders: Vec<(PathBuf, PathBuf)> = hosts
            .into_iter()
            .flat_map(|h| h.autoexec.into_iter().map(move |f| (h.root.clone(), f)))
            .collect();
        if folders.is_empty() {
            return Err(refused("No script host is approved."));
        }
        tokio::task::spawn_blocking(move || {
            let mut change = ScriptChange::default();
            for (root, folder) in &folders {
                match workspace::remote_script(root, folder, &name, text.as_deref()) {
                    Ok(()) => change.done += 1,
                    Err(why) => {
                        change.failed += 1;
                        change.why = Some(why);
                    }
                }
            }
            change
        })
        .await
        .map_err(|_| EngineError::TaskFailed)
    }

    /// Removes every script remote commands wrote, from each folder that was
    /// ever approved. What cannot be removed is said, and tried again by the
    /// next look at the script folders.
    pub(crate) async fn clear_remote_scripts(&self) {
        let Ok(settings) = self.settings() else {
            return;
        };
        let hosts = settings.scripts.written_to();
        let left = tokio::task::spawn_blocking(move || {
            hosts.iter().any(|h| {
                let mut folders = h.autoexec.iter();
                folders.any(|f| !workspace::clear_remote(&h.root, f).is_empty())
            })
        })
        .await;
        if !matches!(left, Ok(false)) {
            self.emit(Event::Notice {
                severity: Severity::Warning,
                message: "Scripts the remote server wrote could not all be removed.".to_owned(),
                next_step: Some(
                    "Delete the suigin-remote-*.lua files in your auto-execute folders.".to_owned(),
                ),
            });
        }
    }
}
