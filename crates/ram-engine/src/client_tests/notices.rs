use ram_core::history::{ClosedFor, HistoryKind, LaunchFailure};
use ram_core::settings::NotificationSettings;

use super::*;
use crate::notify_more::{Happened, Repeats};

fn all_on() -> NotificationSettings {
    NotificationSettings {
        on_disconnect: false,
        on_launch_failed: true,
        on_watcher_closed: true,
        on_rejoin_gave_up: true,
        on_rotation: true,
        on_group_finished: true,
        on_goal_met: true,
        ..NotificationSettings::default()
    }
}

fn every(rig: &Rig) -> [Happened; 6] {
    let first = Some(rig.first);
    let why = LaunchFailure::from(&LaunchError::ExperienceBan("FAKE-SECRET-REASON".into()));
    let relaunch = false;
    [
        Happened::Noted(first, HistoryKind::LaunchFailed { why, relaunch }),
        Happened::Noted(
            first,
            HistoryKind::WatcherClosed {
                rule: ClosedFor::NotResponding,
            },
        ),
        Happened::Noted(first, HistoryKind::RejoinGaveUp { attempts: 5 }),
        Happened::Noted(first, HistoryKind::Rotated { to: rig.second }),
        Happened::GroupFinished("farm".into()),
        Happened::Noted(first, HistoryKind::GoalMet),
    ]
}

#[tokio::test]
async fn each_is_off_until_asked_for_and_names_no_hidden_user() {
    let rig = Rig::new(false).await;
    let off = NotificationSettings::default();
    let mut settings = rig.engine.settings().unwrap();
    settings.general.hide_usernames = true;
    rig.engine.set_settings(settings).await.unwrap();
    for happened in every(&rig) {
        assert_eq!(rig.engine.words_for(&happened, &off), None);
        let (_, text) = rig.engine.words_for(&happened, &all_on()).unwrap();
        for secret in ["FAKE-SECRET-REASON", "FAKE-COOKIE", "fake_one", "fake_two"] {
            assert!(!text.contains(secret), "{text}");
        }
    }
}

#[test]
fn the_same_message_is_held_back_for_a_while() {
    let account = Some(AccountId::random());
    let at = std::time::Duration::from_secs;
    let mut repeats = Repeats::default();
    assert!(repeats.lets_through(account, "one", at(0)));
    assert!(!repeats.lets_through(account, "one", at(599)));
    assert!(repeats.lets_through(account, "two", at(599)));
    assert!(repeats.lets_through(Some(AccountId::random()), "one", at(599)));
    assert!(repeats.lets_through(account, "one", at(600)));
}

#[tokio::test]
async fn the_last_account_marked_done_finishes_its_group() {
    let rig = Rig::new(false).await;
    let mut happened = rig.engine.history_state.happened.subscribe();
    let mut groups = move || {
        std::iter::from_fn(|| happened.try_recv().ok())
            .filter_map(|h| match h {
                Happened::GroupFinished(group) => Some(group),
                Happened::Noted(..) => None,
            })
            .collect::<Vec<_>>()
    };
    rig.engine.set_done(&[rig.first], true).await.unwrap();
    assert!(groups().is_empty());
    rig.engine.set_done(&[rig.second], true).await.unwrap();
    assert_eq!(groups(), [ram_core::account::DEFAULT_GROUP]);
}

#[tokio::test]
async fn an_asked_for_notice_goes_out_once() {
    let rig = Rig::new(false).await;
    let told = Arc::new(FakeNotifier::default());
    rig.engine.notify_with(told.clone());
    let mut settings = rig.engine.settings().unwrap();
    settings.notifications.on_goal_met = true;
    rig.engine.set_settings(settings).await.unwrap();
    rig.engine.note(rig.first, HistoryKind::GoalMet);
    rig.engine.note(rig.first, HistoryKind::GoalMet);
    let sent = async {
        while told.0.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), sent)
        .await
        .unwrap();
    assert_eq!(*told.0.lock().unwrap(), ["fake_one: The goal was met."]);
}
