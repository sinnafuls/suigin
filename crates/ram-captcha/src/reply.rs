//! What a third-party solver answered.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolverStatus {
    Solved,
    NoCaptcha,
    LimitReached,
    /// Also for any reply that is not understood.
    Failed,
}

/// Reads `status` of a JSON reply. No other text of the reply is kept.
pub fn solver_status(reply: &str) -> SolverStatus {
    let status = serde_json::from_str::<Value>(reply)
        .ok()
        .and_then(|reply| Some(reply.get("status")?.as_str()?.to_ascii_lowercase()));
    match status.as_deref() {
        Some("success" | "ok" | "done" | "completed" | "complete") => SolverStatus::Solved,
        Some("nocaptcha" | "no_captcha") => SolverStatus::NoCaptcha,
        Some("skip" | "limit" | "limitreached" | "limit_reached") => SolverStatus::LimitReached,
        _ => SolverStatus::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_words() {
        use SolverStatus as S;
        for (word, expected) in [
            ("success", S::Solved),
            ("OK", S::Solved),
            ("done", S::Solved),
            ("completed", S::Solved),
            ("complete", S::Solved),
            ("nocaptcha", S::NoCaptcha),
            ("no_captcha", S::NoCaptcha),
            ("skip", S::LimitReached),
            ("limit", S::LimitReached),
            ("limitreached", S::LimitReached),
            ("limit_reached", S::LimitReached),
            ("failed", S::Failed),
            ("pending", S::Failed),
            ("", S::Failed),
        ] {
            let reply = format!(r#"{{"status":"{word}"}}"#);
            assert_eq!(solver_status(&reply), expected, "{word}");
        }
        for odd in ["", "success", "[]", r#"{"ok":true}"#, r#"{"status":1}"#] {
            assert_eq!(solver_status(odd), S::Failed, "{odd}");
        }
    }
}
