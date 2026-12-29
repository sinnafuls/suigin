//! The JSON inside the vault. These private structs are the only place where
//! secrets are serialised.

use std::io::{self, Write};

use ram_core::groups::Grouping;
use ram_core::history::History;
use ram_core::schedule::Schedules;
use ram_core::settings::{AppSecrets, FavouriteGame, RecentGame, Settings};
use ram_core::traits::VaultData;
use ram_core::{Account, AccountRecord, SecretString, VaultError};
use serde::{Deserialize, Deserializer, Serialize};
use zeroize::Zeroizing;

use self::sessions::Session;

#[path = "sessions.rs"]
mod sessions;

#[derive(Serialize)]
struct DataOut<'a> {
    accounts: Vec<RecordOut<'a>>,
    /// Always empty: they became groups. Version 1.1.0 does not open a file
    /// without it.
    sessions: [(); 0],
    favourites: &'a [FavouriteGame],
    recent: &'a [RecentGame],
    settings: &'a Settings,
    api_token: Option<&'a str>,
    discord_webhook: Option<&'a str>,
    completion_webhook: Option<&'a str>,
    condition_endpoint: Option<&'a str>,
    yescaptcha_key: Option<&'a str>,
    omocaptcha_key: Option<&'a str>,
    third_party_solver_url: Option<&'a str>,
    third_party_solver_token: Option<&'a str>,
    status_report_url: Option<&'a str>,
    error_report_url: Option<&'a str>,
    error_report_token: Option<&'a str>,
    proxies: Option<&'a str>,
    webshare_api_key: Option<&'a str>,
    companion_token: Option<&'a str>,
    companion_endpoint: Option<&'a str>,
    schedules: &'a Schedules,
    grouping: &'a Grouping,
    history: &'a History,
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
    #[serde(default)]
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
    #[serde(default, deserialize_with = "secret")]
    yescaptcha_key: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    omocaptcha_key: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    third_party_solver_url: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    third_party_solver_token: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    status_report_url: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    error_report_url: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    error_report_token: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    proxies: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    webshare_api_key: Option<SecretString>,
    #[serde(default, deserialize_with = "secret")]
    companion_token: Option<SecretString>,
    #[serde(default)]
    companion_endpoint: Option<String>,
    #[serde(default)]
    schedules: Schedules,
    #[serde(default)]
    grouping: Grouping,
    /// Read one by one, so that an entry this version does not know never
    /// stops the file from opening.
    #[serde(default)]
    history: Vec<serde_json::Value>,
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
        accounts: data.accounts.iter().map(record_out).collect(),
        sessions: [],
        favourites: &data.favourites,
        recent: &data.recent,
        settings: &data.settings,
        api_token: exposed(&data.secrets.api_token),
        discord_webhook: exposed(&data.secrets.discord_webhook),
        completion_webhook: exposed(&data.secrets.completion_webhook),
        condition_endpoint: exposed(&data.secrets.condition_endpoint),
        yescaptcha_key: exposed(&data.secrets.yescaptcha_key),
        omocaptcha_key: exposed(&data.secrets.omocaptcha_key),
        third_party_solver_url: exposed(&data.secrets.third_party_solver_url),
        third_party_solver_token: exposed(&data.secrets.third_party_solver_token),
        status_report_url: exposed(&data.secrets.status_report_url),
        error_report_url: exposed(&data.secrets.error_report_url),
        error_report_token: exposed(&data.secrets.error_report_token),
        proxies: exposed(&data.secrets.proxies),
        webshare_api_key: exposed(&data.secrets.webshare_api_key),
        companion_token: exposed(&data.secrets.companion_token),
        companion_endpoint: data.secrets.companion_endpoint.as_deref(),
        schedules: &data.schedules,
        grouping: &data.grouping,
        history: &data.history,
    };
    to_json(&out)
}

#[derive(Serialize)]
struct RecordsOut<'a> {
    accounts: Vec<RecordOut<'a>>,
}

#[derive(Deserialize)]
struct RecordsIn {
    accounts: Vec<RecordIn>,
}

/// The contents of an account export.
pub(crate) fn encode_records(records: &[AccountRecord]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let accounts = records.iter().map(record_out).collect();
    to_json(&RecordsOut { accounts })
}

pub(crate) fn decode_records(plain: &[u8]) -> Result<Vec<AccountRecord>, VaultError> {
    let data: RecordsIn = serde_json::from_slice(plain)
        .map_err(|_| VaultError::Corrupt("the contents could not be understood"))?;
    let records = data.accounts.into_iter().map(|r| AccountRecord {
        account: r.account,
        cookie: r.cookie,
        password: r.password,
    });
    Ok(records.collect())
}

fn record_out(record: &AccountRecord) -> RecordOut<'_> {
    RecordOut {
        account: &record.account,
        cookie: exposed(&record.cookie),
        password: exposed(&record.password),
    }
}

/// Measured first so the buffer never grows and leaves copies of secrets
/// behind.
fn to_json(value: &impl Serialize) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let fail = |_| VaultError::Corrupt("the data could not be serialised");
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).map_err(fail)?;
    let mut plain = Zeroizing::new(Vec::with_capacity(count.0));
    serde_json::to_writer(&mut *plain, value).map_err(fail)?;
    Ok(plain)
}

pub(crate) fn decode(plain: &[u8]) -> Result<VaultData, VaultError> {
    // The serde message is dropped: it can quote values from the file.
    let data: DataIn = serde_json::from_slice(plain)
        .map_err(|_| VaultError::Corrupt("the contents could not be understood"))?;
    let mut opened = VaultData {
        accounts: data
            .accounts
            .into_iter()
            .map(|record| AccountRecord {
                account: record.account,
                cookie: record.cookie,
                password: record.password,
            })
            .collect(),
        favourites: data.favourites,
        recent: data.recent,
        settings: data.settings,
        secrets: AppSecrets {
            api_token: data.api_token,
            discord_webhook: data.discord_webhook,
            completion_webhook: data.completion_webhook,
            condition_endpoint: data.condition_endpoint,
            yescaptcha_key: data.yescaptcha_key,
            omocaptcha_key: data.omocaptcha_key,
            third_party_solver_url: data.third_party_solver_url,
            third_party_solver_token: data.third_party_solver_token,
            status_report_url: data.status_report_url,
            error_report_url: data.error_report_url,
            error_report_token: data.error_report_token,
            proxies: data.proxies,
            webshare_api_key: data.webshare_api_key,
            companion_token: data.companion_token,
            companion_endpoint: data.companion_endpoint,
        },
        schedules: data.schedules,
        grouping: data.grouping,
        history: data
            .history
            .into_iter()
            .filter_map(|entry| serde_json::from_value(entry).ok())
            .collect(),
        converted: !data.sessions.is_empty(),
    };
    sessions::into_groups(data.sessions, &mut opened);
    Ok(opened)
}

#[cfg(test)]
#[path = "history_disk_tests.rs"]
mod history_tests;

#[cfg(test)]
#[path = "disk_tests.rs"]
mod tests;
