//! Looking for new versions and installing them, over [`ram_update`].

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use ram_core::{Explain, Explanation};
use ram_update::{Check, Installed, Release, UpdateError, Updater};
use semver::Version;
use time::OffsetDateTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    Nothing,
    Offer { version: String, notes: String },
}

#[async_trait]
pub(crate) trait Source: Send + Sync {
    async fn check(&self, skipped: Option<String>) -> Result<Found, Explanation>;
    /// Installs what the last check offered.
    async fn install(&self) -> Result<Installed, Explanation>;
}

pub(crate) struct Signed {
    updater: Updater,
    exe: PathBuf,
    offered: Mutex<Option<Release>>,
}

impl Signed {
    /// `None` in a build that cannot check signatures, where updates are off.
    pub fn new(exe: PathBuf) -> Option<Self> {
        if !ram_update::updates_enabled() {
            return None;
        }
        let updater = Updater::new(env!("CARGO_PKG_VERSION"))
            .inspect_err(|error| tracing::warn!(%error, "updates could not be set up"))
            .ok()?;
        Some(Self {
            updater,
            exe,
            offered: Mutex::default(),
        })
    }

    fn offered(&self) -> std::sync::MutexGuard<'_, Option<Release>> {
        self.offered.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[async_trait]
impl Source for Signed {
    async fn check(&self, skipped: Option<String>) -> Result<Found, Explanation> {
        let skipped = skipped.and_then(|text| Version::parse(&text).ok());
        let answer = self.updater.check(skipped.as_ref()).await;
        match answer.map_err(|error| error.explain())? {
            Check::UpToDate | Check::Skipped(_) => Ok(Found::Nothing),
            Check::Available(release) => {
                let version = release.version().to_string();
                let notes = release.notes().to_owned();
                *self.offered() = Some(release);
                Ok(Found::Offer { version, notes })
            }
        }
    }

    async fn install(&self) -> Result<Installed, Explanation> {
        let release = self.offered().clone();
        let release = release.ok_or_else(|| UpdateError::NotFound.explain())?;
        self.updater
            .download_and_install(&release, &self.exe)
            .await
            .map_err(|error| error.explain())
    }
}

/// Whether a day has passed since the check `stamp` remembers, and if so
/// remembers this one.
pub(crate) fn due(stamp: &Path, now: OffsetDateTime) -> bool {
    let now = now.unix_timestamp();
    let last = fs::read_to_string(stamp)
        .ok()
        .and_then(|text| text.trim().parse::<i64>().ok());
    // A time in the future means the clock was set back.
    if last.is_some_and(|last| (0..24 * 60 * 60).contains(&now.saturating_sub(last))) {
        return false;
    }
    if let Err(error) = fs::write(stamp, now.to_string()) {
        tracing::warn!(%error, "the time of the update check could not be saved");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Duration;

    #[test]
    fn checks_at_most_once_a_day() {
        let folder = tempfile::tempdir().unwrap();
        let stamp = folder.path().join("update-check");
        let start = OffsetDateTime::UNIX_EPOCH + Duration::days(1000);
        assert!(due(&stamp, start));
        assert!(!due(&stamp, start + Duration::hours(23)));
        assert!(due(&stamp, start + Duration::hours(24)));
        // The clock went back.
        assert!(due(&stamp, start));
        fs::write(&stamp, "rubbish").unwrap();
        assert!(due(&stamp, start));
    }
}
