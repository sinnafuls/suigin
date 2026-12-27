use ram_core::{ApiError, Explain, Explanation, LaunchError, VaultError, WatchError};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("the account file is locked")]
    Locked,
    #[error("that account no longer exists")]
    NoSuchAccount,
    #[error("that session no longer exists")]
    NoSuchSession,
    /// The cookie works, but for someone else.
    #[error("the sign-in belongs to a different Roblox user")]
    WrongUser,
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    Vault(#[from] VaultError),
    #[error(transparent)]
    Launch(#[from] LaunchError),
    #[error(transparent)]
    Watch(#[from] WatchError),
    #[error("a background task stopped unexpectedly")]
    TaskFailed,
}

impl Explain for EngineError {
    fn explain(&self) -> Explanation {
        let (message, next_step) = match self {
            Self::Api(error) => return error.explain(),
            Self::Vault(error) => return error.explain(),
            Self::Launch(error) => return error.explain(),
            Self::Watch(error) => return error.explain(),
            Self::Locked => (
                "Your accounts are locked.",
                "Unlock the account file first.",
            ),
            Self::NoSuchAccount => ("That account no longer exists.", "Refresh the list."),
            Self::NoSuchSession => ("That session no longer exists.", "Refresh the list."),
            Self::WrongUser => (
                "That sign-in belongs to a different Roblox user.",
                "Sign in with the account you selected.",
            ),
            Self::TaskFailed => (
                "Something went wrong inside the app.",
                "Try again. If it keeps happening, report it with the log file.",
            ),
        };
        Explanation {
            message: message.to_owned(),
            next_step: next_step.to_owned(),
        }
    }
}
