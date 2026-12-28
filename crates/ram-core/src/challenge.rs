//! Security challenges Roblox may ask for before a launch. These values are
//! never shown to the user: a challenge ID and its metadata can contain a
//! session identifier, so they use [`SecretString`] and never reach logs.

use crate::secret::SecretString;

/// A challenge as Roblox sent it: the opaque ID, its type and the raw
/// base64 metadata header. `kind` is already limited to safe characters.
#[derive(Clone, Debug)]
pub struct Challenge {
    pub id: SecretString,
    pub kind: String,
    pub metadata: SecretString,
}

impl PartialEq for Challenge {
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.id.expose() == other.id.expose()
            && self.metadata.expose() == other.metadata.expose()
    }
}
impl Eq for Challenge {}

impl Challenge {
    pub fn is_pow(&self) -> bool {
        self.kind.eq_ignore_ascii_case("proofofwork")
    }
    pub fn is_captcha(&self) -> bool {
        self.kind.eq_ignore_ascii_case("captcha") || self.kind.eq_ignore_ascii_case("challenge")
    }
    pub fn is_proof_of_space(&self) -> bool {
        self.kind.eq_ignore_ascii_case("proofofspace")
    }
    /// A human-readable name, never the opaque ID or metadata.
    pub fn label(&self) -> &'static str {
        if self.is_pow() {
            "proof of work"
        } else if self.is_captcha() {
            "captcha"
        } else if self.is_proof_of_space() {
            "proof of space"
        } else {
            "security check"
        }
    }
}

/// Headers that complete an already-rediscovered challenge and are replayed on
/// the original request. `metadata` is the exact base64 text to send.
#[derive(Clone, Debug)]
pub struct ChallengePass {
    pub id: SecretString,
    pub kind: String,
    pub metadata: SecretString,
}

/// What a join probe found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChallengeProbe {
    /// No authentication challenge was attached to the reply.
    Clear,
    Challenge(Challenge),
}

/// One proof-of-work puzzle, as the service returned it. Artifacts remain the
/// JSON text until the solver parses and bounds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PowPuzzle {
    pub puzzle_type: String,
    pub artifacts: String,
}

/// What continuing a challenge returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContinueResult {
    /// The chain is finished.
    Done,
    /// Roblox asks for another challenge before the original request may go on.
    Next(Challenge),
}

/// Normalised outcome of a configured image solver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderAnswer {
    /// A zero-based tile index or a small set of indices to click.
    Indices(&'static [usize]),
    /// The provider has no task for this image yet.
    Processing,
    /// The provider refused or could not solve it. Never carries response text.
    Failed,
}
