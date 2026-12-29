//! `suigin mcp`: the MCP server of `ram-mcp` over the app's local API.

use ram_core::SecretString;
use ram_mcp::{LocalApi, Refusal};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncWrite, BufReader};

use crate::api::Api;
use crate::{Exit, Failure, Host};

const SET_UP: &str = "Open Suigin, then in Settings, Local API turn on the local API and make a \
    token. Set it as SUIGIN_API_TOKEN in the MCP client's settings for this server, and \
    SUIGIN_API_PORT if the port is not 7963.";

/// Without a token the server still runs, and every call says why it failed.
pub(crate) struct Bridge(Result<Api, Refusal>);

impl Bridge {
    pub fn new(token: Option<SecretString>, port: Option<&str>) -> Self {
        Self(Api::new(token, port).map_err(refusal))
    }
}

/// The command line's advice is for a terminal, where closing the app helps.
fn refusal(failure: Failure) -> Refusal {
    let (message, next_step) = match failure.code.as_str() {
        "no_api_token" => ("There is no API token.".to_owned(), SET_UP.to_owned()),
        "api_unreachable" => (
            "Suigin's local API does not answer.".to_owned(),
            SET_UP.to_owned(),
        ),
        _ => (failure.message, failure.next_step),
    };
    Refusal {
        code: failure.code,
        message,
        next_step,
    }
}

impl LocalApi for Bridge {
    async fn call(&self, path: &'static str, body: Option<Value>) -> Result<Value, Refusal> {
        let api = self.0.as_ref().map_err(Clone::clone)?;
        let reply = api.call(path, body).await;
        // Whatever listens on the port must not put the token into a reply.
        let said = match &reply {
            Ok(value) => value.to_string(),
            Err(f) => format!("{} {} {}", f.code, f.message, f.next_step),
        };
        if api.holds_token(&said) {
            return Err(Refusal {
                code: "bad_reply".to_owned(),
                message: "The reply was not passed on: it held the API token.".to_owned(),
                next_step: "Check SUIGIN_API_PORT, then make a new token.".to_owned(),
            });
        }
        reply.map_err(refusal)
    }
}

pub(crate) async fn run(
    host: &Host,
    input: impl AsyncBufRead + Unpin,
    output: impl AsyncWrite + Unpin,
) -> Result<(), Failure> {
    let api = Bridge::new(host.token.clone(), host.port.as_deref());
    ram_mcp::serve(input, output, &api).await.map_err(|_| {
        Failure::new(
            Exit::Failed,
            "failed",
            "The MCP client stopped listening.",
            "Start it again from the MCP client.",
        )
    })
}

pub(crate) async fn stdio(host: &Host) -> Result<(), Failure> {
    let input = BufReader::new(tokio::io::stdin());
    run(host, input, tokio::io::stdout()).await
}
