//! Replies, errors and the response body.

use std::convert::Infallible;
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper::body::{Body as HttpBody, Bytes, Frame, SizeHint};
use hyper::header::{self, HeaderValue};
use hyper::{Response, StatusCode};
use ram_core::{ApiError, Explain, LaunchError, WatchError};
use ram_engine::EngineError;
use serde::Serialize;
use tokio::sync::mpsc;

pub(crate) enum Body {
    Full(Option<Bytes>),
    Stream(mpsc::Receiver<Bytes>),
}

impl HttpBody for Body {
    type Data = Bytes;
    type Error = Infallible;

    /// Gives whole replies a `Content-Length` instead of chunks.
    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Full(bytes) => SizeHint::with_exact(bytes.as_ref().map_or(0, Bytes::len) as u64),
            Self::Stream(_) => SizeHint::default(),
        }
    }

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        match self.get_mut() {
            Self::Full(bytes) => Poll::Ready(bytes.take().map(|b| Ok(Frame::data(b)))),
            Self::Stream(chunks) => chunks
                .poll_recv(cx)
                .map(|chunk| chunk.map(|b| Ok(Frame::data(b)))),
        }
    }
}

pub(crate) fn respond(status: StatusCode, kind: &'static str, body: Body) -> Response<Body> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

pub(crate) fn text(status: StatusCode, body: String) -> Response<Body> {
    let body = Body::Full(Some(body.into()));
    respond(status, "text/plain; charset=utf-8", body)
}

pub(crate) fn json(status: StatusCode, value: &impl Serialize) -> Response<Body> {
    // Our own types always serialise.
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let body = Body::Full(Some(bytes.into()));
    respond(status, "application/json", body)
}

/// Why a request was refused or failed. Never holds a secret the client sent.
#[derive(Debug)]
pub(crate) struct Refusal {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub next_step: String,
    pub retry_after: Option<u64>,
}

impl Refusal {
    pub fn new(
        status: StatusCode,
        code: &'static str,
        message: impl Into<String>,
        next_step: impl Into<String>,
    ) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            next_step: next_step.into(),
            retry_after: None,
        }
    }

    pub fn invalid(message: &'static str) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            message,
            "Correct the request and send it again.",
        )
    }

    pub fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "There is nothing at that address.",
            "Check the address against docs/local-api.md.",
        )
    }

    pub fn wrong_method() -> Self {
        Self::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "That address does not take this HTTP method.",
            "Check the method in docs/local-api.md.",
        )
    }

    pub fn response(&self) -> Response<Body> {
        let body = serde_json::json!({ "error": {
            "code": self.code,
            "message": self.message,
            "next_step": self.next_step,
        }});
        self.with_headers(json(self.status, &body))
    }

    pub fn with_headers(&self, mut response: Response<Body>) -> Response<Body> {
        if self.status == StatusCode::UNAUTHORIZED {
            let bearer = HeaderValue::from_static("Bearer");
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, bearer);
        }
        if let Some(seconds) = self.retry_after {
            let headers = response.headers_mut();
            headers.insert(header::RETRY_AFTER, seconds.into());
        }
        response
    }
}

impl From<EngineError> for Refusal {
    fn from(error: EngineError) -> Self {
        use StatusCode as S;
        let (status, code) = match &error {
            EngineError::Locked => (S::SERVICE_UNAVAILABLE, "locked"),
            EngineError::NoSuchAccount => (S::NOT_FOUND, "no_such_account"),
            EngineError::NoSuchSession => (S::NOT_FOUND, "no_such_session"),
            EngineError::WrongUser => (S::CONFLICT, "wrong_user"),
            EngineError::Api(api) | EngineError::Launch(LaunchError::Api(api)) => match api {
                ApiError::SessionExpired => (S::CONFLICT, "session_expired"),
                ApiError::Moderated => (S::CONFLICT, "moderated"),
                ApiError::PinLocked => (S::CONFLICT, "pin_locked"),
                ApiError::ChallengeRequired { .. } => (S::CONFLICT, "challenge_required"),
                ApiError::NotFound => (S::NOT_FOUND, "not_found"),
                ApiError::InvalidInput(_) => (S::BAD_REQUEST, "invalid_request"),
                ApiError::RateLimited { .. } => (S::TOO_MANY_REQUESTS, "rate_limited"),
                _ => (S::BAD_GATEWAY, "roblox_error"),
            },
            EngineError::Launch(LaunchError::AccountExpired) => (S::CONFLICT, "session_expired"),
            EngineError::Launch(LaunchError::AccountModerated) => (S::CONFLICT, "moderated"),
            EngineError::Launch(LaunchError::Unsupported(_)) => (S::CONFLICT, "unsupported"),
            EngineError::Launch(LaunchError::ExperienceBan(_)) => (S::CONFLICT, "experience_ban"),
            EngineError::Launch(LaunchError::NeedsMultiInstance) => {
                (S::CONFLICT, "needs_multi_instance")
            }
            EngineError::Watch(WatchError::Gone) => (S::NOT_FOUND, "client_gone"),
            _ => (S::INTERNAL_SERVER_ERROR, "failed"),
        };
        let why = error.explain();
        let mut refusal = Self::new(status, code, why.message, why.next_step);
        if let EngineError::Api(ApiError::RateLimited { retry_after }) = error {
            refusal.retry_after = retry_after.map(|wait| wait.as_secs().max(1));
        }
        refusal
    }
}
