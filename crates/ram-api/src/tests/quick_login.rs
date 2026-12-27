use std::time::Duration;

use ram_core::error::{ApiError, NetworkFailure};
use ram_core::quick_login::{OfferStatus, QuickLoginCode};
use ram_core::traits::QuickLoginApi;
use serde_json::json;
use time::macros::datetime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

use super::common::*;

const ENTER: &str = "/auth-token-service/v1/login/enterCode";
const VALIDATE: &str = "/auth-token-service/v1/login/validateCode";
const STATUS: &str = "/auth-token-service/v1/login/status";
const CREATE: &str = "/auth-token-service/v1/login/create";

async fn look_up_against(response: ResponseTemplate) -> (ApiError, usize) {
    let (server, client, _) = start().await;
    on(&server, "POST", ENTER, response).await;
    let error = client.look_up(&who(COOKIE), code()).await.unwrap_err();
    (error, requests(&server).await.len())
}

fn csrf_refusal(token: &str) -> ResponseTemplate {
    reply(
        403,
        json!({ "code": 0, "message": "Token Validation Failed" }),
    )
    .append_header("x-csrf-token", token)
}

#[tokio::test]
async fn lookup_400_code_invalid() {
    let response = ResponseTemplate::new(400).set_body_string("\"CodeInvalid\"");
    assert_eq!(
        look_up_against(response).await,
        (ApiError::CodeInvalidOrExpired, 1)
    );
}

#[tokio::test]
async fn lookup_400_empty_body() {
    assert_eq!(
        look_up_against(ResponseTemplate::new(400)).await,
        (ApiError::CodeInvalidOrExpired, 1)
    );
}

#[tokio::test]
async fn lookup_400_unknown_json() {
    let response = reply(400, json!({ "surprise": [1, 2] }));
    assert_eq!(
        look_up_against(response).await,
        (ApiError::CodeInvalidOrExpired, 1)
    );
}

#[tokio::test]
async fn both_error_shapes_mean_an_invalid_code() {
    for body in [
        json!({ "errors": [{ "code": 1, "message": "CodeInvalid" }] }),
        json!({ "message": "CodeInvalid" }),
    ] {
        assert_eq!(
            look_up_against(reply(404, body)).await.0,
            ApiError::CodeInvalidOrExpired
        );
    }
}

#[tokio::test]
async fn lookup_401() {
    assert_eq!(
        look_up_against(ResponseTemplate::new(401)).await,
        (ApiError::SessionExpired, 1)
    );
}

#[tokio::test]
async fn lookup_403_then_success() {
    let (server, client, _) = start().await;
    Mock::given(method("POST"))
        .and(path(ENTER))
        .respond_with(csrf_refusal("FAKE-CSRF-1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    on(
        &server,
        "POST",
        ENTER,
        ok(json!({ "deviceInfo": "Chrome" })),
    )
    .await;

    let pending = client.look_up(&who(COOKIE), code()).await.unwrap();

    assert_eq!(pending.device().device.as_deref(), Some("Chrome"));
    assert_eq!(pending.device().location, None);
    let sent = requests(&server).await;
    assert_eq!(sent.len(), 2);
    assert_eq!(header(&sent[0], "x-csrf-token"), None);
    assert_eq!(header(&sent[1], "x-csrf-token"), Some("FAKE-CSRF-1"));
}

#[tokio::test]
async fn lookup_403_twice_sends_exactly_two_requests() {
    let (server, client, _) = start().await;
    Mock::given(method("POST"))
        .and(path(ENTER))
        .respond_with(csrf_refusal("FAKE-CSRF-1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    // Even a token that is new again does not buy a third try.
    on(&server, "POST", ENTER, csrf_refusal("FAKE-CSRF-2")).await;

    let error = client.look_up(&who(COOKIE), code()).await.unwrap_err();

    assert!(matches!(error, ApiError::Unexpected { status: 403, .. }));
    assert_eq!(requests(&server).await.len(), 2);
}

#[tokio::test]
async fn lookup_429_with_retry_after() {
    let response = ResponseTemplate::new(429)
        .append_header("retry-after", "5")
        .append_header("x-ratelimit-reset", "50");
    let wait = Some(Duration::from_secs(5));
    assert_eq!(
        look_up_against(response).await,
        (ApiError::RateLimited { retry_after: wait }, 1)
    );
}

#[tokio::test]
async fn lookup_429_without_retry_after() {
    let response = ResponseTemplate::new(429).append_header("x-ratelimit-reset", "50");
    let wait = Some(Duration::from_secs(50));
    assert_eq!(
        look_up_against(response).await,
        (ApiError::RateLimited { retry_after: wait }, 1)
    );
    assert_eq!(
        look_up_against(ResponseTemplate::new(429)).await.0,
        ApiError::RateLimited { retry_after: None }
    );
}

#[tokio::test]
async fn lookup_timeout_is_not_repeated() {
    let server = wiremock::MockServer::start().await;
    let slow = ok(json!({})).set_delay(Duration::from_secs(5));
    on(&server, "POST", ENTER, slow).await;
    let (client, _) = client_at(server.uri(), Duration::from_millis(300));

    let error = client.look_up(&who(COOKIE), code()).await.unwrap_err();

    assert_eq!(error, ApiError::Network(NetworkFailure::Timeout));
    assert_eq!(requests(&server).await.len(), 1);
}

#[tokio::test]
async fn lookup_malformed_200() {
    for body in ["<html>", "[1]", ""] {
        let response = ResponseTemplate::new(200).set_body_string(body);
        assert!(matches!(
            look_up_against(response).await.0,
            ApiError::Malformed { .. }
        ));
    }
}

#[tokio::test]
async fn lookup_challenge_stops() {
    let response = ResponseTemplate::new(403)
        .append_header("rblx-challenge-id", "FAKE-CHALLENGE-ID")
        .append_header("rblx-challenge-type", "twostepverification")
        .append_header("x-csrf-token", "FAKE-CSRF-1");
    let kind = Some("twostepverification".to_owned());
    assert_eq!(
        look_up_against(response).await,
        (ApiError::ChallengeRequired { kind }, 1)
    );
}

#[tokio::test]
async fn user_declines_and_nothing_more_is_sent() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;

    let pending = client.look_up(&who(COOKIE), code()).await.unwrap();
    drop(pending);

    let sent = requests(&server).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].url.path(), ENTER);
}

