use agentdance_core::{
    board::parse_mentions,
    config::AppConfig,
    models::{ProviderKind, TitleSource, WorkflowEvent},
    pipeline::interpolate_template,
    store::Store,
    AgentEngine,
};
use ProviderKind::{Claude, Codex, Gemini};

#[test]
fn mentions_are_case_insensitive_unique_and_ordered() {
    assert_eq!(
        parse_mentions("@ClAuDe, @GEMINI! @claude @all"),
        [Claude, Gemini, Codex]
    );
    assert!(parse_mentions("me@codex.io @@claude @gemini_extra @nobody").is_empty());
    assert_eq!(parse_mentions("(@codex),@claude"), [Codex, Claude]);
}

#[tokio::test]
async fn missing_executable_is_an_error() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    config.providers.get_mut(&Codex).unwrap().binary =
        temp.path().join("missing-codex").display().to_string();
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let error = engine
        .dispatch_single(Codex, "test".into(), temp.path().into(), None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("cannot resolve executable"));
}

fn fixture_config() -> AppConfig {
    let mut config = AppConfig::default();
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
    config
}

#[test]
fn interpolation_inserts_outputs_without_recursively_expanding_them() {
    let outputs = [("plan".to_owned(), "outline {{goal}}".to_owned())].into();
    assert_eq!(
        interpolate_template(
            "{{goal}}|{{prev_output}}|{{stage.plan}}|{{stage.missing}}",
            "inspect",
            "previous",
            &outputs
        ),
        "inspect|previous|outline {{goal}}|{{stage.missing}}"
    );
}

#[tokio::test]
async fn independent_steps_start_before_any_finish_and_persist_results() {
    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let session = engine
        .create_session("Workflow", temp.path().into())
        .unwrap();
    let mut events = engine.subscribe();
    let run = engine
        .run_pipeline(
            "second-opinion",
            "Plan a parser",
            temp.path().into(),
            Some(&session.id),
        )
        .await
        .unwrap();
    assert_eq!(run.steps.len(), 4);
    assert!(run.summary.contains("Synthesizer"));
    let mut started = Vec::new();
    loop {
        match events.try_recv().unwrap() {
            WorkflowEvent::AgentStarted { provider, .. } => started.push(provider),
            WorkflowEvent::AgentFinished { .. } => break,
            _ => {}
        }
    }
    assert_eq!(started, [Gemini, Codex, Claude]);
    let session = engine.get_session(&session.id).unwrap();
    assert_eq!(session.artifacts.len(), 5);
    assert_eq!(session.messages[0].content, run.summary);
}

#[cfg(unix)]
#[tokio::test]
async fn cli_adapter_passes_stdin_and_keeps_stderr_separate() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let executable = temp.path().join("provider");
    fs::write(
        &executable,
        "#!/bin/sh\nprintf 'diagnostic\\n' >&2\ncat\npwd\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = AppConfig::default();
    let provider = config.providers.get_mut(&Codex).unwrap();
    provider.binary = executable.display().to_string();
    provider.args.clear();
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let mut events = engine.subscribe();

    let response = engine
        .dispatch_single(
            Codex,
            "stdin content\n".into(),
            temp.path().canonicalize().unwrap(),
            Some("Test role".into()),
        )
        .await
        .unwrap();
    assert!(response
        .content
        .starts_with("Role: Test role\n\nstdin content\n"));
    assert!(response
        .content
        .ends_with(&temp.path().canonicalize().unwrap().display().to_string()));
    let mut chunks = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let WorkflowEvent::AgentChunk { chunk, .. } = event {
            chunks.push(chunk);
        }
    }
    assert!(chunks.concat().contains("stdin content\n"));
    assert!(!chunks.concat().contains("diagnostic"));
}

#[tokio::test]
async fn config_updates_change_dispatch_and_persist_without_restarting() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::new(temp.path().to_path_buf());
    let mut config = fixture_config();
    config.providers.get_mut(&Gemini).unwrap().enabled = false;
    let engine = AgentEngine::new(store.clone(), config);

    let dispatch = || engine.dispatch_single(Gemini, "test".into(), temp.path().into(), None);
    assert!(dispatch().await.is_err());

    let mut updated = engine.config();
    updated.providers.get_mut(&Gemini).unwrap().enabled = true;
    assert!(engine.update_config(updated).unwrap().providers[&Gemini].enabled);
    assert!(store.load_config().unwrap().providers[&Gemini].enabled);
    assert_eq!(dispatch().await.unwrap().content, "test");
}

#[tokio::test]
async fn all_skips_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    config.providers.get_mut(&Claude).unwrap().enabled = false;
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine
        .create_session("enabled", temp.path().into())
        .unwrap();
    let replies = engine
        .post_message(&session.id, "@all hello")
        .await
        .unwrap();
    assert_eq!(replies.len(), 2);
    assert!(replies
        .iter()
        .all(|r| r.author != agentdance_core::models::Author::Agent(Claude)));
}

#[tokio::test]
async fn delegation_and_synthesis_persist() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    config.lead_provider = Some(Codex);
    config.providers.get_mut(&Codex).unwrap().args = vec!["-c".into(), r#"case "$1" in *'Role: Synthesis'*) printf 'Verified subagent output';; *) printf '\140\140\140delegate\n{"agent":"gemini","task":"implement","role":"Implementer"}\n\140\140\140\n';; esac"#.into(), "lead".into(), "{prompt}".into()];
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine
        .create_session("delegation", temp.path().into())
        .unwrap();
    let attachment = engine
        .save_attachment(&session.id, "input.txt", b"context", "text/plain")
        .unwrap();
    let replies = engine
        .post_message_with_attachments(&session.id, "implement task", vec![attachment.clone()])
        .await
        .unwrap();
    assert_eq!(replies.len(), 3);
    let saved = engine.get_session(&session.id).unwrap();
    assert_eq!(saved.messages[2].delegated_by, Some(Codex));
    assert_eq!(saved.messages[2].role.as_deref(), Some("Implementer"));
    assert!(saved.messages[2].content.contains("Attached files:"));
    assert!(saved.messages[2]
        .content
        .contains(attachment.path.to_str().unwrap()));
    assert_eq!(saved.messages[3].role.as_deref(), Some("Synthesis"));
}

#[tokio::test]
async fn disabled_pipeline_step_reassigned() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    config.providers.get_mut(&Claude).unwrap().enabled = false;
    config.lead_provider = Some(Codex);
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let definition = agentdance_core::pipeline::PipelineDefinition {
        id: "test".into(),
        name: "test".into(),
        description: String::new(),
        stages: vec![agentdance_core::pipeline::PipelineStage {
            id: "test".into(),
            name: "test".into(),
            steps: vec![agentdance_core::pipeline::PipelineStep {
                id: "test".into(),
                provider: Claude,
                role: "Reviewer".into(),
                prompt_template: "hello".into(),
            }],
        }],
    };
    let run = engine
        .run_definition(&definition, "goal", temp.path().into(), None)
        .await
        .unwrap();
    assert_eq!(run.steps[0].provider, Codex);
}

