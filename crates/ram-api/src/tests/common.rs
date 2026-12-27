//! A test server, a recording cookie sink and canned replies. All values are
//! made up.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ram_core::account::{
    AccountId, Credential, JobId, JoinTarget, PlaceId, PrivateCode, UniverseId, UserId,
};
use ram_core::error::ApiError;
use ram_core::quick_login::{DeviceInfo, LoginOffer, PendingApproval, QuickLoginCode};
use ram_core::roblox::{FollowPrivacy, Picture, ServerOrder};
use ram_core::secret::SecretString;
use ram_core::traits::{AccountActionsApi, AuthApi, CookieSink, GamesApi, QuickLoginApi, UsersApi};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::{Endpoints, RobloxClient};

pub const COOKIE: &str = "FAKE-COOKIE-1";
pub const CODE: &str = "FAKE12";
pub const JOB: &str = "11111111-2222-3333-4444-555555555555";
pub const ACCESS: &str = "FAKEaaaa-bbbb-cccc-dddd-eeee";

#[derive(Default)]
pub struct Sink(Mutex<Vec<(AccountId, String)>>);

impl Sink {
    pub fn seen(&self) -> Vec<(AccountId, String)> {
        self.0.lock().unwrap().clone()
    }
}

impl CookieSink for Sink {
    fn cookie_rotated(&self, account: AccountId, _sent: &SecretString, cookie: SecretString) {
        self.0
            .lock()
            .unwrap()
            .push((account, cookie.expose().clone()));
    }
}

pub fn client_at(url: String, timeout: Duration) -> (RobloxClient, Arc<Sink>) {
    let sink = Arc::new(Sink::default());
    let client = RobloxClient::with_timeout(Endpoints::all_at(url), sink.clone(), timeout).unwrap();
    (client, sink)
}

pub async fn start() -> (MockServer, RobloxClient, Arc<Sink>) {
    let server = MockServer::start().await;
    let (client, sink) = client_at(server.uri(), Duration::from_secs(20));
    (server, client, sink)
}

pub fn who(cookie: &str) -> Credential {
    Credential {
        account: AccountId::random(),
        cookie: cookie.into(),
    }
}

pub fn code() -> QuickLoginCode {
    QuickLoginCode::parse(CODE).unwrap()
}

pub fn offer() -> LoginOffer {
    LoginOffer {
        code: code(),
        private_key: "FAKE-PRIVATE-KEY".into(),
        expires_at: OffsetDateTime::UNIX_EPOCH,
    }
}

pub fn approval() -> PendingApproval {
    PendingApproval::from_lookup(
        code(),
        DeviceInfo {
            device: None,
            location: None,
        },
    )
}

pub fn private_target(link: &str) -> JoinTarget {
    JoinTarget::PrivateServer {
        place: PlaceId(7),
        link_code: PrivateCode(link.to_owned()),
        access_code: None,
    }
}

pub fn reply(status: u16, body: Value) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(body)
}

pub fn ok(body: Value) -> ResponseTemplate {
    reply(200, body)
}

pub fn set_cookie(response: ResponseTemplate, cookie: &str) -> ResponseTemplate {
    response.append_header(
        "set-cookie",
        format!(".ROBLOSECURITY={cookie}; domain=.roblox.com; path=/; HttpOnly").as_str(),
    )
}

pub async fn on(server: &MockServer, verb: &str, at: &str, response: ResponseTemplate) {
    Mock::given(method(verb))
        .and(path(at))
        .respond_with(response)
        .mount(server)
        .await;
}

pub async fn requests(server: &MockServer) -> Vec<wiremock::Request> {
    server.received_requests().await.unwrap()
}

pub fn header<'a>(request: &'a wiremock::Request, name: &str) -> Option<&'a str> {
    request.headers.get(name).map(|v| v.to_str().unwrap())
}

pub fn body(request: &wiremock::Request) -> Value {
    serde_json::from_slice(&request.body).unwrap()
}

pub fn user_json(id: u64, name: &str) -> Value {
    json!({ "id": id, "name": name, "displayName": name })
}

