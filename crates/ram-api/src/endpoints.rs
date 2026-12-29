//! Every URL the client uses. Statuses are those of `docs/roblox-api.md`:
//! `confirmed` means a current client's source or a recorded response shows it,
//! `assumed` means only the 2024 C# shows it or there is no current evidence.

use reqwest::{Method, Url};

/// The Referer and Origin the website sends (confirmed, RoALT).
pub(crate) const WEB_ORIGIN: &str = "https://www.roblox.com";
pub(crate) const WEB_REFERER: &str = "https://www.roblox.com/";
/// Referer for account settings on the website (confirmed, MultiAlt).
pub(crate) const MY_ACCOUNT_REFERER: &str = "https://www.roblox.com/my/account";
/// The User-Agent the C# sends to the game join host (assumed).
pub(crate) const GAME_JOIN_AGENT: &str = "Roblox/WinInet";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Host {
    Apis,
    Auth,
    Users,
    UserModeration,
    Www,
    Games,
    Presence,
    Thumbnails,
    Economy,
    AccountSettings,
    Friends,
    GameJoin,
    Develop,
    Avatar,
}

impl Host {
    fn live(self) -> &'static str {
        match self {
            Self::Apis => "https://apis.roblox.com",
            Self::Auth => "https://auth.roblox.com",
            Self::Users => "https://users.roblox.com",
            Self::UserModeration => "https://usermoderation.roblox.com",
            Self::Www => "https://www.roblox.com",
            Self::Games => "https://games.roblox.com",
            Self::Presence => "https://presence.roblox.com",
            Self::Thumbnails => "https://thumbnails.roblox.com",
            Self::Economy => "https://economy.roblox.com",
            Self::AccountSettings => "https://accountsettings.roblox.com",
            Self::Friends => "https://friends.roblox.com",
            Self::GameJoin => "https://gamejoin.roblox.com",
            Self::Develop => "https://develop.roblox.com",
            Self::Avatar => "https://avatar.roblox.com",
        }
    }
}

/// Where requests go. The default is live Roblox.
#[derive(Clone, Debug, Default)]
pub struct Endpoints {
    test_server: Option<String>,
}

impl Endpoints {
    /// Sends every host to one test server, which is then trusted with cookies.
    pub fn all_at(url: impl Into<String>) -> Self {
        Self {
            test_server: Some(url.into()),
        }
    }

    pub(crate) fn test_server(&self) -> Option<&str> {
        self.test_server.as_deref()
    }

    pub(crate) fn base(&self, host: Host) -> &str {
        self.test_server().unwrap_or(host.live())
    }
}

/// One endpoint. `path` is a template and is the only part that gets logged.
#[derive(Clone, Debug)]
pub(crate) struct Route {
    pub method: Method,
    pub host: Host,
    pub path: &'static str,
}

impl Route {
    pub(crate) fn url(&self, endpoints: &Endpoints, ids: &[(&str, u64)]) -> Option<Url> {
        let mut url = Url::parse(endpoints.base(self.host)).ok()?;
        let mut path = self.path.to_owned();
        for (name, id) in ids {
            path = path.replace(name, &id.to_string());
        }
        url.set_path(&path);
        Some(url)
    }
}

