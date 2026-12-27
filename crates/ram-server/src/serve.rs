//! Accepting connections, and the checks every request passes first.

use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::body::{Body as _, Incoming};
use hyper::header;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use ram_core::AccountId;
use ram_core::settings::{ApiScope, LocalApiSettings};
use ram_engine::EngineError;
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tokio::time::Sleep;
use zeroize::Zeroizing;

use crate::reply::{Body, Refusal};
use crate::{Shared, audit, legacy, v1};

/// How long open requests get when the server stops.
const DRAIN: Duration = Duration::from_secs(5);

pub(crate) async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    let slots = Arc::new(Semaphore::new(shared.limits.max_connections));
    let mut stop = shared.stop.clone();
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            () = stopped(&mut stop) => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    // Over the limit the connection is dropped, not queued.
                    if let Ok(slot) = Arc::clone(&slots).try_acquire_owned() {
                        let shared = Arc::clone(&shared);
                        connections.spawn(async move {
                            connection(stream, peer, shared).await;
                            drop(slot);
                        });
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "a local API connection was not accepted");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = connections.join_next() => {}
        }
    }
    drop(listener);
    let drained = async { while connections.join_next().await.is_some() {} };
    if tokio::time::timeout(DRAIN, drained).await.is_err() {
        connections.shutdown().await;
    }
}

/// Returns when the server is told to stop or its handle is gone.
pub(crate) async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|stop| *stop).await;
}

async fn connection(stream: TcpStream, peer: SocketAddr, shared: Arc<Shared>) {
    let mut stop = shared.stop.clone();
    let io = TokioIo::new(Stalls {
        io: stream,
        limit: shared.limits.write_timeout,
        waiting: None,
    });
    let timeout = shared.limits.header_timeout;
    let service = service_fn(move |request| {
        let shared = Arc::clone(&shared);
        async move {
            // Its own task, so that a client that hangs up cannot cancel a
            // sign-in or a save half way.
            let task = tokio::spawn(handle(shared, peer, request));
            let response = task
                .await
                .unwrap_or_else(|_| Refusal::from(EngineError::TaskFailed).response());
            Ok::<_, Infallible>(response)
        }
    });
    let serving = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(timeout)
        // One request per connection, so nothing sits idle.
        .keep_alive(false)
        .max_buf_size(16 * 1024)
        .serve_connection(io, service);
    let mut serving = std::pin::pin!(serving);
    // Errors here are a client that broke off. Its bytes are not logged.
    tokio::select! {
        _ = serving.as_mut() => {}
        () = stopped(&mut stop) => {
            serving.as_mut().graceful_shutdown();
            let _ = serving.await;
        }
    }
}

/// Fails a write that the client has not taken for too long.
struct Stalls {
    io: TcpStream,
    limit: Duration,
    waiting: Option<Pin<Box<Sleep>>>,
}

impl Stalls {
    fn watch<T>(&mut self, cx: &mut Context<'_>, poll: Poll<io::Result<T>>) -> Poll<io::Result<T>> {
        if poll.is_ready() {
            self.waiting = None;
            return poll;
        }
        let limit = self.limit;
        let waiting = self
            .waiting
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(limit)));
        match waiting.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(Err(io::ErrorKind::TimedOut.into())),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl AsyncRead for Stalls {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_read(cx, buf)
    }
}

impl AsyncWrite for Stalls {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let poll = Pin::new(&mut this.io).poll_write(cx, buf);
        this.watch(cx, poll)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let poll = Pin::new(&mut this.io).poll_flush(cx);
        this.watch(cx, poll)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().io).poll_shutdown(cx)
    }
}

// ------------------------------------------------------------------- checks

/// Only loopback names with our port, so that a web site cannot point its own
/// name at this computer and be answered.
fn host_allowed(request: &Request<Incoming>, port: u16) -> bool {
    let allowed = |host: &str| {
        ["127.0.0.1", "localhost", "[::1]"]
            .iter()
            .any(|name| host.eq_ignore_ascii_case(&format!("{name}:{port}")))
    };
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let host = hosts.next().and_then(|value| value.to_str().ok());
    let only = hosts.next().is_none();
    let target = request.uri().authority();
    only && host.is_some_and(allowed) && target.is_none_or(|a| allowed(a.as_str()))
}

fn token_matches(request: &Request<Incoming>, shared: &Shared) -> bool {
    let Ok(Some(token)) = shared.engine.api_token() else {
        return false;
    };
    let mut values = request.headers().get_all(header::AUTHORIZATION).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return false;
    };
    let Some((scheme, given)) = value.as_bytes().split_at_checked(7) else {
        return false;
    };
    scheme.eq_ignore_ascii_case(b"Bearer ") && bool::from(given.ct_eq(token.expose().as_bytes()))
}