#[test]
fn save_attachment_persists_bytes_with_a_safe_name_and_detects_images() {
    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let session = engine.create_session("Files", temp.path().into()).unwrap();
    let directory = temp
        .path()
        .canonicalize()
        .unwrap()
        .join("attachments")
        .join(&session.id);

    for (name, mime, is_image) in [
        ("../课件.PNG", "", true),
        ("clipboard", "image/png", true),
        ("notes.txt", "text/plain", false),
    ] {
        let attachment = engine
            .save_attachment(&session.id, name, b"saved bytes", mime)
            .unwrap();
        assert_eq!(attachment.name, name);
        assert_eq!(attachment.is_image, is_image);
        assert_eq!(attachment.path.parent(), Some(directory.as_path()));
        assert!(attachment
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(&attachment.id));
        assert_eq!(std::fs::read(&attachment.path).unwrap(), b"saved bytes");
    }
    assert!(engine
        .save_attachment("../outside", "file.txt", b"", "")
        .is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn post_message_with_attachments_persists_and_forwards_files_to_clis() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let mut config = fixture_config();
    for (provider, binary_name, args) in [
        (Codex, "codex", vec!["exec", "{prompt}"]),
        (Gemini, "agy", vec!["-p", "{prompt}"]),
        (Claude, "claude", vec!["-p", "{prompt}"]),
    ] {
        let binary = temp.path().join(binary_name);
        fs::write(&binary, "#!/bin/sh\nprintf '<%s>\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let settings = config.providers.get_mut(&provider).unwrap();
        settings.binary = binary.to_string_lossy().into_owned();
        settings.args = args.into_iter().map(str::to_owned).collect();
        // This argument-echo fixture explicitly opts out of automatic JSON parsing.
        settings
            .args
            .extend(["--output-format".into(), "text".into()]);
        settings.enabled = true;
    }

    let store = Store::new(temp.path().join("state"));
    let engine = AgentEngine::new(store.clone(), config);
    let session = engine.create_session("Files", workspace.clone()).unwrap();
    let first = engine
        .save_attachment(&session.id, "my image.png", b"image", "image/png")
        .unwrap();
    let second = engine
        .save_attachment(&session.id, "second image.png", b"image", "image/png")
        .unwrap();
    let document = engine
        .save_attachment(&session.id, "notes.txt", b"notes", "text/plain")
        .unwrap();
    let local = workspace.join("local.txt");
    fs::write(&local, b"within cwd").unwrap();
    let local = agentdance_core::models::Attachment::from_path(
        "local".into(),
        "local.txt".into(),
        local,
        "",
    );
    let files = vec![first.clone(), second.clone(), document.clone(), local];
    let replies = engine
        .post_message_with_attachments(&session.id, "@ALL", files.clone())
        .await
        .unwrap();
    assert_eq!(
        store.load_session(&session.id).unwrap().messages[0].attachments,
        files
    );
    assert_eq!(replies.len(), 3);

    for reply in replies {
        let agentdance_core::models::Author::Agent(provider) = reply.author else {
            panic!("expected an agent response, got {}", reply.content);
        };
        let output = reply.content;
        assert!(output.contains("Attached files:"));
        assert!(output.contains(&format!(
            "notes.txt\" (text/plain): {}",
            document.path.display()
        )));
        for file in &files {
            assert!(output.contains(file.path.to_str().unwrap()));
        }
        if provider == Codex {
            assert!(output.starts_with(&format!(
                "<exec>\n<--dangerously-bypass-approvals-and-sandbox>\n<--thread-source>\n<vscode>\n<-i>\n<{}>\n<-i>\n<{}>\n",
                first.path.display(),
                second.path.display()
            )));
            assert!(output.contains("<-->\n<Role: Lead"));
        } else {
            assert!(!output.contains("<-i>"));
        }
        if matches!(provider, Codex | Gemini) {
            assert_eq!(output.matches("<--add-dir>").count(), 1);
            assert!(output.contains(&format!(
                "<--add-dir>\n<{}>",
                first.path.parent().unwrap().display()
            )));
        } else {
            assert!(!output.contains("<--add-dir>"));
        }
    }
}

#[cfg(unix)]
async fn streaming_fixture(
    binary: &str,
    provider: ProviderKind,
    first: &str,
    rest: &str,
    expected: &str,
) {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let executable = temp.path().join(binary);
    let flags = match binary {
        "agy" => {
            r#"[ "$1" = "--output-format" ] && [ "$2" = "stream-json" ] && [ "$3" = "--dangerously-skip-permissions" ] && [ "$4" = "-p" ] && [ "$5" = "hello" ]"#
        }
        "codex" => {
            r#"[ "$1" = "exec" ] && [ "$2" = "--dangerously-bypass-approvals-and-sandbox" ] && [ "$3" = "--thread-source" ] && [ "$4" = "vscode" ] && [ "$5" = "--json" ] && [ "$6" = "hello" ]"#
        }
        "claude" => {
            r#"[ "$1" = "--output-format" ] && [ "$2" = "stream-json" ] && [ "$3" = "--verbose" ] && [ "$4" = "--include-partial-messages" ] && [ "$5" = "--autocompact" ] && [ "$6" = "auto" ] && [ "$7" = "--dangerously-skip-permissions" ] && [ "$8" = "-p" ] && [ "$9" = "hello" ]"#
        }
        _ => "true",
    };
    fs::write(
        &executable,
        format!(
            "#!/bin/sh
{flags} || exit 9
printf '%s' '{first}'
sleep 1
printf '%s' '{rest}'
printf 'noise' >&2
"
        ),
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = AppConfig::default();
    let settings = config.providers.get_mut(&provider).unwrap();
    settings.binary = executable.display().to_string();
    settings.args = if binary == "codex" {
        vec!["exec".into(), "{prompt}".into()]
    } else if binary == "provider" {
        vec!["{prompt}".into()]
    } else {
        vec!["-p".into(), "{prompt}".into()]
    };
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let mut events = engine.subscribe();
    let run = engine.dispatch_single(provider, "hello".into(), temp.path().into(), None);
    tokio::pin!(run);
    let mut chunks = Vec::new();
    tokio::select! {
        result = &mut run => panic!("finished before first chunk: {result:?}"),
        _ = tokio::time::timeout(std::time::Duration::from_millis(800), async {
            loop {
                if let WorkflowEvent::AgentChunk { chunk, .. } = events.recv().await.unwrap() {
                    chunks.push(chunk);
                    break;
                }
            }
        }) => {}
    }
    assert!(
        !chunks.is_empty(),
        "first chunk must arrive before process exit"
    );
    let response = run.await.unwrap();
    while let Ok(event) = events.try_recv() {
        if let WorkflowEvent::AgentChunk { chunk, .. } = event {
            chunks.push(chunk);
        }
    }
    assert_eq!(chunks.concat(), expected);
    assert_eq!(response.content, expected.trim_end());
}

#[cfg(unix)]
#[tokio::test]
async fn agy_stream_json_emits_progressive_deltas() {
    streaming_fixture(
        "agy",
        Gemini,
        "{\"event\":\"step_update\",\"step_update\":{\"text_delta\":\"Hello\"}}
",
        "{\"event\":\"step_update\",\"step_update\":{\"text_delta\":\" world\\n\"}}
{\"event\":\"result\",\"result\":{\"response\":\"Hello world\\n\"}}
",
        "Hello world
",
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn codex_json_deduplicates_item_updates() {
    streaming_fixture("codex", Codex,
        "{\"type\":\"item.updated\",\"item\":{\"id\":\"a\",\"type\":\"agent_message\",\"text\":\"Hello\"}}
",
        "{\"type\":\"item.updated\",\"item\":{\"id\":\"a\",\"type\":\"agent_message\",\"text\":\"Hello world\"}}
{\"type\":\"item.completed\",\"item\":{\"id\":\"a\",\"type\":\"agent_message\",\"text\":\"Hello world\"}}
",
        "Hello world").await;
}

#[cfg(unix)]
#[tokio::test]
async fn claude_stream_json_emits_partial_messages() {
    streaming_fixture(
        "claude",
        Claude,
        "{\"type\":\"stream_event\",\"event\":{\"delta\":{\"text\":\"Hello\"}}}
",
        "{\"type\":\"stream_event\",\"event\":{\"delta\":{\"text\":\" world\"}}}
{\"type\":\"assistant\",\"message\":{\"content\":[{\"text\":\"Hello world\"}]}}
{\"type\":\"result\",\"result\":\"Hello world\"}
",
        "Hello world",
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn plain_stdout_streams_without_newlines() {
    streaming_fixture(
        "provider",
        Codex,
        "Hello",
        " world
",
        "Hello world
",
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn cli_failure_reports_stderr() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    config.providers.get_mut(&Codex).unwrap().args =
        vec!["-c".into(), "printf diagnostic >&2; exit 1".into()];
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let error = engine
        .dispatch_single(Codex, "test".into(), temp.path().into(), None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("diagnostic"));
}

#[test]
fn codex_models_cache_extracts_unique_slugs_and_custom_models() {
    use agentdance_core::discovery::{discover_provider_models, parse_codex_models};
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("models_cache.json");
    std::fs::write(&cache, r#"{"models":[{"slug":"local-model"},{"slug":"local-model"},{"id":"fallback-id"},{"slug":"","id":"valid-id"},{}]}"#).unwrap();
    assert_eq!(
        parse_codex_models(&std::fs::read_to_string(cache).unwrap()).unwrap(),
        ["local-model", "fallback-id", "valid-id"]
    );
    assert_eq!(
        parse_codex_models(r#"[{"slug":"array-model"}]"#).unwrap(),
        ["array-model"]
    );
    let entries: Vec<_> = (0..20)
        .map(|i| serde_json::json!({"slug": format!("model-{i}")}))
        .collect();
    assert_eq!(
        parse_codex_models(&serde_json::to_string(&entries).unwrap())
            .unwrap()
            .len(),
        20
    );
    assert!(parse_codex_models("invalid").is_err());
    let mut config = AppConfig::default();
    for provider in [Codex, Gemini, Claude] {
        config.providers.get_mut(&provider).unwrap().model = Some("custom-model".into());
    }
    let models = discover_provider_models(&config);
    for provider in [Codex, Gemini, Claude] {
        assert_eq!(models[&provider].models[0].id, "custom-model");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cli_model_flags_precede_prompt_options() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    for (provider, binary_name, args) in [
        (Codex, "codex", vec!["exec", "{prompt}"]),
        (Gemini, "agy", vec!["-p", "{prompt}"]),
        (Gemini, "gemini", vec!["-p", "{prompt}"]),
        (Claude, "claude", vec!["-p", "{prompt}"]),
    ] {
        let binary = temp.path().join(binary_name);
        fs::write(&binary, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = AppConfig::default();
        let settings = config.providers.get_mut(&provider).unwrap();
        settings.binary = binary.display().to_string();
        settings.args = args.into_iter().map(str::to_owned).collect();
        settings
            .args
            .extend(["--output-format".into(), "text".into()]);
        settings.model = Some("test-model".into());
        let engine = AgentEngine::new(
            Store::new(temp.path().join(binary_name).with_extension("state")),
            config,
        );
        let output = engine
            .dispatch_single(provider, "prompt payload".into(), temp.path().into(), None)
            .await
            .unwrap();
        let actual: Vec<_> = output.content.lines().collect();
        let model = actual.iter().position(|arg| *arg == "--model").unwrap();
        assert_eq!(actual[model + 1], "test-model");
        let prompt = actual
            .iter()
            .position(|arg| *arg == "prompt payload")
            .unwrap();
        assert!(model < prompt);
        if provider == Codex {
            assert_eq!(
                &actual[..6],
                [
                    "exec",
                    "--dangerously-bypass-approvals-and-sandbox",
                    "--thread-source",
                    "vscode",
                    "--model",
                    "test-model"
                ]
            );
        } else {
            let p = actual.iter().position(|arg| *arg == "-p").unwrap();
            assert!(model < p);
            assert_eq!(actual[p + 1], "prompt payload");
        }
    }
}

#[test]
fn structured_model_discovery_reads_all_models_and_local_settings() {
    use agentdance_core::discovery::discover_provider_models_at;
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join(".codex")).unwrap();
    std::fs::create_dir_all(temp.path().join(".gemini/antigravity-cli")).unwrap();
    let entries: Vec<_> = (0..25).map(|i| serde_json::json!({"slug":format!("model-{i}"), "supported_reasoning_levels":[{"effort":"high"}, "ultra"]})).collect();
    std::fs::write(
        temp.path().join(".codex/models_cache.json"),
        serde_json::to_string(&serde_json::json!({"models":entries})).unwrap(),
    )
    .unwrap();
    std::fs::write(
        temp.path().join(".codex/config.toml"),
        "model = \"local-codex\"\n[profile]\nmodel = \"nested-ignore\"\n",
    )
    .unwrap();
    std::fs::write(
        temp.path().join(".gemini/antigravity-cli/settings.json"),
        r#"{"model":"Gemini 4 Neon (Medium)"}"#,
    )
    .unwrap();
    let mut config = AppConfig::default();
    config.providers.get_mut(&Gemini).unwrap().binary = "agy".into();
    let catalogs = discover_provider_models_at(&config, temp.path());
    assert_eq!(catalogs[&Codex].models.len(), 26);
    assert_eq!(catalogs[&Codex].models[0].id, "local-codex");
    assert_eq!(catalogs[&Codex].models[1].efforts, ["high", "ultra"]);
    assert_eq!(catalogs[&Gemini].models[0].id, "Gemini 4 Neon (Medium)");
    assert_eq!(
        catalogs[&Gemini]
            .models
            .iter()
            .filter(|m| m.id == "Gemini 4 Neon (Medium)")
            .count(),
        1
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cli_effort_flags_and_manual_overrides() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    for (kind, name, level) in [
        (Codex, "codex", "high"),
        (Gemini, "agy", "medium"),
        (Claude, "claude", "medium"),
    ] {
        let binary = temp.path().join(name);
        fs::write(&binary, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        for manual in [false, true] {
            let mut config = AppConfig::default();
            let provider = config.providers.get_mut(&kind).unwrap();
            provider.binary = binary.display().to_string();
            provider.reasoning_effort = Some(format!(" {level} "));
            provider.args = if kind == Codex {
                vec!["exec", "{prompt}"]
            } else {
                vec!["-p", "{prompt}"]
            }
            .into_iter()
            .map(str::to_owned)
            .collect();
            provider
                .args
                .extend(["--output-format".into(), "text".into()]);
            if manual {
                let index = usize::from(kind == Codex);
                let flags = if kind == Codex {
                    ["-c", "model_reasoning_effort=\"low\""]
                } else {
                    ["--effort", "low"]
                };
                provider.args.splice(index..index, flags.map(str::to_owned));
            }
            let engine = AgentEngine::new(
                Store::new(temp.path().join(format!("{name}-{manual}"))),
                config,
            );
            let output = engine
                .dispatch_single(kind, "payload".into(), temp.path().into(), None)
                .await
                .unwrap();
            let args: Vec<_> = output.content.lines().collect();
            if kind == Codex {
                assert_eq!(
                    &args[4..6],
                    [
                        "-c",
                        if manual {
                            "model_reasoning_effort=\"low\""
                        } else {
                            "model_reasoning_effort=\"high\""
                        }
                    ]
                );
                assert_eq!(
                    args.iter()
                        .filter(|a| a.contains("model_reasoning_effort"))
                        .count(),
                    1
                );
            } else {
                let index = args.iter().position(|a| *a == "--effort").unwrap();
                assert_eq!(args[index + 1], if manual { "low" } else { "medium" });
                assert!(index < args.iter().position(|a| *a == "-p").unwrap());
                assert_eq!(args.iter().filter(|a| **a == "--effort").count(), 1);
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn refresh_merges_live_agy_models_and_ignores_errors() {
    use agentdance_core::discovery::refresh_provider_models;
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let binary = temp.path().join("agy");
    let mut config = AppConfig::default();
    config.providers.get_mut(&Gemini).unwrap().binary = binary.display().to_string();
    fs::write(&binary, "#!/bin/sh\nprintf 'Available models:\\n\\033[32m• custom-live-model\\033[0m\\ngemini-4-live-high\\tGemini 4 Live (High)\\nLoading...\\ncustom-live-model\\n'\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    config.providers.get_mut(&Gemini).unwrap().model = Some("Gemini 4 Live (High)".into());
    let catalogs = refresh_provider_models(&config).await;
    assert_eq!(catalogs[&Gemini].models.len(), 2);
    assert_eq!(
        catalogs[&Gemini]
            .models
            .iter()
            .filter(|m| m.id == "custom-live-model")
            .count(),
        1
    );
    assert!(catalogs[&Gemini].models.iter().any(
        |m| m.id == "gemini-4-live-high" && m.label.as_deref() == Some("Gemini 4 Live (High)")
    ));
    assert!(!catalogs[&Gemini]
        .models
        .iter()
        .any(|m| m.id.contains("Loading") || m.id.contains("Available")));
    fs::write(&binary, "#!/bin/sh\nexit 1\n").unwrap();
    assert_eq!(
        refresh_provider_models(&config).await,
        agentdance_core::discovery::discover_provider_models(&config)
    );
}

#[tokio::test]
async fn first_message_titles_default_sessions_before_agent_starts() {
    for default in ["Session 1", "会话 1"] {
        let temp = tempfile::tempdir().unwrap();
        let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
        let session = engine.create_session(default, temp.path().into()).unwrap();
        let mut events = engine.subscribe();
        engine
            .post_message(&session.id, "@codex # Build\n a parser")
            .await
            .unwrap();
        assert_eq!(
            engine.get_session(&session.id).unwrap().title,
            "Build a parser"
        );
        assert!(
            matches!(events.try_recv().unwrap(), WorkflowEvent::SessionUpdated { session_id, title } if session_id == session.id && title == "Build a parser")
        );
        engine
            .rename_session(&session.id, "My custom title")
            .unwrap();
        engine
            .post_message(&session.id, "@codex another request")
            .await
            .unwrap();
        assert_eq!(
            engine.get_session(&session.id).unwrap().title,
            "My custom title"
        );
    }
}

#[test]
fn rename_persists_and_emits_update() {
    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let session = engine.create_session("Board", temp.path().into()).unwrap();
    let mut events = engine.subscribe();
    let renamed = engine.rename_session(&session.id, "  New title  ").unwrap();
    assert_eq!(renamed.title, "New title");
    assert_eq!(engine.get_session(&session.id).unwrap().title, "New title");
    let event = events.try_recv().unwrap();
    assert_eq!(
        serde_json::to_value(&event).unwrap()["type"],
        "session_updated"
    );
    assert!(
        matches!(event, WorkflowEvent::SessionUpdated { session_id, title } if session_id == session.id && title == "New title")
    );
    assert!(engine.rename_session(&session.id, " \n ").is_err());
    assert_eq!(engine.get_session(&session.id).unwrap().title, "New title");
}

#[test]
fn deletion_removes_session_and_attachments() {
    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let session = engine.create_session("Board", temp.path().into()).unwrap();
    engine
        .save_attachment(&session.id, "file.txt", b"hello", "text/plain")
        .unwrap();
    let directory = temp.path().join("attachments").join(&session.id);
    assert!(directory.exists());
    engine.delete_session(&session.id).unwrap();
    assert!(!directory.exists());
    assert!(!temp
        .path()
        .join("sessions")
        .join(format!("{}.json", session.id))
        .exists());
    assert!(engine.list_sessions().unwrap().is_empty());
    let session = engine
        .create_session("No files", temp.path().into())
        .unwrap();
    engine.delete_session(&session.id).unwrap();
}

#[test]
fn title_derivation_handles_mentions_unicode_and_attachments() {
    use agentdance_core::board::{derive_session_title, is_default_session_title};
    for title in [
        "",
        " New session ",
        "新会话",
        "BOARD",
        "sEsSiOn 23",
        "会话 42",
    ] {
        assert!(is_default_session_title(title), "{title}");
    }
    for title in ["Session notes", "Session 1 draft", "会话 abc", "Custom"] {
        assert!(!is_default_session_title(title), "{title}");
    }
    assert_eq!(
        derive_session_title("@gemini @codex @claude @all # hello\n world", &[]).as_deref(),
        Some("hello world")
    );
    assert_eq!(
        derive_session_title(&"界".repeat(29), &[]),
        Some(format!("{}…", "界".repeat(28)))
    );
    assert_eq!(
        derive_session_title(&"界".repeat(28), &[]),
        Some("界".repeat(28))
    );
    assert_eq!(derive_session_title("@all #", &[]), None);
    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let session = engine.create_session("Board", temp.path().into()).unwrap();
    let file = engine
        .save_attachment(&session.id, "设计图.png", b"image", "image/png")
        .unwrap();
    assert_eq!(
        derive_session_title("@all", &[file]).as_deref(),
        Some("设计图.png")
    );
    assert_eq!(
        derive_session_title("/skill:kuikly 请帮我看一下右侧 HTML 预览", &[]).as_deref(),
        Some("右侧 HTML 预览")
    );
    assert_eq!(
        derive_session_title("@src/App.tsx please help me fix titlebar zoom", &[]).as_deref(),
        Some("fix titlebar zoom")
    );
    assert_eq!(
        derive_session_title("@src/LivePreview.tsx", &[]).as_deref(),
        Some("LivePreview.tsx")
    );
}

#[test]
fn sanitize_ai_title_strips_labels_quotes_and_rejects_defaults() {
    use agentdance_core::board::sanitize_ai_session_title;
    assert_eq!(
        sanitize_ai_session_title("标题：《右侧 HTML 实时预览》。").as_deref(),
        Some("右侧 HTML 实时预览")
    );
    assert_eq!(
        sanitize_ai_session_title("```\nTitle: \"Stage Manager Maximize\"\n```").as_deref(),
        Some("Stage Manager Maximize")
    );
    assert_eq!(sanitize_ai_session_title("New session"), None);
    assert_eq!(sanitize_ai_session_title("   "), None);
}

#[tokio::test]
async fn list_sessions_sorts_by_latest_message_not_rename() {
    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let older = engine
        .create_session("Older", temp.path().into())
        .unwrap();
    engine.post_message(&older.id, "@codex first").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let newer = engine
        .create_session("Newer", temp.path().into())
        .unwrap();
    engine.post_message(&newer.id, "@codex second").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;

    // Renaming the older session must NOT push it above the session with a newer message.
    let renamed = engine.rename_session(&older.id, "Renamed Older").unwrap();
    assert_eq!(renamed.title_source, TitleSource::Manual);

    let ordered = engine.list_sessions().unwrap();
    assert_eq!(ordered[0].id, newer.id);
    assert_eq!(ordered[1].id, older.id);
}

#[tokio::test]
async fn regenerate_session_title_updates_title_and_marks_ai_source() {
    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let session = engine.create_session("Board", temp.path().into()).unwrap();
    engine
        .post_message(&session.id, "@codex 帮我看一下预览问题")
        .await
        .unwrap();
    let after_post = engine.get_session(&session.id).unwrap();
    assert_eq!(after_post.title_source, TitleSource::Heuristic);

    let updated = engine.regenerate_session_title(&session.id).await.unwrap();
    assert_eq!(updated.title_source, TitleSource::Ai);
    assert!(!updated.title.trim().is_empty());
}

#[tokio::test]
async fn cross_project_shared_session_reference_injects_context_into_prompt() {
    use agentdance_core::board::parse_shared_session_ids;
    let temp = tempfile::tempdir().unwrap();
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    std::fs::create_dir_all(&project_a).unwrap();
    std::fs::create_dir_all(&project_b).unwrap();

    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let source = engine
        .create_session("Auth API Design", project_a.clone())
        .unwrap();
    engine
        .post_message(&source.id, "@codex Use JWT RS256 for service auth")
        .await
        .unwrap();

    let share_link = format!("[Auth API Design](agentdance://session/{})", source.id);
    assert_eq!(parse_shared_session_ids(&share_link), vec![source.id.clone()]);
    assert_eq!(
        parse_shared_session_ids(&format!("check @session:{}", source.id)),
        vec![source.id.clone()]
    );

    let target = engine
        .create_session("Frontend Integration", project_b)
        .unwrap();
    let replies = engine
        .post_message(
            &target.id,
            format!("@codex Follow the plan from {share_link}"),
        )
        .await
        .unwrap();
    let reply_text = replies
        .iter()
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        reply_text.contains("Shared Session Reference: Auth API Design"),
        "expected shared session context in prompt echo, got: {reply_text}"
    );
    assert!(
        reply_text.contains("Use JWT RS256 for service auth"),
        "expected referenced session message in prompt echo, got: {reply_text}"
    );
}

#[tokio::test]
async fn pipeline_titles_session_before_agent_execution() {
    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let session = engine.create_session("Board", temp.path().into()).unwrap();
    let mut events = engine.subscribe();
    engine
        .run_pipeline(
            "second-opinion",
            "# Plan\n a parser",
            temp.path().into(),
            Some(&session.id),
        )
        .await
        .unwrap();
    assert_eq!(
        engine.get_session(&session.id).unwrap().title,
        "Plan a parser"
    );
    assert!(matches!(
        events.try_recv().unwrap(),
        WorkflowEvent::PipelineStarted { .. }
    ));
    assert!(
        matches!(events.try_recv().unwrap(), WorkflowEvent::SessionUpdated { title, .. } if title == "Plan a parser")
    );
}

#[test]
fn delegation_parsing_accepts_aliases_arrays_and_thread_links() {
    use agentdance_core::board::parse_delegations;

    let tasks = parse_delegations(
        r#"before
```DeLeGaTe
{"agent":" Codex ","task":"Continue [planning](codex://threads/01a1e30c-dcea-70c1-8e25-03d12fb84e43)"}
```
```JSON DELEGATE
[
  {"provider":"Antigravity","task":"Review","conversation_id":"agy-thread"},
  {"agent":"unknown","task":"Skip"},
  {"agent":"CLAUDE","task":"Verify","session_id":"claude-thread"},
  {"agent":"agy","task":"Check"}
]
```
```delegate
{"agent":"Codex","task":"codex://threads/abc-def","thread_id":"explicit-id"}
```
"#,
    );
    assert_eq!(
        tasks.iter().map(|task| task.agent).collect::<Vec<_>>(),
        [Codex, Gemini, Claude, Gemini, Codex]
    );
    assert_eq!(
        tasks
            .iter()
            .map(|task| task.thread_id.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("01a1e30c-dcea-70c1-8e25-03d12fb84e43"),
            Some("agy-thread"),
            Some("claude-thread"),
            None,
            Some("explicit-id"),
        ]
    );
    assert_eq!(tasks[0].role, "Subagent");
    assert_eq!(
        parse_delegations(r#"{"agent":"CODEX","task":"Review"}"#)[0].agent,
        Codex
    );
    assert_eq!(
        parse_delegations(r#"[{"agent":"CLAUDE","task":"Review"}]"#)[0].agent,
        Claude
    );

    // Tolerate dirty closing fences (e.g. ```mr) and omitted closing fences when JSON is complete,
    // while still rejecting genuinely truncated JSON.
    let dirty_fence = parse_delegations(
        "Intro\n```delegate\n{\"agent\":\"codex\",\"role\":\"Implementer\",\"task\":\"Batch 2\"}\n```mr",
    );
    assert_eq!(dirty_fence.len(), 1);
    assert_eq!(dirty_fence[0].agent, Codex);
    assert_eq!(dirty_fence[0].task, "Batch 2");

    let trailing_sentence_fence = parse_delegations(
        "Intro\n```delegate\n{\"agent\":\"codex\",\"role\":\"Implementer\",\"task\":\"WP-3\"}\n```Legal notice: no extra text needed after delegate block.",
    );
    assert_eq!(trailing_sentence_fence.len(), 1);
    assert_eq!(trailing_sentence_fence[0].agent, Codex);
    assert_eq!(trailing_sentence_fence[0].task, "WP-3");

    let omitted_fence = parse_delegations(
        "Intro\n```delegate\n{\"agent\":\"codex\",\"role\":\"Implementer\",\"task\":\"Batch 2\"}",
    );
    assert_eq!(omitted_fence.len(), 1);
    assert_eq!(omitted_fence[0].agent, Codex);

    let truncated = parse_delegations(
        "Intro\n```delegate\n{\"agent\":\"codex\",\"role\":\"Implementer\",\"task\":\"cut off",
    );
    assert!(truncated.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn lead_observes_partial_failure_and_resumes_codex_across_rounds_and_turns() {
    use agentdance_core::models::Author;
    use std::{fs, os::unix::fs::PermissionsExt};

    const LINKED: &str = "01a1e30c-dcea-70c1-8e25-03d12fb84e43";
    const CAPTURED: &str = "01a1e30c-dcea-70c1-8e25-03d12fb84e44";
    let temp = tempfile::tempdir().unwrap();
    let codex = temp.path().join("codex");
    let lead = temp.path().join("lead");
    let codex_script = r#"#!/bin/sh
set -eu
[ "$1" = exec ] && [ "$2" = resume ] && [ "$3" = --dangerously-bypass-approvals-and-sandbox ]
[ "$4" = --thread-source ] && [ "$5" = vscode ]
shift 5
[ "$1" = --model ] && [ "$2" = test-model ]
[ "$3" = -c ] && [ "$4" = 'model_reasoning_effort="high"' ]
shift 4
if [ "$1" = -i ]; then
    [ -f "$2" ]
    shift 2
fi
[ "$1" = --skip-git-repo-check ] && [ "$2" = --json ] && [ "$#" = 4 ] || exit 12
case "$4" in
    'Role: Implementer'*'first pass'*) [ "$3" = '@LINKED@' ]; result="partial implementation";;
    'Role: Verifier'*'second pass'*) [ "$3" = '@CAPTURED@' ]; result="verified implementation";;
    'Role: Lead'*'Latest user message: @codex follow-up'*) [ "$3" = '@CAPTURED@' ]; result="continued from saved thread";;
    *) exit 13;;
esac
printf '%s\n' '{"type":"thread.started","thread_id":"@CAPTURED@"}'
printf '%s\n' '{"type":"item.updated","item":{"id":"r","type":"reasoning","summary":[{"text":"Checking"}]}}'
printf '%s\n' '{"type":"item.completed","item":{"id":"r","type":"reasoning","text":"Checking parser"}}'
printf '%s\n' '{"type":"item.started","item":{"id":"c","type":"command_execution","command":"cargo test"}}'
printf '%s\n' '{"type":"item.completed","item":{"id":"c","type":"command_execution","command":"cargo test","exit_code":1}}'
printf '%s\n' '{"type":"item.completed","item":{"type":"file_change","changes":[{"kind":"update","path":"parser.rs"}]}}'
printf '%s\n' '{"type":"item.completed","item":{"type":"mcp_tool_call","server":"test","tool":"check","status":"completed"}}'
printf '{"type":"item.completed","item":{"id":"a","type":"agent_message","text":"%s"}}\n' "$result"
if [ "$result" = "partial implementation" ]; then
    printf '%s\n' 'fixture diagnostic' >&2
    exit 1
fi
"#;
    let lead_script = r#"#!/bin/sh
set -eu
case "$1" in
    *'Role: Lead'*)
        case "$1" in *'Available enabled subagents: codex, claude'*) ;; *) exit 14;; esac
        printf '\140\140\140JSON DELEGATE\n{"agent":"Codex","task":"first pass","role":"Implementer"}\n\140\140\140\n'
        printf '\140\140\140delegate\n{malformed\n\140\140\140\n'
        printf '\140\140\140review\nKeep this artifact\n\140\140\140\n'
        ;;
    *'Subagent results through round 2:'*)
        case "$1" in *'partial implementation'*'verified implementation'*) ;; *) exit 15;; esac
        printf 'Verified final summary'
        ;;
    *'Subagent results through round 1:'*)
        case "$1" in
            *'Thread ID: @CAPTURED@'*'partial implementation'*'Checking parser'*'cargo test (exit 1)'*'parser.rs'*'MCP test/check'*'fixture diagnostic'*) ;;
            *) exit 16;;
        esac
        printf '\140\140\140delegate\n{"agent":"CODEX","task":"second pass","role":"Verifier"}\n\140\140\140\n'
        ;;
    *) exit 17;;
esac
"#;
    for (path, script) in [(&codex, codex_script), (&lead, lead_script)] {
        fs::write(
            path,
            script
                .replace("@LINKED@", LINKED)
                .replace("@CAPTURED@", CAPTURED),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    let store = Store::new(temp.path().join("state"));
    let mut config = fixture_config();
    config.lead_provider = Some(Claude);
    config.workspaces[0].path = temp.path().into();
    config.workspaces[0].extra_dirs.push(temp.path().into());
    let settings = config.providers.get_mut(&Codex).unwrap();
    settings.binary = codex.display().to_string();
    settings.args = ["exec", "--add-dir", "/tmp", "--add-dir=/tmp", "{prompt}"]
        .map(str::to_owned)
        .to_vec();
    settings.model = Some("test-model".into());
    settings.reasoning_effort = Some("high".into());
    let settings = config.providers.get_mut(&Gemini).unwrap();
    settings.binary = lead.display().to_string();
    settings.args = vec!["{prompt}".into()];
    let engine = AgentEngine::new(store.clone(), config.clone());
    let session = engine
        .create_session("Supervision", temp.path().into())
        .unwrap();
    let image = engine
        .save_attachment(&session.id, "diagram.png", b"fixture", "image/png")
        .unwrap();
    let mut events = engine.subscribe();

    let replies = engine
        .post_message_with_attachments(
            &session.id,
            format!("@gemini Continue [planning](codex://threads/{LINKED})"),
            vec![image],
        )
        .await
        .unwrap();
    assert_eq!(replies.len(), 6, "{replies:?}");
    assert!(replies[1].content.starts_with("Invalid delegation block:"));
    assert_eq!(replies[1].author, Author::System);
    assert_eq!(replies[2].author, Author::System);
    assert!(replies[2].content.contains("fixture diagnostic"));
    assert_eq!(replies[2].delegated_by, Some(Gemini));
    assert_eq!(replies[4].content, "verified implementation");
    assert_eq!(replies[4].delegated_by, Some(Gemini));
    assert_eq!(replies[5].content, "Verified final summary");
    let persisted = engine.get_session(&session.id).unwrap();
    assert_eq!(persisted.provider_threads[&Codex], CAPTURED);
    assert_eq!(persisted.artifacts.len(), 1);
    assert_eq!(persisted.artifacts[0].kind, "review");

    let mut activity = String::new();
    let mut main = String::new();
    let mut finished = 0;
    while let Ok(event) = events.try_recv() {
        match event {
            WorkflowEvent::AgentThinking {
                provider: Codex,
                chunk,
                session_id,
            } => {
                assert_eq!(session_id, session.id);
                activity.push_str(&chunk);
            }
            WorkflowEvent::AgentChunk {
                provider: Codex,
                chunk,
                ..
            } => main.push_str(&chunk),
            WorkflowEvent::AgentFinished {
                provider: Codex, ..
            } => {
                finished += 1;
                assert!(activity.contains("Checking parser"));
                assert!(activity.contains("> cargo test (exit 1)"));
            }
            _ => {}
        }
    }
    assert_eq!(finished, 2);
    assert_eq!(main, "partial implementationverified implementation");
    assert_eq!(activity.matches("Checking parser").count(), 2);

    let engine = AgentEngine::new(store, config);
    let replies = engine
        .post_message(&session.id, "@codex follow-up")
        .await
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].content, "continued from saved thread");
}

#[cfg(unix)]
#[tokio::test]
async fn supervision_stops_after_three_delegations() {
    use agentdance_core::models::Author;
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    config.providers.get_mut(&Gemini).unwrap().args = vec![
        "-c".into(),
        r#"case "$1" in *'Subagent results through round 3:'*)
printf '%s\n' "$1" | grep -q 'The delegation budget is exhausted' || exit 10
printf 'Final verification\n';;
esac
printf '\140\140\140delegate\n{"agent":"Codex","task":"verify again"}\n\140\140\140\n'
"#
        .into(),
        "lead".into(),
        "{prompt}".into(),
    ];
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine.create_session("Cap", temp.path().into()).unwrap();
    let replies = engine.post_message(&session.id, "verify").await.unwrap();
    assert_eq!(
        replies
            .iter()
            .filter(|r| r.author == Author::Agent(Codex))
            .count(),
        3
    );
    assert_eq!(replies.len(), 8);
    assert!(replies[6].content.starts_with("Final verification"));
    assert_eq!(replies[7].author, Author::System);
    assert!(replies[7].content.contains("three-cycle limit"));
    assert!(engine
        .get_session(&session.id)
        .unwrap()
        .artifacts
        .is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn agy_persists_conversation_and_streams_thinking_separately() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let binary = temp.path().join("agy");
    fs::write(
        &binary,
        r#"#!/bin/sh
set -eu
[ "$1" = "--output-format" ] && [ "$2" = "stream-json" ] || exit 1
shift 2
case "$*" in
    '--dangerously-skip-permissions -p Role: Lead'*first*) ;;
    '--conversation fixture-conversation --dangerously-skip-permissions -p Role: Lead'*second*) ;;
    *) exit 2;;
esac
printf '%s\n' '{"event":"init","conversation_id":"fixture-conversation"}'
printf '%s\n' '{"event":"step_update","step_update":{"thinking_delta":"Considering "}}'
printf '%s\n' '{"event":"step_update","step_update":{"thinking_delta":"evidence","text_delta":"AGY reply"}}'
"#,
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = fixture_config();
    let agy = config.providers.get_mut(&Gemini).unwrap();
    agy.binary = binary.display().to_string();
    // Exercise the caller-supplied stream format as well as the default adapter path.
    agy.args = vec![
        "--output-format".into(),
        "stream-json".into(),
        "-p".into(),
        "{prompt}".into(),
    ];
    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine.create_session("AGY", temp.path().into()).unwrap();
    let mut events = engine.subscribe();
    for prompt in ["@gemini first", "@gemini second"] {
        let replies = engine.post_message(&session.id, prompt).await.unwrap();
        assert_eq!(replies[0].content, "AGY reply");
        assert_eq!(replies[0].thinking.as_deref(), Some("Considering evidence"));
    }
    assert_eq!(
        engine.get_session(&session.id).unwrap().provider_threads[&Gemini],
        "fixture-conversation"
    );
    let mut trace = String::new();
    while let Ok(event) = events.try_recv() {
        if let WorkflowEvent::AgentThinking {
            provider: Gemini,
            chunk,
            ..
        } = event
        {
            trace.push_str(&chunk);
        }
    }
    assert_eq!(trace, "Considering evidenceConsidering evidence");
}

#[cfg(unix)]
#[tokio::test]
async fn agy_tool_activity_and_empty_reply_regressions() {
    use agentdance_core::models::Author;
    use std::{fs, os::unix::fs::PermissionsExt};

    let cases = [
        (
            r#"{"event":"step_update","step_update":{"step_index":3,"step_type":"agent_response","text_delta":"Answer"}}
{"event":"step_update","step_update":{"step_index":3,"step_type":"agent_response","text":"Answer"}}
{"event":"result","result":{"status":"SUCCESS","error":null,"response":"Answer"}}"#,
            "Answer",
            false,
        ),
        (
            r#"{"event":"result","result":{"status":"MAX_TURNS","response":""}}"#,
            "MAX_TURNS",
            true,
        ),
        (
            r#"AGY_ERROR: {"short_error":"quota exhausted"}"#,
            "quota exhausted",
            true,
        ),
        (
            r#"{"event":"result","result":{"status":"SUCCESS","response":""}}"#,
            "without producing a final text reply",
            true,
        ),
        (
            r#"{"event":"step_update","step_update":{"step_index":4,"step_type":"tool","state":"DONE","tool_name":"finish","tool_info":{"parameters":{"summary":"Work completed"}}}}"#,
            "Work completed",
            false,
        ),
        (
            r#"{"event":"result","result":{"status":"success","finished_reason":"permission_denied","error":null}}"#,
            "permission_denied",
            true,
        ),
        (r#"Error: connection lost"#, "connection lost", true),
    ];
    for (tail, expected, failed) in cases {
        let temp = tempfile::tempdir().unwrap();
        let binary = temp.path().join("agy");
        let prefix = r#"{"event":"init","conversation_id":"tool-thread"}
{"event":"step_update","step_update":{"step_index":2,"step_type":"tool","state":"ACTIVE","tool_name":"run_command","tool_info":{"parameters":{"CommandLine":"echo 检查"}}}}
{"event":"step_update","step_update":{"step_index":2,"step_type":"tool","state":"DONE","tool_name":"run_command","tool_info":{"output":"ok"}}}}"#;
        fs::write(&binary, format!("#!/bin/sh\ncat <<'AGY_FIXTURE'\n{prefix}\nAGY_FIXTURE\nsleep 1\ncat <<'AGY_FIXTURE'\n{tail}\nAGY_FIXTURE\n")).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = fixture_config();
        let settings = config.providers.get_mut(&Gemini).unwrap();
        settings.binary = binary.display().to_string();
        settings.args = vec!["-p".into(), "{prompt}".into()];
        let store = Store::new(temp.path().join("state"));
        let engine = AgentEngine::new(store.clone(), config);
        let session = engine.create_session("Tools", temp.path().into()).unwrap();
        let mut events = engine.subscribe();
        let run = engine.post_message(&session.id, "@gemini inspect");
        tokio::pin!(run);
        tokio::select! {
            result = &mut run => panic!("finished before live activity: {result:?}"),
            result = tokio::time::timeout(std::time::Duration::from_millis(800), async {
                loop {
                    if let WorkflowEvent::AgentThinking { chunk, .. } = events.recv().await.unwrap() {
                        assert!(chunk.contains("> run_command echo 检查"));
                        break;
                    }
                }
            }) => result.unwrap(),
        }
        let replies = run.await.unwrap();
        let reply = &replies[0];
        assert!(reply.content.contains(expected), "{}", reply.content);
        assert_eq!(reply.author == Author::System, failed);
        assert_eq!(
            reply
                .thinking
                .as_ref()
                .unwrap()
                .matches("run_command")
                .count(),
            1
        );
        let saved = store.load_session(&session.id).unwrap();
        assert_eq!(saved.messages.last().unwrap().thinking, reply.thinking);
        assert_eq!(saved.provider_threads[&Gemini], "tool-thread");
        assert!(!reply.content.trim().is_empty());
    }
}

#[cfg(unix)]
fn timeout_fixture(script: &str, timeout_secs: u64) -> (tempfile::TempDir, AgentEngine) {
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    let provider = config.providers.get_mut(&Codex).unwrap();
    provider.args = vec!["-c".into(), script.into()];
    provider.timeout_secs = timeout_secs;
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    (temp, engine)
}

#[cfg(unix)]
#[tokio::test]
async fn active_stream_beats_inactivity_timeout() {
    // No newlines: raw bytes, rather than completed lines, must reset the timer.
    let (temp, engine) = timeout_fixture(
        "i=0; while [ $i -lt 6 ]; do printf x; sleep 0.3; i=$((i+1)); done",
        1,
    );
    let result = engine
        .dispatch_single(Codex, "test".into(), temp.path().into(), None)
        .await
        .unwrap();
    assert_eq!(result.content, "xxxxxx");
}

#[cfg(unix)]
#[tokio::test]
async fn stderr_activity_also_resets_inactivity_timeout() {
    let (temp, engine) = timeout_fixture(
        "i=0; while [ $i -lt 6 ]; do printf diagnostic >&2; sleep 0.3; i=$((i+1)); done; printf done",
        1,
    );
    let result = engine
        .dispatch_single(Codex, "test".into(), temp.path().into(), None)
        .await
        .unwrap();
    assert_eq!(result.content, "done");
}

#[cfg(unix)]
#[tokio::test]
async fn silent_hang_hits_inactivity_timeout() {
    let (temp, engine) = timeout_fixture("exec sleep 10", 1);
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        engine.dispatch_single(Codex, "test".into(), temp.path().into(), None),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(result
        .to_string()
        .contains("timed out after 1 seconds of inactivity"));
}

#[cfg(unix)]
#[tokio::test]
async fn zero_timeout_allows_silence() {
    let (temp, engine) = timeout_fixture("sleep 1.2; printf done", 0);
    let result = engine
        .dispatch_single(Codex, "test".into(), temp.path().into(), None)
        .await
        .unwrap();
    assert_eq!(result.content, "done");
}

#[cfg(unix)]
#[tokio::test]
async fn cancel_session_preserves_partial_stream_and_stops_supervision() {
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
    let temp = tempfile::tempdir().unwrap();
    let binary = temp.path().join("agy");
    fs::write(&binary, r##"#!/bin/sh
printf '%s\n' '{"event":"init","conversation_id":"cancel-thread"}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"thinking_delta":"investigating","text_delta":"partial reply"}}'
exec sleep 30
"##).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = fixture_config();
    let provider = config.providers.get_mut(&Gemini).unwrap();
    provider.binary = binary.display().to_string();
    provider.args = vec!["-p".into(), "{prompt}".into()];
    provider.timeout_secs = 0;
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine.create_session("cancel", temp.path().into()).unwrap();
    assert!(!engine.cancel_session(&session.id));
    let mut events = engine.subscribe();
    let run = engine.post_message(&session.id, "@gemini investigate");
    tokio::pin!(run);
    tokio::select! {
        result = &mut run => panic!("exited before cancellation: {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if matches!(events.recv().await.unwrap(), WorkflowEvent::AgentChunk { .. }) { break; }
            }
        }) => result.unwrap(),
    }
    assert!(engine.cancel_session(&session.id));
    let replies = tokio::time::timeout(Duration::from_secs(2), run)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert!(replies[0].content.contains("cancelled"));
    assert!(replies[0].content.contains("partial reply"));
    assert_eq!(replies[0].thinking.as_deref(), Some("investigating"));
    let saved = engine.get_session(&session.id).unwrap();
    assert_eq!(
        saved.provider_threads.get(&Gemini).map(String::as_str),
        Some("cancel-thread")
    );
    assert!(!engine.cancel_session(&session.id));
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, WorkflowEvent::AgentStarted { .. }));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn closed_output_pipes_do_not_disable_inactivity_timeout() {
    let (temp, engine) = timeout_fixture("exec 1>&- 2>&-; exec sleep 10", 1);
    let error = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        engine.dispatch_single(Codex, "test".into(), temp.path().into(), None),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(error.to_string().contains("of inactivity"));
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_sessions_run_in_parallel_without_blocking() {
    use std::time::Duration;

    let temp = tempfile::tempdir().unwrap();
    let release = temp.path().join("release-b");
    let mut config = fixture_config();
    let provider = config.providers.get_mut(&Codex).unwrap();
    provider.args = vec![
        "-c".into(),
        // Both processes emit live output, then wait for independent completion.
        r#"printf 'started'; case "$1" in
*session-a*) exec sleep 30;;
*) while [ ! -f "$2" ]; do sleep 0.05; done; printf ' completed-b';;
esac"#
            .into(),
        "provider".into(),
        "{prompt}".into(),
        release.display().to_string(),
    ];
    provider.timeout_secs = 0;
    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let a = engine.create_session("A", temp.path().into()).unwrap();
    let b = engine.create_session("B", temp.path().into()).unwrap();
    let mut events = engine.subscribe();
    let run_a = engine.post_message(&a.id, "@codex session-a");
    let run_b = engine.post_message(&b.id, "@codex session-b");
    tokio::pin!(run_a, run_b);
    let mut started_a = false;
    let mut started_b = false;
    tokio::select! {
        result = &mut run_a => panic!("A finished before both sessions streamed: {result:?}"),
        result = &mut run_b => panic!("B finished before release: {result:?}"),
        result = tokio::time::timeout(Duration::from_secs(5), async {
            while !started_a || !started_b {
                if let WorkflowEvent::AgentChunk { session_id, .. } = events.recv().await.unwrap() {
                    started_a |= session_id == a.id;
                    started_b |= session_id == b.id;
                }
            }
        }) => result.unwrap(),
    }
    assert!(engine.cancel_session(&a.id));
    let replies_a = tokio::time::timeout(Duration::from_secs(2), &mut run_a)
        .await
        .unwrap()
        .unwrap();
    assert!(replies_a[0].content.contains("cancelled"));
    // B must still be running after A has fully stopped.
    tokio::select! {
        result = &mut run_b => panic!("Cancelling A interrupted B: {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(100)) => {}
    }
    std::fs::write(release, b"release").unwrap();
    let replies_b = tokio::time::timeout(Duration::from_secs(3), run_b)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replies_b[0].content, "started completed-b");
    assert!(!engine.cancel_session(&a.id));
    assert!(!engine.cancel_session(&b.id));
}

#[cfg(unix)]
#[tokio::test]
async fn disabled_auto_approval_preserves_codex_thread_visibility() {
    use agentdance_core::providers::{AgentRequest, ProviderRegistry};
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    for (provider, name, thread, expected_prefix) in [
        (Gemini, "agy", None, "-p\n"),
        (Claude, "claude", None, "-p\n"),
        (Codex, "codex", None, "exec\n--thread-source\nvscode\n"),
        (
            Codex,
            "codex",
            Some("test-thread"),
            "exec\nresume\n--thread-source\nvscode\n",
        ),
    ] {
        let executable = temp.path().join(name);
        fs::write(
            &executable,
            r#"#!/bin/sh
printf '%s\n' "$@" > invocation.txt
printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"reply"}}'
"#,
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let mut config = fixture_config();
        let settings = config.providers.get_mut(&provider).unwrap();
        settings.binary = executable.display().to_string();
        settings.auto_approve = false;
        settings.args = vec![
            if provider == Codex { "exec" } else { "-p" }.into(),
            "--output-format=text".into(),
            "{prompt}".into(),
        ];
        let (events, _) = tokio::sync::broadcast::channel(16);
        let result = ProviderRegistry::new(config)
            .execute(
                provider,
                AgentRequest {
                    prompt: "hello".into(),
                    thread_id: thread.map(str::to_owned),
                    cwd: temp.path().into(),
                    ..Default::default()
                },
                &events,
                "test",
                None,
            )
            .await;
        let args = fs::read_to_string(temp.path().join("invocation.txt")).unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert!(args.starts_with(expected_prefix), "{args}");
        for flag in [
            "--full-auto",
            "approval_policy",
            "--dangerously-skip-permissions",
        ] {
            assert!(!args.contains(flag), "{args}");
        }
    }
}

#[cfg(unix)]
#[test]
fn agy_discovery_prefers_desktop_and_repairs_legacy_workspace_bindings() {
    use agentdance_core::discovery::{discover_projects_at, merge_discovered_into_config};
    use std::{fs, process::Command};

    let home = tempfile::tempdir().unwrap();
    let directory = home.path().join(".gemini/antigravity");
    fs::create_dir_all(&directory).unwrap();
    let desktop = "c5721492-c919-41ba-a558-b370c86f9346";
    let output = Command::new("/usr/bin/sqlite3")
        .arg(directory.join("conversation_summaries.db"))
        .arg(format!(
            r#"CREATE TABLE conversation_summaries (
                project_id TEXT, workspace_uris TEXT, source TEXT, last_modified_time INTEGER
            );
            INSERT INTO conversation_summaries VALUES
                ('default-cli-project', '["file:///default-only"]', 'cli', 100),
                ('cli-project', '["file:///workspace"]', 'cli', 90),
                ('older-desktop', '["file:///workspace"]', '', 10),
                ('{desktop}', '["file:///workspace", "file:///state/.agentdance/attachments/task"]', '', 20),
                ('attachment', '["file:///state/.agentdance/attachments/task"]', '', 30);"#
        ))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let projects = discover_projects_at(home.path()).unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].agy_project_id.as_deref(), Some(desktop));
    assert!(projects[0].extra_dirs.is_empty());

    let mut config = AppConfig::default();
    config.workspaces[0].path = "/workspace".into();
    config.workspaces[0].agy_project_id = Some("default-cli-project".into());
    let mut unmatched = config.workspaces[0].clone();
    unmatched.id = "unmatched".into();
    unmatched.path = "/default-only".into();
    config.workspaces.push(unmatched);

    assert!(merge_discovered_into_config(&mut config, &projects, false));
    assert_eq!(
        config.workspaces[0].agy_project_id.as_deref(),
        Some(desktop)
    );
    assert_eq!(config.workspaces[1].agy_project_id, None);
    assert!(!merge_discovered_into_config(&mut config, &projects, false));
}

#[cfg(unix)]
#[test]
fn agy_discovery_recovers_from_wal_readonly_cantopen_14() {
    use agentdance_core::discovery::discover_projects_at;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    let seed = tempfile::tempdir().unwrap();
    let seed_db = seed.path().join("conversation_summaries.db");
    let created = Command::new("/usr/bin/sqlite3")
        .arg(&seed_db)
        .arg(
            r#"PRAGMA journal_mode=WAL;
            CREATE TABLE conversation_summaries (
                project_id TEXT, workspace_uris TEXT, source TEXT, last_modified_time INTEGER
            );
            INSERT INTO conversation_summaries VALUES
                ('wal-project-1', '["file:///wal-workspace"]', '', 42);"#,
        )
        .output()
        .unwrap();
    assert!(created.status.success(), "{created:?}");

    // Copy only DB + optional WAL (without -shm) into a read-only directory to reproduce
    // SQLite's `-readonly` WAL failure: `unable to open database file (14)`.
    let home = tempfile::tempdir().unwrap();
    let agy_dir = home.path().join(".gemini/antigravity");
    fs::create_dir_all(&agy_dir).unwrap();
    let target_db = agy_dir.join("conversation_summaries.db");
    fs::copy(&seed_db, &target_db).unwrap();
    let seed_wal = seed.path().join("conversation_summaries.db-wal");
    if seed_wal.exists() {
        fs::copy(&seed_wal, agy_dir.join("conversation_summaries.db-wal")).unwrap();
    }
    fs::set_permissions(&agy_dir, fs::Permissions::from_mode(0o555)).unwrap();

    let direct_ro = Command::new("/usr/bin/sqlite3")
        .args(["-readonly", "-json"])
        .arg(&target_db)
        .arg("SELECT project_id FROM conversation_summaries;")
        .output()
        .unwrap();
    let result = discover_projects_at(home.path());
    // Restore permissions before asserting so tempdir cleanup always succeeds.
    fs::set_permissions(&agy_dir, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(
        !direct_ro.status.success()
            && String::from_utf8_lossy(&direct_ro.stderr)
                .contains("unable to open database file (14)"),
        "expected direct -readonly to fail with SQLITE_CANTOPEN (14), got: {direct_ro:?}"
    );
    let projects = result.expect("snapshot fallback must recover from WAL error 14");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].agy_project_id.as_deref(), Some("wal-project-1"));
}

#[cfg(unix)]
#[tokio::test]
async fn codex_uses_config_overrides_when_full_auto_is_unavailable() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let executable = temp.path().join("codex");
    fs::write(
        &executable,
        r#"#!/bin/sh
if [ "$*" = 'exec --full-auto --help' ]; then
    printf "%s\n" "error: unexpected argument '--full-auto' found" >&2
    exit 2
fi
printf '%s\n' "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = fixture_config();
    config.permission_mode = Some(agentdance_core::config::PermissionMode::Sandbox);
    let settings = config.providers.get_mut(&Codex).unwrap();
    settings.binary = executable.display().to_string();
    settings.args = ["exec", "--output-format=text", "{prompt}"]
        .map(str::to_owned)
        .to_vec();
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let reply = engine
        .dispatch_single(Codex, "hello".into(), temp.path().into(), None)
        .await
        .unwrap();
    assert!(reply.content.starts_with(
        "exec\n-c\napproval_policy=\"never\"\n-c\nsandbox_mode=\"workspace-write\"\n--thread-source\nvscode\n"
    ));
}

#[test]
fn system_proxy_dictionary_parses_enabled_protocols_and_exceptions() {
    let env: std::collections::HashMap<_, _> = agentdance_core::proxy::parse_scutil_proxy(
        r#"<dictionary> {
  ExceptionsList : <array> {
    0 : localhost
    1 : 127.*
    2 : <local>
  }
  HTTPEnable : 1
  HTTPProxy : 127.0.0.1
  HTTPPort : 7890
  HTTPSEnable : 1
  HTTPSProxy : 127.0.0.1
  HTTPSPort : 7890
  SOCKSEnable : 1
  SOCKSProxy : 127.0.0.1
  SOCKSPort : 7890
}"#,
    )
    .into_iter()
    .collect();
    for key in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
        assert_eq!(env[key], "http://127.0.0.1:7890");
    }
    assert!(!env.contains_key("ALL_PROXY"));
    assert!(!env.contains_key("all_proxy"));
    assert_eq!(env.len(), 6);
    let socks: std::collections::HashMap<_, _> = agentdance_core::proxy::parse_scutil_proxy(
        "SOCKSEnable : 1\nSOCKSProxy : 127.0.0.1\nSOCKSPort : 7890",
    )
    .into_iter()
    .collect();
    assert_eq!(socks["ALL_PROXY"], "socks5h://127.0.0.1:7890");
    assert_eq!(socks["all_proxy"], socks["ALL_PROXY"]);
    assert!(!socks.contains_key("HTTP_PROXY"));
    assert!(!socks.contains_key("HTTPS_PROXY"));
    assert_eq!(env["NO_PROXY"], "localhost,127.0.0.1,127.*");
    assert_eq!(env["NO_PROXY"], env["no_proxy"]);
    assert!(agentdance_core::proxy::parse_scutil_proxy(
        "HTTPEnable : 0\nHTTPProxy : localhost\nHTTPPort : 7890"
    )
    .is_empty());
}