macro_rules! routes {
    ($($(#[$doc:meta])* $name:ident = $method:ident $host:ident $path:literal;)*) => {$(
        $(#[$doc])*
        pub(crate) const $name: Route = Route {
            method: Method::$method,
            host: Host::$host,
            path: $path,
        };
    )*};
}

routes! {
    // ---- Quick Log In
    /// confirmed
    LOGIN_CREATE = POST Apis "/auth-token-service/v1/login/create";
    /// confirmed
    LOGIN_STATUS = POST Apis "/auth-token-service/v1/login/status";
    /// confirmed (one client)
    LOGIN_CANCEL = POST Apis "/auth-token-service/v1/login/cancel";
    /// confirmed path; response fields assumed
    LOGIN_ENTER_CODE = POST Apis "/auth-token-service/v1/login/enterCode";
    /// confirmed path
    LOGIN_VALIDATE_CODE = POST Apis "/auth-token-service/v1/login/validateCode";
    /// confirmed
    LOGIN = POST Auth "/v2/login";

    // ---- Session
    /// confirmed
    AUTHENTICATED_USER = GET Users "/v1/users/authenticated";
    /// confirmed
    CLIENT_ASSERTION = GET Auth "/v1/client-assertion/";
    /// confirmed
    AUTH_TICKET = POST Auth "/v1/authentication-ticket/";
    /// confirmed, but v1 against v2 is unproven. v2 is deliberately not tried.
    SIGN_OUT_OTHERS = POST Auth "/v1/logoutfromallsessionsandreauthenticate";

    // ---- Launch challenges. All assumed from public reverse engineering.
    /// assumed; unverified live
    POW_PUZZLE = GET Apis "/proof-of-work-service/v1/pow-puzzle";
    /// assumed; unverified live
    POW_ANSWER = POST Apis "/proof-of-work-service/v1/pow-puzzle";
    /// assumed; unverified live
    CHALLENGE_CONTINUE = POST Apis "/challenge/v1/continue";

    // ---- Users, presence, thumbnails
    /// confirmed
    USERNAMES = POST Users "/v1/usernames/users";
    /// confirmed (profile); only `isBanned` is read
    USER = GET Users "/v1/users/{userId}";
    /// assumed
    NOT_APPROVED_V2 = GET UserModeration "/v2/not-approved";
    /// assumed
    NOT_APPROVED_V1 = GET UserModeration "/v1/not-approved";
    /// confirmed
    USERS_BY_ID = POST Users "/v1/users";
    /// confirmed
    PRESENCE = POST Presence "/v1/presence/users";
    /// confirmed
    HEADSHOTS = GET Thumbnails "/v1/users/avatar-headshot";
    /// assumed
    THUMBNAIL_BATCH = POST Thumbnails "/v1/batch";
    /// confirmed
    ASSET_THUMBNAILS = GET Thumbnails "/v1/assets";

    // ---- Games and servers
    /// confirmed as an endpoint; the response shape is assumed, with no evidence
    /// in the repository
    SEARCH = GET Apis "/search-api/omni-search";
    /// assumed
    PLACE_DETAILS = GET Games "/v1/games/multiget-place-details";
    /// assumed
    ASSET_DETAILS = GET Economy "/v2/assets/{placeId}/details";
    /// confirmed
    PLACE_UNIVERSE = GET Apis "/universes/v1/places/{placeId}/universe";
    /// confirmed
    UNIVERSE_PLACES = GET Develop "/v1/universes/{universeId}/places";
    /// confirmed (v1; v2 is also in use elsewhere)
    PUBLIC_SERVERS = GET Games "/v1/games/{placeId}/servers/Public";
    /// assumed
    PRIVATE_SERVERS = GET Games "/v1/games/{placeId}/servers/VIP";
    /// assumed: named by the project owner, never seen live
    PRIVATE_SERVER_CREATE = POST Games "/v1/games/vip-servers/{universeId}";
    /// assumed
    PRIVATE_SERVER_UPDATE = PATCH Games "/v1/vip-servers/{vipId}";
    /// confirmed; the ban fields of its reply are assumed
    JOIN_GAME = POST GameJoin "/v1/join-game";
    /// confirmed
    JOIN_GAME_INSTANCE = POST GameJoin "/v1/join-game-instance";
    /// assumed to still carry the access code
    GAME_PAGE = GET Www "/games/{placeId}";
    /// confirmed
    RESOLVE_SHARE_LINK = POST Apis "/sharelinks/v1/resolve-link";

    // ---- Account actions
    /// confirmed
    PIN_STATE = GET Auth "/v1/account/pin";
    /// confirmed
    PIN_UNLOCK = POST Auth "/v1/account/pin/unlock";
    /// confirmed
    CHANGE_PASSWORD = POST Auth "/v2/user/passwords/change";
    /// confirmed
    CHANGE_EMAIL = POST AccountSettings "/v1/email";
    /// confirmed
    FOLLOW_PRIVACY = POST Www "/account/settings/follow-me-privacy";
    /// confirmed
    DISPLAY_NAME = PATCH Users "/v1/users/{userId}/display-names";
    /// confirmed
    FRIEND_REQUEST = POST Friends "/v1/users/{userId}/request-friendship";
    /// assumed (host from the C#)
    BLOCK = POST AccountSettings "/v1/users/{userId}/block";
    /// assumed (host from the C#)
    UNBLOCK = POST AccountSettings "/v1/users/{userId}/unblock";
    /// assumed (host from the C#)
    BLOCKED_USERS = GET AccountSettings "/v1/users/get-detailed-blocked-users";
    /// assumed
    OUTFITS = GET Avatar "/v1/users/{userId}/outfits";
    /// assumed (C# only)
    OUTFIT_DETAILS = GET Avatar "/v1/outfits/{outfitId}/details";
    /// assumed
    SET_AVATAR_TYPE = POST Avatar "/v1/avatar/set-player-avatar-type";
    /// assumed
    SET_SCALES = POST Avatar "/v1/avatar/set-scales";
    /// assumed
    SET_BODY_COLORS = POST Avatar "/v1/avatar/set-body-colors";
    /// assumed
    SET_WEARING = POST Avatar "/v2/avatar/set-wearing-assets";
}
