use crate::{
    models::ProviderKind,
    pipeline::{PipelineDefinition, PipelineStage, PipelineStep},
};
use ProviderKind::{Claude, Codex, Gemini};

pub fn built_in_presets() -> Vec<PipelineDefinition> {
    vec![PipelineDefinition { id: "plan-code-review".into(), name: "Plan → Code → Review → Polish".into(), description: "Design, implement, review, and refine.".into(), stages: vec![stage("plan", "Architecture", &[(Gemini, "Architect", "Design a solution.")]), stage("code", "Implementation", &[(Codex, "Implementer", "Implement the proposed solution.")]), stage("review", "Review", &[(Claude, "Reviewer", "Review the implementation against the plan.\nPlan:\n{{stage.plan}}")]), stage("polish", "Polish", &[(Codex, "Polish", "Address the review and summarize the result.\nImplementation:\n{{stage.code}}")])] },
PipelineDefinition { id: "second-opinion".into(), name: "Parallel Second Opinion".into(), description: "Compare three independent analyses and synthesize their findings.".into(), stages: vec![stage("opinions", "Independent analyses", &[(Gemini, "Architect", "Assess the architecture and trade-offs."), (Codex, "Implementer", "Assess implementation options and feasibility."), (Claude, "Reviewer", "Assess risks and edge cases.")]), stage("synthesis", "Synthesis", &[(Claude, "Synthesizer", "Compare the analyses and recommend a course of action.")])] },
PipelineDefinition { id: "bug-hunt".into(), name: "Bug Hunt & Fix".into(), description: "Diagnose a bug, implement a fix, and build a verification checklist.".into(), stages: vec![stage("diagnosis", "Root cause", &[(Claude, "Root-Cause Analyst", "Identify the root cause and supporting evidence.")]), stage("fix", "Fix", &[(Codex, "Fix Author", "Implement a focused fix for the diagnosed cause.")]), stage("verify", "Verification", &[(Gemini, "Verification Checklist", "Write a verification checklist for the fix.")])] }]
}

fn stage(id: &str, name: &str, steps: &[(ProviderKind, &str, &str)]) -> PipelineStage {
    PipelineStage {
        id: id.into(),
        name: name.into(),
        steps: steps
            .iter()
            .map(|&(provider, role, instruction)| PipelineStep {
                id: format!("{id}-{provider}"),
                provider,
                role: role.into(),
                prompt_template: format!(
                    "Goal: {{{{goal}}}}\n\n{instruction}\n\nPrevious stage:\n{{{{prev_output}}}}"
                ),
            })
            .collect(),
    }
}
