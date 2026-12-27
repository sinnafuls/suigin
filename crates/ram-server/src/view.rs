//! What the API and the command line show. Private server codes are left out.

use std::collections::BTreeMap;

use ram_core::settings::{Session, SessionEntry};
use ram_core::{Account, AccountId, JobId, JoinTarget, PlaceId, PrivateCode, UserId};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Where a client goes, without the codes that grant entry to a private server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TargetView {
    Place { place: PlaceId },
    Server { place: PlaceId, job: JobId },
    PrivateServer { place: PlaceId },
    FollowUser { user: UserId },
}

impl From<&JoinTarget> for TargetView {
    fn from(target: &JoinTarget) -> Self {
        match *target {
            JoinTarget::Place { place } => Self::Place { place },
            JoinTarget::Server { place, job } => Self::Server { place, job },
            JoinTarget::PrivateServer { place, .. } => Self::PrivateServer { place },
            JoinTarget::FollowUser { user } => Self::FollowUser { user },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountView {
    pub id: AccountId,
    pub user_id: UserId,
    pub username: String,
    pub display_name: Option<String>,
    pub alias: String,
    pub description: String,
    pub group: String,
    pub fields: BTreeMap<String, String>,
    pub saved_target: Option<TargetView>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub last_used: Option<OffsetDateTime>,
}

impl From<&Account> for AccountView {
    fn from(account: &Account) -> Self {
        Self {
            id: account.id,
            user_id: account.user_id,
            username: account.username.clone(),
            display_name: account.display_name.clone(),
            alias: account.alias.clone(),
            description: account.description.clone(),
            group: account.group.clone(),
            fields: account.fields.clone(),
            saved_target: account.saved_target.as_ref().map(TargetView::from),
            last_used: account.last_used,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionEntryView {
    pub account: AccountId,
    pub target: TargetView,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionView {
    pub id: Uuid,
    pub name: String,
    pub entries: Vec<SessionEntryView>,
}

impl From<&Session> for SessionView {
    fn from(session: &Session) -> Self {
        let entry = |e: &SessionEntry| SessionEntryView {
            account: e.account,
            target: TargetView::from(&e.target),
        };
        Self {
            id: session.id,
            name: session.name.clone(),
            entries: session.entries.iter().map(entry).collect(),
        }
    }
}

/// A game to join, as a caller describes it. `private_server` is a secret, so
/// there is no `Debug`.
#[derive(Clone, Default)]
pub struct LaunchSpec {
    pub place: u64,
    pub job: Option<Uuid>,
    /// A private server link, share link or link code.
    pub private_server: Option<String>,
}

impl LaunchSpec {
    /// Fails with the reason when the parts do not fit together.
    pub fn target(&self) -> Result<JoinTarget, &'static str> {
        if self.place == 0 {
            return Err("A place ID is needed.");
        }
        let place = PlaceId(self.place);
        match (self.job, &self.private_server) {
            (Some(_), Some(_)) => Err("Give a server ID or a private server link, not both."),
            (Some(job), None) => Ok(JoinTarget::Server {
                place,
                job: JobId(job),
            }),
            (None, Some(link)) => {
                let link = link.trim();
                // A share link is resolved from the whole address.
                let code = match link.split_once("privateServerLinkCode=") {
                    Some((_, rest)) => rest.split(['&', '#']).next().unwrap_or_default(),
                    None => link,
                };
                if code.is_empty() {
                    return Err("The private server link is empty.");
                }
                Ok(JoinTarget::PrivateServer {
                    place,
                    link_code: PrivateCode(code.to_owned()),
                    access_code: None,
                })
            }
            (None, None) => Ok(JoinTarget::Place { place }),
        }
    }
}