/// A success reply for every endpoint the client uses.
pub async fn mount_all_ok(server: &MockServer) {
    let login = "/auth-token-service/v1/login";
    let user = user_json(5, "builder");
    let thumbnail =
        json!({ "data": [{ "targetId": 5, "state": "Completed", "imageUrl": "https://img/5" }] });
    let posts = [
        (
            format!("{login}/create"),
            json!({ "code": CODE, "privateKey": "FAKE-PRIVATE-KEY", "status": "Created", "expirationTime": "2030-01-02T03:04:05" }),
        ),
        (
            format!("{login}/status"),
            json!({ "status": "UserLinked", "accountName": "builder" }),
        ),
        (format!("{login}/cancel"), json!({})),
        (
            format!("{login}/enterCode"),
            json!({ "deviceInfo": "Chrome", "location": "Nowhere" }),
        ),
        (format!("{login}/validateCode"), json!({})),
        ("/v1/usernames/users".into(), json!({ "data": [user] })),
        (
            "/v1/users".into(),
            json!({ "data": [user_json(9, "blocked")] }),
        ),
        (
            "/v1/presence/users".into(),
            json!({ "userPresences": [{ "userPresenceType": 2, "userId": 5, "placeId": 7, "universeId": 3, "gameId": JOB, "lastLocation": "A game" }] }),
        ),
        (
            "/v1/batch".into(),
            json!({ "data": [{ "requestId": "0", "state": "Completed", "imageUrl": "https://img/5" }] }),
        ),
        (
            "/v1/join-game-instance".into(),
            json!({ "status": 2, "joinScript": { "MachineAddress": "10.0.0.1", "ServerPort": 1, "UdmuxEndpoints": [{ "Address": "203.0.113.9" }] } }),
        ),
        (
            "/sharelinks/v1/resolve-link".into(),
            json!({ "privateServerInviteData": { "linkCode": "FAKE-RESOLVED-LINK", "status": "Valid" } }),
        ),
        (
            "/v1/account/pin/unlock".into(),
            json!({ "isEnabled": true, "unlockedUntil": 300 }),
        ),
        ("/v1/email".into(), json!({})),
        ("/account/settings/follow-me-privacy".into(), json!({})),
        ("/v1/users/9/request-friendship".into(), json!({})),
        ("/v1/users/9/block".into(), json!({})),
        ("/v1/users/9/unblock".into(), json!({})),
        ("/v1/avatar/set-player-avatar-type".into(), json!({})),
        ("/v1/avatar/set-scales".into(), json!({})),
        ("/v1/avatar/set-body-colors".into(), json!({})),
        (
            "/v2/avatar/set-wearing-assets".into(),
            json!({ "invalidAssetIds": [44] }),
        ),
    ];
    for (at, response) in posts {
        on(server, "POST", &at, ok(response)).await;
    }
    let gets = [
        ("/v1/users/authenticated", user.clone()),
        (
            "/v1/client-assertion/",
            json!({ "clientAssertion": "FAKE-ASSERTION" }),
        ),
        ("/v1/users/avatar-headshot", thumbnail.clone()),
        ("/v1/assets", thumbnail),
        (
            "/search-api/omni-search",
            json!({ "searchResults": [{ "contents": [{ "universeId": 3, "rootPlaceId": 7, "name": "A game", "creatorName": "maker", "playerCount": 12 }] }], "nextPageToken": "" }),
        ),
        (
            "/v1/games/multiget-place-details",
            json!([{ "placeId": 7, "universeId": 3, "name": "A game", "builder": "maker" }]),
        ),
        (
            "/v2/assets/7/details",
            json!({ "Name": "A game", "Creator": { "Name": "maker" } }),
        ),
        (
            "/universes/v1/places/7/universe",
            json!({ "universeId": 3 }),
        ),
        (
            "/v1/universes/3/places",
            json!({ "data": [{ "id": 7, "name": "A game" }], "nextPageCursor": null }),
        ),
        (
            "/v1/games/7/servers/Public",
            json!({ "nextPageCursor": null, "data": [{ "id": JOB, "maxPlayers": 10, "playing": 4, "ping": 80, "fps": 59.5, "playerTokens": ["FAKE-PLAYER-TOKEN"] }] }),
        ),
        (
            "/v1/games/7/servers/VIP",
            json!({ "nextPageCursor": "next", "data": [{ "name": "mine", "accessCode": ACCESS, "owner": user, "playing": 1, "maxPlayers": 8 }] }),
        ),
        (
            "/v1/account/pin",
            json!({ "isEnabled": true, "unlockedUntil": null }),
        ),
        (
            "/v1/users/get-detailed-blocked-users",
            json!({ "blockedUsers": [{ "userId": 9 }, { "userId": 10 }] }),
        ),
        (
            "/v1/users/5/outfits",
            json!({ "data": [{ "id": 21, "name": "red" }] }),
        ),
        (
            "/v1/outfits/21/details",
            json!({ "playerAvatarType": "R15", "scale": { "height": 1 }, "bodyColors": { "headColorId": 1 }, "assets": [{ "id": 44 }] }),
        ),
    ];
    for (at, response) in gets {
        on(server, "GET", at, ok(response)).await;
    }
    let page = format!("x Roblox.GameLauncher.joinPrivateGame(7, '{ACCESS}', 'l'); y");
    on(
        server,
        "GET",
        "/games/7",
        ResponseTemplate::new(200).set_body_string(page),
    )
    .await;
    on(
        server,
        "POST",
        "/v2/login",
        set_cookie(ok(json!({})), "FAKE-NEW-LOGIN"),
    )
    .await;
    let ticket = ok(json!({})).append_header("rbx-authentication-ticket", "FAKE-TICKET");
    on(server, "POST", "/v1/authentication-ticket/", ticket).await;
    let signed_out = set_cookie(ok(json!({})), "FAKE-COOKIE-SIGNOUT");
    on(
        server,
        "POST",
        "/v1/logoutfromallsessionsandreauthenticate",
        signed_out,
    )
    .await;
    let changed = set_cookie(ok(json!({})), "FAKE-COOKIE-PASSWORD");
    on(server, "POST", "/v2/user/passwords/change", changed).await;
    on(server, "PATCH", "/v1/users/5/display-names", ok(json!({}))).await;
}

