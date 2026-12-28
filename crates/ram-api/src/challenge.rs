//! Launch challenges. The wire formats come from public reverse engineering
//! and are unverified on live Roblox.

use async_trait::async_trait;
use ram_core::account::Credential;
use ram_core::challenge::{Challenge, ChallengePass, ContinueResult, PowPuzzle, TicketReply};
use ram_core::error::ApiError;
use ram_core::secret::SecretString;
use ram_core::traits::ChallengeApi;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::RobloxClient;
use crate::endpoints as at;
use crate::http::{Actor, Call, header_form, safe_kind};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePuzzle {
    puzzle_type: String,
    /// JSON text, or the object itself.
    artifacts: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireAnswer {
    answer_correct: bool,
    redemption_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireContinue {
    challenge_id: String,
    challenge_type: String,
    challenge_metadata: String,
}

#[async_trait]
impl ChallengeApi for RobloxClient {
    async fn ticket_or_challenge(
        &self,
        who: &Credential,
        pass: Option<&ChallengePass>,
    ) -> Result<TicketReply, ApiError> {
        self.ticket(who, pass).await
    }

    async fn pow_puzzle(
        &self,
        who: &Credential,
        session: &SecretString,
    ) -> Result<PowPuzzle, ApiError> {
        let call = Call::new(at::POW_PUZZLE)
            .query("sessionID", session.expose().as_str())
            .secret(session.expose());
        let found: WirePuzzle = self.fetch(&mut Actor::of(who), call, "puzzle").await?;
        Ok(PowPuzzle {
            puzzle_type: found.puzzle_type,
            artifacts: match found.artifacts {
                Value::String(text) => text,
                other => other.to_string(),
            },
        })
    }

    async fn pow_answer(
        &self,
        who: &Credential,
        session: &SecretString,
        solution: &str,
    ) -> Result<Option<SecretString>, ApiError> {
        let call = Call::new(at::POW_ANSWER)
            .json(json!({ "sessionID": session.expose(), "solution": solution }))
            .origin(at::WEB_ORIGIN)
            .referer(at::WEB_REFERER)
            .secret(session.expose())
            .secret(solution);
        let found: WireAnswer = self
            .fetch(&mut Actor::of(who), call, "puzzle answer")
            .await?;
        Ok(found
            .redemption_token
            .filter(|token| found.answer_correct && !token.is_empty())
            .map(SecretString::new))
    }

    async fn continue_challenge(
        &self,
        who: &Credential,
        id: &SecretString,
        kind: &str,
        metadata: &SecretString,
    ) -> Result<ContinueResult, ApiError> {
        let call = Call::new(at::CHALLENGE_CONTINUE)
            .json(json!({
                "challengeId": id.expose(),
                "challengeType": kind,
                "challengeMetadata": metadata.expose(),
            }))
            .origin(at::WEB_ORIGIN)
            .referer(at::WEB_REFERER)
            .secret(id.expose())
            .secret(metadata.expose());
        let next: WireContinue = self.fetch(&mut Actor::of(who), call, "challenge").await?;
        if next.challenge_type.is_empty() {
            return Ok(ContinueResult::Done);
        }
        let kind = safe_kind(&next.challenge_type);
        if kind.is_empty() || next.challenge_id.is_empty() {
            return Err(ApiError::Malformed { what: "challenge" });
        }
        Ok(ContinueResult::Next(Challenge {
            id: next.challenge_id.into(),
            kind,
            metadata: header_form(&next.challenge_metadata),
        }))
    }
}
