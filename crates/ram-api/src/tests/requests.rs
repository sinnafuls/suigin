//! Cookies, CSRF tokens, redirects and retries.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ram_core::account::{JoinTarget, PlaceId, UserId};
use ram_core::error::{ApiError, NetworkFailure};
use ram_core::traits::{AccountActionsApi, AuthApi, GamesApi, UsersApi};
use reqwest::Url;
use serde_json::json;
use tokio::net::TcpListener;
use wiremock::matchers::{header as has_header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::common::*;
use crate::{Endpoints, RobloxClient};

#[tokio::test]
async fn a_rotated_cookie_reaches_the_sink_and_is_used_next() {
    let (server, client, sink) = start().await;
    let assertion = set_cookie(ok(json!({ "clientAssertion": "a" })), "FAKE-COOKIE-2");
    on(&server, "GET", "/v1/client-assertion/", assertion).await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);

    client.auth_ticket(&me).await.unwrap();

    assert_eq!(sink.seen(), [(me.account, "FAKE-COOKIE-2".to_owned())]);
    let sent = requests(&server).await;
    assert_eq!(
        header(&sent[1], "cookie"),
        Some(".ROBLOSECURITY=FAKE-COOKIE-2")
    );
}

#[tokio::test]
async fn rotation_is_reported_from_a_failed_response_too() {
    let (server, client, sink) = start().await;
    let failed = set_cookie(ResponseTemplate::new(500), "FAKE-COOKIE-2");
    on(&server, "GET", "/v1/account/pin", failed).await;
    let me = who(COOKIE);
    assert!(client.pin_state(&me).await.is_err());
    assert_eq!(sink.seen(), [(me.account, "FAKE-COOKIE-2".to_owned())]);
}

#[tokio::test]
async fn an_unchanged_or_cleared_cookie_is_not_reported() {
    let (server, client, sink) = start().await;
    let response = set_cookie(set_cookie(ok(json!({ "isEnabled": false })), COOKIE), "");
    on(&server, "GET", "/v1/account/pin", response).await;
    client.pin_state(&who(COOKIE)).await.unwrap();
    assert!(sink.seen().is_empty());
}

#[tokio::test]
async fn accounts_never_share_cookies_or_tokens() {
    let (server, client, sink) = start().await;
    let friend = "/v1/users/9/request-friendship";
    for n in ["1", "2"] {
        let cookie = format!(".ROBLOSECURITY=FAKE-COOKIE-{n}");
        let token = format!("FAKE-CSRF-{n}");
        Mock::given(method("POST"))
            .and(path(friend))
            .and(has_header("cookie", cookie.as_str()))
            .and(has_header("x-csrf-token", token.as_str()))
            .respond_with(ok(json!({})))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(friend))
            .and(has_header("cookie", cookie.as_str()))
            .respond_with(ResponseTemplate::new(403).append_header("x-csrf-token", token.as_str()))
            .mount(&server)
            .await;
    }
    let first = who("FAKE-COOKIE-1");
    let second = who("FAKE-COOKIE-2");

    for me in [&first, &second, &first, &second] {
        client.send_friend_request(me, UserId(9)).await.unwrap();
    }

    let sent = requests(&server).await;
    // One refusal for each account, then every call goes straight through.
    assert_eq!(sent.len(), 6);
    for request in &sent {
        let n = header(request, "cookie").unwrap().chars().last().unwrap();
        if let Some(token) = header(request, "x-csrf-token") {
            assert!(token.ends_with(n));
        }
    }
    assert!(sink.seen().is_empty());
}

#[tokio::test]
async fn a_redirect_to_another_host_is_not_followed() {
    let (server, client, _) = start().await;
    let elsewhere = MockServer::start().await;
    let target = format!("{}/games/7", elsewhere.uri());
    let away = ResponseTemplate::new(302).append_header("location", target.as_str());
    on(&server, "GET", "/games/7", away.clone()).await;
    on(&server, "GET", "/v1/account/pin", away).await;
    let me = who(COOKIE);

    let link = client.resolve_target(&me, private_target("123")).await;
    assert!(matches!(
        link,
        Err(ApiError::Unexpected { status: 302, .. })
    ));
    assert!(client.pin_state(&me).await.is_err());

    assert!(requests(&elsewhere).await.is_empty());
}

#[tokio::test]
async fn the_access_code_is_read_from_the_final_page() {
    let (server, client, _) = start().await;
    let away = ResponseTemplate::new(302).append_header("location", "/games/7/name?x=1");
    on(&server, "GET", "/games/7", away).await;
    let page = format!("Roblox.GameLauncher.joinPrivateGame(7,'{ACCESS}', 'l')");
    let page = ResponseTemplate::new(200).set_body_string(page);
    on(&server, "GET", "/games/7/name", page).await;

    let target = client
        .resolve_target(&who(COOKIE), private_target("123"))
        .await
        .unwrap();

    assert!(matches!(
        target,
        JoinTarget::PrivateServer { access_code: Some(code), .. } if code.0 == ACCESS
    ));
    assert_eq!(
        header(&requests(&server).await[1], "cookie"),
        Some(".ROBLOSECURITY=FAKE-COOKIE-1")
    );
}

#[test]
fn live_cookies_go_only_to_https_roblox() {
    let sink = Arc::new(Sink::default());
    let client = RobloxClient::new(Endpoints::default(), sink).unwrap();
    let trusts = |url| client.trusts(&Url::parse(url).unwrap());
    assert!(trusts("https://www.roblox.com/x"));
    assert!(trusts("https://roblox.com/x"));
    for url in [
        "http://www.roblox.com/x",
        "https://evilroblox.com/x",
        "https://roblox.com.example/x",
        "https://127.0.0.1/x",
    ] {
        assert!(!trusts(url), "{url}");
    }
}

#[test]
fn a_bad_server_address_is_refused() {
    let sink = Arc::new(Sink::default());
    let client = RobloxClient::new(Endpoints::all_at("not a url"), sink);
    assert!(matches!(client, Err(ApiError::InvalidInput(_))));
}

/// Accepts connections and drops them, counting.
async fn hang_up() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            seen.fetch_add(1, Ordering::SeqCst);
            drop(socket);
        }
    });
    (url, count)
}

#[tokio::test]
async fn only_reads_retry_a_broken_connection_and_only_once() {
    let (url, count) = hang_up().await;
    let (client, _) = client_at(url, Duration::from_secs(20));

    let read = client.universe_of(PlaceId(7)).await.unwrap_err();
    assert!(matches!(read, ApiError::Network(n) if n != NetworkFailure::Timeout));
    assert_eq!(count.load(Ordering::SeqCst), 2);

    assert!(client.find_user("x").await.is_err());
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn validate_returns_the_rotated_cookie() {
    let (server, client, sink) = start().await;
    let user = set_cookie(ok(user_json(5, "builder")), "FAKE-COOKIE-2");
    on(&server, "GET", "/v1/users/authenticated", user).await;
    let login = client.validate(&COOKIE.into()).await.unwrap();
    assert_eq!(login.cookie.expose(), "FAKE-COOKIE-2");
    assert!(sink.seen().is_empty());
}
