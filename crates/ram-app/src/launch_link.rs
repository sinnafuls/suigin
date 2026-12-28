//! "Copy launch link": the `roblox://` link of a target. It names a game and
//! never an account or a login ticket. The format is in `docs/platform.md`
//! section 2.

use eframe::egui;
use ram_core::SecretString;
use ram_core::account::JoinTarget;

use crate::app::App;
use crate::launch::{Mode, game_target, user_target};

struct LaunchLink {
    text: SecretString,
    /// It lets whoever has it into a private server.
    private: bool,
}

/// A code that can go into a link as it is.
fn is_code(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn launch_link(target: &JoinTarget) -> Result<LaunchLink, &'static str> {
    let (text, private) = match target {
        JoinTarget::Place { place } => (format!("roblox://placeId={place}"), false),
        JoinTarget::Server { place, job } => (
            format!("roblox://placeId={place}&gameInstanceId={job}"),
            false,
        ),
        JoinTarget::PrivateServer {
            place,
            link_code,
            access_code,
        } => {
            let mut text = format!("roblox://placeId={place}");
            let access = access_code.as_ref().map_or("", |code| code.0.trim());
            let link = link_code.0.trim();
            // A share link is only a code after Roblox has looked it up.
            // shortcut: a share code pasted without its link is taken for a link
            // code; upgrade when a copied private server link fails for one.
            if (access.is_empty() && link.is_empty()) || !is_code(access) || !is_code(link) {
                return Err(
                    "This private server link has to be looked up by Roblox first. \
                            Use one that contains privateServerLinkCode.",
                );
            }
            for (name, code) in [("accessCode", access), ("linkCode", link)] {
                if !code.is_empty() {
                    text = format!("{text}&{name}={code}");
                }
            }
            (text, true)
        }
        JoinTarget::FollowUser { .. } => {
            return Err("Following a user has no launch link. Enter a game instead.");
        }
    };
    Ok(LaunchLink {
        text: SecretString::new(text),
        private,
    })
}

impl App {
    /// The links of where Launch would go: what is in the launch bar, or else
    /// each selected account's saved game.
    pub(crate) fn copy_launch_link(&mut self, ctx: &egui::Context) {
        match self.launch_links() {
            Ok((text, true)) => self.hold_secret(SecretString::new(text)),
            Ok((text, false)) => {
                ctx.copy_text(text);
                self.info("Copied the launch link.");
            }
            Err(why) => self.warn("No launch link was copied.", why),
        }
    }

    /// One link to a line, and whether any of them is private.
    fn launch_links(&self) -> Result<(String, bool), String> {
        let typed = match self.launch.mode {
            Mode::Follow => Some(user_target(&self.launch.user)),
            Mode::Game => game_target(&self.launch.game, &self.launch.server).transpose(),
        };
        let targets = match typed {
            Some(target) => vec![target?],
            None => self
                .selected()
                .into_iter()
                .map(|id| {
                    let saved = self.account(id).and_then(|a| a.saved_target.clone());
                    saved.ok_or_else(|| {
                        format!(
                            "{} has no saved game. Enter a game in the launch bar.",
                            self.name_of(id)
                        )
                    })
                })
                .collect::<Result<_, _>>()?,
        };
        let mut links: Vec<LaunchLink> = Vec::new();
        for target in &targets {
            let link = launch_link(target)?;
            if !links.iter().any(|l| l.text.expose() == link.text.expose()) {
                links.push(link);
            }
        }
        let private = links.iter().any(|link| link.private);
        let lines: Vec<&str> = links
            .iter()
            .map(|link| link.text.expose().as_str())
            .collect();
        Ok((lines.join("\n"), private))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ram_core::account::{JobId, PrivateCode};
    use ram_core::{PlaceId, UserId};

    fn private(link: &str, access: Option<&str>) -> JoinTarget {
        JoinTarget::PrivateServer {
            place: PlaceId(7),
            link_code: PrivateCode(link.to_owned()),
            access_code: access.map(|code| PrivateCode(code.to_owned())),
        }
    }

    fn built(target: &JoinTarget) -> Option<(String, bool)> {
        let link = launch_link(target).ok()?;
        Some((link.text.expose().to_owned(), link.private))
    }

    #[test]
    fn places_and_servers_are_plain_links() {
        let place = PlaceId(7);
        assert_eq!(
            built(&JoinTarget::Place { place }),
            Some(("roblox://placeId=7".to_owned(), false))
        );
        let job = JobId(uuid::Uuid::nil());
        let server = "roblox://placeId=7&gameInstanceId=00000000-0000-0000-0000-000000000000";
        assert_eq!(
            built(&JoinTarget::Server { place, job }),
            Some((server.to_owned(), false))
        );
    }

    #[test]
    fn private_servers_are_secret_links() {
        let link = |text: &str| Some((format!("roblox://placeId=7{text}"), true));
        assert_eq!(built(&private("FAKE-1", None)), link("&linkCode=FAKE-1"));
        assert_eq!(
            built(&private("", Some("FAKE_A"))),
            link("&accessCode=FAKE_A")
        );
        // A resolved share link has an empty access code.
        assert_eq!(
            built(&private("FAKE-2", Some(""))),
            link("&linkCode=FAKE-2")
        );
    }

    #[test]
    fn what_has_no_link_is_refused() {
        for target in [
            private("https://www.roblox.com/share?code=FAKE&type=Server", None),
            private("FAKE&userId=1", None),
            private("", None),
            JoinTarget::FollowUser { user: UserId(9) },
        ] {
            assert_eq!(built(&target), None, "{target:?}");
        }
    }
}
