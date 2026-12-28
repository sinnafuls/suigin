//! What only the remote command channel needs from the engine.

use std::path::PathBuf;

use ram_core::settings::Settings;
use ram_core::{ApiError, SecretString};
use ram_watch::workspace;

use crate::{Engine, EngineError};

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

    pub fn remote_token(&self) -> Result<Option<SecretString>, EngineError> {
        self.store.read(|data| data.secrets.companion_token.clone())
    }

    /// `None` removes it. It is what signs this PC in to the server.
    pub async fn set_remote_token(&self, token: Option<SecretString>) -> Result<(), EngineError> {
        let printable = |t: &SecretString| {
            let text = t.expose();
            (16..=512).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic())
        };
        if token.as_ref().is_some_and(|t| !printable(t)) {
            return Err(refused("A token is 16 to 512 characters without spaces."));
        }
        self.change(|data| data.secrets.companion_token = token)
            .await
    }

    /// Writes, or removes, `suigin-remote-<name>.lua` in the auto-execute
    /// folders of every approved script host. Returns in how many.
    pub async fn remote_script(
        &self,
        name: String,
        text: Option<String>,
    ) -> Result<usize, EngineError> {
        let hosts = self.settings()?.scripts.hosts;
        let folders: Vec<(PathBuf, PathBuf)> = hosts
            .into_iter()
            .flat_map(|h| h.autoexec.into_iter().map(move |f| (h.root.clone(), f)))
            .collect();
        if folders.is_empty() {
            return Err(refused("No script host is approved."));
        }
        let done = tokio::task::spawn_blocking(move || {
            for (root, folder) in &folders {
                workspace::remote_script(root, folder, &name, text.as_deref())?;
            }
            Ok(folders.len())
        })
        .await
        .map_err(|_| EngineError::TaskFailed)?;
        done.map_err(refused)
    }
}
