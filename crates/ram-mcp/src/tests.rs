use std::sync::Mutex;

use serde_json::{Value, json};
use tokio::io::BufReader;

use super::*;

type Call = (&'static str, Option<Value>);

/// Records the calls and gives one answer to all of them.
struct Fake {
    calls: Mutex<Vec<Call>>,
    answer: Result<Value, Refusal>,
}

impl Fake {
    fn answering(answer: Value) -> Self {
        Self {
            calls: Mutex::default(),
            answer: Ok(answer),
        }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

impl LocalApi for Fake {
    async fn call(&self, path: &'static str, body: Option<Value>) -> Result<Value, Refusal> {
        self.calls.lock().unwrap().push((path, body));
        self.answer.clone()
    }
}

/// Every line of output, each checked to be a protocol message.
async fn talk(api: &Fake, input: &[u8]) -> Vec<Value> {
    let mut output = Vec::new();
    // Small reads, as a pipe may give them.
    let input = BufReader::with_capacity(7, input);
    serve(input, &mut output, api).await.unwrap();
    let text = String::from_utf8(output).unwrap();
    let replies = text.lines().map(|line| {
        let value: Value = serde_json::from_str(line).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");
        value
    });
    replies.collect()
}

fn request(id: u64, method: &str, params: Value) -> String {
    let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
    format!("{request}\n")
}

async fn tool(api: &Fake, name: &str, arguments: Value) -> Value {
    let params = json!({"name": name, "arguments": arguments});
    let replies = talk(api, request(1, "tools/call", params).as_bytes()).await;
    replies[0].clone()
}

#[tokio::test]
async fn a_session_starts_and_lists_the_tools() {
    let api = Fake::answering(json!({}));
    let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let input = [
        request(0, "initialize", json!({"protocolVersion": "2025-06-18"})),
        format!("{note}\r\n\n"),
        request(1, "ping", Value::Null),
        request(2, "tools/list", json!({})),
        request(3, "initialize", json!({"protocolVersion": "1999-01-01"})),
    ]
    .concat();
    let replies = talk(&api, input.as_bytes()).await;
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[1]["result"], json!({}));
    assert_eq!(replies[3]["result"]["protocolVersion"], VERSIONS[0]);
    let tools = replies[2]["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    let expected = [
        "status",
        "list_accounts",
        "list_clients",
        "launch_account",
        "close_client",
    ];
    assert_eq!(names, expected);
    for tool in tools {
        let text = tool["description"].as_str().unwrap();
        assert!(text.contains("read_accounts") || text.contains("(launch)"));
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    }
    assert!(
        tools[3]["description"]
            .as_str()
            .unwrap()
            .contains("as the user")
    );
    assert!(api.calls().is_empty());
}

#[tokio::test]
async fn bad_lines_are_answered_and_the_next_one_still_is() {
    let api = Fake::answering(json!({}));
    let mut input = b"not json FAKE-SECRET\n[1]\n\xff\xfe\n".to_vec();
    input.extend_from_slice(br#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#);
    input.push(b'\n');
    input.extend(std::iter::repeat_n(b'x', MAX_LINE * 3));
    input.push(b'\n');
    input.extend_from_slice(request(7, "resources/FAKE-SECRET", json!({})).as_bytes());
    // The last line may end without a newline.
    input.extend_from_slice(br#"{"jsonrpc":"2.0","id":8,"method":"ping"}"#);
    let replies = talk(&api, &input).await;
    let codes: Vec<_> = replies
        .iter()
        .map(|r| r["error"]["code"].as_i64())
        .collect();
    let expected = [-32700, -32600, -32700, -32600, -32600, -32601];
    assert_eq!(codes[..6], expected.map(Some));
    assert_eq!(replies[6]["id"], 8);
    assert!(!format!("{replies:?}").contains("FAKE-SECRET"));
}

#[tokio::test]
async fn unknown_tools_and_arguments_reach_nothing() {
    let api = Fake::answering(json!({}));
    let reply = tool(&api, "read_cookie", json!({})).await;
    assert_eq!(reply["error"]["code"], -32602);
    let launch = json!({"account": "a", "place_id": 1});
    let mut extra = launch.clone();
    extra["token"] = json!("FAKE-TOKEN");
    for (name, arguments) in [
        ("status", json!({"token": "FAKE-TOKEN"})),
        ("status", json!("FAKE-TOKEN")),
        ("launch_account", extra),
        ("launch_account", json!({"account": "a"})),
        ("launch_account", json!({"account": "a", "place_id": "1"})),
        ("launch_account", json!({"account": "", "place_id": 1})),
        ("close_client", json!({"pid": 4, "started": "soon"})),
    ] {
        let reply = tool(&api, name, arguments).await;
        assert_eq!(reply["result"]["isError"], true, "{name}: {reply}");
        assert!(!reply.to_string().contains("FAKE-TOKEN"));
    }
    // A call without an ID is a notification and does nothing.
    let silent = br#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"status"}}"#;
    assert!(talk(&api, silent).await.is_empty());
    assert!(api.calls().is_empty());
}

#[tokio::test]
async fn each_tool_is_one_route() {
    let api = Fake::answering(json!({}));
    tool(&api, "status", Value::Null).await;
    tool(
        &api,
        "launch_account",
        json!({"account": "a", "place_id": 5}),
    )
    .await;
    let close = json!({"pid": 4, "started": "133000000000000001"});
    tool(&api, "close_client", close).await;
    let expected = [
        ("/v1/status", None),
        (
            "/v1/launch",
            Some(json!({"account": "a", "place": 5, "job": null})),
        ),
        (
            "/v1/clients/close",
            Some(json!({"pid": 4, "started": 133_000_000_000_000_001_u64})),
        ),
    ];
    assert_eq!(api.calls(), expected);
}

#[tokio::test]
async fn replies_keep_exact_numbers_and_leave_free_text_out() {
    let account = json!({"id": "a", "username": "fake", "description": "FAKE-NOTE",
        "fields": {"pw": "FAKE-FIELD"}, "saved_target": null});
    let api = Fake::answering(json!({"accounts": [account]}));
    let reply = tool(&api, "list_accounts", json!({})).await;
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("fake") && !text.contains("FAKE-"), "{text}");

    let client = json!({"process": {"pid": 4, "started": 133_000_000_000_000_001_u64}});
    let api = Fake::answering(json!({"clients": [client]}));
    let reply = tool(&api, "list_clients", json!({})).await;
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("\"133000000000000001\""), "{text}");
}

#[tokio::test]
async fn a_refusal_is_a_plain_error_result() {
    let api = Fake {
        calls: Mutex::default(),
        answer: Err(Refusal {
            code: "missing_scope".into(),
            message: "Not allowed.".into(),
            next_step: "Turn it on.".into(),
        }),
    };
    let reply = tool(&api, "status", json!({})).await;
    assert_eq!(reply["result"]["isError"], true);
    let text = &reply["result"]["content"][0]["text"];
    assert_eq!(text, "Not allowed. Turn it on. (missing_scope)");
}
