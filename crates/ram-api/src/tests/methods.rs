//! A success and a failure for every method outside Quick Log In.

use std::net::IpAddr;

use ram_core::account::{JobId, JoinTarget, PlaceId, PrivateCode, UniverseId, UserId};
use ram_core::error::ApiError;
use ram_core::roblox::{FollowPrivacy, JoinProbe, PresenceKind, ServerOrder};
use ram_core::secret::SecretString;
use ram_core::traits::{AccountActionsApi, AuthApi, GamesApi, UsersApi};
use serde_json::json;
use uuid::Uuid;
use wiremock::matchers::{any, path};
use wiremock::{Mock, ResponseTemplate};

use super::common::*;
use crate::{Endpoints, RobloxClient};

fn job() -> JobId {
    JobId(Uuid::parse_str(JOB).unwrap())
}

#[tokio::test]
async fn every_method_succeeds() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;
    let failed: Vec<_> = call_everything(&client)
        .await
        .into_iter()
        .filter(|(_, error)| error.is_some())
        .collect();
    assert!(failed.is_empty(), "{failed:?}");
}

#[tokio::test]
async fn every_method_reports_a_server_error_and_repeats_nothing() {
    let (server, client, _) = start().await;
    Mock::given(any())
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    for (name, error) in call_everything(&client).await {
        assert!(
            matches!(error, Some(ApiError::Unexpected { status: 500, .. })),
            "{name}: {error:?}"
        );
    }
    // One request per call, plus the assertion that precedes the ticket.
    assert_eq!(requests(&server).await.len(), 34);
}

#[tokio::test]
async fn session_values() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);

    assert_eq!(
        client.validate(&me.cookie).await.unwrap().user.id,
        UserId(5)
    );
    assert_eq!(
        client.auth_ticket(&me).await.unwrap().expose(),
        "FAKE-TICKET"
    );
    assert_eq!(
        client.sign_out_others(&me).await.unwrap().expose(),
        "FAKE-COOKIE-SIGNOUT"
    );

    let sent = requests(&server).await;
    assert_eq!(sent[2].url.path(), "/v1/authentication-ticket/");
    assert_eq!(
        body(&sent[2]),
        json!({ "clientAssertion": "FAKE-ASSERTION" })
    );
    assert_eq!(header(&sent[2], "referer"), Some("https://www.roblox.com/"));
}

#[tokio::test]
async fn ticket_without_an_assertion_sends_an_empty_object() {
    let (server, client, _) = start().await;
    on(
        &server,
        "GET",
        "/v1/client-assertion/",
        ResponseTemplate::new(500),
    )
    .await;
    mount_all_ok(&server).await;
    client.auth_ticket(&who(COOKIE)).await.unwrap();
    assert_eq!(body(&requests(&server).await[1]), json!({}));
}

#[tokio::test]
async fn moderated_accounts() {
    let (server, client, _) = start().await;
    let moderated = reply(
        403,
        json!({ "errors": [{ "message": "User is moderated" }] }),
    );
    on(&server, "POST", "/v1/authentication-ticket/", moderated).await;
    on(
        &server,
        "GET",
        "/v1/users/authenticated",
        ResponseTemplate::new(403),
    )
    .await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);
    assert_eq!(
        client.auth_ticket(&me).await.unwrap_err(),
        ApiError::Moderated
    );
    assert_eq!(
        client.validate(&me.cookie).await.unwrap_err(),
        ApiError::Moderated
    );
}

#[tokio::test]
async fn missing_replacement_cookie_and_ticket_are_errors() {
    let (server, client, _) = start().await;
    let empty = || ok(json!({}));
    on(
        &server,
        "POST",
        "/v1/logoutfromallsessionsandreauthenticate",
        empty(),
    )
    .await;
    on(&server, "POST", "/v1/authentication-ticket/", empty()).await;
    on(&server, "POST", "/v2/user/passwords/change", empty()).await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);
    assert!(matches!(
        client.sign_out_others(&me).await,
        Err(ApiError::Malformed { .. })
    ));
    assert!(matches!(
        client.auth_ticket(&me).await,
        Err(ApiError::Malformed { .. })
    ));
    let password: SecretString = "FAKE-PASS".into();
    let new = client.change_password(&me, &password, &password).await;
    assert!(new.unwrap().is_none());
}

