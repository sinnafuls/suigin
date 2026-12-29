//! Session checks, launch tickets and signing out other sessions.

use async_trait::async_trait;
use ram_core::account::{Credential, UserId};
use ram_core::challenge::{ChallengePass, TicketReply};
use ram_core::error::{ApiError, NetworkFailure};
use ram_core::moderation::{Moderation, clean_text};
use ram_core::roblox::{NewLogin, User};
use ram_core::secret::SecretString;
use ram_core::traits::{AuthApi, ViaProxies};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::endpoints as at;
use crate::http::{Actor, Call, RobloxClient, challenged};

const TICKET_HEADER: &str = "rbx-authentication-ticket";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WireUser {
    id: u64,
    name: String,
    display_name: String,
}

impl From<WireUser> for User {
    fn from(user: WireUser) -> Self {
        Self {
            id: UserId(user.id),
            name: user.name,
            display_name: user.display_name,
        }
    }
}

impl RobloxClient {
    pub(crate) async fn authenticated(&self, actor: &mut Actor) -> Result<User, ApiError> {
        let call = Call::new(at::AUTHENTICATED_USER);
        let reply = self.send(actor, &call).await?;
        // This endpoint answers 403 for a moderated account (measured by
        // MultiAlt), whatever the message says.
        if reply.status == 403 && !reply.is_challenge() {
            return Err(ApiError::Moderated);
        }
        if !reply.status.is_success() {
            return Err(self.failure(&reply, actor, &call));
        }
        Ok(reply.json::<WireUser>("signed-in user")?.into())
    }

    /// The launch ticket, or what the challenge met instead said. `pass` sends
    /// a completed challenge along.
    pub(crate) async fn ticket(
        &self,
        who: &Credential,
        pass: Option<&ChallengePass>,
    ) -> Result<TicketReply, ApiError> {
        let mut actor = Actor::of(who);
        let call = Call::new(at::CLIENT_ASSERTION).pass(pass);
        let assertion = match self.send(&mut actor, &call).await {
            Ok(reply) => {
                if reply.status.is_success() {
                    reply
                        .json::<Value>("client assertion")
                        .ok()
                        .and_then(|body| Some(body.get("clientAssertion")?.as_str()?.to_owned()))
                        .map(SecretString::new)
                } else if let Some(challenge) = reply.challenge() {
                    return Ok(TicketReply::Challenge(challenge));
                } else {
                    match self.failure(&reply, &actor, &call) {
                        // Going on would only add requests to a refused account.
                        error @ (ApiError::SessionExpired
                        | ApiError::RateLimited { .. }
                        | ApiError::Moderated) => return Err(error),
                        _ => None,
                    }
                }
            }
            // The ticket is then asked for without one.
            Err(_) => None,
        };
        let body = match &assertion {
            Some(assertion) => json!({ "clientAssertion": assertion.expose() }),
            None => json!({}),
        };
        let mut call = Call::new(at::AUTH_TICKET)
            .json(body)
            .referer(at::WEB_REFERER)
            .origin(at::WEB_ORIGIN)
            .pass(pass);
        if let Some(assertion) = &assertion {
            call = call.secret(assertion.expose());
        }
        let reply = self.send(&mut actor, &call).await?;
        if !reply.status.is_success() {
            if let Some(challenge) = reply.challenge() {
                return Ok(TicketReply::Challenge(challenge));
            }
            return Err(self.failure(&reply, &actor, &call));
        }
        reply
            .headers
            .get(TICKET_HEADER)
            .and_then(|v| v.to_str().ok())
            .filter(|v| !v.is_empty())
            .map(|v| TicketReply::Ticket(SecretString::from(v)))
            .ok_or(ApiError::Malformed {
                what: "launch ticket",
            })
    }
}

