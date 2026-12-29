//! Place list files and the list for all accounts.

use ram_core::schedule::ListOwner;

use super::*;
use crate::clients::schedules::target_of;

#[tokio::test]
async fn an_import_only_adds_and_a_bad_file_changes_nothing() {
    let rig = Rig::new(true).await;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("places.json");
    let owner = ListOwner::Global;
    rig.engine.add_places(&owner, vec![place(1)]).await.unwrap();
    for text in ["nonsense", r#"{"version":9,"places":[{"place":2}]}"#] {
        std::fs::write(&file, text).unwrap();
        assert!(rig.engine.import_places(&owner, &file).await.is_err());
    }
    let before = rig.engine.schedules().unwrap();
    assert_eq!(before.list(&owner).unwrap().places.len(), 1);

    let text = r#"{"version":1,"wrap":true,"places":[{"place":2},{"place":0}]}"#;
    std::fs::write(&file, text).unwrap();
    let read = rig.engine.import_places(&owner, &file).await.unwrap();
    assert_eq!((read.added, read.bad), (1, vec![2]));
    let list = rig
        .engine
        .schedules()
        .unwrap()
        .list(&owner)
        .unwrap()
        .clone();
    assert_eq!(list.places.len(), 2);
    assert!(!list.wrap, "a list with places kept its own setting");

    assert_eq!(rig.engine.export_places(&owner, &file).await.unwrap(), 0);
    let other = ListOwner::Account(rig.first);
    let read = rig.engine.import_places(&other, &file).await.unwrap();
    assert_eq!(read.added, 2);
}

#[tokio::test]
async fn the_list_for_all_accounts_is_behind_the_others_and_keeps_its_place() {
    let vault = Arc::new(MemoryVault::default());
    let rig = Rig::on(vault.clone(), true).await;
    let global = ListOwner::Global;
    rig.engine
        .add_places(&global, vec![place(1), place(2)])
        .await
        .unwrap();
    rig.engine.set_list_wrap(&global, true).await.unwrap();
    rig.engine.skip_place(&global).await.unwrap();
    rig.engine
        .edit_account(rig.first, |a| a.saved_target = Some(place(9)))
        .await
        .unwrap();
    rig.engine
        .edit_account(rig.second, |a| a.saved_target = Some(place(9)))
        .await
        .unwrap();
    let own = ListOwner::Account(rig.second);
    rig.engine.add_places(&own, vec![place(3)]).await.unwrap();

    let kept = rig.engine.schedules().unwrap();
    let kept = kept.list(&global).unwrap();
    assert_eq!((kept.at, kept.wrap), (1, true));
    assert_eq!(kept.current(), Ok(1));
    let first = rig.engine.list_account(&global).unwrap();
    assert_eq!(first, Some(rig.first));
    assert_eq!(target(&rig, rig.first), Some(place(2)));
    assert_eq!(target(&rig, rig.second), Some(place(3)));

    let grouped = ListOwner::Group("Default".to_owned());
    rig.engine
        .add_places(&grouped, vec![place(4)])
        .await
        .unwrap();
    assert_eq!(target(&rig, rig.first), Some(place(4)));
    assert_eq!(target(&rig, rig.second), Some(place(3)));
}

fn target(rig: &Rig, account: AccountId) -> Option<JoinTarget> {
    let read = |data: &_| target_of(data, account, "Default", None);
    rig.engine.store.read(read).unwrap()
}
