use crate::ai::explore::{explore, ExploreParams};
use crate::ai::gen::{gen, GenParams};
use crate::ai::provider::resolve;
use crate::mcp::tools::mk_schema;
use crate::model::parse_file;
use crate::runner::{run_file, RunOpts};
use async_trait::async_trait;
use harness_core::{Tool, ToolError, ToolResult, ToolRisk, ToolSchema, World};
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

fn size_arg(v: &serde_json::Value) -> [u16; 2] {
    v.as_array()
        .map(|a| [a.first().and_then(|x| x.as_u64()).unwrap_or(80) as u16, a.get(1).and_then(|x| x.as_u64()).unwrap_or(24) as u16])
        .unwrap_or([80, 24])
}
fn cmd_arg(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        serde_json::Value::String(s) => s.split_whitespace().map(String::from).collect(),
        _ => Vec::new(),
    }
}

// --- run_test ---
pub struct RunTest;
static RUNTEST_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for RunTest {
    fn name(&self) -> &str { "run_test" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&RUNTEST_SCHEMA, "run_test", "Run a declarative .tui.yaml test. Provide `path` (file) OR inline `yaml`. Returns pass/fail per step.", json!({"type":"object","properties":{"path":{"type":"string"},"yaml":{"type":"string"},"update":{"type":"boolean"}}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Destructive }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let update = a["update"].as_bool().unwrap_or(false);
        // Resolve to a concrete file path (write inline yaml to a temp file).
        let (path, _tmp): (PathBuf, Option<tempfile::TempDir>) = if let Some(p) = a["path"].as_str() {
            (PathBuf::from(p), None)
        } else if let Some(y) = a["yaml"].as_str() {
            let dir = tempfile::tempdir().map_err(|e| ToolError::Exec(e.to_string()))?;
            let p = dir.path().join("inline.tui.yaml");
            std::fs::write(&p, y).map_err(|e| ToolError::Exec(e.to_string()))?;
            (p, Some(dir))
        } else {
            return Err(ToolError::InvalidArgs { name: "run_test".into(), reason: "provide `path` or `yaml`".into() });
        };
        let text = std::fs::read_to_string(&path).map_err(|e| ToolError::Exec(e.to_string()))?;
        let tf = parse_file(&text).map_err(|e| ToolError::InvalidArgs { name: "run_test".into(), reason: e.to_string() })?;
        let out = run_file(&tf, &path, &RunOpts { update, timeout_scale: 1.0 });
        // ok reflects whether the test actually passed, so MCP's is_error is meaningful.
        let ok = matches!(out.status, crate::report::Status::Passed | crate::report::Status::Updated);
        Ok(ToolResult { ok, content: serde_json::to_value(&out).unwrap_or(json!({})), trace: None })
    }
}

// --- gen ---
pub struct Gen;
static GEN_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Gen {
    fn name(&self) -> &str { "gen" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&GEN_SCHEMA, "gen", "Use an LLM to drive a TUI and write a validated .tui.yaml test. Needs a provider endpoint (env/args). Returns the file path + YAML.", json!({"type":"object","properties":{
            "cmd":{"type":["array","string"]},"goal":{"type":"string"},"name":{"type":"string"},"out":{"type":"string"},"size":{"type":"array","items":{"type":"integer"}},"max_steps":{"type":"integer"},
            "provider":{"type":"string"},"model":{"type":"string"},"base_url":{"type":"string"}
        },"required":["cmd"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Network }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let cfg = resolve(a["provider"].as_str(), a["base_url"].as_str(), a["model"].as_str())
            .map_err(|e| ToolError::InvalidArgs { name: "gen".into(), reason: e })?;
        let params = GenParams {
            cmd: cmd_arg(&a["cmd"]),
            size: size_arg(&a["size"]),
            goal: a["goal"].as_str().map(String::from),
            name: a["name"].as_str().unwrap_or("generated").to_string(),
            out_dir: PathBuf::from(a["out"].as_str().unwrap_or("tests")),
            max_steps: a["max_steps"].as_u64().unwrap_or(20) as u32,
        };
        let path = gen(&cfg, params).await.map_err(ToolError::Exec)?;
        let yaml = std::fs::read_to_string(&path).unwrap_or_default();
        Ok(ToolResult { ok: true, content: json!({ "path": path.display().to_string(), "yaml": yaml }), trace: None })
    }
}

// --- explore ---
pub struct Explore;
static EXPLORE_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Explore {
    fn name(&self) -> &str { "explore" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&EXPLORE_SCHEMA, "explore", "Use an LLM to autonomously hunt for bugs in a TUI. Returns a findings report. Needs a provider endpoint.", json!({"type":"object","properties":{
            "cmd":{"type":["array","string"]},"out":{"type":"string"},"size":{"type":"array","items":{"type":"integer"}},"max_steps":{"type":"integer"},
            "provider":{"type":"string"},"model":{"type":"string"},"base_url":{"type":"string"}
        },"required":["cmd"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Network }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let cfg = resolve(a["provider"].as_str(), a["base_url"].as_str(), a["model"].as_str())
            .map_err(|e| ToolError::InvalidArgs { name: "explore".into(), reason: e })?;
        let params = ExploreParams {
            cmd: cmd_arg(&a["cmd"]),
            size: size_arg(&a["size"]),
            out: PathBuf::from(a["out"].as_str().unwrap_or("test-findings")),
            max_steps: a["max_steps"].as_u64().unwrap_or(25) as u32,
        };
        let path = explore(&cfg, params).await.map_err(ToolError::Exec)?;
        let findings = std::fs::read_to_string(&path).unwrap_or_default();
        Ok(ToolResult { ok: true, content: json!({ "path": path.display().to_string(), "findings": findings }), trace: None })
    }
}

pub fn wrapper_tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(RunTest), Arc::new(Gen), Arc::new(Explore)]
}