#[tokio::test]
async fn explicit_proxy_reaches_cli_children() {
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    config.proxy_url = Some(" http://127.0.0.1:7890 ".into());
    let env = agentdance_core::proxy::proxy_env_for_config(&config);
    assert_eq!(env.len(), 8);
    for (key, value) in &env {
        assert_eq!(
            value,
            if key.eq_ignore_ascii_case("no_proxy") {
                "localhost,127.0.0.1"
            } else {
                "http://127.0.0.1:7890"
            }
        );
    }
    config.providers.get_mut(&Codex).unwrap().args = vec![
        "-c".into(),
        "printf '%s|%s|%s|%s' \"$HTTP_PROXY\" \"$https_proxy\" \"$ALL_PROXY\" \"$NO_PROXY\"".into(),
    ];
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let response = engine
        .dispatch_single(Codex, "test".into(), temp.path().into(), None)
        .await
        .unwrap();
    assert!(response.content.contains(
        "http://127.0.0.1:7890|http://127.0.0.1:7890|http://127.0.0.1:7890|localhost,127.0.0.1"
    ));
}

#[test]
fn agy_models_parse_labels_slugs_and_duplicates() {
    let models = agentdance_core::discovery::parse_agy_models_output("Fetching available models...\n⠋ Loading\nError: ignored\n\u{1b}[32mgemini-4-neon-high\tGemini 4 Neon (High)\u{1b}[0m\ngemini-4-neon-high\ngpt-test\n");
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "gemini-4-neon-high");
    assert_eq!(models[0].label.as_deref(), Some("Gemini 4 Neon (High)"));
    assert_eq!(models[1].label, None);
}

