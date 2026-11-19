use agentdance_core::{config::AppConfig, store::Store, AgentEngine};
use agentdance_mcp::handle_jsonrpc_message;
use serde_json::{json, Value};

async fn request(engine: &AgentEngine, method: &str, params: Value) -> Value {
    let response = handle_jsonrpc_message(
        engine,
        json!({
            "jsonrpc":"2.0","id":"test-id","method":method,"params":params
        }),
    )
    .await
    .unwrap();
    assert_eq!(response["id"], "test-id");
    assert!(response.get("error").is_none(), "{response}");
    response["result"].clone()
}

async fn call(engine: &AgentEngine, name: &str, arguments: Value) -> Value {
    let result = request(
        engine,
        "tools/call",
        json!({"name":name,"arguments":arguments}),
    )
    .await;
    assert_ne!(result["isError"], true, "{result}");
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn initializes_lists_tools_and_runs_board_and_pipeline() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = AppConfig::default();
    use std::{fs, os::unix::fs::PermissionsExt};

    let executable = temp.path().join("provider");
    fs::write(
        &executable,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'fixture 1.0'; else cat; fi\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    config.default_workspace = temp.path().into();
    for provider in config.providers.values_mut() {
        provider.binary = executable.display().to_string();
        provider.args.clear();
    }
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let init = request(&engine, "initialize", json!({})).await;
    assert_eq!(init["protocolVersion"], "2024-11-05");
    assert_eq!(init["serverInfo"]["name"], "agentdance");
    assert_eq!(init["capabilities"], json!({"tools":{}}));
    assert!(handle_jsonrpc_message(
        &engine,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )
    .await
    .is_none());
    assert_eq!(request(&engine, "ping", json!({})).await, json!({}));
    let tools = request(&engine, "tools/list", json!({})).await;
    assert_eq!(tools["tools"].as_array().unwrap().len(), 5);
    let providers = call(&engine, "list_providers", json!({})).await;
    assert_eq!(providers.as_array().unwrap().len(), 3);
    assert_eq!(providers[0]["status"], "ready");
    assert_eq!(providers[0]["version"], "fixture 1.0");

    let board = call(
        &engine,
        "board_post",
        json!({"message":"@all Plan a parser"}),
    )
    .await;
    assert_eq!(board["messages"].as_array().unwrap().len(), 3);
    let session = &board["session_id"];
    let run = call(
        &engine,
        "run_pipeline",
        json!({
            "preset_id":"second-opinion","goal":"Plan a parser","session_id":session
        }),
    )
    .await;
    assert_eq!(run["steps"].as_array().unwrap().len(), 4);
    let board = call(
        &engine,
        "board_read",
        json!({"session_id":session,"limit":1}),
    )
    .await;
    assert_eq!(board["messages"].as_array().unwrap().len(), 1);
    assert_eq!(board["messages"][0]["content"], run["summary"]);
    assert_eq!(board["artifacts"].as_array().unwrap().len(), 5);
}