#[tokio::test]
async fn user_values() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;

    assert_eq!(client.find_user(" builder ").await.unwrap().id, UserId(5));
    let presence = client.presence(None, &[UserId(5)]).await.unwrap().remove(0);
    assert_eq!(presence.kind, PresenceKind::InGame);
    assert_eq!(presence.job, Some(job()));
    assert_eq!(presence.place, Some(PlaceId(7)));
    assert_eq!(
        client.headshot_url(UserId(5)).await.unwrap().as_deref(),
        Some("https://img/5")
    );
}

#[tokio::test]
async fn unknown_user_and_empty_input() {
    let (server, client, _) = start().await;
    on(
        &server,
        "POST",
        "/v1/usernames/users",
        ok(json!({ "data": [] })),
    )
    .await;
    assert_eq!(client.find_user("x").await.unwrap_err(), ApiError::NotFound);
    assert!(matches!(
        client.find_user("  ").await,
        Err(ApiError::InvalidInput(_))
    ));
    assert!(matches!(
        client.search(" ", None).await,
        Err(ApiError::InvalidInput(_))
    ));
    assert_eq!(client.presence(None, &[]).await.unwrap(), []);
    assert_eq!(requests(&server).await.len(), 1);
}

#[tokio::test]
async fn presence_is_batched_by_50() {
    let (server, client, _) = start().await;
    let empty = ok(json!({ "userPresences": [] }));
    on(&server, "POST", "/v1/presence/users", empty).await;
    let ids: Vec<UserId> = (1..=120).chain(1..=3).map(UserId).collect();
    client.presence(None, &ids).await.unwrap();
    let sizes: Vec<usize> = requests(&server)
        .await
        .iter()
        .map(|r| body(r)["userIds"].as_array().unwrap().len())
        .collect();
    assert_eq!(sizes, [50, 50, 20]);
}

#[tokio::test]
async fn game_values() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);
    let place = PlaceId(7);

    let found = client.search("game", None).await.unwrap();
    assert_eq!((found.items[0].place, found.next), (place, None));
    for who in [Some(&me), None] {
        let game = client.game(who, place).await.unwrap();
        assert_eq!(game.name, "A game");
        assert_eq!(game.universe, Some(UniverseId(3)));
        assert_eq!(game.creator.as_deref(), Some("maker"));
    }
    assert_eq!(client.universe_of(place).await.unwrap(), UniverseId(3));
    let places = client.places_in(UniverseId(3), None).await.unwrap();
    assert_eq!(places.items[0].place, place);

    let servers = client
        .servers(None, place, ServerOrder::FewestPlayersFirst, None)
        .await
        .unwrap();
    assert_eq!((servers.items[0].job, servers.items[0].playing), (job(), 4));
    let url = requests(&server).await.pop().unwrap().url;
    assert_eq!(url.query(), Some("sortOrder=Asc&limit=100"));

    let private = client.private_servers(&me, place, None).await.unwrap();
    assert_eq!(private.items[0].access_code, PrivateCode(ACCESS.into()));
    assert_eq!(private.next.as_deref(), Some("next"));
}

