//! Signed updates for Suigin from its release repository.
//!
//! Nothing happens unless the caller asks: [`Updater::check`] only reads the
//! latest release, and [`Updater::download_and_install`] does the rest.
//!
//! A release carries `update.json` (version, file names, sizes, SHA-256) and
//! its minisign signature `update.json.minisig`. The signature binds the
//! version and the names, so a genuine old release cannot pass as a new one.
//!
//! The public key and the repository (`owner/name`) are fixed when the app is
//! built, from `RAM_UPDATE_PUBLIC_KEY` and `RAM_UPDATE_REPO`. The repository
//! defaults to `sinnafuls/suigin`. A build without a key has updates switched
//! off.

mod error;
mod http;
mod installer;
mod manifest;
mod portable;
#[cfg(test)]
mod tests;

use std::io;
use std::path::{Path, PathBuf};

use reqwest::Url;
use semver::Version;
use serde::Deserialize;

pub use error::UpdateError;

use crate::http::{Http, Limits};
use crate::manifest::{MANIFEST, Manifest, SIGNATURE};

/// The project's own repository, unless the build names another (a fork).
const REPOSITORY: &str = match option_env!("RAM_UPDATE_REPO") {
    Some(repository) => repository,
    None => "sinnafuls/suigin",
};
const PUBLIC_KEY: Option<&str> = option_env!("RAM_UPDATE_PUBLIC_KEY");

const MAX_REPLY: u64 = 1024 * 1024;
const MAX_MANIFEST: u64 = 64 * 1024;
/// A minisign 2 (SLH-DSA) signature file is about 11 KB, an Ed25519 one 300 B.
const MAX_SIGNATURE: u64 = 64 * 1024;
const MAX_NOTES: usize = 20_000;

/// Whether this build knows where updates come from and how to check them.
pub fn updates_enabled() -> bool {
    Config::from_build(Some(REPOSITORY), PUBLIC_KEY).is_some()
}

/// How this copy was put on the PC, which decides how it is updated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallKind {
    /// Unpacked from the zip: files are replaced in place.
    Portable,
    /// Put there by the installer: the new installer is run.
    Installed,
}

impl InstallKind {
    /// `exe` is the running program. The installer leaves its uninstaller
    /// beside it.
    pub fn of(exe: &Path) -> Self {
        if exe.with_file_name("unins000.exe").is_file() {
            Self::Installed
        } else {
            Self::Portable
        }
    }
}

/// The answer to a check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    UpToDate,
    /// The newest release is the one the user chose to skip.
    Skipped(Version),
    Available(Release),
}

/// A newer release. Only [`Updater::check`] makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    version: Version,
    tag: String,
    notes: String,
}

impl Release {
    pub fn version(&self) -> &Version {
        &self.version
    }

    /// The release text, as plain text from the server. It is not signed.
    pub fn notes(&self) -> &str {
        &self.notes
    }
}

/// What the caller has to do after an install.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    /// The files are replaced. Start the program again.
    RestartNeeded,
    /// The installer is running and will start the app. Exit now.
    InstallerStarted,
}

struct Config {
    repository: String,
    public_key: minisign_verify::PublicKey,
    /// Where the release list is read and where files are fetched.
    api: Url,
    web: Url,
    limits: Limits,
    /// Where downloaded installers are kept.
    downloads: PathBuf,
}

impl Config {
    fn from_build(repository: Option<&str>, public_key: Option<&str>) -> Option<Self> {
        let repository = repository?.trim();
        let (owner, name) = repository.split_once('/')?;
        let plain = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        if !plain(owner) || !plain(name) {
            return None;
        }
        Some(Self {
            repository: repository.to_owned(),
            public_key: minisign_verify::PublicKey::from_base64(public_key?.trim()).ok()?,
            api: Url::parse("https://api.github.com/").ok()?,
            web: Url::parse("https://github.com/").ok()?,
            limits: Limits::default(),
            downloads: std::env::temp_dir(),
        })
    }
}

pub struct Updater {
    config: Config,
    current: Version,
    http: Http,
}

#[derive(Deserialize)]
struct LatestRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
}

impl Updater {
    /// `current` is the version of the running app.
    ///
    /// Fails with [`UpdateError::Disabled`] in a build without a repository and
    /// key.
    pub fn new(current: &str) -> Result<Self, UpdateError> {
        let config =
            Config::from_build(Some(REPOSITORY), PUBLIC_KEY).ok_or(UpdateError::Disabled)?;
        Self::with(config, current, None)
    }

