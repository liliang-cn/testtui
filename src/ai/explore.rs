use crate::ai::agent::run_agent;
use crate::ai::provider::{build_model, AiConfig};
use crate::ai::session::AiSession;
use crate::ai::tools::driving_tools;
use crate::model::{parse_file, TestFile};
use crate::ai::record::steps_to_yaml;
use crate::session::PtySession;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub struct ExploreParams {
    pub cmd: Vec<String>,
    pub size: [u16; 2],
    pub out: PathBuf,
    pub max_steps: u32,
}

fn explore_prompt(cmd: &str) -> String {
    format!(
        "You are stress-testing a terminal application to find BUGS: crashes, rendering \
         glitches, stuck/dead-end states, unresponsive input, or garbled output.\n\
         The app was launched as: `{cmd}`.\n\
         Tools: read_screen, wait_for(text), send_text(text), send_keys(keys), snapshot(name), done(summary).\n\
         Poke at edge cases: unexpected keys, rapid input, resizing behavior, empty input, \
         very long input, control keys. After each action read_screen and judge whether the UI \
         looks correct.\n\
         When finished, call done(summary) where `summary` is a markdown bug report: list each \
         issue you found with the reproduction steps, or state clearly that no issues were found."
    )
}

pub async fn explore(cfg: &AiConfig, params: ExploreParams) -> Result<PathBuf, String> {
    let spawn_yaml = steps_to_yaml("explore", &params.cmd, params.size, &[]);
    let spawn_tf: TestFile = parse_file(&spawn_yaml).map_err(|e| e.to_string())?;
    let sess = PtySession::spawn(&spawn_tf).map_err(|e| e.to_string())?;
    let shared = Arc::new(Mutex::new(AiSession::new(sess, params.out.join("explore.snap"))));

    let model = build_model(cfg);
    let tools = driving_tools(&shared);
    let mut world = harness_context::default_world(std::env::current_dir().map_err(|e| e.to_string())?);
    let report = run_agent(model, tools, explore_prompt(&params.cmd.join(" ")), &mut world, params.max_steps).await?;

    std::fs::create_dir_all(&params.out).map_err(|e| e.to_string())?;
    let path = params.out.join("findings.md");
    let body = if report.trim().is_empty() { "# Exploration findings\n\n(agent produced no summary)\n".to_string() }
               else { format!("# Exploration findings\n\n{report}\n") };
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    Ok(path)
}
