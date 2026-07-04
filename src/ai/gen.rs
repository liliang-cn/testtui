use crate::ai::agent::{gen_prompt, run_agent};
use crate::ai::provider::{build_model, AiConfig};
use crate::ai::record::steps_to_yaml;
use crate::ai::session::AiSession;
use crate::ai::tools::driving_tools;
use crate::model::{parse_file, TestFile};
use crate::runner::{run_file, RunOpts};
use crate::session::PtySession;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub struct GenParams {
    pub cmd: Vec<String>,
    pub size: [u16; 2],
    pub goal: Option<String>,
    pub name: String,
    pub out_dir: PathBuf,
    pub max_steps: u32,
}

pub async fn gen(cfg: &AiConfig, params: GenParams) -> Result<PathBuf, String> {
    std::fs::create_dir_all(&params.out_dir).map_err(|e| e.to_string())?;
    let yaml_path = params.out_dir.join(format!("{}.tui.yaml", params.name));
    let snap_dir = params.out_dir.join(format!("{}.tui.snap", params.name));

    // Spawn the target via a synthetic TestFile (reuse the core spawn path).
    let spawn_yaml = steps_to_yaml(&params.name, &params.cmd, params.size, &[]);
    let spawn_tf: TestFile = parse_file(&spawn_yaml).map_err(|e| e.to_string())?;
    let sess = PtySession::spawn(&spawn_tf).map_err(|e| e.to_string())?;
    let shared = Arc::new(Mutex::new(AiSession::new(sess, snap_dir)));

    let model = build_model(cfg);
    let tools = driving_tools(&shared);
    let mut world = harness_context::default_world(std::env::current_dir().map_err(|e| e.to_string())?);
    let cmd_str = params.cmd.join(" ");
    let _final = run_agent(model, tools, gen_prompt(&cmd_str, params.goal.as_deref()), &mut world, params.max_steps).await?;

    // Transcribe recorded steps (+ a trailing expect_exit is intentionally omitted:
    // interactive agents rarely exit; the author can add one).
    let steps = shared.lock().unwrap().steps.clone();
    if steps.is_empty() {
        return Err("agent recorded no steps; nothing to write".into());
    }
    let yaml = steps_to_yaml(&params.name, &params.cmd, params.size, &steps);

    // Validate: must parse.
    parse_file(&yaml).map_err(|e| format!("generated yaml failed to parse: {e}"))?;
    std::fs::write(&yaml_path, &yaml).map_err(|e| e.to_string())?;
    Ok(yaml_path)
}

/// Re-run the generated file through the deterministic runner as a sanity dry-run.
pub fn dry_run(path: &std::path::Path) -> String {
    match std::fs::read_to_string(path).ok().and_then(|t| parse_file(&t).ok()) {
        Some(tf) => {
            let out = run_file(&tf, path, &RunOpts { update: true, timeout_scale: 1.0 });
            format!("dry-run status: {:?}", out.status)
        }
        None => "dry-run skipped: unreadable".into(),
    }
}
