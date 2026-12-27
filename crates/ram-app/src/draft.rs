//! An account being edited in the side panel.

use std::collections::BTreeMap;

use ram_core::account::{DEFAULT_GROUP, MAX_ALIAS_CHARS, MAX_DESCRIPTION_CHARS};
use ram_core::{Account, AccountId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Values {
    pub alias: String,
    pub description: String,
    pub group: String,
    pub fields: Vec<(String, String)>,
}

impl Values {
    fn of(account: &Account) -> Self {
        Self {
            alias: account.alias.clone(),
            description: account.description.clone(),
            group: account.group.clone(),
            fields: account.fields.clone().into_iter().collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Draft {
    pub id: AccountId,
    pub original: Values,
    pub now: Values,
}

/// Only what the user changed, so that nothing else is overwritten.
#[derive(Clone, Debug, Default)]
pub(crate) struct Edit {
    alias: Option<String>,
    description: Option<String>,
    group: Option<String>,
    fields: Option<BTreeMap<String, String>>,
}

impl Edit {
    pub fn apply(self, account: &mut Account) {
        if let Some(alias) = self.alias {
            account.alias = alias;
        }
        if let Some(description) = self.description {
            account.description = description;
        }
        if let Some(group) = self.group {
            account.group = group;
        }
        if let Some(fields) = self.fields {
            account.fields = fields;
        }
    }
}

impl Draft {
    pub fn new(account: &Account) -> Self {
        let values = Values::of(account);
        Self {
            id: account.id,
            original: values.clone(),
            now: values,
        }
    }

    pub fn is_changed(&self) -> bool {
        self.original != self.now
    }

    /// The changes to save, or why they cannot be.
    pub fn edit(&self) -> Result<Edit, String> {
        let (old, new) = (&self.original, &self.now);
        let mut edit = Edit::default();
        if new.alias != old.alias {
            if new.alias.chars().count() > MAX_ALIAS_CHARS {
                return Err(format!(
                    "The alias can have at most {MAX_ALIAS_CHARS} characters."
                ));
            }
            edit.alias = Some(new.alias.clone());
        }
        if new.description != old.description {
            if new.description.chars().count() > MAX_DESCRIPTION_CHARS {
                return Err(format!(
                    "The description can have at most {MAX_DESCRIPTION_CHARS} characters."
                ));
            }
            edit.description = Some(new.description.clone());
        }
        if new.group != old.group {
            let group = new.group.trim();
            let group = if group.is_empty() {
                DEFAULT_GROUP
            } else {
                group
            };
            edit.group = Some(group.to_owned());
        }
        if new.fields != old.fields {
            let mut fields = BTreeMap::new();
            for (name, value) in &new.fields {
                let name = name.trim();
                if name.is_empty() {
                    if value.is_empty() {
                        continue;
                    }
                    return Err("Give every custom field a name.".to_owned());
                }
                if fields.insert(name.to_owned(), value.clone()).is_some() {
                    return Err(format!("Two custom fields are called {name}."));
                }
            }
            edit.fields = Some(fields);
        }
        Ok(edit)
    }
}
