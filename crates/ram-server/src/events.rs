//! `GET /v1/events`: the engine's events as server-sent events.

use std::sync::Arc;
use std::time::Duration;

use hyper::body::Bytes;
use hyper::{Response, StatusCode};
use ram_core::settings::ApiScope;
use ram_core::{Event, SecretString};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

use crate::reply::{self, Body, Refusal};
use crate::{Shared, serve};

/// Keeps a quiet stream alive and re-checks the permission.
const PING: Duration = Duration::from_secs(15);

pub(crate) fn stream(shared: &Arc<Shared>) -> Result<Response<Body>, Refusal> {
    let slot = Arc::clone(&shared.streams)
        .try_acquire_owned()
        .map_err(|_| {
            Refusal::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_streams",
                "Too many event streams are open.",
                "Close one and try again.",
            )
        })?;
    let token = shared.engine.api_token()?;
    let mut events = shared.engine.events();
    let (send, chunks) = mpsc::channel::<Bytes>(64);
    let shared = Arc::clone(shared);
    tokio::spawn(async move {
        let _slot = slot;
        let mut stop = shared.stop.clone();
        let mut chunk = Bytes::from_static(b": connected\n\n");
        loop {
            tokio::select! {
                sent = send.send(chunk) => if sent.is_err() { return },
                () = serve::stopped(&mut stop) => return,
            }
            let event = tokio::select! {
                () = serve::stopped(&mut stop) => return,
                () = send.closed() => return,
                () = tokio::time::sleep(PING) => None,
                event = events.recv() => Some(event),
            };
            // A switched-off permission or a new token takes effect here.
            if !still_allowed(&shared, token.as_ref()) {
                return;
            }
            chunk = match event {
                None => Bytes::from_static(b": ping\n\n"),
                Some(Ok(event)) => frame(&event),
                // Events were missed: the client should fetch everything again.
                Some(Err(RecvError::Lagged(_))) => frame(&Event::DataChanged),
                Some(Err(RecvError::Closed)) => return,
            };
        }
    });
    let body = Body::Stream(chunks);
    Ok(reply::respond(StatusCode::OK, "text/event-stream", body))
}

fn still_allowed(shared: &Shared, token: Option<&SecretString>) -> bool {
    let same_token = matches!(
        (shared.engine.api_token(), token),
        (Ok(Some(now)), Some(then)) if now.expose() == then.expose()
    );
    same_token
        && shared.engine.settings().is_ok_and(|settings| {
            settings.api.enabled && settings.api.scopes.contains(&ApiScope::ReadAccounts)
        })
}

/// Events hold no secrets, so they are sent as they are.
fn frame(event: &Event) -> Bytes {
    let data = serde_json::to_string(event).unwrap_or_default();
    Bytes::from(format!("data: {data}\n\n"))
}
