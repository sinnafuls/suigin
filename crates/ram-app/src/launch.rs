//! What the launch bar and the saved-game fields mean.

use ram_core::account::{JobId, JoinTarget, PrivateCode};
use ram_core::{PlaceId, UserId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    /// A game, optionally with a server or a private server link.
    #[default]
    Game,
    /// The server another user is in.
    Follow,
}

impl Mode {
    pub const ALL: [Self; 2] = [Self::Game, Self::Follow];

    pub fn name(self) -> &'static str {
        match self {
            Self::Game => "Game",
            Self::Follow => "Follow user",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LaunchForm {
    pub mode: Mode,
    pub game: String,
    /// A server ID, a private server link or its code.
    pub server: String,
    pub user: String,
}

/// The number after `marker` in a Roblox address, or the text itself.
fn number(text: &str, marker: &str) -> Option<u64> {
    let text = text.trim();
    let digits = match text.split_once(marker) {
        Some((head, rest)) if head.contains("roblox.com") => {
            rest.split(['/', '?', '&', '#']).next()?
        }
        _ => text,
    };
    digits.parse().ok().filter(|&n| n > 0)
}

fn query<'a>(link: &'a str, name: &str) -> Option<&'a str> {
    link.split_once('?')?.1.split(['&', '#']).find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name && !value.is_empty()).then_some(value)
    })
}

/// The target the two game fields describe. `None` when both are empty.
pub(crate) fn game_target(game: &str, server: &str) -> Result<Option<JoinTarget>, &'static str> {
    let (game, server) = (game.trim(), server.trim());
    let place = if game.is_empty() {
        None
    } else {
        let place = number(game, "/games/").ok_or("The game must be a place ID or a game link.")?;
        Some(PlaceId(place))
    };
    let private = |place, code: &str| JoinTarget::PrivateServer {
        place,
        link_code: PrivateCode(code.to_owned()),
        access_code: None,
    };
    // A private server link names its game itself.
    if let Some(code) = query(server, "privateServerLinkCode") {
        let place = number(server, "/games/").map(PlaceId).or(place);
        let place = place.ok_or("Enter the game of that private server.")?;
        return Ok(Some(private(place, code)));
    }
    if server.is_empty() {
        return Ok(place.map(|place| JoinTarget::Place { place }));
    }
    let place = place.ok_or("Enter the game first.")?;
    if let Ok(job) = uuid::Uuid::parse_str(server) {
        return Ok(Some(JoinTarget::Server {
            place,
            job: JobId(job),
        }));
    }
    if server.chars().any(char::is_whitespace) {
        return Err("The server must be a server ID or a private server link.");
    }
    // A share link or a bare code; the engine resolves both.
    Ok(Some(private(place, server)))
}

/// Whether the server field holds a private server link or code, which is
/// anything but a server ID.
pub(crate) fn private_server(server: &str) -> bool {
    let server = server.trim();
    !server.is_empty() && uuid::Uuid::parse_str(server).is_err()
}

/// A user ID or a profile link.
pub(crate) fn user_target(text: &str) -> Result<JoinTarget, &'static str> {
    let user = number(text, "/users/").ok_or("Enter the user ID or profile link to follow.")?;
    Ok(JoinTarget::FollowUser { user: UserId(user) })
}

/// The game and server fields that show `target`. Following a user has none.
pub(crate) fn fields_of(target: &JoinTarget) -> (String, String) {
    match target {
        JoinTarget::Place { place } => (place.to_string(), String::new()),
        JoinTarget::Server { place, job } => (place.to_string(), job.to_string()),
        JoinTarget::PrivateServer {
            place, link_code, ..
        } => (place.to_string(), link_code.0.clone()),
        JoinTarget::FollowUser { .. } => (String::new(), String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn private(place: u64, code: &str) -> Option<JoinTarget> {
        Some(JoinTarget::PrivateServer {
            place: PlaceId(place),
            link_code: PrivateCode(code.to_owned()),
            access_code: None,
        })
    }

    #[test]
    fn fields_become_targets() {
        let place = Some(JoinTarget::Place { place: PlaceId(5) });
        assert_eq!(game_target("", "  "), Ok(None));
        assert_eq!(game_target(" 5 ", ""), Ok(place.clone()));
        assert_eq!(
            game_target("https://www.roblox.com/games/5/A-Game", ""),
            Ok(place)
        );
        assert_eq!(
            game_target(
                "",
                "https://www.roblox.com/games/7/x?privateServerLinkCode=FAKE-1"
            ),
            Ok(private(7, "FAKE-1"))
        );
        let share = "https://www.roblox.com/share?code=FAKE-2&type=Server";
        assert_eq!(game_target("5", share), Ok(private(5, share)));
        let job = "00000000-0000-0000-0000-000000000001";
        assert!(matches!(
            game_target("5", job),
            Ok(Some(JoinTarget::Server { .. }))
        ));
        assert!(game_target("abc", "").is_err());
        assert!(game_target("", job).is_err());
        assert!(user_target("https://www.roblox.com/users/9/profile").is_ok());
        assert!(user_target("someone").is_err());
    }

    #[test]
    fn targets_round_trip_through_the_fields() {
        for target in [
            JoinTarget::Place { place: PlaceId(3) },
            private(3, "FAKE-CODE").unwrap(),
        ] {
            let (game, server) = fields_of(&target);
            assert_eq!(game_target(&game, &server), Ok(Some(target)));
        }
    }
}
