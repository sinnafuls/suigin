//! `suigin mcp` against the real local API.

use ram_core::settings::ApiScope;
use serde_json::{Value, json};
use tokio::io::BufReader;

use super::*;

fn host(with: With) -> Host {
    Host {
        engine: Box::new(|_| Err(Failure::no_vault())),
        token: with.token.map(SecretString::new),
        port: with.port.map(|p| p.to_string()),
        password: Box::new(|_| Ok("unused".into())),
        interrupt: Box::pin(std::future::pending()),
    }
}

/// The result of each tool call, as `(failed, text)`.
async fn calls(with: With, tools: &[(&str, Value)]) -> Vec<(bool, String)> {
    let line = |(id, (name, arguments)): (usize, &(&str, Value))| {
        let params = json!({"name": name, "arguments": arguments});
        let request = json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params});
        format!("{request}\n")
    };
    let input: String = tools.iter().enumerate().map(line).collect();
    let token = with.token.clone();
    let mut output = Vec::new();
    crate::mcp::run(&host(with), BufReader::new(input.as_bytes()), &mut output)
        .await
        .unwrap();
    let output = String::from_utf8(output).unwrap();
    assert!(!output.contains("FAKE-"), "{output}");
    assert!(token.is_none_or(|t| !output.contains(&t)), "{output}");
    let result = |line: &str| {
        let reply: Value = serde_json::from_str(line).unwrap();
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        (result["isError"].as_bool().unwrap(), text)
    };
    output.lines().map(result).collect()
}

#[tokio::test(start_paused = true)]
async fn the_apps_permissions_decide_what_a_tool_may_do() {
    let world = World::new(None).await;
    let app = world.app(&[ApiScope::ReadAccounts]).await;
    let launch = json!({"account": world.first, "place_id": 9});
    let tools = [
        ("status", json!({})),
        ("list_accounts", json!({})),
        ("list_clients", json!({})),
        ("launch_account", launch.clone()),
    ];
    let results = calls(app.with(), &tools).await;
    assert!(!results[0].0 && results[0].1.contains("\"accounts\":2"));
    assert!(!results[1].0 && results[1].1.contains("fake_one"));
    assert!(!results[2].0 && results[2].1.contains("\"clients\":[]"));
    assert!(results[3].0 && results[3].1.contains("(missing_scope)"));
    assert!(world.launched().is_empty());

    let app = world.app(&[ApiScope::Launch]).await;
    let results = calls(app.with(), &[("launch_account", launch)]).await;
    assert!(!results[0].0, "{}", results[0].1);
}

#[tokio::test(start_paused = true)]
async fn no_token_or_no_app_is_a_plain_error() {
    let none = calls(With::default(), &[("status", json!({}))]).await;
    assert!(
        none[0].0 && none[0].1.contains("(no_api_token)"),
        "{none:?}"
    );
    // Nothing listens on port 1.
    let closed = With {
        token: Some("FAKE-TOKEN".into()),
        port: Some(1),
        ..With::default()
    };
    let closed = calls(closed, &[("status", json!({}))]).await;
    assert!(closed[0].0 && closed[0].1.contains("(api_unreachable)"));
    assert!(!closed[0].1.contains("close Suigin"));
}

#[tokio::test]
async fn a_reply_that_repeats_the_token_is_not_passed_on() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let impostor = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 2048];
        let _ = stream.read(&mut request).await.unwrap();
        let body = r#"{"note":"FAKE-TOKEN"}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
    });
    let with = With {
        token: Some("FAKE-TOKEN".into()),
        port: Some(port),
        ..With::default()
    };
    let results = calls(with, &[("status", json!({}))]).await;
    assert!(
        results[0].0 && results[0].1.contains("(bad_reply)"),
        "{results:?}"
    );
    impostor.await.unwrap();
}
