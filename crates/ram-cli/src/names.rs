//! Finding what the user named. Names ignore case.

use ram_server::{AccountView, GroupView};

use crate::{Exit, Failure};

fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// By alias, username or user ID. A name that fits two accounts is not guessed.
pub(crate) fn account<'a>(
    accounts: &'a [AccountView],
    name: &str,
) -> Result<&'a AccountView, Failure> {
    let matches: Vec<_> = accounts
        .iter()
        .filter(|a| {
            !name.is_empty()
                && (same(&a.alias, name)
                    || same(&a.username, name)
                    || a.user_id.0.to_string() == name)
        })
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(Failure::new(
            Exit::NotFound,
            "no_such_account",
            format!("There is no account called \"{name}\"."),
            "Run `suigin list` to see the accounts.",
        )),
        many => {
            let list: Vec<_> = many
                .iter()
                .map(|a| {
                    format!(
                        "{} (alias \"{}\", user ID {})",
                        a.username, a.alias, a.user_id.0
                    )
                })
                .collect();
            Err(Failure::new(
                Exit::Usage,
                "ambiguous_name",
                format!("\"{name}\" matches several accounts: {}.", list.join("; ")),
                "Use the user ID.",
            ))
        }
    }
}

pub(crate) fn group<'a>(groups: &'a [GroupView], name: &str) -> Result<&'a GroupView, Failure> {
    let matches: Vec<_> = groups.iter().filter(|g| same(&g.name, name)).collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(Failure::new(
            Exit::NotFound,
            "no_such_group",
            format!("There is no group called \"{name}\"."),
            "Run `suigin group list` to see the groups.",
        )),
        many => {
            let list: Vec<_> = many
                .iter()
                .map(|g| format!("{} ({} accounts)", g.name, g.accounts.len()))
                .collect();
            Err(Failure::new(
                Exit::Usage,
                "ambiguous_name",
                format!("\"{name}\" matches several groups: {}.", list.join("; ")),
                "Rename one of them in Suigin.",
            ))
        }
    }
}
