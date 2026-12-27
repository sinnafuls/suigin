//! The `roblox-player:` launch URI, as in `docs/platform.md` section 2.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use ram_core::{BrowserTrackerId, JoinTarget, SecretString};
use uuid::Uuid;

const LAUNCHER: &str = "https://www.roblox.com/Game/PlaceLauncher.ashx";

/// Everything but the RFC 3986 unreserved characters.
const ENCODE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn encode(text: &str) -> String {
    utf8_percent_encode(text, ENCODE).to_string()
}

/// Query values write a space as `+`. A literal `%` is already `%25`, so the
/// replacement only hits spaces.
fn query_value(text: &str) -> String {
    encode(text).replace("%20", "+")
}

fn place_launcher_url(target: &JoinTarget, tracker: BrowserTrackerId, attempt: Uuid) -> String {
    let (request, parameters, origin) = match target {
        JoinTarget::Place { place } => (
            "RequestGame",
            format!("&placeId={place}&isPlayTogetherGame=false"),
            "PlayButton",
        ),
        JoinTarget::Server { place, job } => (
            "RequestGameJob",
            format!("&placeId={place}&gameId={job}&isPlayTogetherGame=false"),
            "JoinInstance",
        ),
        JoinTarget::PrivateServer {
            place,
            link_code,
            access_code,
        } => {
            let mut parameters = format!("&placeId={place}");
            if let Some(code) = access_code {
                parameters += &format!("&accessCode={}", query_value(&code.0));
            }
            if !link_code.0.is_empty() {
                parameters += &format!("&linkCode={}", query_value(&link_code.0));
            }
            ("RequestPrivateGame", parameters, "PlayButton")
        }
        JoinTarget::FollowUser { user } => {
            ("RequestFollowUser", format!("&userId={user}"), "JoinUser")
        }
    };
    format!(
        "{LAUNCHER}?request={request}&browserTrackerId={tracker}{parameters}\
         &joinAttemptId={attempt}&joinAttemptOrigin={origin}"
    )
}

