use ram_core::system::{ClientOverride, WatchOverride};

use super::*;

/// An account with every editable field away from its default.
fn own() -> Account {
    Account {
        group: "Alts".to_owned(),
        fps_cap: Some(30),
        priority: ProcessPriority::Low,
        client: ClientOverride {
            cpu_limit: Some(2),
            mute: Some(true),
        },
        follow_group_relaunch: false,
        watch: WatchOverride {
            skip_rules: true,
            skip_memory_scan: true,
        },
        ..Account::default()
    }
}

fn applied(form: Form, mut account: Account) -> Account {
    form.change().unwrap().apply(&mut account);
    account
}

#[test]
fn unchanged_fields_are_kept() {
    let account = own();
    assert_eq!(applied(Form::default(), account.clone()), account);
}

#[test]
fn set_fields_are_written() {
    let form = Form {
        group: Field::Set("  Farm ".to_owned()),
        fps_cap: Field::Set(" 60 ".to_owned()),
        priority: Some(ProcessPriority::AboveNormal),
        cpu_limit: Field::Set("0".to_owned()),
        mute: Some(Some(false)),
        follow_group_relaunch: Some(true),
        skip_rules: Some(false),
        skip_memory_scan: None,
    };
    let account = applied(form, own());
    assert_eq!(account.group, "Farm");
    assert_eq!(account.fps_cap, Some(60));
    assert_eq!(account.priority, ProcessPriority::AboveNormal);
    assert_eq!(account.client.cpu_limit, Some(0));
    assert_eq!(account.client.mute, Some(false));
    assert!(account.follow_group_relaunch);
    assert!(!account.watch.skip_rules);
    assert!(account.watch.skip_memory_scan);
}

#[test]
fn cleared_fields_follow_the_defaults_again() {
    let form = Form {
        group: Field::Clear,
        fps_cap: Field::Clear,
        priority: Some(ProcessPriority::default()),
        cpu_limit: Field::Clear,
        mute: Some(None),
        follow_group_relaunch: Some(true),
        skip_rules: Some(false),
        skip_memory_scan: Some(false),
    };
    let account = applied(form, own());
    let new = Account {
        id: account.id,
        ..Account::default()
    };
    assert_eq!(account, new);
}

#[test]
fn what_cannot_be_saved_says_why() {
    let typed = |text: &str| Field::Set(text.to_owned());
    for form in [
        Form {
            group: typed("  "),
            ..Form::default()
        },
        Form {
            group: typed(&"x".repeat(51)),
            ..Form::default()
        },
        Form {
            fps_cap: typed("0"),
            ..Form::default()
        },
        Form {
            fps_cap: typed(""),
            ..Form::default()
        },
        Form {
            cpu_limit: typed("two"),
            ..Form::default()
        },
        Form {
            cpu_limit: typed(""),
            ..Form::default()
        },
    ] {
        assert!(form.change().is_err(), "{form:?}");
    }
}
