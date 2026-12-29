//! What went wrong, what to do about it and the exit code for it.

use ram_core::{Explain, LaunchError, VaultError};
use ram_engine::EngineError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Success = 0,
    /// The command was tried and did not work.
    Failed = 1,
    /// The command line was wrong, or a name matched more than one thing.
    Usage = 2,
    NotFound = 3,
    /// Not allowed: locked, wrong password or token, a permission that is off.
    Refused = 4,
}

#[derive(Debug)]
pub struct Failure {
    pub exit: Exit,
    /// A stable name, printed with `--json`.
    pub code: String,
    pub message: String,
    pub next_step: String,
}

impl Failure {
    pub fn new(
        exit: Exit,
        code: &str,
        message: impl Into<String>,
        next_step: impl Into<String>,
    ) -> Self {
        Self {
            exit,
            code: code.to_owned(),
            message: message.into(),
            next_step: next_step.into(),
        }
    }

    pub fn nothing_to_start() -> Self {
        Self::new(
            Exit::Failed,
            "nothing_to_start",
            "No account of that group can be started now.",
            "Finished, signed-out, restricted, protected and running accounts are left out, and one \
             without a game needs a default place for the group.",
        )
    }

    pub fn no_vault() -> Self {
        Self::new(
            Exit::NotFound,
            "no_vault",
            "There is no account file yet.",
            "Open Suigin and add an account first.",
        )
    }
}

impl From<EngineError> for Failure {
    fn from(error: EngineError) -> Self {
        let (exit, code) = match &error {
            EngineError::NoSuchAccount => (Exit::NotFound, "no_such_account"),
            EngineError::NoSuchGroup => (Exit::NotFound, "no_such_group"),
            EngineError::Locked => (Exit::Refused, "locked"),
            EngineError::Vault(VaultError::Decrypt | VaultError::PasswordRequired) => {
                (Exit::Refused, "wrong_password")
            }
            EngineError::Launch(LaunchError::AccountExpired) => (Exit::Refused, "session_expired"),
            EngineError::Launch(LaunchError::AccountModerated) => (Exit::Refused, "moderated"),
            EngineError::Launch(LaunchError::Unsupported(_)) => (Exit::Refused, "unsupported"),
            EngineError::Launch(LaunchError::ExperienceBan(_)) => (Exit::Refused, "experience_ban"),
            EngineError::Launch(LaunchError::NeedsMultiInstance) => {
                (Exit::Refused, "needs_multi_instance")
            }
            _ => (Exit::Failed, "failed"),
        };
        let why = error.explain();
        Self::new(exit, code, why.message, why.next_step)
    }
}
