//! Nothing done unattended closes, starts or removes a protected account.

use std::time::Duration as Span;

use ram_core::account::DEFAULT_GROUP;
use ram_core::clock::Now;
use ram_core::groups::GroupRotation;
use ram_core::memory::Marker;
use ram_core::mock::MockScanner;
use ram_core::{AccountState, StateKind};

use super::*;

/// Both clocks moved on together.
fn at(seconds: u64) -> Now {
    Now {
        steady: Span::from_secs(1_000_000 + seconds),
        local: NOW + Duration::seconds(seconds as i64),
    }
}

async fn protect(rig: &Rig, account: AccountId) {
    rig.engine
        .edit_account(account, |a| a.protected = true)
        .await
        .unwrap();
}

async fn mark(rig: &Rig, account: AccountId, kind: StateKind) {
    rig.engine
        .edit_account(account, |a| {
            a.state = AccountState {
                kind,
                ..AccountState::default()
            };
        })
        .await
        .unwrap();
}

fn launched(rig: &Rig) -> Vec<AccountId> {
    let all = rig.launcher.launched.lock().unwrap();
    all.iter().map(|(id, _)| *id).collect()
}

fn closed(rig: &Rig) -> Vec<ProcessKey> {
    rig.processes.closed.lock().unwrap().clone()
}

#[tokio::test]
async fn no_close_rule_or_timed_restart_touches_it() {
    let mut rig = Rig::new(true).await;
    rig.relaunch_policy(rig.first, 5).await;
    let process = rig.launch(rig.first).await;
    protect(&rig, rig.first).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.watch.timed_close = true;
    settings.watch.timed_close_after = Span::from_secs(120);
    settings.watch.restart_every_hours = Some(1);
    rig.engine.set_settings(settings).await.unwrap();
    rig.engine
        .edit_account(rig.first, |a| {
            a.restart = ram_core::instance::RestartOverride::Hours(1);
        })
        .await
        .unwrap();
    rig.watch(0, 7200).await;
    assert!(closed(&rig).is_empty());
    // And a client that is lost stays lost.
    rig.kill(process);
    for second in [7230, 7500, 8000] {
        rig.engine.scan(at(second)).await.unwrap();
    }
    assert_eq!(launched(&rig), [rig.first]);
}

#[tokio::test]
async fn a_group_launch_leaves_it_out() {
    let mut rig = Rig::new(true).await;
    for account in [rig.first, rig.second] {
        rig.engine
            .edit_account(account, |a| a.saved_target = Some(place(1234)))
            .await
            .unwrap();
    }
    protect(&rig, rig.first).await;
    assert_eq!(rig.engine.launch_group(DEFAULT_GROUP).unwrap(), 1);
    rig.outcome(rig.second).await;
    assert_eq!(launched(&rig), [rig.second]);
}

#[tokio::test]
async fn a_finished_one_is_neither_removed_nor_closed() {
    let mut rig = Rig::new(true).await;
    rig.engine.run_timed_switches();
    let process = rig.launch(rig.first).await;
    protect(&rig, rig.first).await;
    let mut settings = rig.engine.settings().unwrap();
    settings.general.remove_finished = true;
    rig.engine.set_settings(settings).await.unwrap();
    mark(&rig, rig.first, StateKind::Done).await;
    for _ in 0..3 {
        rig.engine.scan(NOW).await.unwrap();
    }
    assert!(closed(&rig).is_empty(), "{process:?}");
    assert_eq!(rig.engine.accounts().unwrap().len(), 2);
    assert!(
        rig.engine
            .remove_finished(&[rig.first])
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn rotation_neither_replaces_it_nor_picks_it() {
    for protected_is_done in [true, false] {
        let mut rig = Rig::new(true).await;
        rig.engine.run_timed_switches();
        let mut config = rig
            .engine
            .grouping()
            .unwrap()
            .config_or_default(DEFAULT_GROUP);
        config.rotation = GroupRotation {
            enabled: true,
            source_group: None,
            done_group: Some("Done".into()),
        };
        rig.engine.save_group_config(config).await.unwrap();
        rig.launch(rig.first).await;
        protect(
            &rig,
            if protected_is_done {
                rig.first
            } else {
                rig.second
            },
        )
        .await;
        rig.engine.scan(NOW).await.unwrap();
        rig.engine.set_done(&[rig.first], true).await.unwrap();
        for _ in 0..3 {
            rig.engine.scan(NOW).await.unwrap();
        }
        tokio::task::yield_now().await;
        assert_eq!(launched(&rig), [rig.first]);
        assert_eq!(closed(&rig).len(), usize::from(!protected_is_done));
    }
}

#[tokio::test]
async fn the_timed_switch_neither_closes_nor_starts_it() {
    for protected in [0, 1] {
        let mut rig = Rig::new(true).await;
        rig.engine.run_timed_switches();
        let mut settings = rig.engine.settings().unwrap();
        settings.watch.scan_interval = Span::from_secs(600);
        rig.engine.set_settings(settings).await.unwrap();
        for account in [rig.first, rig.second] {
            rig.engine
                .edit_account(account, |a| a.saved_target = Some(place(1234)))
                .await
                .unwrap();
        }
        rig.launch(rig.first).await;
        protect(&rig, [rig.first, rig.second][protected]).await;
        rig.engine
            .set_group_switch(DEFAULT_GROUP, true, 1)
            .await
            .unwrap();
        for turn in 0..=12 {
            let now = Now {
                steady: Span::from_secs(turn * 600),
                local: NOW,
            };
            rig.engine.scan(now).await.unwrap();
        }
        assert!(closed(&rig).is_empty(), "{protected}");
        assert_eq!(launched(&rig), [rig.first], "{protected}");
        if protected == 0 {
            assert!(rig.engine.switch_now(DEFAULT_GROUP).await.is_err());
            assert!(closed(&rig).is_empty());
        }
    }
}

#[tokio::test]
async fn its_client_is_not_read_for_messages() {
    let mut rig = Rig::new(true).await;
    let scanner = Arc::new(MockScanner::default());
    assert!(rig.engine.set_scanner(scanner.clone()));
    let mut settings = rig.engine.settings().unwrap();
    settings.memory.enabled = true;
    settings.memory.notice_accepted = true;
    rig.engine.set_settings(settings).await.unwrap();
    let process = rig.launch(rig.first).await;
    protect(&rig, rig.first).await;
    rig.engine.scan(NOW).await.unwrap();
    scanner
        .found
        .lock()
        .unwrap()
        .insert(process, Marker::Banned);
    rig.engine.scan_memory().await.unwrap();
    assert!(scanner.scanned.lock().unwrap().is_empty());
    assert!(closed(&rig).is_empty());
}