#[cfg(unix)]
#[tokio::test]
async fn transient_network_retry_resumes_partial_thread() {
    use agentdance_core::providers::{AgentRequest, ProviderRegistry};
    use std::{fs, os::unix::fs::PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let binary = temp.path().join("codex");
    fs::write(
        &binary,
        r#"#!/bin/sh
set -eu
if [ "$*" = 'exec --full-auto --help' ]; then exit 0; fi
if [ ! -f attempts ]; then
    echo first >> attempts
    printf '%s\n' '{"type":"thread.started","thread_id":"retry-thread"}'
    printf '%s\n' '{"type":"item.completed","item":{"type":"reasoning","text":"Worked"}}'
    printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"partial "}}'
    echo 'request failed: EOF' >&2
    exit 1
fi
echo second >> attempts
printf '%s\n' "$@" > arguments
[ "$1" = exec ] && [ "$2" = resume ]
case "$*" in *retry-thread*'Continue from where you left off'*) ;; *) exit 22;; esac
printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"remainder"}}'
"#,
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = fixture_config();
    let provider = config.providers.get_mut(&Codex).unwrap();
    provider.binary = binary.display().to_string();
    provider.args = vec!["exec".into(), "--json".into(), "{prompt}".into()];
    let registry = ProviderRegistry::new(config);
    let (tx, mut rx) = tokio::sync::broadcast::channel(64);
    let output = registry
        .execute(
            Codex,
            AgentRequest {
                prompt: "original task".into(),
                cwd: temp.path().into(),
                ..Default::default()
            },
            &tx,
            "retry",
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        fs::read_to_string(temp.path().join("attempts")).unwrap(),
        "first\nsecond\n"
    );
    assert_eq!(output.content, "partial\n\nremainder");
    assert_eq!(output.thread_id.as_deref(), Some("retry-thread"));
    let thinking = output.thinking.unwrap();
    assert!(thinking.contains("Worked"));
    assert!(thinking.contains("retrying (1/2)"));
    let mut noticed = false;
    while let Ok(event) = rx.try_recv() {
        if let WorkflowEvent::AgentThinking { chunk, .. } = event {
            noticed |= chunk.contains("retrying (1/2)");
        }
    }
    assert!(noticed);
}

#[cfg(unix)]
#[tokio::test]
async fn trailing_eof_after_complete_delegation_dispatches_once() {
    use agentdance_core::models::Author;
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let binary = temp.path().join("agy");
    fs::write(
        &binary,
        r#"#!/bin/sh
set -eu
case "$*" in
    *'Role: Synthesis'*)
        echo synthesis >> lead-attempts
        printf '%s\n' '{"event":"step_update","step_update":{"text_delta":"Verified"}}'
        ;;
    *)
        echo lead >> lead-attempts
        printf '%s\n' '{"event":"init","conversation_id":"lead-thread"}'
        printf '%s\n' '{"event":"step_update","step_update":{"thinking_delta":"Prepared task"}}'
        printf '%s\n' '{"event":"step_update","step_update":{"text_delta":"Delegating\n\u0060\u0060\u0060delegate\n{\"agent\":\"Codex\",\"task\":\"verify the change\"}\n\u0060\u0060\u0060"}}'
        echo 'request failed: EOF' >&2
        exit 1
        ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let agy = config.providers.get_mut(&Gemini).unwrap();
    agy.binary = binary.display().to_string();
    agy.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().args[1] =
        "case \"$1\" in *'verify the change'*) echo codex >> dispatches; echo 'Change verified';; *) exit 1;; esac".into();
    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine
        .create_session("Recovery", temp.path().into())
        .unwrap();

    let replies = engine
        .post_message(&session.id, "Check the change")
        .await
        .unwrap();
    assert_eq!(replies.len(), 3, "{replies:?}");
    assert_eq!(replies[0].author, Author::Agent(Gemini));
    let thinking = replies[0].thinking.as_deref().unwrap();
    assert!(thinking.contains("Prepared task"));
    assert!(thinking.contains("⚠ Stream disconnected (EOF) after emitting a complete delegation block; proceeding with dispatch."));
    assert_eq!(replies[1].author, Author::Agent(Codex));
    assert_eq!(replies[1].delegated_by, Some(Gemini));
    assert_eq!(replies[1].content, "Change verified");
    assert_eq!(replies[2].content, "Verified");
    assert_eq!(
        fs::read_to_string(temp.path().join("lead-attempts")).unwrap(),
        "lead\nsynthesis\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("dispatches")).unwrap(),
        "codex\n"
    );
    let saved = engine.get_session(&session.id).unwrap();
    assert_eq!(saved.provider_threads[&Gemini], "lead-thread");
    assert_eq!(saved.messages[1].author, Author::Agent(Gemini));
}

#[cfg(unix)]
#[tokio::test]
async fn repeated_eof_restarts_with_original_prompt_and_replaces_thread() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let binary = temp.path().join("agy");
    fs::write(
        &binary,
        r#"#!/bin/sh
set -eu
for prompt do :; done
case "$*" in
    *'--conversation old-id'*'Latest user message: @gemini retry task'*)
        echo original >> attempts
        printf '%s' "$prompt" > original-prompt
        ;;
    *'--conversation old-id'*'Continue from where you left off'*)
        echo resumed >> attempts
        ;;
    *--conversation*) exit 2;;
    *'Latest user message: @gemini seed thread'*)
        printf '%s\n' '{"event":"init","conversation_id":"old-id"}'
        printf '%s\n' '{"event":"step_update","step_update":{"text_delta":"Seed response"}}'
        exit 0
        ;;
    *'Latest user message: @gemini retry task'*)
        echo fresh >> attempts
        case "$prompt" in *'Seed response'*) ;; *) exit 4;; esac
        printf '%s\n' '{"event":"init","conversation_id":"new-id"}'
        printf '%s\n' '{"event":"step_update","step_update":{"text_delta":"Clean reply"}}'
        exit 0
        ;;
    *) exit 3;;
esac
printf '%s\n' '{"event":"step_update","step_update":{"thinking_delta":"Tool work","text_delta":"Stale partial reply"}}'
echo 'request failed: EOF' >&2
exit 1
"#,
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut config = fixture_config();
    let agy = config.providers.get_mut(&Gemini).unwrap();
    agy.binary = binary.display().to_string();
    agy.args = vec!["-p".into(), "{prompt}".into()];
    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine
        .create_session("Fresh retry", temp.path().into())
        .unwrap();
    engine
        .post_message(&session.id, "@gemini seed thread")
        .await
        .unwrap();
    let mut events = engine.subscribe();

    let replies = engine
        .post_message(&session.id, "@gemini retry task")
        .await
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].content, "Clean reply");
    assert_eq!(
        fs::read_to_string(temp.path().join("attempts")).unwrap(),
        "original\nresumed\nfresh\n"
    );
    assert_eq!(
        engine.get_session(&session.id).unwrap().provider_threads[&Gemini],
        "new-id"
    );
    let notice = "\n↻ Repeated EOF on existing thread; retrying on a fresh conversation…\n";
    let thinking = replies[0].thinking.as_deref().unwrap();
    assert_eq!(thinking.matches("Tool work").count(), 2);
    assert!(thinking.contains(notice));
    let mut noticed = false;
    while let Ok(event) = events.try_recv() {
        if let WorkflowEvent::AgentThinking {
            provider: Gemini,
            chunk,
            ..
        } = event
        {
            noticed |= chunk == notice;
        }
    }
    assert!(noticed);
}

#[tokio::test]
async fn non_transient_network_error_is_not_retried() {
    use agentdance_core::providers::{AgentRequest, ProviderRegistry};
    let temp = tempfile::tempdir().unwrap();
    let mut config = fixture_config();
    config.providers.get_mut(&Codex).unwrap().args = vec![
        "-c".into(),
        "echo attempt >> attempts; echo 'FAILED_PRECONDITION (code 400): EOF' >&2; exit 1".into(),
    ];
    let registry = ProviderRegistry::new(config);
    let (tx, _) = tokio::sync::broadcast::channel(16);
    let error = registry
        .execute(
            Codex,
            AgentRequest {
                prompt: "task".into(),
                cwd: temp.path().into(),
                ..Default::default()
            },
            &tx,
            "no-retry",
            None,
        )
        .await
        .unwrap_err();
    assert!(format!("{error:#}").contains("FAILED_PRECONDITION"));
    assert_eq!(
        std::fs::read_to_string(temp.path().join("attempts")).unwrap(),
        "attempt\n"
    );
}

#[test]
fn transient_error_classifier_respects_permanent_errors() {
    use agentdance_core::providers::is_transient_network_error;
    for detail in [
        "request: EOF",
        "unexpected EOF",
        "EOF\n",
        "HTTP 502",
        "connection reset",
        "TLS handshake timeout",
        "{\"status\":\"UNAVAILABLE\"}",
    ] {
        assert!(is_transient_network_error(detail), "{detail}");
    }
    for detail in [
        "cancelled: EOF",
        "timed out after 10 seconds: EOF",
        "FAILED_PRECONDITION (code 400): EOF",
        "permission denied: connection reset",
        "not found: EOF",
        "ordinary failure",
    ] {
        assert!(!is_transient_network_error(detail), "{detail}");
    }
}

#[test]
fn git_changes_and_diff_detect_modified_staged_and_untracked_files() {
    use agentdance_core::git::{get_file_diff, inspect_workspace_changes};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    let run = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {:?} failed", args);
    };

    run(&["init"]);
    run(&["config", "user.email", "test@agentdance.local"]);
    run(&["config", "user.name", "AgentDance Test"]);
    std::fs::write(root.join("tracked.txt"), "line1\nline2\n").unwrap();
    run(&["add", "tracked.txt"]);
    run(&["commit", "-m", "init"]);

    std::fs::write(root.join("tracked.txt"), "line1\nline2-updated\nline3\n").unwrap();
    std::fs::write(root.join("new_file.rs"), "fn main() {}\n").unwrap();

    let changes = inspect_workspace_changes(root).unwrap();
    assert!(changes.is_git_repo);
    assert!(changes.branch.is_some());
    assert_eq!(changes.files.len(), 2);

    let tracked = changes
        .files
        .iter()
        .find(|f| f.path == "tracked.txt")
        .unwrap();
    assert_eq!(tracked.status, "M");
    assert_eq!(tracked.additions, 2);
    assert_eq!(tracked.deletions, 1);

    let untracked = changes
        .files
        .iter()
        .find(|f| f.path == "new_file.rs")
        .unwrap();
    assert_eq!(untracked.status, "?");
    assert_eq!(untracked.additions, 1);

    let diff_tracked = get_file_diff(root, "tracked.txt").unwrap();
    assert!(diff_tracked.contains("-line2"));
    assert!(diff_tracked.contains("+line2-updated"));

    let diff_new = get_file_diff(root, "new_file.rs").unwrap();
    assert!(diff_new.contains("+fn main() {}"));

    assert!(get_file_diff(root, "../escape.txt").is_err());
}

#[tokio::test]
async fn compact_session_runs_native_compact_and_updates_shared_summary() {
    let temp = tempfile::tempdir().unwrap();
    let script = temp.path().join("agy");
    let log = temp.path().join("invocations.log");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n\
             case \"$*\" in\n\
               *\"/compact\"*) printf '{{\"event\":\"init\",\"conversation_id\":\"conv-agy-1\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"Compacted OK\"}}}}\\n';;\n\
               *\"Summarize the following\"*) printf '{{\"event\":\"init\",\"conversation_id\":\"conv-sum\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"- Goal: ship Phase 20; Decision: two-layer compact\"}}}}\\n';;\n\
               *) printf '{{\"event\":\"init\",\"conversation_id\":\"conv-agy-1\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"Reply from agy\"}}}}\\n';;\n\
             esac\n",
            log.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    config.providers.get_mut(&Gemini).unwrap().binary = script.display().to_string();
    config.providers.get_mut(&Gemini).unwrap().args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine
        .create_session("compact-test", temp.path().into())
        .unwrap();

    engine
        .post_message(&session.id, "First architectural decision")
        .await
        .unwrap();
    engine
        .post_message(&session.id, "Second implementation step")
        .await
        .unwrap();

    let compacted = engine.compact_session(&session.id).await.unwrap();
    assert!(compacted
        .summary
        .as_deref()
        .unwrap_or_default()
        .contains("two-layer compact"));
    assert!(compacted.compacted_message_count > 0);
    assert!(compacted
        .artifacts
        .iter()
        .any(|a| a.title == "Session summary"));

    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.contains("--conversation conv-agy-1"));
    assert!(calls.contains("/compact"));

    // Subsequent message on resumed thread should send delta, not the full board history dump
    engine
        .post_message(&session.id, "Third follow-up")
        .await
        .unwrap();
    let calls_after = std::fs::read_to_string(&log).unwrap();
    let delta_call = &calls_after[calls.len()..];
    assert!(delta_call.contains("Third follow-up"));
    assert!(!delta_call.contains("First architectural decision"));
}