/// The URI carries the ticket, so it is a secret as a whole. It never contains
/// a space or a quote.
pub(crate) fn launch_uri(
    target: &JoinTarget,
    ticket: &SecretString,
    tracker: BrowserTrackerId,
    launch_time_ms: i128,
    attempt: Uuid,
) -> SecretString {
    let ticket = SecretString::new(encode(ticket.expose()));
    let url = encode(&place_launcher_url(target, tracker, attempt));
    SecretString::new(format!(
        "roblox-player:1+launchmode:play+gameinfo:{}+launchtime:{launch_time_ms}\
         +placelauncherurl:{url}+browsertrackerid:{tracker}\
         +robloxLocale:en_us+gameLocale:en_us+LaunchExp:InApp",
        ticket.expose()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use percent_encoding::percent_decode_str;
    use ram_core::{JobId, PlaceId, PrivateCode, UserId};

    const TICKET: &str = "FAKE-TICKET+/= :%&";
    const ATTEMPT: &str = "00000000-0000-0000-0000-000000000000";

    fn build(target: &JoinTarget) -> SecretString {
        launch_uri(
            target,
            &TICKET.into(),
            BrowserTrackerId(42),
            1_700_000_000_000,
            Uuid::nil(),
        )
    }

    fn decode(text: &str) -> String {
        percent_decode_str(text).decode_utf8().unwrap().into_owned()
    }

    fn query_pairs(url: &str) -> Vec<(String, String)> {
        url.split_once('?')
            .unwrap()
            .1
            .split('&')
            .map(|pair| {
                let (name, value) = pair.split_once('=').unwrap();
                (name.to_owned(), decode(&value.replace('+', " ")))
            })
            .collect()
    }

    /// Checks the whole string, then parses both encoding layers back.
    fn check(target: JoinTarget, url_snapshot: &str, parameters: &[(&str, &str)]) {
        let uri = build(&target);
        let uri = uri.expose();
        assert_eq!(
            uri,
            &format!(
                "roblox-player:1+launchmode:play\
                 +gameinfo:FAKE-TICKET%2B%2F%3D%20%3A%25%26\
                 +launchtime:1700000000000+placelauncherurl:{url_snapshot}\
                 +browsertrackerid:42+robloxLocale:en_us+gameLocale:en_us+LaunchExp:InApp"
            )
        );
        let field = |name: &str| {
            uri.split('+')
                .find_map(|part| part.strip_prefix(name)?.strip_prefix(':'))
                .unwrap()
        };
        assert_eq!(decode(field("gameinfo")), TICKET);
        let url = decode(field("placelauncherurl"));
        assert!(url.starts_with("https://www.roblox.com/Game/PlaceLauncher.ashx?request="));
        let expected: Vec<_> = parameters
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        assert_eq!(query_pairs(&url), expected);
    }

    const BASE: &str = "https%3A%2F%2Fwww.roblox.com%2FGame%2FPlaceLauncher.ashx%3Frequest%3D";
    const TAIL: &str =
        "%26joinAttemptId%3D00000000-0000-0000-0000-000000000000%26joinAttemptOrigin%3D";

    #[test]
    fn place() {
        check(
            JoinTarget::Place { place: PlaceId(7) },
            &format!(
                "{BASE}RequestGame%26browserTrackerId%3D42%26placeId%3D7\
                 %26isPlayTogetherGame%3Dfalse{TAIL}PlayButton"
            ),
            &[
                ("request", "RequestGame"),
                ("browserTrackerId", "42"),
                ("placeId", "7"),
                ("isPlayTogetherGame", "false"),
                ("joinAttemptId", ATTEMPT),
                ("joinAttemptOrigin", "PlayButton"),
            ],
        );
    }

    #[test]
    fn server() {
        check(
            JoinTarget::Server {
                place: PlaceId(7),
                job: JobId(Uuid::nil()),
            },
            &format!(
                "{BASE}RequestGameJob%26browserTrackerId%3D42%26placeId%3D7\
                 %26gameId%3D{ATTEMPT}%26isPlayTogetherGame%3Dfalse{TAIL}JoinInstance"
            ),
            &[
                ("request", "RequestGameJob"),
                ("browserTrackerId", "42"),
                ("placeId", "7"),
                ("gameId", ATTEMPT),
                ("isPlayTogetherGame", "false"),
                ("joinAttemptId", ATTEMPT),
                ("joinAttemptOrigin", "JoinInstance"),
            ],
        );
    }

    #[test]
    fn private_server_codes_are_encoded_twice() {
        let target = |access: Option<&str>| JoinTarget::PrivateServer {
            place: PlaceId(7),
            link_code: PrivateCode("L&1".into()),
            access_code: access.map(|code| PrivateCode(code.into())),
        };
        check(
            target(Some("a b+c")),
            &format!(
                "{BASE}RequestPrivateGame%26browserTrackerId%3D42%26placeId%3D7\
                 %26accessCode%3Da%2Bb%252Bc%26linkCode%3DL%25261{TAIL}PlayButton"
            ),
            &[
                ("request", "RequestPrivateGame"),
                ("browserTrackerId", "42"),
                ("placeId", "7"),
                ("accessCode", "a b+c"),
                ("linkCode", "L&1"),
                ("joinAttemptId", ATTEMPT),
                ("joinAttemptOrigin", "PlayButton"),
            ],
        );
        let without = build(&target(None));
        assert!(!without.expose().contains("accessCode"));
        assert!(without.expose().contains("linkCode"));
    }

    #[test]
    fn follow_user() {
        check(
            JoinTarget::FollowUser { user: UserId(9) },
            &format!("{BASE}RequestFollowUser%26browserTrackerId%3D42%26userId%3D9{TAIL}JoinUser"),
            &[
                ("request", "RequestFollowUser"),
                ("browserTrackerId", "42"),
                ("userId", "9"),
                ("joinAttemptId", ATTEMPT),
                ("joinAttemptOrigin", "JoinUser"),
            ],
        );
    }

    #[test]
    fn debug_hides_the_ticket() {
        let uri = build(&JoinTarget::Place { place: PlaceId(7) });
        assert!(!format!("{uri:?}").contains("FAKE"));
    }
}
