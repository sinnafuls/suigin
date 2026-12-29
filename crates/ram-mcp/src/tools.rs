//! The tools, each one route of the local API.

use serde_json::{Map, Value, json};

use crate::{LocalApi, Refusal};

struct Tool {
    name: &'static str,
    description: &'static str,
    read_only: bool,
    /// JSON Schema of each argument.
    arguments: fn() -> Value,
    required: &'static [&'static str],
}

fn none() -> Value {
    json!({})
}

const TOOLS: [Tool; 5] = [
    Tool {
        name: "status",
        description: "Counts of accounts and running Roblox clients, the version and uptime. \
            No names. Needs the \"List accounts\" permission (read_accounts).",
        read_only: true,
        arguments: none,
        required: &[],
    },
    Tool {
        name: "list_accounts",
        description: "The accounts: ID, user ID, names, alias, groups and last use. No \
            cookies or passwords. Needs the \"List accounts\" permission (read_accounts).",
        read_only: true,
        arguments: none,
        required: &[],
    },
    Tool {
        name: "list_clients",
        description: "The running Roblox clients and their state. Needs the \"List accounts\" \
            permission (read_accounts).",
        read_only: true,
        arguments: none,
        required: &[],
    },
    Tool {
        name: "launch_account",
        description: "Starts the Roblox client, a program on this PC, as the user and signed \
            in as one account, into a game. It only queues the launch; see list_clients for \
            the outcome. Needs the \"Start games\" permission (launch).",
        read_only: false,
        arguments: || {
            json!({
                "account": {"type": "string", "description": "An account ID from list_accounts."},
                "place_id": {"type": "integer", "minimum": 1},
                "job_id": {"type": "string", "description": "ID of one server of the place."},
            })
        },
        required: &["account", "place_id"],
    },
    Tool {
        name: "close_client",
        description: "Closes one running Roblox client, ending its game. Needs the \"Start \
            games\" permission (launch).",
        read_only: false,
        arguments: || {
            json!({
                "pid": {"type": "integer", "minimum": 1, "description": "process.pid from list_clients."},
                "started": {"type": "string", "description": "process.started from list_clients."},
            })
        },
        required: &["pid", "started"],
    },
];

pub(crate) fn list() -> Vec<Value> {
    let tool = |tool: &Tool| {
        json!({
            "name": tool.name,
            "description": tool.description,
            "inputSchema": {
                "type": "object",
                "properties": (tool.arguments)(),
                "required": tool.required,
                "additionalProperties": false,
            },
            "annotations": {"readOnlyHint": tool.read_only},
        })
    };
    TOOLS.iter().map(tool).collect()
}

/// The result of `tools/call`. `None` for a tool there is not.
pub(crate) async fn call(api: &impl LocalApi, params: &Value) -> Option<Value> {
    let name = params["name"].as_str()?;
    let tool = TOOLS.iter().find(|tool| tool.name == name)?;
    let done = match checked(tool, params.get("arguments")) {
        Ok(arguments) => run(api, tool.name, &arguments).await,
        Err(refusal) => Err(refusal),
    };
    let (text, failed) = match done {
        Ok(value) => (value.to_string(), false),
        Err(r) => (format!("{} {} ({})", r.message, r.next_step, r.code), true),
    };
    Some(json!({"content": [{"type": "text", "text": text}], "isError": failed}))
}

/// Says what a tool takes, never what was sent.
fn bad_arguments(tool: &Tool) -> Refusal {
    let schema = (tool.arguments)();
    let takes: Vec<&str> = schema
        .as_object()
        .into_iter()
        .flat_map(Map::keys)
        .map(String::as_str)
        .collect();
    let takes = match takes.as_slice() {
        [] => "Call it without arguments.".to_owned(),
        names => format!(
            "It takes {}; required: {}.",
            names.join(", "),
            tool.required.join(", ")
        ),
    };
    Refusal {
        code: "invalid_arguments".to_owned(),
        message: format!("The arguments do not fit {}.", tool.name),
        next_step: takes,
    }
}

/// The arguments, when they have the names and types of the schema.
fn checked(tool: &Tool, given: Option<&Value>) -> Result<Map<String, Value>, Refusal> {
    let given = match given {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(given)) => given.clone(),
        Some(_) => return Err(bad_arguments(tool)),
    };
    let schema = (tool.arguments)();
    let fits = |(name, value): (&String, &Value)| match schema[name]["type"].as_str() {
        Some("string") => value.as_str().is_some_and(|text| !text.is_empty()),
        Some("integer") => value.as_u64().is_some_and(|number| number > 0),
        _ => false,
    };
    let complete = tool.required.iter().all(|name| given.contains_key(*name));
    if complete && given.iter().all(fits) {
        Ok(given)
    } else {
        Err(bad_arguments(tool))
    }
}

async fn run(
    api: &impl LocalApi,
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<Value, Refusal> {
    let get = |name: &str| arguments.get(name).cloned().unwrap_or_default();
    match tool {
        "status" => api.call("/v1/status", None).await,
        "list_accounts" => api.call("/v1/accounts", None).await.map(accounts),
        "list_clients" => api.call("/v1/clients", None).await.map(clients),
        "launch_account" => {
            let body = json!({
                "account": get("account"),
                "place": get("place_id"),
                "job": get("job_id"),
            });
            api.call("/v1/launch", Some(body)).await
        }
        _ => {
            let started = get("started").as_str().and_then(|s| s.parse::<u64>().ok());
            let Some(started) = started else {
                return Err(bad_arguments(&TOOLS[4]));
            };
            let body = json!({ "pid": get("pid"), "started": started });
            api.call("/v1/clients/close", Some(body)).await
        }
    }
}

/// Only what names an account. Descriptions and custom fields are free text
/// that may hold anything, and the reply leaves this PC with an assistant.
fn accounts(reply: Value) -> Value {
    const KEPT: [&str; 8] = [
        "id",
        "user_id",
        "username",
        "display_name",
        "alias",
        "group",
        "groups",
        "last_used",
    ];
    let mut accounts = reply["accounts"].as_array().cloned().unwrap_or_default();
    for account in &mut accounts {
        if let Some(fields) = account.as_object_mut() {
            fields.retain(|name, _| KEPT.contains(&name.as_str()));
        }
    }
    json!({ "accounts": accounts })
}

/// A creation time is too large for the numbers of JavaScript clients, which
/// would round it, so it travels as text.
fn clients(mut reply: Value) -> Value {
    if let Some(clients) = reply["clients"].as_array_mut() {
        for client in clients {
            if let Some(started) = client["process"]["started"].as_u64() {
                client["process"]["started"] = started.to_string().into();
            }
        }
    }
    reply
}
