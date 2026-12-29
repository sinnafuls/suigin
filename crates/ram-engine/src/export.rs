//! Moving chosen accounts to another PC in a password-protected file.

use std::fmt;
use std::path::PathBuf;

use ram_core::account::{DEFAULT_GROUP, MAX_ALIAS_CHARS, MAX_DESCRIPTION_CHARS};
use ram_core::moderation::clean_text;
use ram_core::traits::VaultData;
use ram_core::{
    Account, AccountId, AccountRecord, AccountState, ApiError, JoinTarget, SecretString, StateKind,
};

use crate::{Engine, EngineError, ImportSummary, same_user, store};

/// Where an account goes when its own group would act on it by itself.
const IMPORTED: &str = "Imported";

/// What goes into the file beside the accounts. Both off unless asked for.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExportOptions {
    /// Sign-in cookies, and private server links, which also let someone in.
    pub cookies: bool,
    pub passwords: bool,
}

/// What an export file holds. Nothing is saved until the user agrees.
pub struct ExportPreview {
    pub records: Vec<AccountRecord>,
    /// For each record, whether that user is already listed.
    pub listed: Vec<bool>,
}

/// Counts only: account fields may hold a private server link.
impl fmt::Debug for ExportPreview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExportPreview")
            .field("records", &self.records.len())
            .field("listed", &self.listed)
            .finish()
    }
}

fn private(target: &Option<JoinTarget>) -> bool {
    matches!(target, Some(JoinTarget::PrivateServer { .. }))
}

/// Only what describes an account. No rejoin, restart, window or history.
fn portable(from: &Account) -> Account {
    let done = from.state.kind == StateKind::Done;
    Account {
        user_id: from.user_id,
        username: from.username.clone(),
        display_name: from.display_name.clone(),
        alias: from.alias.chars().take(MAX_ALIAS_CHARS).collect(),
        description: from
            .description
            .chars()
            .take(MAX_DESCRIPTION_CHARS)
            .collect(),
        fields: from.fields.clone(),
        group: from.group.clone(),
        other_groups: from.other_groups.clone(),
        saved_target: from.saved_target.clone(),
        // A done mark could have the account removed by itself.
        state: if done {
            AccountState::default()
        } else {
            from.state.clone()
        },
        // Bounded again: a file is not Roblox.
        moderation: from.moderation.clone().map(|mut said| {
            said.reason = said.reason.as_deref().and_then(clean_text);
            said
        }),
        protected: from.protected,
        follow_group_relaunch: false,
        // Renewing would sign the other PC out.
        skip_auto_refresh: true,
        ..Account::default()
    }
}

/// Whether a group on this PC switches or replaces accounts by itself.
fn automated(data: &VaultData, group: &str) -> bool {
    let switched = data
        .schedules
        .switches
        .iter()
        .any(|s| s.enabled && s.group == group);
    let rotated = data.grouping.configs.iter().any(|c| {
        let source = c.rotation.source_group.as_deref();
        c.rotation.enabled && (c.group == group || source == Some(group))
    });
    switched || rotated
}

impl Engine {
    /// Writes the accounts to `file`. Returns how many went in.
    pub async fn export_accounts(
        &self,
        file: PathBuf,
        ids: &[AccountId],
        password: SecretString,
        options: ExportOptions,
    ) -> Result<usize, EngineError> {
        if password.expose().is_empty() {
            return Err(ApiError::InvalidInput("The export needs a password.").into());
        }
        let records = self.store.read(|data| {
            ids.iter()
                .filter_map(|&id| store::find(data, id))
                .map(|record| {
                    let mut account = portable(&record.account);
                    if !options.cookies && private(&account.saved_target) {
                        account.saved_target = None;
                    }
                    // A job the old import did not understand may be a link.
                    if !options.cookies {
                        account.fields.remove("SavedJobId");
                    }
                    AccountRecord {
                        account,
                        cookie: record.cookie.clone().filter(|_| options.cookies),
                        password: record.password.clone().filter(|_| options.passwords),
                    }
                })
                .collect::<Vec<_>>()
        })?;
        if records.is_empty() {
            return Err(EngineError::NoSuchAccount);
        }
        let count = records.len();
        self.store
            .blocking(move |vault| vault.write_export(&file, &records, &password))
            .await??;
        Ok(count)
    }

    /// Reads an export file. Saves nothing.
    pub async fn preview_export(
        &self,
        file: PathBuf,
        password: SecretString,
    ) -> Result<ExportPreview, EngineError> {
        let records = self
            .store
            .blocking(move |vault| vault.read_export(&file, &password))
            .await??;
        let listed = self.store.read(|data| {
            records
                .iter()
                .map(|new| data.accounts.iter().any(|have| same_user(have, new)))
                .collect()
        })?;
        Ok(ExportPreview { records, listed })
    }

    /// Adds the chosen records in one save. Accounts that are already listed
    /// are not touched.
    pub async fn import_accounts(
        &self,
        records: Vec<AccountRecord>,
        keep_notes: bool,
    ) -> Result<ImportSummary, EngineError> {
        let _signing = self.signing.lock().await;
        self.change(|data| {
            let mut summary = ImportSummary {
                added: 0,
                skipped: 0,
            };
            for record in records {
                if data.accounts.iter().any(|have| same_user(have, &record)) {
                    summary.skipped += 1;
                    continue;
                }
                let mut account = portable(&record.account);
                if !keep_notes {
                    account.alias.clear();
                    account.description.clear();
                    account.fields.clear();
                }
                account.other_groups.retain(|g| !automated(data, g));
                if automated(data, &account.group) {
                    let plain = !automated(data, DEFAULT_GROUP);
                    account.group = if plain { DEFAULT_GROUP } else { IMPORTED }.to_owned();
                }
                if record.cookie.is_none() {
                    account.state = AccountState {
                        kind: StateKind::Expired,
                        reason: "No sign-in is saved for this account.".to_owned(),
                        since: None,
                    };
                }
                let password = record
                    .password
                    .filter(|_| data.settings.general.save_passwords);
                data.accounts.push(AccountRecord {
                    account,
                    cookie: record.cookie,
                    password,
                });
                summary.added += 1;
            }
            summary
        })
        .await
    }
}
