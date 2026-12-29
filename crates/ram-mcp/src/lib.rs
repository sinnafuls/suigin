//! A Model Context Protocol server: one JSON-RPC 2.0 message per line.
//!
//! It holds no token and opens nothing. The caller passes a [`LocalApi`], so
//! the app's permissions decide what every tool may do.

#[cfg(test)]
mod tests;
mod tools;

use std::future::Future;
use std::io;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

/// Longest message taken. A call of these tools is a few hundred bytes.
pub const MAX_LINE: usize = 64 * 1024;

/// Newest first. 2025-03-26 is left out: it asks servers to take batches.
const VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2024-11-05"];

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const NO_METHOD: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;

/// Why the local API did not do something. None of it may hold a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: String,
    pub message: String,
    pub next_step: String,
}

/// The running app's local API.
pub trait LocalApi {
    /// `GET path` without a body, `POST path` with one.
    fn call(
        &self,
        path: &'static str,
        body: Option<Value>,
    ) -> impl Future<Output = Result<Value, Refusal>>;
}

/// Answers messages until the input ends.
pub async fn serve(
    mut input: impl AsyncBufRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    api: &impl LocalApi,
) -> io::Result<()> {
    let mut line = Vec::new();
    while let Some(fits) = read_line(&mut input, &mut line).await? {
        let reply = if fits {
            answer(&line, api).await
        } else {
            Some(error(
                Value::Null,
                INVALID_REQUEST,
                "The message is too long.",
            ))
        };
        if let Some(reply) = reply {
            let mut text = reply.to_string();
            text.push('\n');
            output.write_all(text.as_bytes()).await?;
            output.flush().await?;
        }
    }
    Ok(())
}

/// The next line, without ever holding more than [`MAX_LINE`] of it. `None` at
/// the end of the input, `false` for a line that was too long and is dropped.
async fn read_line(
    input: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> io::Result<Option<bool>> {
    line.clear();
    let (mut any, mut fits) = (false, true);
    loop {
        let chunk = input.fill_buf().await?;
        if chunk.is_empty() {
            return Ok(any.then_some(fits));
        }
        any = true;
        let end = chunk.iter().position(|&byte| byte == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        fits = fits && line.len() + part.len() <= MAX_LINE;
        if fits {
            line.extend_from_slice(part);
        }
        let used = end.map_or(chunk.len(), |at| at + 1);
        input.consume(used);
        if end.is_some() {
            return Ok(Some(fits));
        }
    }
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The reply to one line, if it gets one. Nothing sent is repeated in it but
/// the request's ID.
async fn answer(line: &[u8], api: &impl LocalApi) -> Option<Value> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    let Ok(message) = serde_json::from_slice::<Value>(line) else {
        return Some(error(Value::Null, PARSE_ERROR, "The line is not JSON."));
    };
    let invalid = || error(Value::Null, INVALID_REQUEST, "Not a JSON-RPC 2.0 request.");
    if message["jsonrpc"] != "2.0" {
        return Some(invalid());
    }
    let Some(method) = message["method"].as_str() else {
        // A reply to us needs none, though we ask nothing.
        let reply = message.get("result").or(message.get("error"));
        return reply.is_none().then(invalid);
    };
    // Without an ID it is a notification: nothing is done or said.
    let id = message.get("id")?;
    if !(id.is_string() || id.is_number()) {
        return Some(invalid());
    }
    let params = &message["params"];
    let result = match method {
        "initialize" => Ok(initialize(params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools::list() })),
        "tools/call" => tools::call(api, params)
            .await
            .ok_or((INVALID_PARAMS, "Unknown tool.")),
        _ => Err((NO_METHOD, "Unknown method.")),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err((code, message)) => error(id.clone(), code, message),
    })
}

fn initialize(params: &Value) -> Value {
    let asked = params["protocolVersion"].as_str();
    let version = VERSIONS.iter().find(|v| asked == Some(**v));
    json!({
        "protocolVersion": version.unwrap_or(&VERSIONS[0]),
        "capabilities": {"tools": {}},
        "serverInfo": {"name": "suigin", "version": env!("CARGO_PKG_VERSION")},
        "instructions": "Tools for the Suigin Roblox account manager. They work while the app \
            is open with its local API on, and only as far as its permissions allow.",
    })
}
