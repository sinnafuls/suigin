//! Why Roblox refuses a sign-in, and adding an account whose cookie it refuses.

use ram_core::moderation::Moderation;
use ram_core::roblox::User;
use ram_core::{
    Account, AccountId, AccountRecord, AccountState, ApiError, Credential, SecretString,
    SessionCheck, StateKind, UserId,
};
use time::UtcOffset;

use crate::{Engine, EngineError, belongs_to, set_user, store};

/// A refused cookie and the account the user says it is.
#[derive(Clone, Debug)]
pub struct Refused {
    /// [`StateKind::Moderated`] or [`StateKind::Expired`].
    pub kind: StateKind,
    pub user: User,
    pub moderation: Moderation,
}

fn listed() -> EngineError {
    ApiError::InvalidInput("That account is already in your list.").into()
}

impl Engine {
    /// What can be learned about a refused account. Anything Roblox does not
    /// answer is left unsaid. The cookie is sent only with `who`.
    async fn ask_moderation(&self, who: Option<&Credential>, user: UserId) -> Moderation {
        let mut said = match who {
            Some(who) => self.api.moderation(who).await.unwrap_or_default(),
            None => Moderation::default(),
        };
        said.banned = match user.0 {
            0 => None,
            _ => self.api.is_banned(user).await.ok().flatten(),
        };
        said
    }

    /// Records, in memory only, why the account is refused. The caller saves.
    pub(crate) async fn note_moderation(
        &self,
        who: &Credential,
        kind: StateKind,
    ) -> Result<(), EngineError> {
        let (user, proxied) = self.store.read(|data| {
            let record = store::find(data, who.account);
            let user = record.map(|r| r.account.user_id);
            (user.unwrap_or(UserId(0)), data.settings.proxies.on())
        })?;
        // With checks sent through proxies, the cookie must not go direct.
        let with_cookie = kind == StateKind::Moderated && !proxied;
        let said = self.ask_moderation(with_cookie.then_some(who), user).await;
        if said == Moderation::default() {
            return Ok(());
        }
        self.store.stage(|data| {
            let record = store::find_mut(data, who.account)?;
            let same = record.cookie.as_ref()?.expose() == who.cookie.expose();
            same.then(|| {
                let account = &mut record.account;
                account.moderation.get_or_insert_default().learn(said);
            })
        })?;
        Ok(())
    }

    /// Looks up the account a refused cookie is said to be for. Saves nothing.
    pub async fn look_up_refused(
        &self,
        cookie: &SecretString,
        kind: StateKind,
        name: &str,
    ) -> Result<Refused, EngineError> {
        let user = self.api.find_user(name).await?;
        let (known, proxied) = self.store.read(|data| {
            let mut all = data.accounts.iter();
            let known = all.any(|r| belongs_to(&r.account, &user));
            (known, data.settings.proxies.on())
        })?;
        if known {
            return Err(listed());
        }
        let who = Credential {
            account: AccountId::random(),
            cookie: cookie.clone(),
        };
        // As above: not sent direct beside checks that go through proxies.
        let with_cookie = (kind == StateKind::Moderated && !proxied).then_some(&who);
        let moderation = self.ask_moderation(with_cookie, user.id).await;
        Ok(Refused {
            kind,
            user,
            moderation,
        })
    }

    /// Adds an account with a cookie Roblox refuses, marked so that it is not
    /// launched. Only for the user's explicit request. An account that is
    /// already listed keeps the sign-in it has.
    pub async fn add_refused(
        &self,
        found: Refused,
        cookie: SecretString,
        password: Option<SecretString>,
    ) -> Result<AccountId, EngineError> {
        let error = match found.kind {
            StateKind::Moderated => ApiError::Moderated,
            StateKind::Expired => ApiError::SessionExpired,
            _ => return Err(ApiError::InvalidInput("Roblox did not refuse that cookie.").into()),
        };
        let _signing = self.signing.lock().await;
        let now = self.clock.wall().to_offset(UtcOffset::UTC);
        self.change(|data| {
            if data
                .accounts
                .iter()
                .any(|r| belongs_to(&r.account, &found.user))
            {
                return Err(listed());
            }
            let reason = AccountState::told_by(&error).map_or("", |(_, reason)| reason);
            let mut account = Account {
                state: AccountState {
                    kind: found.kind,
                    reason: reason.to_owned(),
                    since: Some(now),
                },
                last_check: Some(SessionCheck {
                    at: now,
                    reason: reason.to_owned(),
                }),
                moderation: Some(found.moderation).filter(|m| *m != Moderation::default()),
                ..Account::default()
            };
            set_user(&mut account, found.user);
            let id = account.id;
            let password = password.filter(|_| data.settings.general.save_passwords);
            data.accounts.push(AccountRecord {
                account,
                cookie: Some(cookie),
                password,
            });
            Ok(id)
        })
        .await?
    }
}