#[tokio::test]
async fn join_replies() {
    let address = |text: &str| JoinProbe::Reachable {
        address: Some(text.parse::<IpAddr>().unwrap()),
    };
    let cases = [
        (json!({ "status": 6 }), JoinProbe::Full),
        (json!({ "status": 11 }), JoinProbe::Gone),
        (json!({ "status": 12 }), JoinProbe::NoAccess),
        (json!({ "status": 1 }), JoinProbe::Other { status: 1 }),
        (
            json!({ "status": 2, "joinScript": { "MachineAddress": "10.0.0.1", "UdmuxEndpoints": [{ "Address": "203.0.113.9" }] } }),
            address("203.0.113.9"),
        ),
        (
            json!({ "status": 2, "joinScript": { "MachineAddress": "203.0.113.8" } }),
            address("203.0.113.8"),
        ),
    ];
    for (response, expected) in cases {
        let (server, client, _) = start().await;
        on(&server, "POST", "/v1/join-game-instance", ok(response)).await;
        let got = client.probe_server(&who(COOKIE), PlaceId(7), job()).await;
        assert_eq!(got.unwrap(), expected);
        let sent = requests(&server).await;
        assert_eq!(header(&sent[0], "user-agent"), Some("Roblox/WinInet"));
    }
}

#[tokio::test]
async fn private_link_targets() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);
    let resolved = |link: &str, access: &str| JoinTarget::PrivateServer {
        place: PlaceId(7),
        link_code: PrivateCode(link.into()),
        access_code: Some(PrivateCode(access.into())),
    };

    let target = client.resolve_target(&me, private_target("123")).await;
    assert_eq!(target.unwrap(), resolved("123", ACCESS));

    let link = "https://www.roblox.com/share?code=FAKE-SHARE&type=Server";
    let target = client.resolve_target(&me, private_target(link)).await;
    assert_eq!(target.unwrap(), resolved("FAKE-RESOLVED-LINK", ""));
    let sent = requests(&server).await;
    assert_eq!(
        body(sent.last().unwrap()),
        json!({ "linkId": "FAKE-SHARE", "linkType": "Server" })
    );

    let place = JoinTarget::Place { place: PlaceId(7) };
    assert_eq!(
        client.resolve_target(&me, place.clone()).await.unwrap(),
        place
    );
    assert_eq!(requests(&server).await.len(), sent.len());
}

#[tokio::test]
async fn a_private_link_that_leads_nowhere_is_not_found() {
    let (server, client, _) = start().await;
    on(&server, "GET", "/games/7", ResponseTemplate::new(200)).await;
    let refused = reply(400, json!("bad link"));
    on(&server, "POST", "/sharelinks/v1/resolve-link", refused).await;
    let error = client
        .resolve_target(&who(COOKIE), private_target("123"))
        .await;
    assert_eq!(error.unwrap_err(), ApiError::NotFound);
}

#[tokio::test]
async fn player_finder() {
    let (server, client, _) = start().await;
    let headshot = ok(json!({ "data": [{ "state": "Completed", "imageUrl": "https://img/5" }] }));
    on(&server, "GET", "/v1/users/avatar-headshot", headshot).await;
    let page = |cursor: Option<&str>, tokens: Vec<String>| {
        ok(json!({ "nextPageCursor": cursor, "data": [{ "id": JOB, "playerTokens": tokens }] }))
    };
    let first: Vec<String> = (0..101).map(|i| format!("FAKE-TOKEN-{i}")).collect();
    Mock::given(path("/v1/games/7/servers/Public"))
        .respond_with(page(Some("p2"), first))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let second = page(None, vec!["FAKE-TOKEN-X".to_owned()]);
    on(&server, "GET", "/v1/games/7/servers/Public", second).await;
    let image = |url: &str| {
        ok(json!({ "data": [{ "requestId": "0", "state": "Completed", "imageUrl": url }] }))
    };
    Mock::given(path("/v1/batch"))
        .respond_with(image("https://img/other"))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    on(&server, "POST", "/v1/batch", image("https://img/5")).await;

    let found = client
        .find_player(None, PlaceId(7), UserId(5))
        .await
        .unwrap();

    assert_eq!(found.unwrap().player_tokens, ["FAKE-TOKEN-X"]);
    let sizes: Vec<usize> = requests(&server)
        .await
        .iter()
        .filter(|r| r.url.path() == "/v1/batch")
        .map(|r| body(r).as_array().unwrap().len())
        .collect();
    assert_eq!(sizes, [100, 1, 1]);
}

