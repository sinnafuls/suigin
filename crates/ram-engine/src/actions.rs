//! Calls to Roblox made as one of the accounts.
//!
//! Front ends name the account; the cookie stays in here.

use ram_core::roblox::{
    FollowPrivacy, GameServer, JoinProbe, Outfit, Page, PinState, PrivateServer, ServerOrder, User,
    WearResult,
};
use ram_core::{
    AccountId, ApiError, Credential, Event, JobId, PlaceId, SecretString, SessionHealth,
    UniverseId, UserId,
};

use crate::{Engine, EngineError, store};

type Answer<T> = Result<T, EngineError>;

impl Engine {
    /// Shows an expired session, or what else an error says about the account,
    /// as soon as any call finds it.
    pub(crate) async fn seen<T>(&self, who: &Credential, answer: Result<T, ApiError>) -> Answer<T> {
        if let Err(error) = &answer {
            if matches!(error, ApiError::SessionExpired) {
                self.emit(Event::Health {
                    account: who.account,
                    health: SessionHealth::Expired,
                });
            }
            self.note_error(who, error).await;
        }
        Ok(answer?)
    }

    fn maybe(&self, account: Option<AccountId>) -> Answer<Option<Credential>> {
        account.map(|id| self.store.credential(id)).transpose()
    }

    /// The raw cookie, for the account's browser window, or for showing it
    /// after the user confirmed or a caller proved the right to read it.
    pub fn reveal_cookie(&self, id: AccountId) -> Answer<SecretString> {
        Ok(self.store.credential(id)?.cookie)
    }

    /// The saved password, for copying after the user confirmed.
    pub fn reveal_password(&self, id: AccountId) -> Answer<Option<SecretString>> {
        self.store
            .read(|data| store::find(data, id).map(|r| r.password.clone()))?
            .ok_or(EngineError::NoSuchAccount)
    }

    // ------------------------------------------------------------- servers

    pub async fn servers(
        &self,
        viewer: Option<AccountId>,
        place: PlaceId,
        order: ServerOrder,
        cursor: Option<&str>,
    ) -> Answer<Page<GameServer>> {
        let who = self.maybe(viewer)?;
        Ok(self.api.servers(who.as_ref(), place, order, cursor).await?)
    }

    pub async fn private_servers(
        &self,
        id: AccountId,
        place: PlaceId,
        cursor: Option<&str>,
    ) -> Answer<Page<PrivateServer>> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.private_servers(&who, place, cursor).await)
            .await
    }

    /// A free private server of a game, for the account. Only for a person who
    /// just confirmed it: no schedule, session or caller of the API may.
    pub async fn create_private_server(
        &self,
        id: AccountId,
        universe: UniverseId,
        name: &str,
    ) -> Answer<()> {
        let who = self.store.credential(id)?;
        let answer = self.api.create_private_server(&who, universe, name).await;
        self.seen(&who, answer).await
    }

    /// A new join code for one of the account's private servers, so old links
    /// stop working. The new link or code, when Roblox sends one, is a secret.
    pub async fn renew_join_code(
        &self,
        id: AccountId,
        server: u64,
    ) -> Answer<Option<SecretString>> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.renew_join_code(&who, server).await)
            .await
    }

    pub async fn probe_server(
        &self,
        id: AccountId,
        place: PlaceId,
        job: JobId,
    ) -> Answer<JoinProbe> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.probe_server(&who, place, job).await)
            .await
    }

    /// Slow: reads the server list page by page.
    pub async fn find_player(
        &self,
        viewer: Option<AccountId>,
        place: PlaceId,
        user: UserId,
    ) -> Answer<Option<GameServer>> {
        let who = self.maybe(viewer)?;
        Ok(self.api.find_player(who.as_ref(), place, user).await?)
    }

    // ------------------------------------------------------- account tools

    pub async fn pin_state(&self, id: AccountId) -> Answer<PinState> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.pin_state(&who).await).await
    }

    pub async fn unlock_pin(&self, id: AccountId, pin: &SecretString) -> Answer<()> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.unlock_pin(&who, pin).await).await
    }

    /// Also saves the new password if the old one was saved, or if saving
    /// passwords is on.
    pub async fn change_password(
        &self,
        id: AccountId,
        current: &SecretString,
        new: SecretString,
    ) -> Answer<()> {
        let who = self.store.credential(id)?;
        let answer = self.api.change_password(&who, current, &new).await;
        let cookie = self.seen(&who, answer).await?;
        self.change(|data| {
            let keep = data.settings.general.save_passwords;
            if let Some(record) = store::find_mut(data, id) {
                if let Some(cookie) = cookie {
                    record.cookie = Some(cookie);
                }
                if keep || record.password.is_some() {
                    record.password = Some(new);
                }
            }
        })
        .await
    }

    pub async fn change_email(
        &self,
        id: AccountId,
        password: &SecretString,
        email: &str,
    ) -> Answer<()> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.change_email(&who, password, email).await)
            .await
    }

    pub async fn set_follow_privacy(&self, id: AccountId, value: FollowPrivacy) -> Answer<()> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.set_follow_privacy(&who, value).await)
            .await
    }

    pub async fn set_display_name(&self, id: AccountId, name: &str) -> Answer<()> {
        let who = self.store.credential(id)?;
        let user = self
            .store
            .read(|data| store::find(data, id).map(|r| r.account.user_id))?
            .ok_or(EngineError::NoSuchAccount)?;
        self.seen(&who, self.api.set_display_name(&who, user, name).await)
            .await?;
        self.edit_account(id, |a| a.display_name = Some(name.to_owned()))
            .await
    }

    pub async fn send_friend_request(&self, id: AccountId, to: UserId) -> Answer<()> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.send_friend_request(&who, to).await)
            .await
    }

    pub async fn set_blocked(&self, id: AccountId, user: UserId, blocked: bool) -> Answer<()> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.set_blocked(&who, user, blocked).await)
            .await
    }

    pub async fn blocked_users(&self, id: AccountId) -> Answer<Vec<User>> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.blocked_users(&who).await).await
    }

    pub async fn outfits(&self, user: UserId) -> Answer<Vec<Outfit>> {
        Ok(self.api.outfits(user).await?)
    }

    pub async fn wear_outfit(&self, id: AccountId, outfit: u64) -> Answer<WearResult> {
        let who = self.store.credential(id)?;
        self.seen(&who, self.api.wear_outfit(&who, outfit).await)
            .await
    }
}
