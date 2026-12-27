//! Wrapper for values that must never be printed.

use std::fmt;

use zeroize::Zeroize;

/// A value that is redacted in `Debug`, has no `Display` or `Serialize`, and is
/// wiped on drop. Read it with [`Secret::expose`], as late as possible.
pub struct Secret<T: Zeroize>(T);

/// The common case: a cookie, password, ticket or token.
pub type SecretString = Secret<String>;

impl<T: Zeroize> Secret<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// The raw value. Do not log it, format it into an error or store it in a
    /// type that derives `Debug`.
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T: Zeroize + Clone> Clone for Secret<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Zeroize> Drop for Secret<T> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl<T: Zeroize> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

impl From<String> for Secret<String> {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for Secret<String> {
    fn from(value: &str) -> Self {
        Self::new(value.to_owned())
    }
}

/// A server response reduced to what is safe to show and log.
///
/// JSON keeps only error codes and messages, with token-like words removed.
/// Anything else is described by its size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedactedBody(String);

const MAX_TEXT: usize = 200;
const MAX_WORD: usize = 20;

impl RedactedBody {
    /// `known_secrets` are values the request contained, such as a login code.
    /// They are removed even when they look like ordinary words.
    pub fn new(body: &str, known_secrets: &[&str]) -> Self {
        let body = body.trim();
        if body.is_empty() {
            return Self("empty body".to_owned());
        }
        let Ok(json) = serde_json::from_str::<serde_json::Value>(body) else {
            return Self(format!("non-JSON body, {} bytes", body.len()));
        };
        let mut parts = Vec::new();
        collect(&json, &mut parts);
        if parts.is_empty() {
            return Self(format!(
                "JSON without an error message, {} bytes",
                body.len()
            ));
        }
        Self(scrub(&parts.join("; "), known_secrets))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RedactedBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn collect(value: &serde_json::Value, out: &mut Vec<String>) {
    use serde_json::Value;
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Object(map) => {
            if let Some(code) = map.get("code").and_then(Value::as_i64) {
                out.push(format!("code {code}"));
            }
            if let Some(message) = map.get("message").and_then(Value::as_str) {
                out.push(message.to_owned());
            }
            if let Some(Value::Array(errors)) = map.get("errors") {
                for error in errors.iter().filter(|e| e.is_object()) {
                    collect(error, out);
                }
            }
        }
        _ => {}
    }
}

fn scrub(text: &str, known_secrets: &[&str]) -> String {
    let mut text = text.to_owned();
    for secret in known_secrets.iter().filter(|s| !s.is_empty()) {
        text = text.replace(secret, "[redacted]");
    }
    let mut out = String::new();
    for word in text.split_whitespace() {
        let word = if word.chars().count() > MAX_WORD || word.contains('@') {
            "[redacted]"
        } else {
            word
        };
        if out.chars().count() + word.chars().count() + 1 > MAX_TEXT {
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn debug_is_redacted_even_when_nested() {
        let shown = format!("{:?}", Some(vec![Secret::from("FAKE-COOKIE-1")]));
        assert!(!shown.contains("FAKE"), "{shown}");
    }

    #[test]
    fn body_keeps_codes_and_messages_only() {
        let body = r#"{"errors":[{"code":3,"message":"Too many ids"}],"cookie":"FAKE"}"#;
        assert_eq!(
            RedactedBody::new(body, &[]).as_str(),
            "code 3; Too many ids"
        );
        assert_eq!(
            RedactedBody::new("\"CodeInvalid\"", &[]).as_str(),
            "CodeInvalid"
        );
        assert_eq!(RedactedBody::new("", &[]).as_str(), "empty body");
        assert_eq!(
            RedactedBody::new("<html>FAKE</html>", &[]).as_str(),
            "non-JSON body, 17 bytes"
        );
    }

    #[test]
    fn body_drops_an_echoed_code() {
        let shown = RedactedBody::new(r#"{"message":"code ABC123 is bad"}"#, &["ABC123"]);
        assert_eq!(shown.as_str(), "code [redacted] is bad");
    }

    proptest! {
        #[test]
        fn long_tokens_never_survive(token in "[A-Za-z0-9_|.-]{21,300}") {
            let body = serde_json::json!({ "message": format!("bad {token} here") }).to_string();
            prop_assert!(!RedactedBody::new(&body, &[]).as_str().contains(&token));
        }
    }
}
