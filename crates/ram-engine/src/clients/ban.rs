//! Beta: asking before a launch whether the experience banned the account. Once
//! per account in ten minutes, and not at all for a while after a rate limit.
//! A check that fails lets the launch go on.

use std::collections::HashMap;
use std::time::Duration;

use ram_core::account::{JoinTarget, PlaceId};
use ram_core::{AccountId, ApiError, Credential, LaunchError};
use tokio::time::Instant;

use super::{Clients, lock};
use crate::Engine;

const ASK_AGAIN: Duration = Duration::from_secs(600);
/// Waited after a rate limit that names no time.
const LIMITED: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct State {
    asked: HashMap<AccountId, Asked>,
    held_until: Option<Instant>,
}

struct Asked {
    at: Instant,
    place: PlaceId,
    ban: Option<String>,
}

impl Engine {
    pub(super) async fn check_ban(
        &self,
        clients: &Clients,
        account: AccountId,
        who: &Credential,
        target: &JoinTarget,
    ) -> Result<(), LaunchError> {
        let place = match target {
            JoinTarget::Place { place }
            | JoinTarget::Server { place, .. }
            | JoinTarget::PrivateServer { place, .. } => *place,
            // The game is not known before the client follows.
            JoinTarget::FollowUser { .. } => return Ok(()),
        };
        let refused = |ban: &Option<String>| match ban {
            Some(reason) => Err(LaunchError::ExperienceBan(reason.clone())),
            None => Ok(()),
        };
        {
            let state = lock(&clients.bans);
            let now = Instant::now();
            if let Some(asked) = state.asked.get(&account)
                && now - asked.at < ASK_AGAIN
            {
                // The answer is about one place and is not carried to another.
                return if asked.place == place {
                    refused(&asked.ban)
                } else {
                    Ok(())
                };
            }
            if state.held_until.is_some_and(|until| now < until) {
                return Ok(());
            }
        }
        let answer = self.api.experience_ban(who, place).await;
        let mut state = lock(&clients.bans);
        let at = Instant::now();
        let ban = match answer {
            Ok(ban) => ban,
            // Never gone past: the launch stops and the user is asked.
            Err(error @ ApiError::ChallengeRequired { .. }) => {
                return Err(LaunchError::Api(error));
            }
            Err(error) => {
                tracing::warn!(%error, "the ban check failed, so the launch goes on");
                if let ApiError::RateLimited { retry_after } = error {
                    state.held_until = at.checked_add(retry_after.unwrap_or(LIMITED));
                }
                None
            }
        };
        let result = refused(&ban);
        state.asked.insert(account, Asked { at, place, ban });
        result
    }
}