#[tokio::test]
async fn player_finder_stops_after_its_page_limit() {
    let (server, client, _) = start().await;
    let headshot = ok(json!({ "data": [{ "state": "Completed", "imageUrl": "https://img/5" }] }));
    on(&server, "GET", "/v1/users/avatar-headshot", headshot).await;
    let endless = ok(json!({ "nextPageCursor": "again", "data": [] }));
    on(&server, "GET", "/v1/games/7/servers/Public", endless).await;
    let found = client
        .find_player(None, PlaceId(7), UserId(5))
        .await
        .unwrap();
    assert_eq!(found, None);
    assert_eq!(requests(&server).await.len(), 11);
}

#[tokio::test]
async fn account_actions() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);
    let other = UserId(9);

    let pin = client.pin_state(&me).await.unwrap();
    assert!(pin.enabled && !pin.unlocked);
    client.unlock_pin(&me, &"9137".into()).await.unwrap();
    let (old, new): (SecretString, SecretString) = ("FAKE-OLD".into(), "FAKE-NEW".into());
    let cookie = client.change_password(&me, &old, &new).await.unwrap();
    assert_eq!(cookie.unwrap().expose(), "FAKE-COOKIE-PASSWORD");
    client
        .change_email(&me, &old, "a@example.invalid")
        .await
        .unwrap();
    client
        .set_follow_privacy(&me, FollowPrivacy::Everyone)
        .await
        .unwrap();
    client
        .set_display_name(&me, UserId(5), "New")
        .await
        .unwrap();
    client.send_friend_request(&me, other).await.unwrap();
    client.set_blocked(&me, other, true).await.unwrap();
    client.set_blocked(&me, other, false).await.unwrap();

    let sent = requests(&server).await;
    let text = |i: usize| String::from_utf8(sent[i].body.clone()).unwrap();
    assert_eq!(text(1), "pin=9137");
    assert_eq!(text(2), "currentPassword=FAKE-OLD&newPassword=FAKE-NEW");
    assert_eq!(
        text(3),
        "password=FAKE-OLD&emailAddress=a%40example.invalid"
    );
    assert_eq!(text(4), "FollowMePrivacy=All");
    assert_eq!(body(&sent[5]), json!({ "newDisplayName": "New" }));
    assert_eq!(sent[5].method.as_str(), "PATCH");
    assert_eq!(sent[8].url.path(), "/v1/users/9/unblock");

    let blocked = client.blocked_users(&me).await.unwrap();
    let names: Vec<_> = blocked.iter().map(|u| (u.id.0, u.name.as_str())).collect();
    assert_eq!(names, [(9, "blocked"), (10, "")]);
    assert_eq!(client.outfits(UserId(5)).await.unwrap()[0].name, "red");
    let worn = client.wear_outfit(&me, 21).await.unwrap();
    assert_eq!(worn.missing_assets, [44]);
}

#[tokio::test]
async fn bad_input_sends_nothing() {
    let (server, client, _) = start().await;
    let me = who(COOKIE);
    let empty: SecretString = "".into();
    let errors = [
        client.unlock_pin(&me, &"12a4".into()).await.unwrap_err(),
        client
            .change_password(&me, &empty, &empty)
            .await
            .unwrap_err(),
        client.change_email(&me, &empty, "x").await.unwrap_err(),
        client
            .set_display_name(&me, UserId(5), " ")
            .await
            .unwrap_err(),
        client
            .resolve_target(&me, private_target(" "))
            .await
            .unwrap_err(),
    ];
    for error in errors {
        assert!(matches!(error, ApiError::InvalidInput(_)), "{error:?}");
    }
    assert!(requests(&server).await.is_empty());
}

