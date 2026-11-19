use agentdance_core::{
    config::AppConfig,
    models::{Author, ProviderKind, WorkflowEvent},
    presets::built_in_presets,
    AgentEngine,
};
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::{path::PathBuf, sync::Arc};

#[derive(Parser)]
#[command(
    version,
    about = "Run collaborative workflows with Gemini, Codex, and Claude"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check available providers and print MCP setup.
    Doctor,
    /// Send a prompt to one provider.
    Ask {
        #[arg(long)]
        agent: ProviderKind,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        role: Option<String>,
        prompt: String,
    },
    /// Post to a collaboration session and invoke @mentioned providers.
    Board {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
        message: String,
    },
    /// List built-in pipelines.
    Presets,
    /// Run a multi-stage workflow.
    Pipeline {
        #[arg(long)]
        preset: String,
        #[arg(long)]
        goal: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// Serve MCP over standard input and output.
    Mcp,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let engine = AgentEngine::from_env()?;
    let default_cwd = || engine.config().default_workspace;
    match cli.command {
        Command::Doctor => {
            println!("{:<9} {:<20} {:<20} PATH", "PROVIDER", "STATUS", "VERSION");
            for health in engine.registry().check_health().await {
                println!(
                    "{:<9} {:<20} {:<20} {}",
                    health.provider.to_string(),
                    format!("{:?}", health.status),
                    health.version.as_deref().unwrap_or("-"),
                    health.resolved_path.as_deref().unwrap_or(&health.binary)
                );
                if let Some(note) = health.note {
                    println!("  {note}");
                }
            }
            let binary = std::env::current_exe()?;
            let snippets = AppConfig::mcp_snippets(&binary.to_string_lossy());
            println!("\nClaude Code (.mcp.json)\n{}\n\nCodex CLI (config.toml)\n{}\nGemini CLI (settings.json)\n{}",
                snippets.claude_code, snippets.codex_cli, snippets.gemini_cli);
        }
        Command::Ask {
            agent,
            cwd,
            role,
            prompt,
        } => {
            let response = engine
                .dispatch_single(agent, prompt, cwd.unwrap_or_else(default_cwd), role)
                .await?;
            println!("{}", response.content);
        }
        Command::Board {
            session,
            cwd,
            message,
        } => {
            let id = match session {
                Some(id) => id,
                None => {
                    engine
                        .create_session(
                            message.chars().take(80).collect::<String>(),
                            cwd.unwrap_or_else(default_cwd),
                        )?
                        .id
                }
            };
            println!("Session {id}");
            for reply in engine.post_message(&id, message).await? {
                if let Author::Agent(provider) = reply.author {
                    println!("\n{provider}\n{}", reply.content);
                }
            }
        }
        Command::Presets => {
            for preset in built_in_presets() {
                println!("{}\t{}", preset.id, preset.description);
            }
        }
        Command::Pipeline { preset, goal, cwd } => {
            let mut events = engine.subscribe();
            let run = engine.run_pipeline(&preset, &goal, cwd.unwrap_or_else(default_cwd), None);
            tokio::pin!(run);
            let run = loop {
                tokio::select! {
                    biased;
                    event = events.recv() => match event {
                        Ok(WorkflowEvent::StageStarted { stage_name, .. }) => eprintln!("Starting {stage_name}"),
                        Ok(WorkflowEvent::StepCompleted { role, provider, latency_ms, .. }) => {
                            eprintln!("Finished {role} ({provider}, {latency_ms} ms)");
                        }
                        _ => {}
                    },
                    result = &mut run => {
                        while let Ok(event) = events.try_recv() {
                            if let WorkflowEvent::StepCompleted { role, provider, .. } = event {
                                eprintln!("Finished {role} ({provider})");
                            }
                        }
                        break result?;
                    },
                }
            };
            println!("{}", run.summary);
        }
        Command::Mcp => agentdance_mcp::serve_stdio(Arc::new(engine)).await?,
    }
    Ok(())
}
