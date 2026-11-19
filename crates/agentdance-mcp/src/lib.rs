use agentdance_core::{models::ProviderKind, AgentEngine};
use anyhow::{bail, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub async fn handle_jsonrpc_message(engine: &AgentEngine, request: Value) -> Option<Value> {
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str);
    if request["jsonrpc"] != "2.0"
        || method.is_none()
        || id
            .as_ref()
            .is_some_and(|id| !(id.is_null() || id.is_number() || id.is_string()))
    {
        return Some(error(Value::Null, -32600, "Invalid Request"));
    }
    let id = id?;
    let result = match method? {
        "initialize" => json!({
            "protocolVersion": "2024-11-05", "capabilities": {"tools": {}},
            "serverInfo": {"name": "agentdance", "version": env!("CARGO_PKG_VERSION")}
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let Ok(call) = serde_json::from_value::<ToolCall>(request["params"].clone()) else {
                return Some(error(id, -32602, "Invalid tool call parameters"));
            };
            if !tools().iter().any(|tool| tool["name"] == call.name) {
                return Some(error(id, -32602, "Unknown tool"));
            }
            match call_tool(engine, call).await {
                Ok(value) => json!({"content": [{"type": "text", "text": value.to_string()}]}),
                Err(err) => {
                    json!({"isError": true, "content": [{"type": "text", "text": format!("{err:#}")}]})
                }
            }
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tools() -> Vec<Value> {
    let string = json!({"type":"string"});
    let cwd = &string;
    let tool = |name, description, properties, required| {
        json!({
            "name": name, "description": description,
            "inputSchema": {"type":"object", "properties": properties, "required": required, "additionalProperties":false}
        })
    };
    vec![
        tool(
            "list_providers",
            "Check provider binaries and versions",
            json!({}),
            json!([]),
        ),
        tool(
            "dispatch_agent",
            "Send a prompt to one provider",
            json!({
                "provider":{"type":"string","enum":["gemini","codex","claude"]},
                "prompt":string,"cwd":cwd,"role":string
            }),
            json!(["provider", "prompt"]),
        ),
        tool(
            "board_post",
            "Post a board message and dispatch mentioned agents",
            json!({
                "session_id":string,"message":string,"cwd":cwd
            }),
            json!(["message"]),
        ),
        tool(
            "board_read",
            "Read recent board messages and artifacts",
            json!({
                "session_id":string,"limit":{"type":"integer","minimum":0}
            }),
            json!(["session_id"]),
        ),
        tool(
            "run_pipeline",
            "Run a built-in multi-agent pipeline",
            json!({
                "preset_id":{"type":"string","enum":["plan-code-review","second-opinion","bug-hunt"]},
                "goal":string,"cwd":cwd,"session_id":string
            }),
            json!(["preset_id", "goal"]),
        ),
    ]
}

fn empty_args() -> Value {
    json!({})
}

#[derive(Deserialize)]
struct ToolCall {
    name: String,
    #[serde(default = "empty_args")]
    arguments: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DispatchArgs {
    provider: ProviderKind,
    prompt: String,
    cwd: Option<PathBuf>,
    role: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardPostArgs {
    session_id: Option<String>,
    message: String,
    cwd: Option<PathBuf>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardReadArgs {
    session_id: String,
    limit: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PipelineArgs {
    preset_id: String,
    goal: String,
    cwd: Option<PathBuf>,
    session_id: Option<String>,
}

async fn call_tool(engine: &AgentEngine, call: ToolCall) -> Result<Value> {
    let default_cwd = || engine.config().default_workspace;
    let args = call.arguments;
    match call.name.as_str() {
        "list_providers" => {
            if !args.as_object().is_some_and(|args| args.is_empty()) {
                bail!("list_providers takes no arguments");
            }
            Ok(serde_json::to_value(
                engine.registry().check_health().await,
            )?)
        }
        "dispatch_agent" => {
            let args: DispatchArgs = serde_json::from_value(args)?;
            let response = engine
                .dispatch_single(
                    args.provider,
                    args.prompt,
                    args.cwd.unwrap_or_else(default_cwd),
                    args.role,
                )
                .await?;
            Ok(serde_json::to_value(response)?)
        }
        "board_post" => {
            let args: BoardPostArgs = serde_json::from_value(args)?;
            let session_id = match args.session_id {
                Some(id) => id,
                None => {
                    engine
                        .create_session(
                            args.message.chars().take(80).collect::<String>(),
                            args.cwd.unwrap_or_else(default_cwd),
                        )?
                        .id
                }
            };
            let messages = engine.post_message(&session_id, args.message).await?;
            Ok(json!({"session_id":session_id, "messages":messages}))
        }
        "board_read" => {
            let args: BoardReadArgs = serde_json::from_value(args)?;
            let mut session = engine.get_session(&args.session_id)?;
            if let Some(limit) = args.limit {
                session
                    .messages
                    .drain(..session.messages.len().saturating_sub(limit));
            }
            Ok(serde_json::to_value(session)?)
        }
        "run_pipeline" => {
            let args: PipelineArgs = serde_json::from_value(args)?;
            let cwd = match (args.cwd, args.session_id.as_deref()) {
                (Some(cwd), _) => cwd,
                (None, Some(id)) => engine.get_session(id)?.workspace_path,
                (None, None) => default_cwd(),
            };
            let run = engine
                .run_pipeline(&args.preset_id, &args.goal, cwd, args.session_id.as_deref())
                .await?;
            Ok(serde_json::to_value(run)?)
        }
        _ => bail!("unknown tool {}", call.name),
    }
}

pub async fn serve_stdio(engine: Arc<AgentEngine>) -> Result<()> {
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let mut output = tokio::io::stdout();
    while let Some(line) = input.next_line().await? {
        let response = match serde_json::from_str(&line) {
            Ok(request) => handle_jsonrpc_message(&engine, request).await,
            Err(_) => Some(error(Value::Null, -32700, "Parse error")),
        };
        if let Some(response) = response {
            let mut message = serde_json::to_vec(&response)?;
            message.push(b'\n');
            output.write_all(&message).await?;
            output.flush().await?;
        }
    }
    Ok(())
}