#[tokio::test]
async fn a_pin_that_stays_locked_and_an_outfit_step_that_fails() {
    let (server, client, _) = start().await;
    let locked = ok(json!({ "isEnabled": true, "unlockedUntil": 0 }));
    on(&server, "POST", "/v1/account/pin/unlock", locked).await;
    on(
        &server,
        "POST",
        "/v1/avatar/set-scales",
        ResponseTemplate::new(400),
    )
    .await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);

    let error = client.unlock_pin(&me, &"9137".into()).await;
    assert_eq!(error.unwrap_err(), ApiError::PinLocked);
    assert!(client.wear_outfit(&me, 21).await.is_err());
    // The steps after the failed one are not sent.
    let last = requests(&server).await.pop().unwrap();
    assert_eq!(last.url.path(), "/v1/avatar/set-scales");
}

#[tokio::test]
async fn pictures_are_batched_and_matched_by_id() {
    use ram_core::roblox::Picture;
    let (server, client, _) = start().await;
    let image = |id: u64, state: &str| json!({ "targetId": id, "state": state, "imageUrl": format!("https://img/{id}") });
    let faces =
        ok(json!({ "data": [image(2, "Completed"), image(1, "Completed"), image(3, "Pending")] }));
    on(&server, "GET", "/v1/users/avatar-headshot", faces).await;
    on(
        &server,
        "GET",
        "/v1/assets",
        ok(json!({ "data": [image(1, "Completed")] })),
    )
    .await;
    let mut wanted: Vec<_> = (1..=101).map(|id| Picture::User(UserId(id))).collect();
    wanted.push(Picture::Place(PlaceId(1)));
    let urls = client.picture_urls(&wanted).await.unwrap();
    assert_eq!(requests(&server).await.len(), 3);
    let first = (Picture::User(UserId(2)), "https://img/2".to_owned());
    assert_eq!(urls[0], first);
    assert!(urls.contains(&(Picture::Place(PlaceId(1)), "https://img/1".to_owned())));
    assert!(!urls.iter().any(|(of, _)| *of == Picture::User(UserId(3))));
}

#[tokio::test]
async fn pictures_come_only_from_the_picture_servers_and_have_a_size_limit() {
    let (server, client, _) = start().await;
    let bytes = |size| ResponseTemplate::new(200).set_body_bytes(vec![7u8; size]);
    on(&server, "GET", "/small", bytes(10)).await;
    on(&server, "GET", "/large", bytes(3 << 20)).await;
    let at = |path: &str| format!("{}{path}", server.uri());
    assert_eq!(client.picture(&at("/small")).await.unwrap(), [7; 10]);
    assert!(matches!(
        client.picture(&at("/large")).await,
        Err(ApiError::Malformed { .. })
    ));

    let live =
        RobloxClient::new(Endpoints::default(), std::sync::Arc::new(Sink::default())).unwrap();
    for url in [
        "http://tr.rbxcdn.com/1",
        "https://rbxcdn.com.example.invalid/1",
        "https://evilrbxcdn.com/1",
        "https://127.0.0.1/1",
        "file:///C:/1",
        "nonsense",
    ] {
        let answer = live.picture(url).await;
        assert!(matches!(answer, Err(ApiError::InvalidInput(_))), "{url}");
    }
}

#[tokio::test]
async fn a_401_means_signed_out_only_when_a_cookie_was_sent() {
    let (server, client, _) = start().await;
    let missing = ResponseTemplate::new(401).set_body_json(
        json!({ "errors": [{ "code": 9002, "message": "Authentication token is missing" }] }),
    );
    on(&server, "POST", "/v1/presence/users", missing).await;
    let users = [UserId(5)];
    assert!(matches!(
        client.presence(None, &users).await,
        Err(ApiError::Unexpected { status: 401, .. })
    ));
    assert_eq!(
        client
            .presence(Some(&who("FAKE-COOKIE")), &users)
            .await
            .unwrap_err(),
        ApiError::SessionExpired
    );
}
