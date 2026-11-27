use crate::{
    board::{artifact, board_prompt, message},
    models::{Attachment, Author, ProviderKind, WorkflowEvent},
    presets::built_in_presets,
    providers::AgentRequest,
    AgentEngine,
};
use anyhow::{ensure, Context, Result};
use futures::future::try_join_all;
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf, sync::LazyLock};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStep {
    pub id: String,
    pub provider: ProviderKind,
    pub role: String,
    pub prompt_template: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStage {
    pub id: String,
    pub name: String,
    pub steps: Vec<PipelineStep>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    pub stages: Vec<PipelineStage>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineStepResult {
    pub stage_id: String,
    pub step_id: String,
    pub provider: ProviderKind,
    pub role: String,
    pub output: String,
    pub latency_ms: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineRun {
    pub id: String,
    pub preset_id: String,
    pub goal: String,
    pub steps: Vec<PipelineStepResult>,
    pub summary: String,
}

pub fn interpolate_template(
    template: &str,
    goal: &str,
    prev_output: &str,
    stages: &HashMap<String, String>,
) -> String {
    static VARIABLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\{\{(goal|prev_output|stage\.([^{}]+))\}\}").unwrap());
    VARIABLE
        .replace_all(template, |capture: &Captures<'_>| match &capture[1] {
            "goal" => goal.to_owned(),
            "prev_output" => prev_output.to_owned(),
            _ => stages
                .get(&capture[2])
                .cloned()
                .unwrap_or_else(|| capture[0].to_owned()),
        })
        .into_owned()
}

impl AgentEngine {
    pub async fn run_pipeline(
        &self,
        preset_id: &str,
        goal: &str,
        cwd: PathBuf,
        session_id: Option<&str>,
    ) -> Result<PipelineRun> {
        let preset = built_in_presets()
            .into_iter()
            .find(|preset| preset.id == preset_id)
            .with_context(|| format!("unknown pipeline preset {preset_id:?}"))?;
        self.run_definition(&preset, goal, cwd, session_id).await
    }

    pub async fn run_board_workflow(
        &self,
        session_id: &str,
        preset_id: &str,
        content: impl Into<String>,
        attachments: Vec<Attachment>,
    ) -> Result<PipelineRun> {
        let mut definition = built_in_presets()
            .into_iter()
            .find(|preset| preset.id == preset_id)
            .with_context(|| format!("unknown pipeline preset {preset_id:?}"))?;
        let config = self.config();
        for stage in &mut definition.stages {
            for step in &mut stage.steps {
                if !config.enabled_providers().contains(&step.provider) {
                    step.provider = config
                        .effective_lead()
                        .context("No providers are enabled")?;
                }
            }
        }
        self.preempt_auto_compact(session_id);
        let turn = self.board_turn(session_id);
        let _turn = turn.lock().await;
        let (cancel, _active) = self.register_session_run(session_id, false);
        let _awake = self.keep_awake();

        let goal = content.into();
        let mut user = message(Author::User, goal.clone());
        user.attachments = attachments.clone();
        user.role = Some(definition.name.clone());
        let session = self.append(session_id, vec![user], vec![])?;
        let cwd = session.workspace_path.clone();
        let history = &session.messages[..session.messages.len() - 1];
        let uncompacted_start = session.compacted_message_count.min(history.len());
        let tail_start = history.len().saturating_sub(8);
        let recent = &history[uncompacted_start.max(tail_start)..];
        let has_prior_context = !recent.is_empty()
            || session
                .summary
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());

        let id = Uuid::new_v4().to_string();
        self.emit(WorkflowEvent::PipelineStarted {
            run_id: id.clone(),
            preset_id: definition.id.clone(),
            goal: goal.clone(),
        });

        let result = async {
            ensure!(!definition.stages.is_empty(), "pipeline must have a stage");
            let mut stages = HashMap::new();
            let mut previous = String::new();
            let mut steps = Vec::new();
            for (stage_index, stage) in definition.stages.iter().enumerate() {
                ensure!(
                    !stage.steps.is_empty(),
                    "stage {} must have a step",
                    stage.id
                );
                if *cancel.borrow() {
                    anyhow::bail!("workflow cancelled");
                }
                self.emit(WorkflowEvent::StageStarted {
                    run_id: id.clone(),
                    stage_id: stage.id.clone(),
                    stage_name: stage.name.clone(),
                });
                let results = try_join_all(stage.steps.iter().map(|step| {
                    let base_prompt = interpolate_template(
                        &step.prompt_template,
                        &goal,
                        &previous,
                        &stages,
                    );
                    let prompt = if stage_index == 0 && has_prior_context {
                        board_prompt(&base_prompt, session.summary.as_deref(), recent, "")
                    } else {
                        base_prompt
                    };
                    let request = AgentRequest {
                        prompt,
                        system_role: Some(step.role.clone()),
                        cwd: cwd.clone(),
                        attachments: if stage_index == 0 {
                            attachments.clone()
                        } else {
                            Vec::new()
                        },
                        ..Default::default()
                    };
                    let run_id = &id;
                    async move {
                        let response = self
                            .execute(step.provider, request, session_id)
                            .await
                            .with_context(|| format!("stage {} step {}", stage.id, step.id))?;
                        let mut reply =
                            message(Author::Agent(step.provider), response.content.clone());
                        reply.role = Some(step.role.clone());
                        reply.thinking = response.thinking;
                        reply.latency_ms = Some(response.latency_ms);
                        let kind = match stage.id.as_str() {
                            "plan" => "plan",
                            "code" | "fix" | "polish" => "code",
                            "review" => "review",
                            _ => "report",
                        };
                        let step_artifact = artifact(
                            Author::Agent(step.provider),
                            step.role.clone(),
                            kind,
                            response.content.clone(),
                        );
                        self.append(session_id, vec![reply], vec![step_artifact])?;
                        self.emit(WorkflowEvent::StepCompleted {
                            run_id: run_id.clone(),
                            stage_id: stage.id.clone(),
                            step_id: step.id.clone(),
                            provider: step.provider,
                            role: step.role.clone(),
                            output: response.content.clone(),
                            latency_ms: response.latency_ms,
                        });
                        Ok::<_, anyhow::Error>(PipelineStepResult {
                            stage_id: stage.id.clone(),
                            step_id: step.id.clone(),
                            provider: step.provider,
                            role: step.role.clone(),
                            output: response.content,
                            latency_ms: response.latency_ms,
                        })
                    }
                }))
                .await?;
                previous = if let [step] = results.as_slice() {
                    step.output.clone()
                } else {
                    results
                        .iter()
                        .map(|step| {
                            format!("### {} ({})\n\n{}", step.role, step.provider, step.output)
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n")
                };
                stages.insert(stage.id.clone(), previous.clone());
                steps.extend(results);
            }
            Ok(PipelineRun {
                id: id.clone(),
                preset_id: definition.id.clone(),
                goal,
                steps,
                summary: previous,
            })
        }
        .await;

        self.emit(match &result {
            Ok(run) => WorkflowEvent::PipelineCompleted {
                run_id: id,
                summary: run.summary.clone(),
            },
            Err(error) => WorkflowEvent::PipelineFailed {
                run_id: id,
                error: format!("{error:#}"),
            },
        });
        result
    }

    pub async fn run_definition(
        &self,
        definition: &PipelineDefinition,
        goal: &str,
        cwd: PathBuf,
        session_id: Option<&str>,
    ) -> Result<PipelineRun> {
        let mut definition = definition.clone();
        let config = self.config();
        for stage in &mut definition.stages {
            for step in &mut stage.steps {
                if !config.enabled_providers().contains(&step.provider) {
                    step.provider = config
                        .effective_lead()
                        .context("No providers are enabled")?;
                }
            }
        }
        let _awake = self.keep_awake();
        let id = Uuid::new_v4().to_string();
        self.emit(WorkflowEvent::PipelineStarted {
            run_id: id.clone(),
            preset_id: definition.id.clone(),
            goal: goal.into(),
        });
        let result = async {
            if let Some(session_id) = session_id {
                self.auto_title_session(session_id, goal)?;
            }
            ensure!(!definition.stages.is_empty(), "pipeline must have a stage");
            let mut stages = HashMap::new();
            let mut previous = String::new();
            let mut steps = Vec::new();
            for stage in &definition.stages {
                ensure!(
                    !stage.steps.is_empty(),
                    "stage {} must have a step",
                    stage.id
                );
                self.emit(WorkflowEvent::StageStarted {
                    run_id: id.clone(),
                    stage_id: stage.id.clone(),
                    stage_name: stage.name.clone(),
                });
                let results = try_join_all(stage.steps.iter().map(|step| {
                    let request = AgentRequest {
                        prompt: interpolate_template(
                            &step.prompt_template,
                            goal,
                            &previous,
                            &stages,
                        ),
                        system_role: Some(step.role.clone()),
                        cwd: cwd.clone(),
                        ..Default::default()
                    };
                    let run_id = &id;
                    async move {
                        let response = self
                            .execute(step.provider, request, session_id.unwrap_or(run_id))
                            .await
                            .with_context(|| format!("stage {} step {}", stage.id, step.id))?;
                        self.emit(WorkflowEvent::StepCompleted {
                            run_id: run_id.clone(),
                            stage_id: stage.id.clone(),
                            step_id: step.id.clone(),
                            provider: step.provider,
                            role: step.role.clone(),
                            output: response.content.clone(),
                            latency_ms: response.latency_ms,
                        });
                        Ok::<_, anyhow::Error>(PipelineStepResult {
                            stage_id: stage.id.clone(),
                            step_id: step.id.clone(),
                            provider: step.provider,
                            role: step.role.clone(),
                            output: response.content,
                            latency_ms: response.latency_ms,
                        })
                    }
                }))
                .await?;
                previous = if let [step] = results.as_slice() {
                    step.output.clone()
                } else {
                    results
                        .iter()
                        .map(|step| {
                            format!("### {} ({})\n\n{}", step.role, step.provider, step.output)
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n")
                };
                stages.insert(stage.id.clone(), previous.clone());
                steps.extend(results);
            }
            if let Some(session_id) = session_id {
                let mut artifacts = steps
                    .iter()
                    .map(|step| {
                        let kind = match step.stage_id.as_str() {
                            "plan" => "plan",
                            "code" | "fix" | "polish" => "code",
                            "review" => "review",
                            _ => "report",
                        };
                        artifact(
                            Author::Agent(step.provider),
                            step.role.clone(),
                            kind,
                            step.output.clone(),
                        )
                    })
                    .collect::<Vec<_>>();
                artifacts.push(artifact(
                    Author::System,
                    format!("{} summary", definition.name),
                    "report",
                    previous.clone(),
                ));
                let summary_message = message(Author::System, previous.clone());
                self.append(session_id, vec![summary_message], artifacts)?;
            }
            Ok(PipelineRun {
                id: id.clone(),
                preset_id: definition.id.clone(),
                goal: goal.into(),
                steps,
                summary: previous,
            })
        }
        .await;
        self.emit(match &result {
            Ok(run) => WorkflowEvent::PipelineCompleted {
                run_id: id,
                summary: run.summary.clone(),
            },
            Err(error) => WorkflowEvent::PipelineFailed {
                run_id: id,
                error: format!("{error:#}"),
            },
        });
        result
    }
}
