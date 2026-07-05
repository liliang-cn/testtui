use crate::mcp::state::Shared;
use async_trait::async_trait;
use harness_core::{Tool, ToolError, ToolResult, ToolRisk, ToolSchema, World};
use serde_json::json;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub(crate) fn mk_schema(store: &'static OnceLock<ToolSchema>, name: &str, desc: &str, input: serde_json::Value) -> &'static ToolSchema {
    store.get_or_init(|| ToolSchema { name: name.into(), description: desc.into(), input })
}

fn cmd_from_args(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        serde_json::Value::String(s) => s.split_whitespace().map(String::from).collect(),
        _ => Vec::new(),
    }
}

// --- spawn ---
pub struct Spawn(pub Shared);
static SPAWN_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Spawn {
    fn name(&self) -> &str { "spawn" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&SPAWN_SCHEMA, "spawn",
            "Launch a terminal program in a PTY (replaces any running one). Returns the initial screen.",
            json!({"type":"object","properties":{
                "cmd":{"description":"argv array or a command string","type":["array","string"]},
                "size":{"type":"array","items":{"type":"integer"},"description":"[cols, rows]"},
                "env":{"type":"object","description":"extra env vars"}
            },"required":["cmd"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Network }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let cmd = cmd_from_args(&a["cmd"]);
        let size = a["size"].as_array()
            .map(|v| [v.first().and_then(|x| x.as_u64()).unwrap_or(80) as u16, v.get(1).and_then(|x| x.as_u64()).unwrap_or(24) as u16])
            .unwrap_or([80, 24]);
        let env = a["env"].as_object().cloned().unwrap_or_default();
        { self.0.lock().unwrap().spawn_session(&cmd, size, &env).map_err(|e| ToolError::InvalidArgs { name: "spawn".into(), reason: e })?; }
        tokio::time::sleep(Duration::from_millis(200)).await; // let it paint
        let screen = self.0.lock().unwrap().screen_text();
        Ok(ToolResult { ok: true, content: json!({ "screen": screen }), trace: None })
    }
}

// --- read_screen ---
pub struct ReadScreen(pub Shared);
static READ_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for ReadScreen {
    fn name(&self) -> &str { "read_screen" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&READ_SCHEMA, "read_screen", "Return the current rendered terminal screen as text.", json!({"type":"object","properties":{}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::ReadOnly }
    async fn invoke(&self, _a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let screen = self.0.lock().unwrap().screen_text();
        Ok(ToolResult { ok: true, content: json!({ "screen": screen }), trace: None })
    }
}

// --- stop ---
pub struct Stop(pub Shared);
static STOP_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Stop {
    fn name(&self) -> &str { "stop" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&STOP_SCHEMA, "stop", "Kill the running program and clear the session.", json!({"type":"object","properties":{}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, _a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        self.0.lock().unwrap().session = None; // Drop kills+reaps
        Ok(ToolResult { ok: true, content: json!({ "stopped": true }), trace: None })
    }
}

/// The interactive tools (extended in Task M2).
pub fn interactive_tools(shared: &Shared) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(Spawn(shared.clone())),
        Arc::new(ReadScreen(shared.clone())),
        Arc::new(Stop(shared.clone())),
    ]
}
