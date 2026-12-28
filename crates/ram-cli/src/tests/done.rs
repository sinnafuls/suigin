//! `done` and `undone`, on the file and through the app.

use ram_core::StateKind;

use super::*;

async fn state(engine: &Engine) -> StateKind {
    engine.accounts().unwrap()[0].state.kind
}

async fn saved_state(world: &World) -> StateKind {
    let engine = build(
        world.vault.clone(),
        world.api.clone(),
        world.launcher.clone(),
        world.processes.clone(),
        world.folder.path(),
    );
    engine.unlock(VaultKey::WindowsUser).await.unwrap();
    state(&engine).await
}

#[tokio::test(start_paused = true)]
async fn marks_an_account_on_the_file() {
    let world = World::new(None).await;
    let ran = world
        .run(&["done", "main", "--json"], With::default())
        .await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(ran.json()["account"], world.first.to_string());
    assert_eq!(ran.json()["done"], true);
    assert_eq!(saved_state(&world).await, StateKind::Done);
    let ran = world.run(&["undone", "1"], With::default()).await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert_eq!(saved_state(&world).await, StateKind::Ok);
    let unknown = world.run(&["done", "nobody"], With::default()).await;
    assert_eq!(unknown.code, 3, "{}", unknown.err);
}

#[tokio::test]
async fn marks_an_account_through_the_app() {
    let world = World::new(None).await;
    let app = world
        .app(&[ApiScope::ReadAccounts, ApiScope::EditAccounts])
        .await;
    let ran = world.run(&["done", "fake_one"], app.with()).await;
    assert_eq!(ran.code, 0, "{}", ran.err);
    assert!(ran.out.contains("fake_one: marked as done"), "{}", ran.out);
    drop(app);

    let app = world.app(&[ApiScope::ReadAccounts]).await;
    let refused = world.run(&["undone", "fake_one"], app.with()).await;
    assert_eq!(refused.code, 4, "{}", refused.err);
}
