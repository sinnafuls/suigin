//! Quick Log In, in both directions.
//!
//! Approving: [`QuickLoginCode::parse`], look it up to get a
//! [`PendingApproval`], show the device, then consume that value to approve.
//! It is not `Clone` and cannot be built from stored data, so an approval can
//! never be remembered or reused.
//!
//! Adding: create a [`LoginOffer`], show its code, poll, then redeem.

use time::OffsetDateTime;

use crate::error::ApiError;
use crate::secret::{Secret, SecretString};

pub const CODE_LENGTH: usize = 6;

/// A code that passed local checks. Letter case is kept, because no evidence
/// shows that codes ignore it.
#[derive(Clone, Debug)]
pub struct QuickLoginCode(SecretString);

impl QuickLoginCode {
    /// Trims, then requires six ASCII letters or digits. Sends nothing.
    pub fn parse(input: &str) -> Result<Self, ApiError> {
        let code = input.trim();
        if code.chars().count() != CODE_LENGTH {
            return Err(ApiError::InvalidInput("A login code has 6 characters."));
        }
        if !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(ApiError::InvalidInput(
                "A login code has only letters and digits.",
            ));
        }
        Ok(Self(Secret::from(code)))
    }

    pub fn expose(&self) -> &str {
        self.0.expose()
    }
}

/// The device asking to sign in. `None` means Roblox did not say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub device: Option<String>,
    pub location: Option<String>,
}

/// A looked-up code waiting for the user's decision.
#[derive(Debug)]
#[must_use = "show the device and let the user approve or decline"]
pub struct PendingApproval {
    code: QuickLoginCode,
    device: DeviceInfo,
}

impl PendingApproval {
    /// For `QuickLoginApi` implementations, right after a successful lookup.
    pub fn from_lookup(code: QuickLoginCode, device: DeviceInfo) -> Self {
        Self { code, device }
    }

    pub fn device(&self) -> &DeviceInfo {
        &self.device
    }

    /// Consumes the approval. Call only because the user just pressed Approve.
    pub fn into_confirmed_code(self) -> QuickLoginCode {
        self.code
    }
}

/// A code we created so that another device can sign this app in.
#[derive(Debug)]
pub struct LoginOffer {
    /// Shown to the user, but never logged.
    pub code: QuickLoginCode,
    pub private_key: SecretString,
    pub expires_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfferStatus {
    /// Waiting for someone to enter the code.
    Created,
    /// Entered, not yet approved.
    UserLinked {
        account_name: Option<String>,
    },
    /// Approved. Redeem it now.
    Validated,
    Cancelled,
    Expired,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plausible_codes_pass() {
        assert_eq!(
            QuickLoginCode::parse(" aB12cD\r\n").unwrap().expose(),
            "aB12cD"
        );
        for bad in [
            "",
            "12345",
            "1234567",
            "12 456",
            "12-456",
            "héllo1",
            "１２３４５６",
        ] {
            assert!(
                matches!(QuickLoginCode::parse(bad), Err(ApiError::InvalidInput(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn debug_hides_the_code() {
        let code = QuickLoginCode::parse("FAKE12").unwrap();
        let pending = PendingApproval::from_lookup(
            code,
            DeviceInfo {
                device: None,
                location: None,
            },
        );
        assert!(!format!("{pending:?}").contains("FAKE12"));
    }
}