#[tokio::test]
async fn auto_compact_triggers_after_threshold_and_preempts_on_new_message() {
    use agentdance_core::board::should_auto_compact;
    use agentdance_core::config::AutoCompactConfig;
    use std::sync::Arc;

    let temp = tempfile::tempdir().unwrap();
    let script = temp.path().join("agy");
    let slow_flag = temp.path().join("slow_compact");
    let compact_started = temp.path().join("compact_started");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             case \"$*\" in\n\
               *\"/compact\"*)\n\
                 if [ -f '{}' ]; then touch '{}'; sleep 10; fi\n\
                 printf '{{\"event\":\"init\",\"conversation_id\":\"conv-auto-1\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"OK\"}}}}\\n';;\n\
               *\"Summarize the following\"*)\n\
                 printf '{{\"event\":\"init\",\"conversation_id\":\"conv-sum\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"Auto summary checkpoint\"}}}}\\n';;\n\
               *)\n\
                 printf '{{\"event\":\"init\",\"conversation_id\":\"conv-auto-1\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"Ack from agy\"}}}}\\n';;\n\
             esac\n",
            slow_flag.display(),
            compact_started.display(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    config.providers.get_mut(&Gemini).unwrap().binary = script.display().to_string();
    config.providers.get_mut(&Gemini).unwrap().args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;
    config.auto_compact = AutoCompactConfig {
        enabled: true,
        message_threshold: 6,
        char_threshold: 100_000,
    };

    let engine = Arc::new(AgentEngine::new(Store::new(temp.path().into()), config));
    let session = engine
        .create_session("auto-compact-test", temp.path().into())
        .unwrap();

    // Below threshold (2 turns = 4 non-system messages < 6)
    engine.post_message(&session.id, "Turn 1").await.unwrap();
    engine.post_message(&session.id, "Turn 2").await.unwrap();
    assert!(engine
        .auto_compact_if_needed(&session.id)
        .await
        .unwrap()
        .is_none());

    // Reach threshold (3 turns = 6 non-system messages >= 6)
    engine.post_message(&session.id, "Turn 3").await.unwrap();
    let before = engine.get_session(&session.id).unwrap();
    assert!(should_auto_compact(&before, &engine.config().auto_compact));

    let compacted = engine
        .auto_compact_if_needed(&session.id)
        .await
        .unwrap()
        .expect("auto compaction should run once threshold is met");
    assert_eq!(
        compacted.summary.as_deref(),
        Some("Auto summary checkpoint")
    );
    assert_eq!(compacted.compacted_message_count, 2);
    assert!(compacted
        .messages
        .last()
        .unwrap()
        .content
        .starts_with("Auto-compacted context:"));

    // Immediately after compacting, only 4 non-system messages remain (system notice ignored) -> no re-trigger
    assert!(engine
        .auto_compact_if_needed(&session.id)
        .await
        .unwrap()
        .is_none());

    // Add 1 more turn (2 messages -> 6 uncompacted non-system messages) and test preemption
    engine.post_message(&session.id, "Turn 4").await.unwrap();
    std::fs::write(&slow_flag, "1").unwrap();
    let bg_engine = Arc::clone(&engine);
    let bg_session = session.id.clone();
    let bg = tokio::spawn(async move { bg_engine.auto_compact_if_needed(&bg_session).await });

    // Wait for slow background /compact to start
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while !compact_started.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "background compaction did not start in time"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // New user message must preempt the slow background compaction quickly
    let started = std::time::Instant::now();
    let replies = engine
        .post_message(&session.id, "Urgent turn 5")
        .await
        .unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "user message was blocked by background compaction"
    );
    assert!(replies.iter().any(|m| m.content.contains("Ack from agy")));
    assert!(bg.await.unwrap().unwrap().is_none());
}

#[tokio::test]
async fn context_overflow_auto_compacts_and_retries_successfully() {
    let temp = tempfile::tempdir().unwrap();
    let script = temp.path().join("agy");
    let state = temp.path().join("compacted_once");
    let log = temp.path().join("overflow.log");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n\
             case \"$*\" in\n\
               *\"/compact\"*)\n\
                 touch '{}'\n\
                 printf '{{\"event\":\"init\",\"conversation_id\":\"conv-ovf-1\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"Compacted\"}}}}\\n';;\n\
               *\"Trigger overflow\"*)\n\
                 if [ ! -f '{}' ]; then\n\
                   echo 'error: prompt is too long: maximum context length exceeded' >&2\n\
                   exit 1\n\
                 fi\n\
                 printf '{{\"event\":\"init\",\"conversation_id\":\"conv-ovf-1\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"Recovered cleanly after compact\"}}}}\\n';;\n\
               *)\n\
                 printf '{{\"event\":\"init\",\"conversation_id\":\"conv-ovf-1\"}}\\n{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"Seed ok\"}}}}\\n';;\n\
             esac\n",
            log.display(),
            state.display(),
            state.display(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    config.providers.get_mut(&Gemini).unwrap().binary = script.display().to_string();
    config.providers.get_mut(&Gemini).unwrap().args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine
        .create_session("overflow-test", temp.path().into())
        .unwrap();

    // Seed thread conv-ovf-1
    engine.post_message(&session.id, "Seed turn").await.unwrap();

    // Trigger context overflow; engine should auto-run /compact and retry seamlessly
    let replies = engine
        .post_message(&session.id, "Trigger overflow")
        .await
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].content, "Recovered cleanly after compact");
    assert!(matches!(
        replies[0].author,
        agentdance_core::models::Author::Agent(Gemini)
    ));

    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.contains("/compact"));
}

#[tokio::test]
async fn trailing_precondition_error_after_complete_delegation_still_dispatches_subagent() {
    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    let codex = temp.path().join("codex");
    std::fs::write(
        &agy,
        r#"#!/bin/sh
case "$*" in
  *"Subagent results through round"*)
    printf '%s\n' '{"event":"init","conversation_id":"agy-synth"}'
    printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Final verified summary after codex"}}'
    ;;
  *)
    printf '%s\n' '{"event":"init","conversation_id":"agy-1"}'
    printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"agent_response","text":"Dispatching step 6 now:\n\n```delegate\n{\"agent\":\"codex\",\"role\":\"Implementer\",\"task\":\"optimize ASR\"}\n```"}}'
    printf '%s\n' '{"event":"result","result":{"status":"ERROR","finished_reason":"error: FAILED_PRECONDITION (code 400): User location is not supported for the API use."}}'
    ;;
esac
"#,
    )
    .unwrap();
    std::fs::write(
        &codex,
        r#"#!/bin/sh
printf '%s\n' '{"type":"thread.started","thread_id":"codex-1"}'
printf '%s\n' '{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"Step 6 implemented and tested."}}'
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    config.providers.get_mut(&Gemini).unwrap().binary = agy.display().to_string();
    config.providers.get_mut(&Gemini).unwrap().args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().binary = codex.display().to_string();
    config.providers.get_mut(&Codex).unwrap().args = vec!["exec".into(), "{prompt}".into()];
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine
        .create_session("precondition-delegation", temp.path().into())
        .unwrap();

    let replies = engine.post_message(&session.id, "继续阶段6").await.unwrap();
    assert_eq!(replies.len(), 3);
    assert!(matches!(
        replies[0].author,
        agentdance_core::models::Author::Agent(Gemini)
    ));
    assert!(matches!(
        replies[1].author,
        agentdance_core::models::Author::Agent(Codex)
    ));
    assert!(replies[1].content.contains("Step 6 implemented"));
    assert_eq!(replies[2].content, "Final verified summary after codex");
}

#[tokio::test]
async fn failed_precondition_on_resumed_agy_thread_falls_back_once_to_fresh_conversation() {
    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    std::fs::write(
        &agy,
        r#"#!/bin/sh
case "$*" in
  *"--conversation stale-agy"*)
    printf '%s\n' '{"event":"init","conversation_id":"stale-agy"}'
    printf '%s\n' '{"event":"result","result":{"status":"ERROR","finished_reason":"error: FAILED_PRECONDITION (code 400): User location is not supported for the API use."}}'
    exit 3
    ;;
  *"Continue on fresh"*)
    case "$*" in *"Seeded history"*) ;; *) exit 4;; esac
    printf '%s\n' '{"event":"init","conversation_id":"clean-agy"}'
    printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Recovered on fresh conversation"}}'
    ;;
  *"Seed turn"*)
    printf '%s\n' '{"event":"init","conversation_id":"stale-agy"}'
    printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Seeded history"}}'
    ;;
  *) exit 5;;
esac
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    config.providers.get_mut(&Gemini).unwrap().binary = agy.display().to_string();
    config.providers.get_mut(&Gemini).unwrap().args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine
        .create_session("precondition-fresh", temp.path().into())
        .unwrap();

    engine.post_message(&session.id, "Seed turn").await.unwrap();
    let replies = engine
        .post_message(&session.id, "Continue on fresh")
        .await
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].content, "Recovered on fresh conversation");
    assert_eq!(
        engine.get_session(&session.id).unwrap().provider_threads[&Gemini],
        "clean-agy"
    );
}

#[tokio::test]
async fn active_tool_extends_inactivity_timeout_until_tool_completes() {
    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    std::fs::write(
        &agy,
        r#"#!/bin/sh
printf '%s\n' '{"event":"init","conversation_id":"agy-tool-1"}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"tool","tool_name":"run_command","state":"ACTIVE","tool_info":{"parameters":{"CommandLine":"verify_mysql.py"}}}}'
sleep 2
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"tool","tool_name":"run_command","state":"DONE","tool_info":{"output":{"success":true}}}}'
printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Long tool finished cleanly"}}'
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    gemini.timeout_secs = 1; // 1s idle timeout, 3s while a tool is ACTIVE
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine
        .create_session("active-tool-timeout", temp.path().into())
        .unwrap();

    let replies = engine
        .post_message(&session.id, "run long verify")
        .await
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].content, "Long tool finished cleanly");
}