#[tokio::test]
async fn approve_success() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;
    let me = who(COOKIE);

    let mixed = QuickLoginCode::parse(" aB12cD ").unwrap();
    let pending = client.look_up(&me, mixed).await.unwrap();
    assert_eq!(pending.device().location.as_deref(), Some("Nowhere"));
    client.approve(&me, pending).await.unwrap();

    let sent = requests(&server).await;
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].url.path(), VALIDATE);
    for request in &sent {
        assert_eq!(body(request), json!({ "code": "aB12cD" }));
        assert_eq!(
            header(request, "cookie"),
            Some(".ROBLOSECURITY=FAKE-COOKIE-1")
        );
    }
}

#[tokio::test]
async fn approve_reports_a_dead_code() {
    let (server, client, _) = start().await;
    on(&server, "POST", VALIDATE, ResponseTemplate::new(400)).await;
    let error = client.approve(&who(COOKIE), approval()).await.unwrap_err();
    assert_eq!(error, ApiError::CodeInvalidOrExpired);
}

#[tokio::test]
async fn invalid_text_sends_nothing() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;
    for text in ["", "hello world", "12345", "12-456", "https://x"] {
        // The only way to a lookup is through `parse`.
        let sent = match QuickLoginCode::parse(text) {
            Ok(code) => client.look_up(&who(COOKIE), code).await.is_ok(),
            Err(error) => {
                assert!(matches!(error, ApiError::InvalidInput(_)));
                false
            }
        };
        assert!(!sent, "{text}");
    }
    assert!(requests(&server).await.is_empty());
}

#[tokio::test]
async fn offer_is_created_without_a_cookie() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;

    let offer = client.create_offer().await.unwrap();

    assert_eq!(offer.code.expose(), CODE);
    assert_eq!(offer.private_key.expose(), "FAKE-PRIVATE-KEY");
    assert_eq!(offer.expires_at, datetime!(2030-01-02 03:04:05 UTC));
    let sent = requests(&server).await;
    assert_eq!(header(&sent[0], "cookie"), None);
    assert_eq!(body(&sent[0]), json!({}));
}

#[tokio::test]
async fn offer_expiry_with_a_zone_or_unreadable() {
    for (sent, expected) in [
        (
            "2030-01-02T03:04:05+02:00",
            Some(datetime!(2030-01-02 01:04:05 UTC)),
        ),
        (
            "2030-01-02T03:04:05.123Z",
            Some(datetime!(2030-01-02 03:04:05.123 UTC)),
        ),
        ("soon", None),
    ] {
        let (server, client, _) = start().await;
        let body = json!({ "code": CODE, "privateKey": "k", "expirationTime": sent });
        on(&server, "POST", CREATE, ok(body)).await;
        let got = client.create_offer().await.unwrap().expires_at;
        match expected {
            Some(expected) => assert_eq!(got, expected),
            None => assert!(got > time::OffsetDateTime::now_utc()),
        }
    }
}

