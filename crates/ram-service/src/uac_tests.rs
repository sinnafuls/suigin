use std::cell::RefCell;
use std::collections::BTreeMap;

use super::*;

#[derive(Default)]
struct Fake(RefCell<BTreeMap<String, u32>>);

impl Policy for Fake {
    fn read(&self, name: &str) -> io::Result<Option<u32>> {
        Ok(self.0.borrow().get(name).copied())
    }
    fn write(&self, name: &str, value: Option<u32>) -> io::Result<()> {
        match value {
            Some(value) => self.0.borrow_mut().insert(name.to_owned(), value),
            None => self.0.borrow_mut().remove(name),
        };
        Ok(())
    }
}

fn fake(values: &[(&str, u32)]) -> Fake {
    let held = values.iter().map(|(n, v)| ((*n).to_owned(), *v)).collect();
    Fake(RefCell::new(held))
}

#[test]
fn uninstalling_puts_back_what_was_there_even_after_two_changes() {
    let folder = tempfile::tempdir().unwrap();
    let record = folder.path().join("uac.json");
    // One value differs, one is missing, one is already as wanted.
    let before = [("ConsentPromptBehaviorAdmin", 5), ("EnableLUA", 1)];
    let policy = fake(&before);
    assert_eq!(never_notify(&policy, &record).unwrap(), 2);
    assert_eq!(never_notify(&policy, &record).unwrap(), 0);
    for (name, value) in NEVER_NOTIFY {
        assert_eq!(policy.read(name).unwrap(), Some(value), "{name}");
    }
    assert_eq!(restore(&policy, &record).unwrap(), 2);
    assert_eq!(*policy.0.borrow(), *fake(&before).0.borrow());
    assert!(!record.exists());
    assert_eq!(restore(&policy, &record).unwrap(), 0);
}

#[test]
fn a_value_changed_since_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let record = folder.path().join("uac.json");
    let policy = fake(&[
        ("ConsentPromptBehaviorAdmin", 5),
        ("PromptOnSecureDesktop", 1),
    ]);
    never_notify(&policy, &record).unwrap();
    policy.write("ConsentPromptBehaviorAdmin", Some(2)).unwrap();
    restore(&policy, &record).unwrap();
    assert_eq!(policy.read("ConsentPromptBehaviorAdmin").unwrap(), Some(2));
    assert_eq!(policy.read("PromptOnSecureDesktop").unwrap(), Some(1));
    assert_eq!(policy.read("EnableLUA").unwrap(), None);
}

#[test]
fn what_an_administrator_chose_since_is_what_comes_back() {
    let folder = tempfile::tempdir().unwrap();
    let record = folder.path().join("uac.json");
    let name = "ConsentPromptBehaviorAdmin";
    let policy = fake(&[(name, 5), ("EnableLUA", 1), ("PromptOnSecureDesktop", 1)]);
    never_notify(&policy, &record).unwrap();
    policy.write(name, Some(2)).unwrap();
    never_notify(&policy, &record).unwrap();
    restore(&policy, &record).unwrap();
    assert_eq!(policy.read(name).unwrap(), Some(2));
    assert_eq!(policy.read("PromptOnSecureDesktop").unwrap(), Some(1));
}

#[test]
fn nothing_changes_when_the_values_before_cannot_be_kept() {
    let folder = tempfile::tempdir().unwrap();
    let policy = fake(&[("ConsentPromptBehaviorAdmin", 5)]);
    let record = folder.path().join("missing").join("uac.json");
    assert!(never_notify(&policy, &record).is_err());
    assert_eq!(policy.read("ConsentPromptBehaviorAdmin").unwrap(), Some(5));
}
