//! Exporting chosen accounts and importing them elsewhere.

use std::path::PathBuf;

use ram_core::account::{JoinTarget, PrivateCode};
use ram_core::{PlaceId, StateKind};

use super::*;
use crate::ExportOptions;

const ALL: ExportOptions = ExportOptions {
    cookies: true,
    passwords: true,
};

fn file() -> PathBuf {
    PathBuf::from("fake.suigin")
}

fn password() -> SecretString {
    "FAKE-EXPORT-PASSWORD".into()
}

async fn prepared() -> (Rig, AccountId) {
    let rig = Rig::new().await;
    let id = rig.add("FAKE-COOKIE-1").await;
    let private = JoinTarget::PrivateServer {
        place: PlaceId(1),
        link_code: PrivateCode("FAKE-LINK".to_owned()),
        access_code: None,
    };
    rig.engine
        .edit_account(id, |account| {
            account.alias = "Bank".to_owned();
            account.saved_target = Some(private);
            account.relaunch.enabled = true;
            let link = "FAKE-LINK".to_owned();
            account.fields.insert("SavedJobId".to_owned(), link);
        })
        .await
        .unwrap();
    (rig, id)
}

#[tokio::test]
async fn secrets_go_only_when_asked_for() {
    let (rig, id) = prepared().await;
    let engine = &rig.engine;
    engine
        .export_accounts(file(), &[id], password(), ExportOptions::default())
        .await
        .unwrap();
    let preview = engine.preview_export(file(), password()).await.unwrap();
    assert_eq!(preview.listed, [true]);
    let record = &preview.records[0];
    assert!(record.cookie.is_none() && record.password.is_none());
    assert_eq!(record.account.saved_target, None);
    assert!(record.account.fields.is_empty());
    assert!(!record.account.relaunch.enabled);

    engine
        .export_accounts(file(), &[id], password(), ALL)
        .await
        .unwrap();
    let preview = engine.preview_export(file(), password()).await.unwrap();
    assert!(preview.records[0].cookie.is_some());
    assert!(preview.records[0].account.saved_target.is_some());
    assert!(!format!("{preview:?}").contains("FAKE-COOKIE"));
    assert!(!format!("{preview:?}").contains("FAKE-LINK"));

    let wrong = engine.preview_export(file(), "no".into()).await;
    let error = wrong.unwrap_err();
    assert!(!format!("{error} {error:?}").contains("FAKE"));
    let empty = engine.export_accounts(file(), &[id], "".into(), ALL).await;
    assert!(empty.is_err());
}

#[tokio::test]
async fn import_adds_only_new_accounts_and_no_automation() {
    let (rig, id) = prepared().await;
    let second = rig.add("FAKE-COOKIE-2").await;
    let engine = &rig.engine;
    engine
        .edit_account(second, |account| account.protected = true)
        .await
        .unwrap();
    engine
        .export_accounts(file(), &[id, second], password(), ALL)
        .await
        .unwrap();
    engine.remove_accounts(&[second]).await.unwrap();
    engine
        .edit_account(id, |account| account.alias = "Kept".to_owned())
        .await
        .unwrap();

    let preview = engine.preview_export(file(), password()).await.unwrap();
    assert_eq!(preview.listed, [true, false]);
    let done = engine
        .import_accounts(preview.records, false)
        .await
        .unwrap();
    assert_eq!((done.added, done.skipped), (1, 1));
    let accounts = engine.accounts().unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].alias, "Kept");
    assert!(accounts[0].relaunch.enabled);
    let added = &accounts[1];
    assert!(added.skip_auto_refresh && !added.follow_group_relaunch);
    assert!(added.protected);
    assert_eq!(added.state.kind, StateKind::Ok);
    assert_eq!(rig.saved_cookie(added.id).as_deref(), Some("FAKE-COOKIE-2"));
}
