use harness_core::{DynModel, Model, Task, World};
use harness_loop::{AgentLoop, Outcome};
use std::sync::Arc;

/// Run a driving agent to completion; returns the final assistant text (may be empty).
pub async fn run_agent(
    model: Arc<dyn Model>,
    tools: Vec<Arc<dyn harness_core::Tool>>,
    system_task: String,
    world: &mut World,
    max_steps: u32,
) -> Result<String, String> {
    let mut lp = AgentLoop::new(DynModel(model)).with_streaming(false);
    for t in tools {
        lp = lp.with_tool(t);
    }
    let task = Task { description: system_task, source: None, deadline: None };
    match lp.run_with_max_iters(task, world, max_steps).await {
        Ok(Outcome::Done { text, .. }) => Ok(text.unwrap_or_default()),
        Ok(Outcome::BudgetExhausted { last_text, .. }) => Ok(last_text.unwrap_or_default()),
        Err(e) => Err(format!("agent error: {e}")),
    }
}

/// The instruction prompt for generating a test.
pub fn gen_prompt(cmd: &str, goal: Option<&str>) -> String {
    let mut p = format!(
        "You are driving a terminal application to author an automated test for it.\n\
         The app was launched as: `{cmd}`.\n\n\
         You have tools: read_screen, wait_for(text), wait_idle(quiet_ms), send_text(text), send_keys(keys), resize(cols,rows), snapshot(name), done(summary).\n\
         Workflow:\n\
         1. read_screen to see the initial UI.\n\
         2. Before sending input that expects a reaction, call wait_for on a STABLE label that proves the UI is ready (never wait_for volatile model output).\n\
         3. Drive a short, meaningful path through the UI with send_text / send_keys.\n\
         4. For apps that stream output slowly, call wait_idle after sending input to let the screen settle before asserting/snapshotting.\n\
         5. After the UI settles at an interesting state, call snapshot to capture a regression golden.\n\
         6. Keep it SHORT (a handful of steps). When the scenario is captured, call done.\n\
         Every tool call is recorded verbatim as a test step, so only take actions you want in the test."
    );
    if let Some(g) = goal {
        p.push_str(&format!("\n\nSpecific goal for this test: {g}"));
    }
    p
}
