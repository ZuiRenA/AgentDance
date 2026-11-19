use std::process::Command;

#[test]
fn persists_sessions_across_cli_processes_in_agentdance_home() {
    let temp = tempfile::tempdir().unwrap();
    let store = agentdance_core::store::Store::new(temp.path().into());
    let mut config = agentdance_core::config::AppConfig::default();
    for provider in config.providers.values_mut() {
        provider.binary = "/bin/sh".into();
        provider.args = vec![
            "-c".into(),
            r#"printf '%s
' "$1""#
                .into(),
            "provider".into(),
            "{prompt}".into(),
        ];
    }
    store.save_config(&config).unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_agentdance"))
            .env("AGENTDANCE_HOME", temp.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let first = run(&["board", "First board note"]);
    let id = first
        .lines()
        .next()
        .unwrap()
        .trim()
        .strip_prefix("Session ")
        .unwrap();
    let second = run(&["board", "--session", id, "@codex Review the note"]);
    assert!(second.contains("codex"));

    let session = store.load_session(id).unwrap();
    assert_eq!(session.messages.len(), 4);
    assert_eq!(session.messages[0].content, "First board note");
    assert!(session.messages[3]
        .content
        .contains("@codex Review the note"));
    assert_eq!(store.list_sessions().unwrap().len(), 1);
    store.delete_session(id).unwrap();
    assert!(store.list_sessions().unwrap().is_empty());
}

#[test]
fn mcp_stdio_outputs_only_jsonrpc_responses() {
    use std::{io::Write, process::Stdio};

    let temp = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agentdance"))
        .env("AGENTDANCE_HOME", temp.path())
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize"}}"#).unwrap();
    writeln!(
        input,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();
    writeln!(input, r#"{{"jsonrpc":"2.0","id":2,"method":"ping"}}"#).unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(responses[1]["id"], 2);
}
