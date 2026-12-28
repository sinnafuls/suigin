//! The JSON inside the vault. These private structs are the only place where
//! secrets are serialised.

use std::io::{self, Write};

use ram_core::schedule::Schedules;
use ram_core::settings::{AppSecrets, FavouriteGame, RecentGame, Session, Settings};
use ram_core::traits::VaultData;
use ram_core::{Account, AccountRecord, SecretString, VaultError};
use serde::{Deserialize, Deserializer, Serialize};
use zeroize::Zeroizing;

#[derive(Serialize)]
struct DataOut<'a> {
    accounts: Vec<RecordOut<'a>>,
    sessions: &'a [Session],
    favourites: &'a [FavouriteGame],
    recent: &'a [RecentGame],
    settings: &'a Settings,
    api_token: Option<&'a str>,
    discord_webhook: Option<&'a str>,
    completion_webhook: Option<&'a str>,
    condition_endpoint: Option<&'a str>,
    schedules: &'a Schedules,
}

#[derive(Serialize)]
struct RecordOut<'a> {
    account: &'a Account,
    cookie: Option<&'a str>,
    password: Option<&'a str>,
}

#[derive(Deserialize)]
struct DataIn {
    accounts: Vec<RecordIn>,
    sessions: Vec<Session>,
    favourites: Vec<FavouriteGame>,
    recent: Vec<RecentGame>,
    settings: Settings,
    #[serde(deserialize_with = "secret")]
    api_token: Option<SecretString>,
    #[serde(deserialize_with = "secret")]
    discord_webhook: Option<SecretString>,
    // Not in files written before schedules existed.
    #[serde(default, deserialize_with = "secret")]
    completion_webhook: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    condition_endpoint: Option<SecretString>,
    #[serde(default)]
    schedules: Schedules,
}

#[derive(Deserialize)]
struct RecordIn {
    account: Account,
    #[serde(deserialize_with = "secret")]
    cookie: Option<SecretString>,
    #[serde(deserialize_with = "secret")]
    password: Option<SecretString>,
}

fn secret<'de, D: Deserializer<'de>>(from: D) -> Result<Option<SecretString>, D::Error> {
    Ok(Option::<String>::deserialize(from)?.map(SecretString::new))
}

fn exposed(secret: &Option<SecretString>) -> Option<&str> {
    secret.as_ref().map(|value| value.expose().as_str())
}

struct Count(usize);

impl Write for Count {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn encode(data: &VaultData) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let out = DataOut {
        accounts: data
            .accounts
            .iter()
            .map(|record| RecordOut {
                account: &record.account,
                cookie: exposed(&record.cookie),
                password: exposed(&record.password),
            })
            .collect(),
        sessions: &data.sessions,
        favourites: &data.favourites,
        recent: &data.recent,
        settings: &data.settings,
        api_token: exposed(&data.secrets.api_token),
        discord_webhook: exposed(&data.secrets.discord_webhook),
        completion_webhook: exposed(&data.secrets.completion_webhook),
        condition_endpoint: exposed(&data.secrets.condition_endpoint),
        schedules: &data.schedules,
    };
    let fail = |_| VaultError::Corrupt("the data could not be serialised");
    // Measured first so the buffer never grows and leaves copies of secrets
    // behind.
    let mut count = Count(0);
    serde_json::to_writer(&mut count, &out).map_err(fail)?;
    let mut plain = Zeroizing::new(Vec::with_capacity(count.0));
    serde_json::to_writer(&mut *plain, &out).map_err(fail)?;
    Ok(plain)
}

pub(crate) fn decode(plain: &[u8]) -> Result<VaultData, VaultError> {
    // The serde message is dropped: it can quote values from the file.
    let data: DataIn = serde_json::from_slice(plain)
        .map_err(|_| VaultError::Corrupt("the contents could not be understood"))?;
    Ok(VaultData {
        accounts: data
            .accounts
            .into_iter()
            .map(|record| AccountRecord {
                account: record.account,
                cookie: record.cookie,
                password: record.password,
            })
            .collect(),
        sessions: data.sessions,
        favourites: data.favourites,
        recent: data.recent,
        settings: data.settings,
        secrets: AppSecrets {
            api_token: data.api_token,
            discord_webhook: data.discord_webhook,
            completion_webhook: data.completion_webhook,
            condition_endpoint: data.condition_endpoint,
        },
        schedules: data.schedules,
    })
}

#[cfg(test)]
#[path = "disk_tests.rs"]
mod tests;
