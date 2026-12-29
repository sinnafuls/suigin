use ram_core::history::{HistoryEntry, HistoryKind};
use ram_core::traits::VaultData;
use time::macros::datetime;

use super::{decode, encode};

fn entry() -> HistoryEntry {
    HistoryEntry {
        at: datetime!(2030-01-20 12:00 +2),
        account: None,
        kind: HistoryKind::Disconnected { code: Some(267) },
    }
}

#[test]
fn history_is_kept() {
    let data = VaultData {
        history: [entry()].into_iter().collect(),
        ..VaultData::default()
    };
    let opened = decode(&encode(&data).unwrap()).unwrap();
    assert_eq!(opened.history, data.history);
}

#[test]
fn a_file_without_it_opens_and_an_unknown_entry_is_left_out() {
    let plain = encode(&VaultData::default()).unwrap();
    let mut old: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    old.as_object_mut().unwrap().remove("history");
    let opened = decode(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(opened.history.is_empty() && opened.settings.general.keep_history);

    old["history"] = serde_json::json!([
        { "at": "2030-01-20T12:00:00Z", "account": null, "kind": "from_a_later_version" },
        entry(),
    ]);
    let opened = decode(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(
        opened.history.newest_first().collect::<Vec<_>>(),
        [&entry()]
    );
}
