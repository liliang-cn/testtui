use crate::ai::agent::run_agent;
use crate::ai::provider::{build_model, AiConfig};
use crate::report::{FileOutcome, Status};
use std::sync::Arc;

fn heal_prompt(name: &str, diff: &str) -> String {
    format!(
        "A terminal-UI snapshot regression test failed. Snapshot name: `{name}`.\n\
         Below is the unified-style diff (lines with `- ` are the saved golden, `+ ` are the \
         new output; lines with two leading spaces are unchanged). Each line is wrapped in \
         `|...|` to show exact whitespace.\n\n\
         ```\n{diff}\n```\n\n\
         Decide whether this is (A) an INTENDED UI change that should update the golden, or \
         (B) a genuine REGRESSION. Reply with a short markdown verdict starting with either \
         `VERDICT: intended` or `VERDICT: regression`, then one or two sentences of reasoning \
         referencing what changed."
    )
}

/// For each failed snapshot step in the outcome, ask the agent to triage it.
/// Returns a printable report. Never writes goldens (advisory only).
pub async fn heal(cfg: &AiConfig, outcomes: &[FileOutcome]) -> Result<String, String> {
    let model = build_model(cfg);
    let mut report = String::new();
    for f in outcomes.iter().filter(|f| f.status == Status::Failed) {
        for s in f.steps.iter().filter(|s| s.diff.is_some()) {
            let diff = s.diff.as_deref().unwrap_or("");
            let mut world = harness_context::default_world(std::env::current_dir().map_err(|e| e.to_string())?);
            let name = format!("{}#step{}", f.name, s.index);
            let verdict = run_agent(Arc::clone(&model), vec![], heal_prompt(&name, diff), &mut world, 2).await?;
            report.push_str(&format!("## {name}\n{verdict}\n\n"));
        }
    }
    if report.is_empty() {
        report.push_str("(no failed snapshots to triage)\n");
    }
    Ok(report)
}
