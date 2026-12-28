//! Setting the UAC prompt to "never notify", and putting it back. Only ever on
//! the user's typed request; the values before are kept until then.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// The values under `HKLM\...\Policies\System`, and what "never notify" is.
pub const NEVER_NOTIFY: [(&str, u32); 3] = [
    ("ConsentPromptBehaviorAdmin", 0),
    ("EnableLUA", 1),
    ("PromptOnSecureDesktop", 0),
];

pub trait Policy {
    fn read(&self, name: &str) -> io::Result<Option<u32>>;
    /// `None` removes the value.
    fn write(&self, name: &str, value: Option<u32>) -> io::Result<()>;
}

/// One value that was changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub name: String,
    pub before: Option<u32>,
}

/// Changes what differs. The values before are written to `record` first. A
/// value that is no longer what Suigin set was chosen by somebody since, and is
/// the one to put back; the others keep the value recorded first.
pub fn never_notify(policy: &dyn Policy, record: &Path) -> io::Result<usize> {
    let mut changes: Vec<Change> = read_record(record)?;
    let mut wanted = Vec::new();
    for (name, value) in NEVER_NOTIFY {
        let before = policy.read(name)?;
        if before == Some(value) {
            continue;
        }
        match changes.iter_mut().find(|change| change.name == name) {
            Some(change) => change.before = before,
            None => changes.push(Change {
                name: name.to_owned(),
                before,
            }),
        }
        wanted.push((name, value));
    }
    if wanted.is_empty() {
        return Ok(0);
    }
    let aside = record.with_extension("tmp");
    fs::write(&aside, serde_json::to_vec(&changes)?)?;
    fs::File::options().write(true).open(&aside)?.sync_all()?;
    fs::rename(&aside, record)?;
    for &(name, value) in &wanted {
        policy.write(name, Some(value))?;
    }
    Ok(wanted.len())
}

fn read_record(record: &Path) -> io::Result<Vec<Change>> {
    match fs::read(record) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Puts back what [`never_notify`] changed. A value somebody set to something
/// else since is left as it is. The record goes once every value is back.
pub fn restore(policy: &dyn Policy, record: &Path) -> io::Result<usize> {
    let changes = read_record(record)?;
    let mut restored = 0;
    for change in &changes {
        let ours = NEVER_NOTIFY.iter().find(|(name, _)| *name == change.name);
        // Only the three values, whatever the record says.
        let Some(&(name, value)) = ours else { continue };
        if policy.read(name)? == Some(value) {
            policy.write(name, change.before)?;
            restored += 1;
        }
    }
    if !changes.is_empty() {
        fs::remove_file(record)?;
    }
    Ok(restored)
}

#[cfg(test)]
#[path = "uac_tests.rs"]
mod tests;
