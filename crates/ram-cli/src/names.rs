//! Finding what the user named. Names ignore case.

use ram_server::{AccountView, SessionView};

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

pub(crate) fn session<'a>(
    sessions: &'a [SessionView],
    name: &str,
) -> Result<&'a SessionView, Failure> {
    let matches: Vec<_> = sessions.iter().filter(|s| same(&s.name, name)).collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(Failure::new(
            Exit::NotFound,
            "no_such_session",
            format!("There is no session called \"{name}\"."),
            "Run `suigin session list` to see the sessions.",
        )),
        many => {
            let list: Vec<_> = many
                .iter()
                .map(|s| format!("{} ({} accounts)", s.name, s.entries.len()))
                .collect();
            Err(Failure::new(
                Exit::Usage,
                "ambiguous_name",
                format!("\"{name}\" matches several sessions: {}.", list.join("; ")),
                "Rename one of them in Suigin.",
            ))
        }
    }
}
