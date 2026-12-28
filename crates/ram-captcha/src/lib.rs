//! The pure part of handling a launch challenge: what kind it is, what its
//! metadata and puzzle say, and the time-lock arithmetic. No network.
//!
//! Every format here comes from public reverse engineering
//! (docs/roblox-api.md) and is unverified on live Roblox. Anything unexpected
//! is refused, so the caller stops and asks the user.

pub mod omocaptcha;
mod pow;
mod reply;

pub use pow::{PowError, TimeLock};
pub use reply::{SolverStatus, solver_status};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ram_core::SecretString;
use ram_core::challenge::{Challenge, ChallengePass};
use serde_json::{Map, Value};

/// Longest metadata header that is read.
const LARGEST_METADATA: usize = 16 * 1024;

/// What to do about a challenge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ProofOfWork,
    Captcha,
    /// Proof of space has no known format, and nothing else is guessed at.
    Unsupported,
}

pub fn classify(challenge: &Challenge) -> Kind {
    if challenge.is_pow() {
        Kind::ProofOfWork
    } else if challenge.is_captcha() {
        Kind::Captcha
    } else {
        Kind::Unsupported
    }
}

/// The metadata of a proof-of-work challenge.
pub struct PowChallenge {
    /// Names the puzzle.
    pub session: SecretString,
    /// The ID the continue call takes.
    pub continue_id: SecretString,
    header_id: SecretString,
    metadata: Map<String, Value>,
}

impl PowChallenge {
    /// `None` unless the metadata is a base64 JSON object with a `sessionId`.
    pub fn parse(challenge: &Challenge) -> Option<Self> {
        let raw = challenge.metadata.expose();
        if raw.len() > LARGEST_METADATA {
            return None;
        }
        let Value::Object(metadata) = serde_json::from_slice(&STANDARD.decode(raw).ok()?).ok()?
        else {
            return None;
        };
        let text = |value: &Value| {
            value
                .as_str()
                .filter(|text| !text.is_empty())
                .map(SecretString::from)
        };
        let session = text(metadata.get("sessionId")?)?;
        let generic = metadata
            .get("sharedParameters")
            .and_then(|shared| text(shared.get("genericChallengeId")?));
        Some(Self {
            session,
            continue_id: generic.unwrap_or_else(|| challenge.id.clone()),
            header_id: challenge.id.clone(),
            metadata,
        })
    }

    /// The metadata with the redemption token added: the JSON the continue call
    /// takes, and the headers that replay the original request.
    pub fn redeemed(mut self, token: &SecretString) -> (SecretString, ChallengePass) {
        self.metadata.insert(
            "redemptionToken".to_owned(),
            Value::String(token.expose().clone()),
        );
        let json = Value::Object(self.metadata).to_string();
        let pass = ChallengePass {
            id: self.header_id,
            kind: "proofofwork".to_owned(),
            metadata: SecretString::new(STANDARD.encode(&json)),
        };
        (SecretString::new(json), pass)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn challenge(kind: &str, metadata: &str) -> Challenge {
        Challenge {
            id: "FAKE-ID".into(),
            kind: kind.to_owned(),
            metadata: SecretString::new(STANDARD.encode(metadata)),
        }
    }

    #[test]
    fn kinds_are_told_apart() {
        for (kind, expected) in [
            ("proofofwork", Kind::ProofOfWork),
            ("ProofOfWork", Kind::ProofOfWork),
            ("captcha", Kind::Captcha),
            ("captchav2", Kind::Captcha),
            ("proofofspace", Kind::Unsupported),
            ("twostepverification", Kind::Unsupported),
            ("challenge", Kind::Unsupported),
            ("", Kind::Unsupported),
        ] {
            assert_eq!(classify(&challenge(kind, "{}")), expected, "{kind}");
        }
    }

    #[test]
    fn metadata_without_a_session_is_refused() {
        for bad in [
            "{}",
            "[]",
            "nonsense",
            r#"{"sessionId":""}"#,
            r#"{"sessionId":5}"#,
        ] {
            assert!(
                PowChallenge::parse(&challenge("proofofwork", bad)).is_none(),
                "{bad}"
            );
        }
        let mut not_base64 = challenge("proofofwork", "{}");
        not_base64.metadata = "***".into();
        assert!(PowChallenge::parse(&not_base64).is_none());
        let long = format!(r#"{{"sessionId":"{}"}}"#, "a".repeat(LARGEST_METADATA));
        assert!(PowChallenge::parse(&challenge("proofofwork", &long)).is_none());
    }

    #[test]
    fn the_token_is_added_to_the_metadata() {
        let metadata = r#"{"sessionId":"FAKE-SESSION","sharedParameters":{"genericChallengeId":"FAKE-GENERIC"}}"#;
        let parsed = PowChallenge::parse(&challenge("proofofwork", metadata)).unwrap();
        assert_eq!(parsed.session.expose(), "FAKE-SESSION");
        assert_eq!(parsed.continue_id.expose(), "FAKE-GENERIC");
        let (json, pass) = parsed.redeemed(&"FAKE-TOKEN".into());
        let sent: Value = serde_json::from_str(json.expose()).unwrap();
        assert_eq!(sent["redemptionToken"], "FAKE-TOKEN");
        assert_eq!(sent["sessionId"], "FAKE-SESSION");
        assert_eq!(pass.id.expose(), "FAKE-ID");
        assert_eq!(
            STANDARD.decode(pass.metadata.expose()).unwrap(),
            json.expose().as_bytes()
        );
    }
}