    fn with(config: Config, current: &str, test_origin: Option<Url>) -> Result<Self, UpdateError> {
        let current = Version::parse(current)
            .map_err(|_| UpdateError::Malformed("the running version number"))?;
        let http = Http::new(config.limits, test_origin)?;
        Ok(Self {
            config,
            current,
            http,
        })
    }

    /// Reads the latest release. Sends nothing that identifies the user.
    /// `skipped` is a version the user does not want to be offered.
    pub async fn check(&self, skipped: Option<&Version>) -> Result<Check, UpdateError> {
        let url = url(
            &self.config.api,
            &format!("repos/{}/releases/latest", self.config.repository),
        )?;
        let reply = self.http.reply(url, MAX_REPLY).await?;
        let latest: LatestRelease = serde_json::from_slice(&reply)
            .map_err(|_| UpdateError::Malformed("the release list"))?;
        if latest.draft || latest.prerelease {
            return Ok(Check::UpToDate);
        }
        // The tag goes into download addresses and is not signed, so only `v`
        // and a version number may pass.
        let version = latest
            .tag_name
            .strip_prefix('v')
            .and_then(|number| Version::parse(number).ok())
            .ok_or(UpdateError::Malformed("the release version"))?;
        if !version.pre.is_empty() || !self.is_newer(&version) {
            return Ok(Check::UpToDate);
        }
        if skipped == Some(&version) {
            return Ok(Check::Skipped(version));
        }
        let notes = latest.body.unwrap_or_default();
        Ok(Check::Available(Release {
            version,
            tag: latest.tag_name,
            notes: notes.chars().take(MAX_NOTES).collect(),
        }))
    }

    /// Downloads `release`, checks its signature and installs it over the copy
    /// whose program is `exe`. On any error the old version is left working.
    pub async fn download_and_install(
        &self,
        release: &Release,
        exe: &Path,
    ) -> Result<Installed, UpdateError> {
        let kind = InstallKind::of(exe);
        let bytes = self.download(release, kind).await?;
        let exe = exe.to_owned();
        let downloads = self.config.downloads.clone();
        tokio::task::spawn_blocking(move || match kind {
            InstallKind::Portable => {
                portable::install(&bytes, &exe)?;
                Ok(Installed::RestartNeeded)
            }
            InstallKind::Installed => {
                installer::start(&bytes, &exe, &downloads)?;
                Ok(Installed::InstallerStarted)
            }
        })
        .await
        .map_err(|_| UpdateError::Io(io::Error::other("the install task stopped")))?
    }

    /// The file for this kind of copy, after the signed manifest has vouched
    /// for every byte of it.
    async fn download(&self, release: &Release, kind: InstallKind) -> Result<Vec<u8>, UpdateError> {
        if !self.is_newer(&release.version) {
            return Err(UpdateError::NotNewer);
        }
        let signature = self
            .asset(release, SIGNATURE, MAX_SIGNATURE)
            .await
            .map_err(|error| match error {
                UpdateError::NotFound => UpdateError::SignatureMissing,
                other => other,
            })?;
        let manifest = self.asset(release, MANIFEST, MAX_MANIFEST).await?;
        let manifest = Manifest::verified(&manifest, &signature, &self.config.public_key)?;
        let file = manifest.file_for(&release.version, kind)?;
        let bytes = self.asset(release, &file.name, file.size).await?;
        file.check(&bytes)?;
        Ok(bytes)
    }

    fn is_newer(&self, version: &Version) -> bool {
        version.cmp_precedence(&self.current).is_gt()
    }

    /// Download addresses are built here; none is taken from a server reply.
    async fn asset(
        &self,
        release: &Release,
        name: &str,
        limit: u64,
    ) -> Result<Vec<u8>, UpdateError> {
        let url = url(
            &self.config.web,
            &format!(
                "{}/releases/download/{}/{name}",
                self.config.repository, release.tag
            ),
        )?;
        self.http.file(url, limit).await
    }
}

fn url(base: &Url, path: &str) -> Result<Url, UpdateError> {
    base.join(path)
        .map_err(|_| UpdateError::Malformed("the release address"))
}

/// Call once at start. Finishes or undoes an update that was interrupted and
/// removes what earlier updates left behind.
pub fn recover(exe: &Path) -> Result<(), UpdateError> {
    installer::remove_old_downloads(&std::env::temp_dir());
    portable::recover(exe)
}