#[tokio::test]
async fn offer_with_an_unusable_code_is_malformed() {
    let (server, client, _) = start().await;
    let body = json!({ "code": "too long", "privateKey": "k" });
    on(&server, "POST", CREATE, ok(body)).await;
    assert!(matches!(
        client.create_offer().await,
        Err(ApiError::Malformed { .. })
    ));
}

#[tokio::test]
async fn every_poll_state() {
    let linked = OfferStatus::UserLinked {
        account_name: Some("builder".to_owned()),
    };
    for (state, expected) in [
        ("Created", OfferStatus::Created),
        ("UserLinked", linked),
        ("Validated", OfferStatus::Validated),
        ("Cancelled", OfferStatus::Cancelled),
        ("Expired", OfferStatus::Expired),
        ("CodeInvalid", OfferStatus::Expired),
    ] {
        let (server, client, _) = start().await;
        let body = json!({ "status": state, "accountName": "builder" });
        on(&server, "POST", STATUS, ok(body)).await;
        assert_eq!(client.poll_offer(&offer()).await.unwrap(), expected);
    }
}

#[tokio::test]
async fn poll_400_is_expired_and_an_unknown_state_is_not_guessed() {
    let (server, client, _) = start().await;
    let response = ResponseTemplate::new(400).set_body_string("\"CodeInvalid\"");
    on(&server, "POST", STATUS, response).await;
    assert_eq!(
        client.poll_offer(&offer()).await.unwrap(),
        OfferStatus::Expired
    );

    let (server, client, _) = start().await;
    on(&server, "POST", STATUS, ok(json!({ "status": "Novel" }))).await;
    assert!(matches!(
        client.poll_offer(&offer()).await,
        Err(ApiError::Malformed { .. })
    ));
}

#[tokio::test]
async fn cancel_sends_only_the_code() {
    let (server, client, _) = start().await;
    mount_all_ok(&server).await;
    client.cancel_offer(offer()).await.unwrap();
    let sent = requests(&server).await;
    assert_eq!(body(&sent[0]), json!({ "code": CODE }));
    assert_eq!(header(&sent[0], "cookie"), None);
}

#[tokio::test]
async fn redeem_returns_the_user_and_cookie() {
    let (server, client, sink) = start().await;
    Mock::given(method("POST"))
        .and(path("/v2/login"))
        .respond_with(csrf_refusal("FAKE-CSRF-1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    mount_all_ok(&server).await;

    let login = client.redeem_offer(offer()).await.unwrap();

    assert_eq!(login.user.name, "builder");
    assert_eq!(login.cookie.expose(), "FAKE-NEW-LOGIN");
    // There is no account yet, so there is nothing to report.
    assert!(sink.seen().is_empty());
    let sent = requests(&server).await;
    assert_eq!(sent.len(), 3);
    assert_eq!(
        body(&sent[1]),
        json!({ "ctype": "AuthToken", "cvalue": CODE, "password": "FAKE-PRIVATE-KEY" })
    );
    assert_eq!(
        header(&sent[2], "cookie"),
        Some(".ROBLOSECURITY=FAKE-NEW-LOGIN")
    );
}

#[tokio::test]
async fn redeem_failures() {
    let cases = [
        (ok(json!({})), "cookie"),
        (
            reply(400, json!({ "errors": [{ "message": "CodeInvalid" }] })),
            "code",
        ),
        (
            reply(400, json!({ "errors": [{ "message": "Other" }] })),
            "other",
        ),
        (
            ResponseTemplate::new(403).append_header("rblx-challenge-type", "captcha"),
            "challenge",
        ),
    ];
    for (response, case) in cases {
        let (server, client, _) = start().await;
        on(&server, "POST", "/v2/login", response).await;
        let error = client.redeem_offer(offer()).await.unwrap_err();
        let right = match case {
            "cookie" => matches!(error, ApiError::Malformed { .. }),
            "code" => error == ApiError::CodeInvalidOrExpired,
            "other" => matches!(error, ApiError::Unexpected { status: 400, .. }),
            _ => matches!(error, ApiError::ChallengeRequired { .. }),
        };
        assert!(right, "{case}: {error:?}");
        assert_eq!(requests(&server).await.len(), 1);
    }
}