/// Calls every method once, with a secret wherever one fits.
pub async fn call_everything(client: &RobloxClient) -> Vec<(&'static str, Option<ApiError>)> {
    let me = who(COOKIE);
    let secret = |v: &str| SecretString::from(v);
    let (user, other, place) = (UserId(5), UserId(9), PlaceId(7));
    let job = JobId(Uuid::parse_str(JOB).unwrap());
    let mut out = Vec::new();
    macro_rules! run {
        ($($name:ident($($arg:expr),*);)*) => {$(
            out.push((stringify!($name), client.$name($($arg),*).await.err()));
        )*};
    }
    run! {
        validate(&me.cookie);
        auth_ticket(&me);
        sign_out_others(&me);
        look_up(&me, code());
        approve(&me, approval());
        create_offer();
        poll_offer(&offer());
        cancel_offer(offer());
        redeem_offer(offer());
        find_user("builder");
        presence(Some(&me), &[user]);
        headshot_url(user);
        search("game", None);
        game(Some(&me), place);
        universe_of(place);
        places_in(UniverseId(3), None);
        picture_urls(&[Picture::User(user), Picture::Place(place)]);
        servers(Some(&me), place, ServerOrder::MostPlayersFirst, Some("c"));
        private_servers(&me, place, None);
        probe_server(&me, place, job);
        resolve_target(&me, private_target("FAKE-LINK"));
        find_player(Some(&me), place, user);
        pin_state(&me);
        unlock_pin(&me, &secret("9137"));
        change_password(&me, &secret("FAKE-OLD-PASS"), &secret("FAKE-NEW-PASS"));
        change_email(&me, &secret("FAKE-PASS"), "FAKE@example.invalid");
        set_follow_privacy(&me, FollowPrivacy::Friends);
        set_display_name(&me, user, "Name");
        send_friend_request(&me, other);
        set_blocked(&me, other, true);
        blocked_users(&me);
        outfits(user);
        wear_outfit(&me, 21);
    }
    out
}