/// The settings as they are now, after the checks that apply to every request.
fn admit(request: &Request<Incoming>, shared: &Shared) -> Result<LocalApiSettings, Refusal> {
    let forbidden = |code, message, next_step| {
        Err(Refusal::new(
            StatusCode::FORBIDDEN,
            code,
            message,
            next_step,
        ))
    };
    if !host_allowed(request, shared.port) {
        return forbidden(
            "bad_host",
            "The Host header does not name this computer.",
            "Connect to 127.0.0.1 and the API port.",
        );
    }
    if request.headers().contains_key(header::ORIGIN) {
        return forbidden(
            "browser_refused",
            "Web pages may not use this API.",
            "Send the request from a program, without an Origin header.",
        );
    }
    if !token_matches(request, shared) {
        return Err(Refusal::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "The API token is missing or wrong.",
            "Send `Authorization: Bearer <token>` with the token from Suigin.",
        ));
    }
    let settings = shared.engine.settings().map_err(Refusal::from)?.api;
    if !settings.enabled {
        return forbidden(
            "api_off",
            "The local API is switched off.",
            "Turn it on in Suigin's settings.",
        );
    }
    Ok(settings)
}

pub(crate) fn scope_name(scope: ApiScope) -> &'static str {
    match scope {
        ApiScope::ReadAccounts => "read_accounts",
        ApiScope::EditAccounts => "edit_accounts",
        ApiScope::Launch => "launch",
        ApiScope::AccountActions => "account_actions",
        ApiScope::ImportAccounts => "import_accounts",
        ApiScope::ReadCookies => "read_cookies",
    }
}

pub(crate) fn require(settings: &LocalApiSettings, scope: ApiScope) -> Result<(), Refusal> {
    if settings.scopes.contains(&scope) {
        return Ok(());
    }
    let name = scope_name(scope);
    Err(Refusal::new(
        StatusCode::FORBIDDEN,
        "missing_scope",
        format!("The `{name}` permission is off."),
        format!("Turn on `{name}` in Suigin's Local API settings."),
    ))
}

/// Reads a body of at most `max_body` bytes. It may hold a secret.
pub(crate) async fn read_body(
    body: Incoming,
    shared: &Shared,
) -> Result<Zeroizing<Vec<u8>>, Refusal> {
    let max = shared.limits.max_body;
    let too_large = || {
        Refusal::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "The request body is too large.",
            "Send less data.",
        )
    };
    if body.size_hint().lower() > max as u64 {
        return Err(too_large());
    }
    let collect = Limited::new(body, max).collect();
    match tokio::time::timeout(shared.limits.body_timeout, collect).await {
        Ok(Ok(body)) => Ok(Zeroizing::new(body.to_bytes().to_vec())),
        Ok(Err(error)) if error.is::<LengthLimitError>() => Err(too_large()),
        Ok(Err(_)) => Err(Refusal::invalid("The request body could not be read.")),
        Err(_) => Err(Refusal::new(
            StatusCode::REQUEST_TIMEOUT,
            "timed_out",
            "The request body did not arrive in time.",
            "Send the whole body at once.",
        )),
    }
}

// ----------------------------------------------------------------- dispatch

async fn handle(
    shared: Arc<Shared>,
    peer: SocketAddr,
    request: Request<Incoming>,
) -> Response<Body> {
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or_default().to_owned();
    let call = legacy::Call::parse(&path, &query);
    // Noted before anything can refuse the request. The inner value is the
    // account it names, when we have it.
    let attempt: Option<Option<AccountId>> =
        v1::cookie_attempt(&path).or_else(|| call.as_ref()?.cookie_attempt(&shared));
    let listed = call
        .as_ref()
        .is_some_and(legacy::Call::asks_list_for_cookies);

    let admitted = admit(&request, &shared);
    // Old-style routes and reply shapes only while they are switched on.
    let call = call.filter(|_| {
        let settings = shared.engine.settings();
        settings.is_ok_and(|settings| settings.api.legacy_routes)
    });
    let answer = match admitted {
        Err(refusal) => Err(refusal),
        Ok(settings) => match &call {
            Some(call) => call.run(&shared, &settings, request).await,
            None => v1::run(&shared, &settings, request).await,
        },
    };
    let refused = answer.as_ref().err().map(|refusal| refusal.code);
    let response = match answer {
        Ok(response) => response,
        Err(refusal) => match &call {
            Some(call) => call.refused(&refusal),
            None => refusal.response(),
        },
    };

    if attempt.is_none() && !listed {
        return response;
    }
    // Lists never hold cookies, so asking one for them is always refused.
    let reason = refused.or_else(|| listed.then_some("lists_hold_no_cookies"));
    let entry = audit::Entry {
        time: OffsetDateTime::now_utc(),
        account: attempt.flatten(),
        client: peer,
        outcome: if reason.is_none() {
            "allowed"
        } else {
            "refused"
        },
        reason,
    };
    match shared.audit.record(&entry) {
        Ok(()) => response,
        // No cookie leaves without a record of it.
        Err(error) => {
            tracing::error!(%error, "the API audit log could not be written");
            Refusal::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "audit_failed",
                "The request could not be recorded, so it was not answered.",
                "Check that Suigin's log folder can be written to.",
            )
            .response()
        }
    }
}
