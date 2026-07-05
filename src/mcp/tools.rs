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

use crate::keys::key_bytes;
use crate::matcher::eval_criterion;
use crate::model::Criterion;
use std::time::Instant;

// --- send_text ---
pub struct SendText(pub Shared);
static SEND_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for SendText {
    fn name(&self) -> &str { "send_text" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&SEND_SCHEMA, "send_text", "Type literal text (\\n=Enter, \\t=Tab). Returns the screen after a short settle.", json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let text = a["text"].as_str().unwrap_or_default().to_string();
        let bytes = text.replace("\\n", "\n").replace("\\r", "\r").replace("\\t", "\t");
        {
            let mut st = self.0.lock().unwrap();
            match st.session.as_mut() {
                Some(s) => s.write_bytes(bytes.as_bytes()).map_err(|e| ToolError::Exec(e.to_string()))?,
                None => return Err(ToolError::Exec("no session: call `spawn` first".into())),
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
        let screen = self.0.lock().unwrap().screen_text();
        Ok(ToolResult { ok: true, content: json!({ "screen": screen }), trace: None })
    }
}

// --- send_keys ---
pub struct SendKeys(pub Shared);
static KEYS_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for SendKeys {
    fn name(&self) -> &str { "send_keys" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&KEYS_SCHEMA, "send_keys", "Press named keys (Enter, Tab, Esc, Up, Down, C-c, F1, single chars). Returns the screen.", json!({"type":"object","properties":{"keys":{"type":"array","items":{"type":"string"}}},"required":["keys"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let keys: Vec<String> = a["keys"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        {
            let mut st = self.0.lock().unwrap();
            let s = st.session.as_mut().ok_or_else(|| ToolError::Exec("no session: call `spawn` first".into()))?;
            for k in &keys {
                let b = key_bytes(k).map_err(|e| ToolError::InvalidArgs { name: "send_keys".into(), reason: e })?;
                s.write_bytes(&b).map_err(|e| ToolError::Exec(e.to_string()))?;
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
        let screen = self.0.lock().unwrap().screen_text();
        Ok(ToolResult { ok: true, content: json!({ "screen": screen }), trace: None })
    }
}

// --- wait_for ---
pub struct WaitFor(pub Shared);
static WAIT_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for WaitFor {
    fn name(&self) -> &str { "wait_for" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&WAIT_SCHEMA, "wait_for", "Wait until a substring appears on screen (timeout_ms default 8000).", json!({"type":"object","properties":{"text":{"type":"string"},"timeout_ms":{"type":"integer"}},"required":["text"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::ReadOnly }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let text = a["text"].as_str().unwrap_or_default().to_string();
        let timeout = Duration::from_millis(a["timeout_ms"].as_u64().unwrap_or(8000));
        let crit = Criterion::Substr(text);
        let deadline = Instant::now() + timeout;
        loop {
            let found = {
                let st = self.0.lock().unwrap();
                match st.grid() { Some(g) => eval_criterion(&g, &crit).is_ok(), None => false }
            };
            if found {
                let screen = self.0.lock().unwrap().screen_text();
                return Ok(ToolResult { ok: true, content: json!({ "found": true, "screen": screen }), trace: None });
            }
            if Instant::now() >= deadline {
                let screen = self.0.lock().unwrap().screen_text();
                return Ok(ToolResult { ok: false, content: json!({ "found": false, "screen": screen }), trace: None });
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

// --- wait_idle ---
pub struct WaitIdle(pub Shared);
static IDLE_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for WaitIdle {
    fn name(&self) -> &str { "wait_idle" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&IDLE_SCHEMA, "wait_idle", "Wait until output stops for quiet_ms (default 500), up to timeout_ms (default 8000).", json!({"type":"object","properties":{"quiet_ms":{"type":"integer"},"timeout_ms":{"type":"integer"}}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::ReadOnly }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let quiet = Duration::from_millis(a["quiet_ms"].as_u64().unwrap_or(500));
        let timeout = Duration::from_millis(a["timeout_ms"].as_u64().unwrap_or(8000));
        let deadline = Instant::now() + timeout;
        loop {
            let idle = {
                let st = self.0.lock().unwrap();
                st.session.as_ref().map(|s| s.idle_for() >= quiet).unwrap_or(true)
            };
            if idle {
                let screen = self.0.lock().unwrap().screen_text();
                return Ok(ToolResult { ok: true, content: json!({ "idle": true, "screen": screen }), trace: None });
            }
            if Instant::now() >= deadline {
                let screen = self.0.lock().unwrap().screen_text();
                return Ok(ToolResult { ok: false, content: json!({ "idle": false, "screen": screen }), trace: None });
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

// --- assert_text ---
pub struct AssertText(pub Shared);
static ASSERT_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for AssertText {
    fn name(&self) -> &str { "assert_text" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&ASSERT_SCHEMA, "assert_text", "Assert a substring is present (or absent if present=false) on screen now.", json!({"type":"object","properties":{"text":{"type":"string"},"present":{"type":"boolean"}},"required":["text"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::ReadOnly }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let text = a["text"].as_str().unwrap_or_default().to_string();
        let want_present = a["present"].as_bool().unwrap_or(true);
        let st = self.0.lock().unwrap();
        let screen = st.screen_text();
        let present = screen.contains(&text);
        Ok(ToolResult { ok: present == want_present, content: json!({ "ok": present == want_present, "present": present, "screen": screen }), trace: None })
    }
}

// --- resize ---
pub struct Resize(pub Shared);
static RESIZE_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Resize {
    fn name(&self) -> &str { "resize" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&RESIZE_SCHEMA, "resize", "Resize the terminal to cols x rows.", json!({"type":"object","properties":{"cols":{"type":"integer"},"rows":{"type":"integer"}},"required":["cols","rows"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let cols = a["cols"].as_u64().unwrap_or(80) as u16;
        let rows = a["rows"].as_u64().unwrap_or(24) as u16;
        {
            let mut st = self.0.lock().unwrap();
            let s = st.session.as_mut().ok_or_else(|| ToolError::Exec("no session: call `spawn` first".into()))?;
            s.resize(cols, rows).map_err(|e| ToolError::Exec(e.to_string()))?;
            st.size = [cols, rows];
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
        let screen = self.0.lock().unwrap().screen_text();
        Ok(ToolResult { ok: true, content: json!({ "screen": screen }), trace: None })
    }
}

// --- snapshot ---
pub struct Snapshot(pub Shared);
static SNAP_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Snapshot {
    fn name(&self) -> &str { "snapshot" }
    fn schema(&self) -> &ToolSchema {
        mk_schema(&SNAP_SCHEMA, "snapshot", "Capture the current screen as a golden file for later regression. Optional name.", json!({"type":"object","properties":{"name":{"type":"string"}}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let mut st = self.0.lock().unwrap();
        let name = a["name"].as_str().map(String::from).unwrap_or_else(|| { st.snap_n += 1; format!("snap{}", st.snap_n) });
        let screen = st.screen_text();
        let body: Vec<String> = screen.lines().map(|l| format!("|{l}|")).collect();
        std::fs::create_dir_all(&st.snap_dir).map_err(|e| ToolError::Exec(e.to_string()))?;
        let path = st.snap_dir.join(format!("{name}.txt"));
        std::fs::write(&path, body.join("\n") + "\n").map_err(|e| ToolError::Exec(e.to_string()))?;
        Ok(ToolResult { ok: true, content: json!({ "path": path.display().to_string(), "screen": screen }), trace: None })
    }
}

/// The interactive tools (extended in Task M2).
pub fn interactive_tools(shared: &Shared) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(Spawn(shared.clone())),
        Arc::new(ReadScreen(shared.clone())),
        Arc::new(SendText(shared.clone())),
        Arc::new(SendKeys(shared.clone())),
        Arc::new(WaitFor(shared.clone())),
        Arc::new(WaitIdle(shared.clone())),
        Arc::new(AssertText(shared.clone())),
        Arc::new(Resize(shared.clone())),
        Arc::new(Snapshot(shared.clone())),
        Arc::new(Stop(shared.clone())),
    ]
}