/// The restriction in a reply of either version. The field names are assumed,
/// so a reply without them says nothing rather than something wrong.
fn read_moderation(body: &Value) -> Moderation {
    let text = |name| body.get(name).and_then(Value::as_str).and_then(clean_text);
    let words: Vec<String> = [text("punishmentTypeDescription"), text("messageToUser")]
        .into_iter()
        .flatten()
        .collect();
    Moderation {
        reason: clean_text(&words.join(": ")),
        until: text("endDate").and_then(|at| OffsetDateTime::parse(&at, &Rfc3339).ok()),
        banned: None,
    }
}

#[async_trait]
impl AuthApi for RobloxClient {
    async fn moderation(&self, who: &Credential) -> Result<Moderation, ApiError> {
        let mut actor = Actor::of(who);
        let mut answered = false;
        let mut failed = ApiError::NotFound;
        for route in [at::NOT_APPROVED_V2, at::NOT_APPROVED_V1] {
            let call = Call::new(route).referer(at::WEB_REFERER);
            match self.fetch::<Value>(&mut actor, call, "restriction").await {
                Ok(body) => {
                    let said = read_moderation(&body);
                    if said != Moderation::default() {
                        return Ok(said);
                    }
                    answered = true;
                }
                // The other version would be refused the same way.
                Err(error @ (ApiError::RateLimited { .. } | ApiError::SessionExpired)) => {
                    return Err(error);
                }
                Err(error) => failed = error,
            }
        }
        if answered {
            Ok(Moderation::default())
        } else {
            Err(failed)
        }
    }

    async fn validate(&self, cookie: &SecretString) -> Result<NewLogin, ApiError> {
        // No account is known here, so a rotated cookie goes back to the caller
        // instead of the sink.
        let mut actor = Actor::unknown(cookie.clone());
        let user = self.authenticated(&mut actor).await?;
        let cookie = actor.cookie.unwrap_or_else(|| cookie.clone());
        Ok(NewLogin { user, cookie })
    }

    async fn validate_via(
        &self,
        cookie: &SecretString,
        route: &[Option<SecretString>],
    ) -> ViaProxies {
        // One actor for the whole route: a cookie replaced on a try that then
        // broke off is the one the next try must send.
        let mut actor = Actor::unknown(cookie.clone());
        let mut failed = Vec::new();
        let mut answer = Err(ApiError::Network(NetworkFailure::Connect));
        for (at, hop) in route.iter().enumerate() {
            actor.via = None;
            if let Some(proxy) = hop {
                // Never the direct client in place of a proxy that cannot be made.
                let Some(client) = self.through(proxy) else {
                    failed.push(at);
                    continue;
                };
                actor.via = Some(client);
            }
            answer = self.authenticated(&mut actor).await.map(|user| NewLogin {
                user,
                cookie: actor.cookie.clone().unwrap_or_else(|| cookie.clone()),
            });
            if !matches!(answer, Err(ApiError::Network(_))) {
                break;
            }
            if hop.is_some() {
                failed.push(at);
            }
        }
        ViaProxies { answer, failed }
    }

    async fn auth_ticket(&self, who: &Credential) -> Result<SecretString, ApiError> {
        match self.ticket(who, None).await? {
            TicketReply::Ticket(ticket) => Ok(ticket),
            TicketReply::Challenge(challenge) => Err(challenged(&challenge)),
        }
    }

    async fn sign_out_others(&self, who: &Credential) -> Result<SecretString, ApiError> {
        // MultiAlt uses v1 and RoALT v2. Neither is proven, and trying the
        // second after the first could repeat a sign-out, so only v1 is sent.
        let mut actor = Actor::of(who);
        let call = Call::new(at::SIGN_OUT_OTHERS)
            .json(json!({}))
            .referer(at::WEB_REFERER)
            .origin(at::WEB_ORIGIN);
        self.ok(&mut actor, call).await?;
        actor
            .cookie
            .filter(|_| actor.rotated)
            .ok_or(ApiError::Malformed {
                what: "replacement cookie",
            })
    }
}
