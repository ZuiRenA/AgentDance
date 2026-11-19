use agentdance_core::{
    board::parse_mentions,
    config::AppConfig,
    models::{ProviderKind, WorkflowEvent},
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
                "<exec>\n<-i>\n<{}>\n<-i>\n<{}>\n",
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
            r#"[ "$1" = "--output-format" ] && [ "$2" = "stream-json" ] && [ "$3" = "-p" ] && [ "$4" = "hello" ]"#
        }
        "codex" => r#"[ "$1" = "exec" ] && [ "$2" = "--json" ] && [ "$3" = "hello" ]"#,
        "claude" => {
            r#"[ "$1" = "--output-format" ] && [ "$2" = "stream-json" ] && [ "$3" = "--verbose" ] && [ "$4" = "--include-partial-messages" ] && [ "$5" = "-p" ] && [ "$6" = "hello" ]"#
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
            assert_eq!(&actual[..3], ["exec", "--model", "test-model"]);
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
                    &args[..3],
                    [
                        "exec",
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
    fs::write(&binary, "#!/bin/sh\nprintf 'Available models:\\n\\033[32m• custom-live-model\\033[0m\\nGemini 4 Live (High)\\nLoading...\\ncustom-live-model\\n'\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let catalogs = refresh_provider_models(&config).await;
    assert_eq!(
        catalogs[&Gemini]
            .models
            .iter()
            .filter(|m| m.id == "custom-live-model")
            .count(),
        1
    );
    assert!(catalogs[&Gemini]
        .models
        .iter()
        .any(|m| m.id == "Gemini 4 Live (High)"));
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
