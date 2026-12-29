//! More launches than the engine keeps events for.

use super::*;

#[tokio::test(start_paused = true)]
async fn ctrl_c_ends_a_very_large_group() {
    let world = World::new(None).await;
    let mut data = world.vault.open(&VaultKey::WindowsUser).unwrap();
    let like = data.accounts[0].clone();
    for number in 0..1_100 {
        let mut record = like.clone();
        record.account.id = AccountId::random();
        record.account.user_id = ram_core::UserId(1_000 + number);
        record.account.username = format!("extra_{number}");
        let config = data.grouping.config_mut("Farm");
        let target = config.places[&world.second].clone();
        config.places.insert(record.account.id, target);
        data.accounts.push(record);
    }
    world.vault.save(&data, &VaultKey::WindowsUser).unwrap();
    let with = With {
        interrupt: Some(Duration::ZERO),
        ..With::default()
    };

    let run = world.run(&["group", "launch", "Farm"], with);

    let ran = tokio::time::timeout(Duration::from_secs(3_600), run).await;
    let Ok(ran) = ran else {
        unreachable!("still waiting an hour after Ctrl+C");
    };
    // Every account is reported, those whose events were lost included.
    assert_eq!(ran.out.lines().count(), 1_102, "{}", ran.err);
}