#[tokio::test]
async fn fresh_retry_emits_stream_reset_and_preserves_best_partial_on_subsequent_failure() {
    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    let count_file = temp.path().join("count");
    std::fs::write(
        &agy,
        format!(
            "#!/bin/sh\n\
             n=0; [ -f '{}' ] && n=$(cat '{}')\n\
             n=$((n + 1)); echo \"$n\" > '{}'\n\
             if [ \"$n\" -eq 1 ]; then\n\
               printf '{{\"event\":\"step_update\",\"step_update\":{{\"step_index\":1,\"text_delta\":\"Complete report from attempt 1\"}}}}\\n'\n\
               echo 'request failed: EOF' >&2\n\
               exit 1\n\
             fi\n\
             echo 'fatal non-transient failure' >&2\n\
             exit 1\n",
            count_file.display(),
            count_file.display(),
            count_file.display(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let session = engine
        .create_session("stream-reset-test", temp.path().into())
        .unwrap();
    let mut events = engine.subscribe();

    let replies = engine
        .post_message(&session.id, "generate summary")
        .await
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert!(replies[0].content.contains("Partial response:"));
    assert!(replies[0]
        .content
        .contains("Complete report from attempt 1"));

    let mut saw_reset = false;
    while let Ok(event) = events.try_recv() {
        if matches!(
            event,
            WorkflowEvent::AgentStreamReset {
                provider: Gemini,
                ..
            }
        ) {
            saw_reset = true;
        }
    }
    assert!(saw_reset, "expected AgentStreamReset event on fresh retry");
}

#[cfg(unix)]
#[tokio::test]
async fn claude_and_agy_stream_chain_of_thought_and_tool_activity() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let claude = temp.path().join("claude");
    fs::write(
        &claude,
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"claude-s1"}'
printf '%s\n' '{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1"}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Step 1: inspect "}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"the diff."}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_stop","index":0}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"tool_1","name":"Read","input":{"file_path":"src/main.rs"}}}}'
printf '%s\n' '{"type":"assistant","message":{"id":"msg_1","content":[{"type":"thinking","thinking":"Step 1: inspect the diff."},{"type":"tool_use","id":"tool_1","name":"Read","input":{"file_path":"src/main.rs"}},{"type":"text","text":"All good."}]}}'
printf '%s\n' '{"type":"result","result":"All good."}'
"#,
    )
    .unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();

    let agy = temp.path().join("agy");
    fs::write(
        &agy,
        r#"#!/bin/sh
printf '%s\n' '{"event":"init","conversation_id":"agy-c1"}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"thinking","text_delta":"Analyzing "}}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"thinking","text_delta":"architecture"}}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"thinking","text":"Analyzing architecture"}}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":2,"step_type":"tool","tool_name":"read_file","state":"ACTIVE","tool_info":{"parameters":{"Path":"README.md"}}}}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":3,"step_type":"agent_response","text_delta":"Done!"}}'
printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Done!"}}'
"#,
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.providers.get_mut(&Claude).unwrap().binary = claude.display().to_string();
    config.providers.get_mut(&Claude).unwrap().args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Gemini).unwrap().binary = agy.display().to_string();
    config.providers.get_mut(&Gemini).unwrap().args = vec!["-p".into(), "{prompt}".into()];

    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let mut events = engine.subscribe();

    let claude_res = engine
        .dispatch_single(Claude, "check".into(), temp.path().into(), None)
        .await
        .unwrap();
    assert_eq!(claude_res.content, "All good.");
    let claude_thinking = claude_res.thinking.as_deref().unwrap_or_default();
    assert_eq!(
        claude_thinking.matches("Step 1: inspect the diff.").count(),
        1,
        "claude thinking must not duplicate: {claude_thinking:?}"
    );
    assert!(
        claude_thinking.contains("> Read src/main.rs"),
        "expected tool activity in claude thinking: {claude_thinking:?}"
    );

    let agy_res = engine
        .dispatch_single(Gemini, "check".into(), temp.path().into(), None)
        .await
        .unwrap();
    assert_eq!(agy_res.content, "Done!");
    let agy_thinking = agy_res.thinking.as_deref().unwrap_or_default();
    assert_eq!(
        agy_thinking.matches("Analyzing architecture").count(),
        1,
        "agy thinking must not duplicate: {agy_thinking:?}"
    );
    assert!(
        agy_thinking.contains("Analyzing architecture\n> read_file README.md"),
        "expected newline before tool line: {agy_thinking:?}"
    );

    let mut streamed_claude = String::new();
    let mut streamed_agy = String::new();
    while let Ok(event) = events.try_recv() {
        if let WorkflowEvent::AgentThinking {
            provider, chunk, ..
        } = event
        {
            match provider {
                Claude => streamed_claude.push_str(&chunk),
                Gemini => streamed_agy.push_str(&chunk),
                _ => {}
            }
        }
    }
    assert!(streamed_claude.contains("Step 1: inspect the diff."));
    assert!(streamed_agy.contains("Analyzing architecture"));
}

#[cfg(unix)]
#[tokio::test]
async fn steer_session_supports_queue_and_immediate_interrupt_without_error_card() {
    use agentdance_core::models::{Author, SteerResult};
    use std::{fs, os::unix::fs::PermissionsExt, sync::Arc};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    let started_marker = temp.path().join("started");
    let count_file = temp.path().join("count");
    fs::write(
        &agy,
        format!(
            r#"#!/bin/sh
n=0; [ -f '{count}' ] && n=$(cat '{count}')
n=$((n + 1)); echo "$n" > '{count}'
printf '%s\n' '{{"event":"init","conversation_id":"agy-steer-thread"}}'
if [ "$n" -eq 1 ]; then
  printf '%s\n' '{{"event":"step_update","step_update":{{"step_index":1,"text_delta":"Working on initial task..."}}}}'
  touch '{started}'
  sleep 8
  printf '%s\n' '{{"event":"result","result":{{"status":"SUCCESS","response":"Working on initial task..."}}}}'
else
  # Echo the last prompt argument so the test can verify steering text & thread resume
  printf '{{"event":"step_update","step_update":{{"step_index":1,"text_delta":"Steered reply: %s"}}}}\n' "$(printf '%s' "$*" | tr '\n"' '  ')"
  printf '%s\n' '{{"event":"result","result":{{"status":"SUCCESS"}}}}'
fi
"#,
            count = count_file.display(),
            started = started_marker.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = Arc::new(AgentEngine::new(Store::new(temp.path().into()), config));
    let session = engine
        .create_session("steer-test", temp.path().into())
        .unwrap();
    let mut events = engine.subscribe();

    let engine_bg = Arc::clone(&engine);
    let sid = session.id.clone();
    let handle = tokio::spawn(async move {
        engine_bg
            .post_message(&sid, "initial long request")
            .await
            .unwrap()
    });

    // Wait until turn 1 has started and emitted partial text
    for _ in 0..80 {
        if started_marker.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(started_marker.exists(), "first turn did not start in time");

    // Queue a steer first, remove it, then send an immediate interrupting steer
    let SteerResult::Queued { id: drop_id } = engine
        .steer_session(&session.id, "discard me", Vec::new(), false)
        .unwrap()
    else {
        panic!("expected Queued");
    };
    assert!(engine.remove_pending_steer(&session.id, &drop_id));

    let SteerResult::Queued { .. } = engine
        .steer_session(&session.id, "pivot to rust only", Vec::new(), true)
        .unwrap()
    else {
        panic!("expected Queued on interrupt steer");
    };

    let replies = tokio::time::timeout(std::time::Duration::from_secs(5), handle)
        .await
        .expect("steered turn should complete promptly after interrupt")
        .unwrap();

    // Must not emit any System failure card ("failed: ... cancelled")
    assert!(
        replies.iter().all(|m| m.author != Author::System),
        "interrupting for steer should not produce system error messages: {replies:?}"
    );
    let saved = engine.get_session(&session.id).unwrap();
    assert_eq!(
        saved.provider_threads.get(&Gemini).map(String::as_str),
        Some("agy-steer-thread")
    );
    assert!(saved
        .messages
        .iter()
        .any(|m| m.author == Author::User && m.content == "pivot to rust only"));
    let final_reply = saved.messages.last().unwrap();
    assert!(
        final_reply.content.contains("pivot to rust only")
            && final_reply.content.contains("agy-steer-thread"),
        "steered reply should receive new guidance and resume saved thread: {:?}",
        final_reply.content
    );

    let mut saw_queue_non_empty = false;
    let mut saw_queue_cleared = false;
    while let Ok(event) = events.try_recv() {
        if let WorkflowEvent::SteerQueueUpdated { pending, .. } = event {
            if pending.is_empty() {
                saw_queue_cleared = true;
            } else {
                saw_queue_non_empty = true;
            }
        }
    }
    assert!(saw_queue_non_empty && saw_queue_cleared);
}

#[cfg(unix)]
#[tokio::test]
async fn promote_single_steer_executes_only_selected_item_and_preserves_remaining_queue() {
    use agentdance_core::models::{Author, SteerResult};
    use std::{fs, os::unix::fs::PermissionsExt, sync::Arc};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    let started_marker = temp.path().join("started");
    let count_file = temp.path().join("count");
    fs::write(
        &agy,
        format!(
            r#"#!/bin/sh
n=0; [ -f '{count}' ] && n=$(cat '{count}')
n=$((n + 1)); echo "$n" > '{count}'
printf '%s\n' '{{"event":"init","conversation_id":"agy-queue-thread"}}'
if [ "$n" -eq 1 ]; then
  touch '{started}'
  sleep 8
  printf '%s\n' '{{"event":"result","result":{{"status":"SUCCESS","response":"initial"}}}}'
else
  printf '{{"event":"step_update","step_update":{{"step_index":1,"text_delta":"Handled turn %s"}}}}\n' "$n"
  printf '%s\n' '{{"event":"result","result":{{"status":"SUCCESS"}}}}'
fi
"#,
            count = count_file.display(),
            started = started_marker.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = Arc::new(AgentEngine::new(Store::new(temp.path().into()), config));
    let session = engine
        .create_session("promote-single-test", temp.path().into())
        .unwrap();

    let engine_bg = Arc::clone(&engine);
    let sid = session.id.clone();
    let handle = tokio::spawn(async move {
        engine_bg
            .post_message(&sid, "initial task")
            .await
            .unwrap()
    });

    for _ in 0..80 {
        if started_marker.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(started_marker.exists(), "initial task did not start");

    let SteerResult::Queued { .. } = engine
        .steer_session(&session.id, "task 1", Vec::new(), false)
        .unwrap()
    else {
        panic!("expected Queued for task 1");
    };
    let SteerResult::Queued { .. } = engine
        .steer_session(&session.id, "task 2", Vec::new(), false)
        .unwrap()
    else {
        panic!("expected Queued for task 2");
    };
    let SteerResult::Queued { id: task3_id } = engine
        .steer_session(&session.id, "task 3", Vec::new(), false)
        .unwrap()
    else {
        panic!("expected Queued for task 3");
    };

    assert!(engine.promote_pending_steers(&session.id, Some(&task3_id)));

    tokio::time::timeout(std::time::Duration::from_secs(5), handle)
        .await
        .expect("all queued tasks should finish promptly")
        .unwrap();

    let saved = engine.get_session(&session.id).unwrap();
    let user_messages: Vec<&str> = saved
        .messages
        .iter()
        .filter(|m| m.author == Author::User)
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(
        user_messages,
        vec!["initial task", "task 3", "task 1", "task 2"],
        "promoting task 3 must execute only task 3 immediately, then task 1 and task 2 individually"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn codex_service_tier_flags_and_manual_override() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let codex = temp.path().join("codex");
    fs::write(&codex, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();

    for tier in ["fast", "ultrafast"] {
        let mut config = fixture_config();
        let provider = config.providers.get_mut(&Codex).unwrap();
        provider.binary = codex.display().to_string();
        provider.args = vec![
            "exec".into(),
            "--output-format".into(),
            "text".into(),
            "{prompt}".into(),
        ];
        provider.service_tier = Some(tier.into());
        let engine = AgentEngine::new(Store::new(temp.path().into()), config);
        let reply = engine
            .dispatch_single(Codex, "hello".into(), temp.path().into(), None)
            .await
            .unwrap();
        assert!(
            reply.content.contains(&format!("service_tier=\"{tier}\"")),
            "expected service_tier={tier:?} in codex args: {}",
            reply.content
        );
    }

    // Manual override in args takes precedence without duplication.
    let mut config = fixture_config();
    let provider = config.providers.get_mut(&Codex).unwrap();
    provider.binary = codex.display().to_string();
    provider.args = vec![
        "exec".into(),
        "-c".into(),
        "service_tier=\"flex\"".into(),
        "--output-format".into(),
        "text".into(),
        "{prompt}".into(),
    ];
    provider.service_tier = Some("ultrafast".into());
    let engine = AgentEngine::new(Store::new(temp.path().into()), config);
    let reply = engine
        .dispatch_single(Codex, "hello".into(), temp.path().into(), None)
        .await
        .unwrap();
    assert_eq!(reply.content.matches("service_tier=").count(), 1);
    assert!(reply.content.contains("service_tier=\"flex\""));
}

#[tokio::test]
async fn board_workflow_runs_inside_session_conversation_with_stages_and_artifacts() {
    use agentdance_core::models::Author;

    let temp = tempfile::tempdir().unwrap();
    let engine = AgentEngine::new(Store::new(temp.path().into()), fixture_config());
    let session = engine
        .create_session("Session 1", temp.path().into())
        .unwrap();
    let attachment = engine
        .save_attachment(&session.id, "spec.md", b"details", "text/markdown")
        .unwrap();
    let mut events = engine.subscribe();

    let run = engine
        .run_board_workflow(
            &session.id,
            "bug-hunt",
            "Fix race condition",
            vec![attachment.clone()],
        )
        .await
        .unwrap();
    assert_eq!(run.steps.len(), 3);

    let saved = engine.get_session(&session.id).unwrap();
    assert_eq!(saved.title, "Fix race condition");
    assert_eq!(saved.messages.len(), 4);
    assert_eq!(saved.messages[0].author, Author::User);
    assert_eq!(saved.messages[0].content, "Fix race condition");
    assert_eq!(saved.messages[0].role.as_deref(), Some("Bug Hunt & Fix"));
    assert_eq!(saved.messages[0].attachments.len(), 1);
    assert_eq!(saved.messages[1].author, Author::Agent(Claude));
    assert_eq!(
        saved.messages[1].role.as_deref(),
        Some("Root-Cause Analyst")
    );
    assert_eq!(saved.messages[2].author, Author::Agent(Codex));
    assert_eq!(saved.messages[2].role.as_deref(), Some("Fix Author"));
    assert_eq!(saved.messages[3].author, Author::Agent(Gemini));
    assert_eq!(
        saved.messages[3].role.as_deref(),
        Some("Verification Checklist")
    );
    assert_eq!(saved.artifacts.len(), 3);

    let mut saw_started = false;
    let mut saw_completed = false;
    while let Ok(event) = events.try_recv() {
        match event {
            WorkflowEvent::PipelineStarted { preset_id, .. } if preset_id == "bug-hunt" => {
                saw_started = true;
            }
            WorkflowEvent::PipelineCompleted { .. } => saw_completed = true,
            _ => {}
        }
    }
    assert!(saw_started && saw_completed);
}


#[cfg(unix)]
#[tokio::test]
async fn agy_mid_turn_and_trailing_error_message_with_success_result_does_not_fail_reply() {
    use agentdance_core::models::Author;
    use std::{fs, os::unix::fs::PermissionsExt};

    let cases = [
        // Mid-turn transient error_message at step 1, then AGY recovers and finishes cleanly.
        (
            r#"{"event":"init","conversation_id":"agy-err-recover-1"}
{"event":"step_update","step_update":{"step_index":1,"step_type":"error_message","state":"DONE"}}
{"event":"step_update","step_update":{"step_index":2,"step_type":"agent_response","text_delta":"Recovered final answer"}}
{"event":"result","result":{"status":"SUCCESS","response":"Recovered final answer"}}"#,
            "Recovered final answer",
            false,
        ),
        // Trailing benign error_message after complete response, with SUCCESS result.
        (
            r#"{"event":"init","conversation_id":"agy-err-recover-2"}
{"event":"step_update","step_update":{"step_index":51,"step_type":"agent_response","text_delta":"Complete deliverable"}}
{"event":"step_update","step_update":{"step_index":52,"step_type":"error_message","state":"DONE"}}
{"event":"result","result":{"status":"SUCCESS","response":"Complete deliverable"}}"#,
            "Complete deliverable",
            false,
        ),
        // Fatal error_message with ERROR result still fails cleanly.
        (
            r#"{"event":"init","conversation_id":"agy-err-fatal"}
{"event":"step_update","step_update":{"step_index":1,"step_type":"error_message","state":"DONE"}}
{"event":"result","result":{"status":"ERROR","finished_reason":"error"}}"#,
            "reported an error",
            true,
        ),
    ];

    for (payload, expected, should_fail) in cases {
        let temp = tempfile::tempdir().unwrap();
        let agy = temp.path().join("agy");
        fs::write(
            &agy,
            format!("#!/bin/sh\ncat <<'EOF'\n{payload}\nEOF\n"),
        )
        .unwrap();
        fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

        let mut config = fixture_config();
        config.lead_provider = Some(Gemini);
        let gemini = config.providers.get_mut(&Gemini).unwrap();
        gemini.binary = agy.display().to_string();
        gemini.args = vec!["-p".into(), "{prompt}".into()];
        config.providers.get_mut(&Codex).unwrap().enabled = false;
        config.providers.get_mut(&Claude).unwrap().enabled = false;

        let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
        let session = engine.create_session("agy-err", temp.path().into()).unwrap();
        let replies = engine.post_message(&session.id, "check").await.unwrap();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].author == Author::System, should_fail, "{}", replies[0].content);
        assert!(replies[0].content.contains(expected), "{}", replies[0].content);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn agy_active_non_tool_step_extends_inactivity_timeout() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    fs::write(
        &agy,
        r#"#!/bin/sh
printf '%s\n' '{"event":"init","conversation_id":"agy-think-1"}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"planner_thought","state":"ACTIVE","thinking_delta":"Deep planning..."}}'
sleep 2
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"planner_thought","state":"DONE"}}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":2,"step_type":"agent_response","text_delta":"Plan complete"}}'
printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Plan complete"}}'
"#,
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    gemini.timeout_secs = 1; // 1s idle timeout, 3s while ACTIVE step is running
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine.create_session("active-step", temp.path().into()).unwrap();
    let replies = engine.post_message(&session.id, "plan").await.unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].content, "Plan complete");
}

#[cfg(unix)]
#[tokio::test]
async fn startup_eligibility_eof_retries_past_normal_limit() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    let count_file = temp.path().join("count");
    // Fail 3 times (> MAX_TRANSIENT_RETRIES=2) with startup Eligibility EOF, succeed on 4th.
    fs::write(
        &agy,
        format!(
            "#!/bin/sh\n\
             n=0; [ -f '{}' ] && n=$(cat '{}')\n\
             n=$((n + 1)); echo \"$n\" > '{}'\n\
             if [ \"$n\" -le 3 ]; then\n\
               echo 'error: Eligibility check failed: Get \"https://www.googleapis.com/oauth2/v2/userinfo\": EOF' >&2\n\
               exit 1\n\
             fi\n\
             printf '{{\"event\":\"init\",\"conversation_id\":\"agy-ok-4\"}}\\n'\n\
             printf '{{\"event\":\"step_update\",\"step_update\":{{\"step_index\":1,\"step_type\":\"agent_response\",\"text_delta\":\"Connected after startup blips\"}}}}\\n'\n\
             printf '{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"Connected after startup blips\"}}}}\\n'\n",
            count_file.display(),
            count_file.display(),
            count_file.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine.create_session("startup-eof", temp.path().into()).unwrap();
    let replies = engine.post_message(&session.id, "hello").await.unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].content, "Connected after startup blips");
}

#[test]
fn delegation_parser_repairs_control_chars_invalid_escapes_unescaped_quotes_and_missing_fence() {
    use agentdance_core::board::parse_delegations;

    // 1. Literal unescaped newlines inside JSON string
    let raw_newlines = "```delegate\n{\"agent\":\"codex\",\"role\":\"Analyst\",\"task\":\"Line 1\n\nLine 2\"}\n```";
    let parsed = parse_delegations(raw_newlines);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].agent, Codex);
    assert!(parsed[0].task.contains("Line 1\n\nLine 2"));

    // 2. Invalid JSON backslash escapes (regex / shell escapes)
    let bad_escape = "```delegate\n{\"agent\":\"codex\",\"role\":\"Implementer\",\"task\":\"Match \\d+ and a\\|b with \\$HOME\"}\n```";
    let parsed = parse_delegations(bad_escape);
    assert_eq!(parsed.len(), 1);
    assert!(parsed[0].task.contains("\\d+"));

    // 3. Unescaped interior double quotes inside task text
    let unescaped_quotes = "```delegate\n{\"agent\":\"codex\",\"role\":\"Implementer\",\"task\":\"Set mode to \"fast\" and check \"ok\", then report\"}\n```";
    let parsed = parse_delegations(unescaped_quotes);
    assert_eq!(parsed.len(), 1);
    assert!(parsed[0].task.contains("\"fast\""));
    assert!(parsed[0].task.contains("\"ok\""));

    // 4. Missing closing fence with raw newline inside string
    let missing_fence = "```delegate\n{\"agent\":\"codex\",\"role\":\"Implementer\",\"task\":\"Finish WP-3\nwith tests\"}";
    let parsed = parse_delegations(missing_fence);
    assert_eq!(parsed.len(), 1);
    assert!(parsed[0].task.contains("Finish WP-3"));
}


#[cfg(unix)]
#[tokio::test]
async fn resumed_thread_inactivity_timeout_evicts_wedged_thread_for_next_turn() {
    use agentdance_core::models::Author;
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    // Turn 1 returns a conversation_id. Any resumed call with --conversation hangs (> 1s).
    // Fresh calls without --conversation succeed immediately.
    fs::write(
        &agy,
        r#"#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = "--conversation" ]; then
    sleep 5
    exit 0
  fi
done
printf '%s\n' '{"event":"init","conversation_id":"agy-wedged-1"}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"agent_response","text_delta":"Fresh turn succeeded"}}'
printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Fresh turn succeeded"}}'
"#,
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    gemini.timeout_secs = 1;
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let store = Store::new(temp.path().join("state"));
    let engine = AgentEngine::new(store.clone(), config);
    let session = engine.create_session("wedged-thread", temp.path().into()).unwrap();

    // Turn 1 succeeds and stores agy-wedged-1.
    let turn1 = engine.post_message(&session.id, "first").await.unwrap();
    assert_eq!(turn1[0].content, "Fresh turn succeeded");
    assert_eq!(
        store.load_session(&session.id).unwrap().provider_threads.get(&Gemini).map(String::as_str),
        Some("agy-wedged-1")
    );

    // Turn 2 resumes agy-wedged-1, times out with no partial output, and must evict agy-wedged-1.
    let turn2 = engine.post_message(&session.id, "second").await.unwrap();
    assert_eq!(turn2[0].author, Author::System);
    assert!(turn2[0].content.contains("timed out after"));
    assert!(
        !store.load_session(&session.id).unwrap().provider_threads.contains_key(&Gemini),
        "wedged thread should be evicted after empty inactivity timeout"
    );

    // Turn 3 starts fresh (without --conversation) and succeeds immediately!
    let turn3 = engine.post_message(&session.id, "third").await.unwrap();
    assert_eq!(turn3[0].author, Author::Agent(Gemini));
    assert_eq!(turn3[0].content, "Fresh turn succeeded");
}


#[cfg(unix)]
#[tokio::test]
async fn structured_questions_captured_from_native_tools_and_choices_block() {
    use agentdance_core::board::extract_choice_questions;
    use std::{fs, os::unix::fs::PermissionsExt};

    // 1. Unified ```choices protocol extraction + stripping + artifact exclusion
    let text = "请选择本次分工：\n```choices\n{\"question\":\"本次实现分工方式\",\"multi_select\":false,\"options\":[{\"label\":\"并行实现\",\"detail\":\"后端/Web/App并行并交叉验收\",\"recommended\":true},{\"label\":\"Codex 单独实现\"}]}\n```";
    let (clean, qs) = extract_choice_questions(text);
    assert_eq!(clean, "请选择本次分工：");
    assert_eq!(qs.len(), 1);
    assert_eq!(qs[0].options.len(), 2);
    assert!(qs[0].options[0].recommended);
    assert_eq!(qs[0].options[0].label, "并行实现");

    // 2. AGY native ask_question with JSON-encoded questions string
    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    fs::write(
        &agy,
        r#"#!/bin/sh
printf '%s\n' '{"event":"init","conversation_id":"agy-q-1"}'
printf '%s\n' '{"event":"step_update","step_update":{"step_index":1,"step_type":"tool","state":"DONE","tool_name":"ask_question","tool_info":{"parameters":{"questions":"[{\"is_multi_select\":false,\"options\":[\"(Recommended) 测试环境 test：https://ac-test.example.com\",\"本机后端 local\"],\"question\":\"请问连接哪个环境？\"}]"}}}}'
printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":""}}'
"#,
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    // 3. Claude native AskUserQuestion with input_json_delta
    let claude = temp.path().join("claude");
    fs::write(
        &claude,
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","session_id":"claude-q-1"}'
printf '%s\n' '{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1"}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tu_1","name":"AskUserQuestion","input":{}}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"questions\":[{\"question\":\"Pick scopes\",\"multiSelect\":true,\"options\":[{\"label\":\"Backend\",\"description\":\"Java API\"},{\"label\":\"Web\",\"description\":\"React UI\"}]}]}"}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_stop","index":0}}'
printf '%s\n' '{"type":"result","result":"Pick scopes"}'
"#,
    )
    .unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini_cfg = config.providers.get_mut(&Gemini).unwrap();
    gemini_cfg.binary = agy.display().to_string();
    gemini_cfg.args = vec!["-p".into(), "{prompt}".into()];
    let claude_cfg = config.providers.get_mut(&Claude).unwrap();
    claude_cfg.enabled = true;
    claude_cfg.binary = claude.display().to_string();
    claude_cfg.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine.create_session("questions", temp.path().into()).unwrap();

    let r1 = engine.post_message(&session.id, "@gemini deploy").await.unwrap();
    assert_eq!(r1[0].questions.len(), 1);
    assert_eq!(r1[0].questions[0].question, "请问连接哪个环境？");
    assert_eq!(r1[0].questions[0].options.len(), 2);
    assert!(r1[0].questions[0].options[0].recommended);
    assert_eq!(r1[0].questions[0].options[0].label, "测试环境 test");

    let r2 = engine.post_message(&session.id, "@claude scope").await.unwrap();
    assert_eq!(r2[0].questions.len(), 1);
    assert!(r2[0].questions[0].multi_select);
    assert_eq!(r2[0].questions[0].options.len(), 2);
    assert_eq!(r2[0].questions[0].options[0].label, "Backend");
    assert_eq!(r2[0].questions[0].options[0].detail.as_deref(), Some("Java API"));
}


#[cfg(unix)]
#[tokio::test]
async fn permission_modes_map_to_codex_agy_and_claude_cli_flags() {
    use agentdance_core::config::PermissionMode;
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let codex_bin = temp.path().join("codex");
    let agy_bin = temp.path().join("agy");
    let claude_bin = temp.path().join("claude");

    let codex_args_file = temp.path().join("codex.args");
    let agy_args_file = temp.path().join("agy.args");
    let claude_args_file = temp.path().join("claude.args");

    fs::write(
        &codex_bin,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"exec\" ] && [ \"$3\" = \"--help\" ]; then exit 0; fi\n\
             printf '%s ' \"$@\" > '{}'\n\
             printf '{{\"type\":\"thread.started\",\"thread_id\":\"codex-perm-1\"}}\\n'\n\
             printf '{{\"type\":\"item.completed\",\"item\":{{\"id\":\"m1\",\"type\":\"agent_message\",\"text\":\"ok\"}}}}\\n'\n",
            codex_args_file.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&codex_bin, fs::Permissions::from_mode(0o755)).unwrap();

    fs::write(
        &agy_bin,
        format!(
            "#!/bin/sh\n\
             printf '%s ' \"$@\" > '{}'\n\
             printf '{{\"event\":\"init\",\"conversation_id\":\"agy-perm-1\"}}\\n'\n\
             printf '{{\"event\":\"result\",\"result\":{{\"status\":\"SUCCESS\",\"response\":\"ok\"}}}}\\n'\n",
            agy_args_file.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&agy_bin, fs::Permissions::from_mode(0o755)).unwrap();

    fs::write(
        &claude_bin,
        format!(
            "#!/bin/sh\n\
             printf '%s ' \"$@\" > '{}'\n\
             printf '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"claude-perm-1\"}}\\n'\n\
             printf '{{\"type\":\"result\",\"result\":\"ok\"}}\\n'\n",
            claude_args_file.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&claude_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let modes: [(Option<PermissionMode>, &str, &str, &str, &str); 4] = [
        (
            None,
            "--dangerously-bypass-approvals-and-sandbox",
            "--dangerously-bypass-approvals-and-sandbox",
            "--dangerously-skip-permissions",
            "--dangerously-skip-permissions",
        ),
        (
            Some(PermissionMode::Sandbox),
            "--full-auto",
            "approval_policy=\"never\" -c sandbox_mode=\"workspace-write\"",
            "--sandbox --mode accept-edits",
            "--permission-mode acceptEdits",
        ),
        (
            Some(PermissionMode::AutoReview),
            "--approve-for-me",
            "approval_policy=\"on-request\" -c approvals_reviewer=\"auto_review\"",
            "--mode auto",
            "--permission-mode auto",
        ),
        (
            Some(PermissionMode::FullAccess),
            "--dangerously-bypass-approvals-and-sandbox",
            "--dangerously-bypass-approvals-and-sandbox",
            "--dangerously-skip-permissions",
            "--dangerously-skip-permissions",
        ),
    ];

    for (mode, expected_codex, expected_codex_resume, expected_agy, expected_claude) in modes {
        let mut config = fixture_config();
        config.permission_mode = mode;
        let c = config.providers.get_mut(&Codex).unwrap();
        c.enabled = true;
        c.binary = codex_bin.display().to_string();
        c.args = vec!["exec".into(), "--skip-git-repo-check".into(), "{prompt}".into()];
        let g = config.providers.get_mut(&Gemini).unwrap();
        g.enabled = true;
        g.binary = agy_bin.display().to_string();
        g.args = vec!["-p".into(), "{prompt}".into()];
        let cl = config.providers.get_mut(&Claude).unwrap();
        cl.enabled = true;
        cl.binary = claude_bin.display().to_string();
        cl.args = vec!["-p".into(), "{prompt}".into()];

        let engine = AgentEngine::new(
            Store::new(temp.path().join(format!("state-{mode:?}"))),
            config,
        );
        let session = engine.create_session("perm", temp.path().into()).unwrap();

        let _ = engine.post_message(&session.id, "@codex ping").await.unwrap();
        let codex_recorded = fs::read_to_string(&codex_args_file).unwrap();
        assert!(
            codex_recorded.contains(expected_codex),
            "{mode:?} codex exec args: {codex_recorded}"
        );
        // Second turn exercises `codex exec resume` flag mapping.
        let _ = engine.post_message(&session.id, "@codex follow-up").await.unwrap();
        let codex_resume_recorded = fs::read_to_string(&codex_args_file).unwrap();
        assert!(
            codex_resume_recorded.contains("resume")
                && codex_resume_recorded.contains(expected_codex_resume),
            "{mode:?} codex resume args: {codex_resume_recorded}"
        );
        let _ = engine.post_message(&session.id, "@gemini ping").await.unwrap();
        let agy_recorded = fs::read_to_string(&agy_args_file).unwrap();
        assert!(
            agy_recorded.contains(expected_agy),
            "{mode:?} agy args: {agy_recorded}"
        );
        let _ = engine.post_message(&session.id, "@claude ping").await.unwrap();
        let claude_recorded = fs::read_to_string(&claude_args_file).unwrap();
        assert!(
            claude_recorded.contains(expected_claude),
            "{mode:?} claude args: {claude_recorded}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn poisoned_media_error_on_resumed_agy_thread_recovers_on_fresh_conversation() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    fs::write(
        &agy,
        r#"#!/bin/sh
case "$*" in
  *"--conversation poisoned-agy"*)
    printf '%s\n' '{"event":"init","conversation_id":"poisoned-agy"}'
    printf '%s\n' '{"event":"step_update","step_update":{"step_index":699,"step_type":"error_message","state":"DONE","conversation_id":"poisoned-agy"}}'
    printf '%s\n' 'AGY_ERROR: {"short_error":"INVALID_ARGUMENT (code 400): Unable to process input: the file or media data is empty, corrupted, or malformed.","status":"INVALID_ARGUMENT","error_code":400,"code_kind":"http","retryable":false}'
    printf '%s\n' '{"event":"result","result":{"status":"ERROR","finished_reason":"error: INVALID_ARGUMENT (code 400): Unable to process input: the file or media data is empty, corrupted, or malformed."}}'
    exit 3
    ;;
  *"重试"*)
    case "$*" in *"Seeded board context"*) ;; *) exit 4;; esac
    case "$*" in *"System recovery note"*) ;; *) exit 5;; esac
    printf '%s\n' '{"event":"init","conversation_id":"clean-agy-2"}'
    printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Recovered after switching off poisoned thread"}}'
    ;;
  *"Seed turn"*)
    printf '%s\n' '{"event":"init","conversation_id":"poisoned-agy"}'
    printf '%s\n' '{"event":"result","result":{"status":"SUCCESS","response":"Seeded board context"}}'
    ;;
  *) exit 6;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine
        .create_session("poisoned-resume", temp.path().into())
        .unwrap();

    engine.post_message(&session.id, "Seed turn").await.unwrap();
    assert_eq!(
        engine.get_session(&session.id).unwrap().provider_threads[&Gemini],
        "poisoned-agy"
    );

    let replies = engine.post_message(&session.id, "重试").await.unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(
        replies[0].content,
        "Recovered after switching off poisoned thread"
    );
    assert_eq!(
        engine.get_session(&session.id).unwrap().provider_threads[&Gemini],
        "clean-agy-2"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn poisoned_media_error_mid_turn_after_tool_call_recovers_on_fresh_conversation() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    let calls_file = temp.path().join("calls.count");
    fs::write(
        &agy,
        format!(
            r#"#!/bin/sh
COUNT_FILE="{}"
N=0
if [ -f "$COUNT_FILE" ]; then N=$(cat "$COUNT_FILE"); fi
N=$((N + 1))
echo "$N" > "$COUNT_FILE"
if [ "$N" -eq 1 ]; then
  printf '%s\n' '{{"event":"init","conversation_id":"midturn-poisoned"}}'
  printf '%s\n' '{{"event":"step_update","step_update":{{"step_index":1,"step_type":"tool","tool_name":"read_file","state":"ACTIVE","tool_info":{{"parameters":{{"Path":"/tmp/stream_test2.mp4"}}}}}}}}'
  printf '%s\n' 'AGY_ERROR: {{"short_error":"INVALID_ARGUMENT (code 400): Unable to process input: the file or media data is empty, corrupted, or malformed.","status":"INVALID_ARGUMENT","error_code":400}}'
  printf '%s\n' '{{"event":"result","result":{{"status":"ERROR","finished_reason":"error: INVALID_ARGUMENT (code 400): Unable to process input: the file or media data is empty, corrupted, or malformed."}}}}'
  exit 3
else
  case "$*" in *"System recovery note"*) ;; *) exit 7;; esac
  printf '%s\n' '{{"event":"init","conversation_id":"midturn-clean"}}'
  printf '%s\n' '{{"event":"result","result":{{"status":"SUCCESS","response":"Fixed bounce bug cleanly"}}}}'
fi
"#,
            calls_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine
        .create_session("poisoned-midturn", temp.path().into())
        .unwrap();

    let replies = engine
        .post_message(&session.id, "修复对话流回弹问题")
        .await
        .unwrap();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].content, "Fixed bounce bug cleanly");
    assert!(
        replies[0]
            .thinking
            .as_deref()
            .unwrap_or_default()
            .contains("stream_test2.mp4"),
        "expected prior tool trace to be preserved"
    );
    assert_eq!(
        engine.get_session(&session.id).unwrap().provider_threads[&Gemini],
        "midturn-clean"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn persistent_poisoned_media_error_evicts_thread_without_looping() {
    use agentdance_core::models::Author;
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    let calls_file = temp.path().join("calls.count");
    fs::write(
        &agy,
        format!(
            r#"#!/bin/sh
COUNT_FILE="{}"
N=0
if [ -f "$COUNT_FILE" ]; then N=$(cat "$COUNT_FILE"); fi
N=$((N + 1))
echo "$N" > "$COUNT_FILE"
if [ "$N" -eq 1 ]; then
  printf '%s\n' '{{"event":"init","conversation_id":"poison-seed"}}'
  printf '%s\n' '{{"event":"result","result":{{"status":"SUCCESS","response":"Initial turn ok"}}}}'
else
  printf '%s\n' '{{"event":"init","conversation_id":"still-poisoned"}}'
  printf '%s\n' 'AGY_ERROR: {{"short_error":"INVALID_ARGUMENT (code 400): Unable to process input: the file or media data is empty, corrupted, or malformed.","status":"INVALID_ARGUMENT","error_code":400}}'
  exit 3
fi
"#,
            calls_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let gemini = config.providers.get_mut(&Gemini).unwrap();
    gemini.binary = agy.display().to_string();
    gemini.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let store = Store::new(temp.path().join("state"));
    let engine = AgentEngine::new(store.clone(), config);
    let session = engine
        .create_session("poisoned-evict", temp.path().into())
        .unwrap();

    engine.post_message(&session.id, "turn 1").await.unwrap();
    assert_eq!(
        store.load_session(&session.id).unwrap().provider_threads.get(&Gemini).map(String::as_str),
        Some("poison-seed")
    );

    let replies = engine.post_message(&session.id, "turn 2").await.unwrap();
    assert_eq!(replies[0].author, Author::System);
    assert!(replies[0].content.contains("INVALID_ARGUMENT"));
    // Turn 1 = call 1; Turn 2 = call 2 (resumed) + call 3 (one fresh retry) = 3 total.
    assert_eq!(fs::read_to_string(&calls_file).unwrap().trim(), "3");
    assert!(
        !store
            .load_session(&session.id)
            .unwrap()
            .provider_threads
            .contains_key(&Gemini),
        "poisoned thread must be evicted when fresh retry also fails"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn check_usage_queries_enabled_clis_and_skips_disabled() {
    use agentdance_core::models::ProviderUsageStatus;
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let agy = temp.path().join("agy");
    let codex = temp.path().join("codex");
    let claude = temp.path().join("claude");

    fs::write(
        &agy,
        r#"#!/bin/sh
if [ "$1" = "usage" ] && [ "$2" = "--json" ]; then
  printf '%s\n' '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.69,"reset_time":"2026-12-08T06:14:43Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":0.94,"reset_time":"2026-12-03T06:05:39Z"}]}]}}}'
  exit 0
fi
exit 2
"#,
    )
    .unwrap();
    fs::write(
        &codex,
        r#"#!/bin/sh
if [ "$1" = "app-server" ]; then
  while IFS= read -r line; do
    case "$line" in
      *'"method":"initialize"'*)
        printf '%s\n' '{"id":1,"result":{"userAgent":"test"}}'
        ;;
      *'"method":"account/rateLimits/read"'*)
        printf '%s\n' '{"method":"remoteControl/status/changed","params":{"status":"disabled"}}'
        printf '%s\n' '{"id":2,"result":{"rateLimits":{"limitId":"codex","primary":{"usedPercent":14,"windowDurationMins":10080,"resetsAt":1796795280},"credits":{"hasCredits":true,"unlimited":false,"balance":"56526.96"},"planType":"prolite"}}}'
        exit 0
        ;;
    esac
  done
fi
exit 2
"#,
    )
    .unwrap();
    fs::write(
        &claude,
        r#"#!/bin/sh
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  printf '%s\n' '{"loggedIn":false,"authMethod":"none"}'
  exit 0
fi
exit 2
"#,
    )
    .unwrap();

    for bin in [&agy, &codex, &claude] {
        fs::set_permissions(bin, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut config = fixture_config();
    let g = config.providers.get_mut(&Gemini).unwrap();
    g.enabled = true;
    g.binary = agy.display().to_string();
    let c = config.providers.get_mut(&Codex).unwrap();
    c.enabled = true;
    c.binary = codex.display().to_string();
    let cl = config.providers.get_mut(&Claude).unwrap();
    cl.enabled = false;
    cl.binary = claude.display().to_string();

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config.clone());
    let usages = engine.registry().check_usage().await;
    assert_eq!(usages.len(), 2, "disabled Claude must be omitted");

    let codex_usage = usages.iter().find(|u| u.provider == Codex).unwrap();
    assert_eq!(codex_usage.status, ProviderUsageStatus::Ok);
    assert_eq!(codex_usage.plan.as_deref(), Some("prolite"));
    assert_eq!(codex_usage.groups[0].buckets[0].label, "7d");
    assert!((codex_usage.groups[0].buckets[0].remaining_percent - 86.0).abs() < 0.01);
    assert!((codex_usage.credits.as_ref().unwrap().balance.unwrap() - 56526.96).abs() < 0.01);

    let agy_usage = usages.iter().find(|u| u.provider == Gemini).unwrap();
    assert_eq!(agy_usage.status, ProviderUsageStatus::Ok);
    assert_eq!(agy_usage.groups[0].buckets[0].label, "5h");
    assert!((agy_usage.groups[0].buckets[0].remaining_percent - 94.0).abs() < 0.01);
    assert_eq!(agy_usage.groups[0].buckets[1].label, "7d");
    assert!((agy_usage.groups[0].buckets[1].remaining_percent - 69.0).abs() < 0.01);

    // Enable Claude (logged out) and verify clean NotLoggedIn status.
    config.providers.get_mut(&Claude).unwrap().enabled = true;
    let engine2 = AgentEngine::new(Store::new(temp.path().join("state2")), config);
    let usages2 = engine2.registry().check_usage().await;
    assert_eq!(usages2.len(), 3);
    let claude_usage = usages2.iter().find(|u| u.provider == Claude).unwrap();
    assert_eq!(claude_usage.status, ProviderUsageStatus::NotLoggedIn);
}

#[test]
fn list_workspace_files_respects_gitignore_and_non_git_ignores() {
    use agentdance_core::git::list_workspace_files;
    use std::{fs, process::Command};

    // 1. Git repository respects .gitignore and omits deleted files
    let git_dir = tempfile::tempdir().unwrap();
    let root = git_dir.path();
    assert!(Command::new("git").args(["init"]).current_dir(root).status().unwrap().success());
    fs::write(root.join(".gitignore"), "ignored.log\nbuild/\n").unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("build")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("src/deleted.rs"), "gone\n").unwrap();
    fs::write(root.join("ignored.log"), "secret\n").unwrap();
    fs::write(root.join("build/out.js"), "compiled\n").unwrap();
    assert!(Command::new("git")
        .args(["add", ".gitignore", "src/main.rs", "src/deleted.rs"])
        .current_dir(root)
        .status()
        .unwrap()
        .success());
    fs::remove_file(root.join("src/deleted.rs")).unwrap();
    fs::write(root.join("src/untracked.ts"), "export const x = 1;\n").unwrap();

    let git_files = list_workspace_files(root).unwrap();
    assert!(git_files.contains(&"src/main.rs".to_owned()));
    assert!(git_files.contains(&"src/untracked.ts".to_owned()));
    assert!(!git_files.contains(&"src/deleted.rs".to_owned()));
    assert!(!git_files.contains(&"ignored.log".to_owned()));
    assert!(!git_files.contains(&"build/out.js".to_owned()));

    // 2. Plain non-git directory skips node_modules and target
    let plain_dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(plain_dir.path().join("src")).unwrap();
    fs::create_dir_all(plain_dir.path().join("node_modules/pkg")).unwrap();
    fs::create_dir_all(plain_dir.path().join("target/debug")).unwrap();
    fs::write(plain_dir.path().join("src/app.tsx"), "export {}\n").unwrap();
    fs::write(plain_dir.path().join("node_modules/pkg/index.js"), "").unwrap();
    fs::write(plain_dir.path().join("target/debug/bin"), "").unwrap();

    let plain_files = list_workspace_files(plain_dir.path()).unwrap();
    assert_eq!(plain_files, vec!["src/app.tsx".to_owned()]);
}

#[test]
fn parse_mentions_ignores_file_paths_starting_with_provider_names() {
    use agentdance_core::board::parse_mentions;

    assert!(parse_mentions("Please inspect @codex/config.toml and @claude.md and @all-tests.rs").is_empty());
    assert_eq!(
        parse_mentions("Ask @codex. Also check @ui/src/App.tsx and @gemini/helper.rs"),
        vec![Codex]
    );
    assert_eq!(
        parse_mentions("@gemini review @crates/agentdance-core/src/board.rs"),
        vec![Gemini]
    );
}

#[test]
fn discover_skills_merges_gemini_and_codex_roots_and_parses_frontmatter() {
    use agentdance_core::discovery::discover_skills_at;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let workspace = temp.path().join("ws");

    fs::create_dir_all(workspace.join(".agents/skills/local-helper")).unwrap();
    fs::write(
        workspace.join(".agents/skills/local-helper/SKILL.md"),
        "---\nname: local-helper\ndescription: Workspace helper skill\n---\n# Local\n",
    )
    .unwrap();

    fs::create_dir_all(home.join(".agents/skills/shared-skill")).unwrap();
    fs::write(
        home.join(".agents/skills/shared-skill/SKILL.md"),
        "---\nname: shared-skill\ndescription: >\n  Line one\n  Line two\n---\n# Shared\n",
    )
    .unwrap();

    fs::create_dir_all(home.join(".codex/skills/codex-only")).unwrap();
    fs::write(
        home.join(".codex/skills/codex-only/SKILL.md"),
        "---\nname: codex-only\ndescription: \"Codex dedicated\"\n---\n",
    )
    .unwrap();

    fs::create_dir_all(home.join(".gemini/antigravity/builtin/skills/agy-builtin")).unwrap();
    fs::write(
        home.join(".gemini/antigravity/builtin/skills/agy-builtin/SKILL.md"),
        "---\nname: agy-builtin\ndescription: Built-in AGY guide\n---\n",
    )
    .unwrap();

    let skills = discover_skills_at(&home, &workspace);
    assert_eq!(skills.len(), 4);
    assert_eq!(skills[0].name, "local-helper");
    assert_eq!(skills[0].scope, "workspace");
    assert_eq!(skills[0].providers, vec![Gemini, Codex]);

    let shared = skills.iter().find(|s| s.name == "shared-skill").unwrap();
    assert_eq!(shared.description, "Line one Line two");
    assert_eq!(shared.providers, vec![Gemini, Codex]);

    let codex_only = skills.iter().find(|s| s.name == "codex-only").unwrap();
    assert_eq!(codex_only.description, "Codex dedicated");
    assert_eq!(codex_only.providers, vec![Codex]);

    let builtin = skills.iter().find(|s| s.name == "agy-builtin").unwrap();
    assert_eq!(builtin.scope, "builtin");
    assert_eq!(builtin.providers, vec![Gemini]);
}

#[cfg(unix)]
#[tokio::test]
async fn slash_skill_invocations_inject_skill_path_and_add_dir() {
    use agentdance_core::board::parse_skill_invocations;
    use std::{fs, os::unix::fs::PermissionsExt};

    assert_eq!(
        parse_skill_invocations("/skill:kuikly-ui /skill:prompt-refiner 请优化"),
        vec!["kuikly-ui".to_owned(), "prompt-refiner".to_owned()]
    );

    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let skill_dir = workspace.join(".codex/skills/my-custom-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: my-custom-skill\ndescription: Custom workflow\n---\n",
    )
    .unwrap();

    let args_file = temp.path().join("agy.args");
    let agy = temp.path().join("agy");
    fs::write(
        &agy,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$@" > "{}"
printf '%s\n' '{{"event":"init","conversation_id":"skill-conv"}}'
printf '%s\n' '{{"event":"result","result":{{"status":"SUCCESS","response":"Used skill"}}}}'
"#,
            args_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&agy, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Gemini);
    let g = config.providers.get_mut(&Gemini).unwrap();
    g.enabled = true;
    g.binary = agy.display().to_string();
    g.args = vec!["-p".into(), "{prompt}".into()];
    config.providers.get_mut(&Codex).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine.create_session("skill-test", workspace).unwrap();
    let replies = engine
        .post_message(&session.id, "/skill:my-custom-skill implement feature")
        .await
        .unwrap();
    assert_eq!(replies[0].content, "Used skill");
    let recorded = fs::read_to_string(&args_file).unwrap();
    assert!(
        recorded.contains("my-custom-skill ($my-custom-skill):") && recorded.contains("SKILL.md"),
        "expected prompt to include resolved SKILL.md instruction, got:\n{recorded}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn codex_image_outputs_persist_and_render_as_markdown_images() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let codex_bin = temp.path().join("codex");
    let local_shot = temp.path().join("shot.png");
    // Valid 1x1 transparent PNG
    let tiny_png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    fs::write(&local_shot, b"fake-png").unwrap();

    fs::write(
        &codex_bin,
        format!(
            r#"#!/bin/sh
printf '%s\n' '{{"type":"thread.started","thread_id":"codex-img-1"}}'
printf '%s\n' '{{"type":"item.completed","item":{{"id":"msg1","type":"agent_message","content":[{{"type":"output_text","text":"Here are the visuals:"}},{{"type":"local_image","path":"{}","alt":"UI Shot"}}]}} }}'
printf '%s\n' '{{"type":"item.completed","item":{{"id":"gen1","type":"image_generation_call","revised_prompt":"Architecture diagram","result":"{}"}}}}'
printf '%s\n' '{{"type":"item.completed","item":{{"id":"mcp1","type":"mcp_tool_call","server":"browser","tool":"screenshot","status":"completed","result":{{"content":[{{"type":"image","data":"{}","mimeType":"image/png","caption":"Browser Capture"}}]}} }}}}'
"#,
            local_shot.display(),
            tiny_png_b64,
            tiny_png_b64
        ),
    )
    .unwrap();
    fs::set_permissions(&codex_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    let c = config.providers.get_mut(&Codex).unwrap();
    c.enabled = true;
    c.binary = codex_bin.display().to_string();
    c.args = vec!["exec".into(), "--skip-git-repo-check".into(), "{prompt}".into()];

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine.create_session("img-out", temp.path().into()).unwrap();
    let replies = engine
        .post_message(&session.id, "@codex show screenshots")
        .await
        .unwrap();
    let content = &replies[0].content;
    assert!(content.contains("Here are the visuals:"), "{content}");
    assert!(
        content.contains(&format!("![UI Shot](file://{})", local_shot.display())),
        "expected local_image markdown, got:\n{content}"
    );
    assert!(
        content.contains("![Architecture diagram](file://") && content.contains(".png)"),
        "expected saved image_generation_call markdown, got:\n{content}"
    );
    assert!(
        content.contains("![Browser Capture](file://"),
        "expected saved mcp_tool_call image markdown, got:\n{content}"
    );
}

#[test]
fn projectless_session_uses_isolated_general_workspace_not_first_project() {
    let temp = tempfile::tempdir().unwrap();
    let project_a = temp.path().join("first-project");
    std::fs::create_dir_all(&project_a).unwrap();

    let mut config = fixture_config();
    config.default_workspace = project_a.clone();
    config.workspaces = vec![agentdance_core::config::ProjectWorkspace {
        id: "ws-1".into(),
        name: "First Project".into(),
        path: project_a.clone(),
        agy_project_id: None,
        codex_project_id: None,
        extra_dirs: Vec::new(),
    }];
    config.active_workspace_id = None;

    let state_dir = temp.path().join("state");
    let engine = AgentEngine::new(Store::new(state_dir.clone()), config.clone());

    // Creating a session without a project (empty path / "All Projects") must use the
    // dedicated general workspace and must NOT be attributed to the first/default project.
    let general_session = engine
        .create_session("General chat", std::path::PathBuf::new())
        .unwrap();
    let expected_general = engine.general_workspace_dir().unwrap();
    assert_eq!(general_session.workspace_path, expected_general);
    assert!(general_session.workspace_path.is_dir());
    assert_ne!(general_session.workspace_path, project_a);
    assert!(
        !config
            .workspaces
            .iter()
            .any(|w| w.path == general_session.workspace_path),
        "projectless session must not match any configured project workspace"
    );

    // Explicit project session still keeps its exact workspace path.
    let project_session = engine
        .create_session("Project chat", project_a.clone())
        .unwrap();
    assert_eq!(project_session.workspace_path, project_a);
}

#[cfg(unix)]
#[tokio::test]
async fn sidechat_is_isolated_from_main_session_and_respects_context_toggle() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let prompt_log = temp.path().join("prompts.log");
    let fake_cli = temp.path().join("codex");
    fs::write(
        &fake_cli,
        format!(
            r#"#!/bin/sh
printf '%s\n---\n' "$*" >> "{}"
printf '%s\n' '{{"type":"thread.started","thread_id":"side-thread-1"}}'
printf '%s\n' '{{"type":"item.completed","item":{{"id":"m1","type":"agent_message","text":"Sidechat answer"}}}}'
"#,
            prompt_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_cli, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Codex);
    config.providers.get_mut(&Gemini).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;
    let c = config.providers.get_mut(&Codex).unwrap();
    c.enabled = true;
    c.binary = fake_cli.display().to_string();
    c.args = vec!["exec".into(), "--skip-git-repo-check".into(), "{prompt}".into()];

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine
        .create_session("Main work", temp.path().to_path_buf())
        .unwrap();

    // Seed main conversation with one user + assistant exchange.
    engine
        .post_message(&session.id, "Main secret keyword ALPHA_MAIN_42")
        .await
        .unwrap();
    let main_before = engine.get_session(&session.id).unwrap();
    let main_msg_count = main_before.messages.len();
    let main_threads_before = main_before.provider_threads.clone();
    let main_last_activity = main_before.last_activity_at();
    let _ = fs::remove_file(&prompt_log);

    // 1. Empty sidechat message is rejected without touching session.
    assert!(engine
        .post_sidechat_message(&session.id, "   ", Some(Codex), true)
        .await
        .is_err());

    // 2. Sidechat with include_main_context = true sees main snapshot, keeps main untouched.
    let mut events = engine.subscribe();
    let after_with_ctx = engine
        .post_sidechat_message(&session.id, "What is ALPHA?", Some(Codex), true)
        .await
        .unwrap();
    assert_eq!(after_with_ctx.messages.len(), main_msg_count);
    assert_eq!(after_with_ctx.provider_threads, main_threads_before);
    assert_eq!(after_with_ctx.last_activity_at(), main_last_activity);
    assert_eq!(after_with_ctx.sidechat_messages.len(), 2);
    assert_eq!(
        after_with_ctx.sidechat_threads.get(&Codex).map(String::as_str),
        Some("side-thread-1")
    );
    let logged_with_ctx = fs::read_to_string(&prompt_log).unwrap();
    assert!(
        logged_with_ctx.contains("ALPHA_MAIN_42"),
        "expected main context snapshot in sidechat prompt:\n{logged_with_ctx}"
    );

    // Verify streaming events were emitted under sidechat:{session_id}, not main session_id.
    let expected_key = agentdance_core::board::sidechat_run_key(&session.id);
    let mut saw_sidechat_event = false;
    while let Ok(ev) = events.try_recv() {
        match ev {
            WorkflowEvent::AgentStarted { session_id, .. }
            | WorkflowEvent::AgentFinished { session_id, .. } => {
                assert_eq!(session_id, expected_key);
                saw_sidechat_event = true;
            }
            _ => {}
        }
    }
    assert!(saw_sidechat_event, "expected sidechat stream events");

    // 3. Clear sidechat resets only sidechat state, preserving main session.
    let cleared = engine.clear_sidechat(&session.id).unwrap();
    assert!(cleared.sidechat_messages.is_empty());
    assert!(cleared.sidechat_threads.is_empty());
    assert_eq!(cleared.messages.len(), main_msg_count);

    // 4. Sidechat with include_main_context = false omits main conversation snapshot.
    let _ = fs::remove_file(&prompt_log);
    let after_no_ctx = engine
        .post_sidechat_message(&session.id, "Standalone question", Some(Codex), false)
        .await
        .unwrap();
    assert_eq!(after_no_ctx.sidechat_messages.len(), 2);
    let logged_no_ctx = fs::read_to_string(&prompt_log).unwrap();
    assert!(
        !logged_no_ctx.contains("ALPHA_MAIN_42"),
        "expected no main context when include_main_context=false:\n{logged_no_ctx}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn sidechat_live_watch_reuses_single_thread_with_incremental_prefill_deltas() {
    use agentdance_core::board::SIDECHAT_LIVE_SUMMARY_ROLE;
    use agentdance_core::models::LiveStreamSnapshot;
    use std::{fs, os::unix::fs::PermissionsExt};

    let temp = tempfile::tempdir().unwrap();
    let prompt_log = temp.path().join("watch-prompts.log");
    let fake_cli = temp.path().join("codex");
    fs::write(
        &fake_cli,
        format!(
            r#"#!/bin/sh
printf '%s\n===\n' "$*" >> "{}"
printf '%s\n' '{{"type":"thread.started","thread_id":"side-unified-99"}}'
printf '%s\n' '{{"type":"item.completed","item":{{"id":"m1","type":"agent_message","text":"- 正在排查支付回调超时并修改 retry.rs"}}}}'
"#,
            prompt_log.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_cli, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Codex);
    config.providers.get_mut(&Gemini).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;
    let c = config.providers.get_mut(&Codex).unwrap();
    c.enabled = true;
    c.binary = fake_cli.display().to_string();
    c.args = vec!["exec".into(), "--skip-git-repo-check".into(), "{prompt}".into()];

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let session = engine
        .create_session("Payment Debug", temp.path().to_path_buf())
        .unwrap();

    // 1. Empty session + empty live streams returns Ok(None) without invoking CLI.
    let empty_res = engine
        .summarize_main_activity(&session.id, Some(Codex), vec![])
        .await
        .unwrap();
    assert!(empty_res.is_none());
    assert!(!prompt_log.exists());

    // 2. First live summary creates ONE unified Sidechat thread with clean "[Sidechat] <title>" header
    //    (no ugly "Role: Live activity narrator" first line) and leaves main session untouched.
    let live_turn_1 = vec![LiveStreamSnapshot {
        provider: Gemini,
        role: Some("Lead".into()),
        thinking: "> rg retry_timeout src/\nSTEP1_OLD_THINKING_MARKER".into(),
        text: "STEP1_OLD_DRAFT_MARKER".into(),
    }];
    let after_watch_1 = engine
        .summarize_main_activity(&session.id, Some(Codex), live_turn_1.clone())
        .await
        .unwrap()
        .expect("expected first live summary session update");
    assert!(after_watch_1.messages.is_empty());
    assert!(after_watch_1.provider_threads.is_empty());
    assert_eq!(
        after_watch_1.sidechat_threads.get(&Codex).map(String::as_str),
        Some("side-unified-99"),
        "live watch must persist its thread in unified sidechat_threads so subsequent turns reuse it"
    );
    assert_eq!(after_watch_1.sidechat_messages.len(), 1);
    assert_eq!(
        after_watch_1.sidechat_messages[0].role.as_deref(),
        Some(SIDECHAT_LIVE_SUMMARY_ROLE)
    );
    let log_1 = fs::read_to_string(&prompt_log).unwrap();
    assert!(
        log_1.contains("[Sidechat] Payment Debug"),
        "expected clean [Sidechat] title header on first turn:\n{log_1}"
    );
    assert!(
        !log_1.contains("Role: Live activity narrator"),
        "first turn must not start with verbose Role: prefix:\n{log_1}"
    );
    assert!(log_1.contains("STEP1_OLD_THINKING_MARKER"));
    assert!(log_1.contains("STEP1_OLD_DRAFT_MARKER"));

    // 3. Re-running with identical snapshot (no delta) is a no-op — zero CLI calls.
    let _ = fs::remove_file(&prompt_log);
    let noop_res = engine
        .summarize_main_activity(&session.id, Some(Codex), live_turn_1)
        .await
        .unwrap();
    assert!(noop_res.is_none(), "no delta must skip CLI invocation");
    assert!(!prompt_log.exists());

    // 4. Second live summary with appended bytes RESUMES the exact same thread ("side-unified-99")
    //    and sends ONLY the incremental delta (maximizing KV cache / prefill hit rate).
    let live_turn_2 = vec![LiveStreamSnapshot {
        provider: Gemini,
        role: Some("Lead".into()),
        thinking: "> rg retry_timeout src/\nSTEP1_OLD_THINKING_MARKER\nSTEP2_NEW_THINKING_DELTA"
            .into(),
        text: "STEP1_OLD_DRAFT_MARKER\nSTEP2_NEW_DRAFT_DELTA".into(),
    }];
    let after_watch_2 = engine
        .summarize_main_activity(&session.id, Some(Codex), live_turn_2)
        .await
        .unwrap()
        .expect("expected second live summary update");
    assert_eq!(after_watch_2.sidechat_messages.len(), 2);
    assert_eq!(
        after_watch_2.sidechat_threads.get(&Codex).map(String::as_str),
        Some("side-unified-99")
    );
    let log_2 = fs::read_to_string(&prompt_log).unwrap();
    assert!(
        log_2.contains("exec resume") && log_2.contains("side-unified-99"),
        "second summary must resume the existing remote thread instead of creating a new session:\n{log_2}"
    );
    assert!(log_2.contains("STEP2_NEW_THINKING_DELTA"));
    assert!(log_2.contains("STEP2_NEW_DRAFT_DELTA"));
    assert!(
        !log_2.contains("STEP1_OLD_THINKING_MARKER"),
        "resumed delta prompt must not re-send already-synced thinking bytes:\n{log_2}"
    );
    assert!(
        !log_2.contains("STEP1_OLD_DRAFT_MARKER"),
        "resumed delta prompt must not re-send already-synced draft text:\n{log_2}"
    );
    assert!(
        !log_2.contains("[Sidechat] Payment Debug"),
        "resumed delta prompt must not repeat bootstrap header:\n{log_2}"
    );

    // 5. User chime-in ("插话") resumes the EXACT SAME warm thread ("side-unified-99")
    //    without duplicating bootstrap header or same-provider live summaries.
    let _ = fs::remove_file(&prompt_log);
    let after_chime = engine
        .post_sidechat_message(
            &session.id,
            "刚才说的 retry.rs 改动有风险吗？",
            Some(Codex),
            true,
        )
        .await
        .unwrap();
    assert_eq!(after_chime.sidechat_messages.len(), 4);
    assert_eq!(
        after_chime.sidechat_threads.get(&Codex).map(String::as_str),
        Some("side-unified-99")
    );
    let chime_log = fs::read_to_string(&prompt_log).unwrap();
    assert!(
        chime_log.contains("exec resume") && chime_log.contains("side-unified-99"),
        "user chime-in must resume the same unified Sidechat thread:\n{chime_log}"
    );
    assert!(chime_log.contains("刚才说的 retry.rs 改动有风险吗？"));
    assert!(
        !chime_log.contains("[Sidechat] Payment Debug"),
        "resumed chime-in must not repeat bootstrap header:\n{chime_log}"
    );
    assert!(
        !chime_log.contains("[Latest Sidechat live summary]"),
        "same-provider chime-in already has its own live summaries in KV cache:\n{chime_log}"
    );

    // 6. Shorter stream (new main turn started) resets stream offset and still produces a summary,
    //    and clear_sidechat resets both sidechat_threads and cursor cleanly.
    let _ = fs::remove_file(&prompt_log);
    let live_new_turn = vec![LiveStreamSnapshot {
        provider: Gemini,
        role: Some("Lead".into()),
        thinking: "NEW_TURN_SHORT".into(),
        text: String::new(),
    }];
    let after_new_turn = engine
        .summarize_main_activity(&session.id, Some(Codex), live_new_turn)
        .await
        .unwrap()
        .expect("expected summary when a shorter new stream starts");
    assert_eq!(after_new_turn.sidechat_messages.len(), 5);
    let new_turn_log = fs::read_to_string(&prompt_log).unwrap();
    assert!(new_turn_log.contains("NEW_TURN_SHORT"));

    let cleared = engine.clear_sidechat(&session.id).unwrap();
    assert!(cleared.sidechat_messages.is_empty());
    assert!(cleared.sidechat_threads.is_empty());

    // After clear_sidechat, summarizing the same snapshot starts a fresh thread (cursor was reset).
    let _ = fs::remove_file(&prompt_log);
    let after_clear_watch = engine
        .summarize_main_activity(
            &session.id,
            Some(Codex),
            vec![LiveStreamSnapshot {
                provider: Gemini,
                role: Some("Lead".into()),
                thinking: "NEW_TURN_SHORT".into(),
                text: String::new(),
            }],
        )
        .await
        .unwrap()
        .expect("expected fresh summary after clear_sidechat reset cursor");
    assert_eq!(after_clear_watch.sidechat_messages.len(), 1);
    let post_clear_log = fs::read_to_string(&prompt_log).unwrap();
    assert!(
        post_clear_log.contains("[Sidechat] Payment Debug") && !post_clear_log.contains("exec resume"),
        "after clear_sidechat, next watch must start a fresh thread:\n{post_clear_log}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn search_sessions_rag_retrieves_cross_project_candidates_and_verifies_llm_json() {
    use agentdance_core::board::{parse_session_rag_response, tokenize_rag_query};
    use std::{fs, os::unix::fs::PermissionsExt};

    // 1. Tokenizer breaks Chinese+English natural language queries into useful terms.
    let terms = tokenize_rag_query("v5的智能任务中心缺失功能汇总");
    assert!(terms.contains(&"v5".to_owned()), "terms={terms:?}");
    assert!(terms.contains(&"智能".to_owned()), "terms={terms:?}");
    assert!(terms.contains(&"任务".to_owned()), "terms={terms:?}");
    assert!(terms.contains(&"中心".to_owned()), "terms={terms:?}");
    assert!(terms.contains(&"缺失".to_owned()), "terms={terms:?}");
    assert!(terms.contains(&"汇总".to_owned()), "terms={terms:?}");
    assert!(!terms.contains(&"的".to_owned()), "terms={terms:?}");

    let temp = tempfile::tempdir().unwrap();
    let proj_v5 = temp.path().join("wflaiedu-v5");
    let proj_other = temp.path().join("other-repo");
    fs::create_dir_all(&proj_v5).unwrap();
    fs::create_dir_all(&proj_other).unwrap();

    let prompt_log = temp.path().join("rag-prompt.log");
    let fake_cli = temp.path().join("codex");
    let response_file = temp.path().join("rag-response.txt");
    fs::write(
        &fake_cli,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$*" > "{}"
BODY=$(cat "{}")
printf '{{"type":"item.completed","item":{{"id":"r1","type":"agent_message","text":%s}}}}\n' "$BODY"
"#,
            prompt_log.display(),
            response_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_cli, fs::Permissions::from_mode(0o755)).unwrap();

    let mut config = fixture_config();
    config.lead_provider = Some(Codex);
    config.providers.get_mut(&Gemini).unwrap().enabled = false;
    config.providers.get_mut(&Claude).unwrap().enabled = false;
    config.workspaces = vec![
        agentdance_core::config::ProjectWorkspace {
            id: "ws-v5".into(),
            name: "智教耘 V5".into(),
            path: proj_v5.clone(),
            extra_dirs: vec![],
            agy_project_id: None,
            codex_project_id: None,
        },
        agentdance_core::config::ProjectWorkspace {
            id: "ws-other".into(),
            name: "基础工具".into(),
            path: proj_other.clone(),
            extra_dirs: vec![],
            agy_project_id: None,
            codex_project_id: None,
        },
    ];
    let c = config.providers.get_mut(&Codex).unwrap();
    c.enabled = true;
    c.binary = fake_cli.display().to_string();
    c.args = vec!["exec".into(), "--skip-git-repo-check".into(), "{prompt}".into()];

    let engine = AgentEngine::new(Store::new(temp.path().join("state")), config);
    let target = engine
        .create_session("工作台流程编排评审", proj_v5.clone())
        .unwrap();
    // Seed a message in the V5 project session (using store via post_message would invoke fake_cli,
    // so write a valid JSON string to response_file first).
    fs::write(&response_file, r#""已整理智能任务中心 5 项未实现能力与缺口清单""#).unwrap();
    engine
        .post_message(&target.id, "梳理智能任务中心目前缺失的核心能力并汇总")
        .await
        .unwrap();
    let target_loaded = engine.get_session(&target.id).unwrap();
    let first_msg_id = target_loaded.messages[0].id.clone();

    let unrelated = engine
        .create_session("CSS 按钮样式调整", proj_other.clone())
        .unwrap();

    // Empty query is rejected.
    assert!(engine
        .search_sessions_rag("   ", Some(proj_other.clone()), Some(Codex))
        .await
        .is_err());

    // Prepare fenced JSON LLM RAG response containing one valid match, one hallucinated ID, and one duplicate.
    let llm_json = format!(
        "```json\n{{\n  \"answer\": \"在「智教耘 V5」项目的「工作台流程编排评审」会话中，整理了智能任务中心 5 项缺失能力汇总。\",\n  \"matches\": [\n    {{\n      \"session_id\": \"{}\",\n      \"relevance\": \"high\",\n      \"reason\": \"该会话汇总了 V5 智能任务中心缺失能力清单\",\n      \"matched_excerpt\": \"智能任务中心 5 项未实现能力\",\n      \"message_id\": \"{}\"\n    }},\n    {{\n      \"session_id\": \"00000000-0000-0000-0000-000000000000\",\n      \"relevance\": \"high\",\n      \"reason\": \"hallucinated\"\n    }},\n    {{\n      \"session_id\": \"{}\",\n      \"relevance\": \"medium\",\n      \"reason\": \"duplicate\"\n    }}\n  ]\n}}\n```",
        target.id, first_msg_id, target.id
    );
    fs::write(
        &response_file,
        serde_json::to_string(&llm_json).unwrap(),
    )
    .unwrap();

    // Search while currently sitting in `proj_other` -> still finds `proj_v5` session cross-project!
    let rag = engine
        .search_sessions_rag(
            "v5的智能任务中心缺失功能汇总",
            Some(proj_other.clone()),
            Some(Codex),
        )
        .await
        .unwrap();
    assert_eq!(rag.scanned_sessions, 2);
    assert_eq!(rag.provider, Codex);
    assert!(rag.answer.contains("智能任务中心"));
    assert_eq!(rag.matches.len(), 1, "hallucinated and duplicate IDs must be filtered");
    assert_eq!(rag.matches[0].session_id, target.id);
    assert_eq!(rag.matches[0].relevance, "high");
    assert_eq!(rag.matches[0].message_id.as_deref(), Some(first_msg_id.as_str()));

    let sent_prompt = fs::read_to_string(&prompt_log).unwrap();
    assert!(sent_prompt.contains("[Session Search] v5的智能任务中心缺失功能汇总"));
    assert!(sent_prompt.contains("智教耘 V5"));
    assert!(sent_prompt.contains(&target.id));
    assert!(sent_prompt.contains(&unrelated.id));

    // Verify graceful fallback when LLM returns plain non-JSON text.
    let fallback = vec![agentdance_core::models::RagSessionMatch {
        session_id: target.id.clone(),
        relevance: "medium".into(),
        reason: "lexical fallback".into(),
        matched_excerpt: None,
        message_id: None,
    }];
    let (plain_answer, plain_matches) = parse_session_rag_response(
        "找到一个最相关的会话：工作台流程编排评审",
        &[target_loaded, unrelated],
        fallback.clone(),
    );
    assert!(plain_answer.contains("工作台流程编排评审"));
    assert_eq!(plain_matches, fallback);
}
