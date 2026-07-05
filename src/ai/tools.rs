use crate::ai::record::GenStep;
use crate::ai::session::AiSession;
use crate::keys::key_bytes;
use crate::matcher::eval_criterion;
use crate::model::Criterion;
use async_trait::async_trait;
use harness_core::{Tool, ToolError, ToolResult, ToolRisk, ToolSchema, World};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub type Shared = Arc<Mutex<AiSession>>;

fn schema(store: &'static OnceLock<ToolSchema>, name: &str, desc: &str, input: serde_json::Value) -> &'static ToolSchema {
    store.get_or_init(|| ToolSchema { name: name.into(), description: desc.into(), input })
}

// --- read_screen ---
pub struct ReadScreen(pub Shared);
static READ_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for ReadScreen {
    fn name(&self) -> &str { "read_screen" }
    fn schema(&self) -> &ToolSchema {
        schema(&READ_SCHEMA, "read_screen", "Return the current rendered terminal screen as text.", json!({"type":"object","properties":{}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::ReadOnly }
    async fn invoke(&self, _a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let text = { self.0.lock().unwrap().grid().text() };
        Ok(ToolResult { ok: true, content: json!({ "screen": text }), trace: None })
    }
}

// --- send_text ---
pub struct SendText(pub Shared);
static SEND_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for SendText {
    fn name(&self) -> &str { "send_text" }
    fn schema(&self) -> &ToolSchema {
        schema(&SEND_SCHEMA, "send_text", "Type literal text into the app. Use \\n for Enter, \\t for Tab.", json!({"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let text = a["text"].as_str().unwrap_or_default().to_string();
        let bytes = text.replace("\\n", "\n").replace("\\r", "\r").replace("\\t", "\t");
        let mut s = self.0.lock().unwrap();
        s.session.write_bytes(bytes.as_bytes()).map_err(|e| ToolError::Exec(e.to_string()))?;
        s.steps.push(GenStep::Send(text));
        Ok(ToolResult { ok: true, content: json!({ "sent": true }), trace: None })
    }
}

// --- send_keys ---
pub struct SendKeys(pub Shared);
static KEYS_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for SendKeys {
    fn name(&self) -> &str { "send_keys" }
    fn schema(&self) -> &ToolSchema {
        schema(&KEYS_SCHEMA, "send_keys", "Press named keys (Enter, Tab, Esc, Up, Down, C-c, F1, single chars).", json!({"type":"object","properties":{"keys":{"type":"array","items":{"type":"string"}}},"required":["keys"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let keys: Vec<String> = a["keys"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let mut s = self.0.lock().unwrap();
        for k in &keys {
            let bytes = key_bytes(k).map_err(|e| ToolError::InvalidArgs { name: "send_keys".into(), reason: e })?;
            s.session.write_bytes(&bytes).map_err(|e| ToolError::Exec(e.to_string()))?;
        }
        s.steps.push(GenStep::SendKeys(keys));
        Ok(ToolResult { ok: true, content: json!({ "sent": true }), trace: None })
    }
}

// --- wait_for ---
pub struct WaitFor(pub Shared);
static WAIT_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for WaitFor {
    fn name(&self) -> &str { "wait_for" }
    fn schema(&self) -> &ToolSchema {
        schema(&WAIT_SCHEMA, "wait_for", "Wait until a substring appears on screen (up to timeout_ms, default 8000). Records a wait_for step.", json!({"type":"object","properties":{"text":{"type":"string"},"timeout_ms":{"type":"integer"}},"required":["text"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::ReadOnly }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let text = a["text"].as_str().unwrap_or_default().to_string();
        let timeout = Duration::from_millis(a["timeout_ms"].as_u64().unwrap_or(8000));
        let crit = Criterion::Substr(text.clone());
        let deadline = Instant::now() + timeout;
        loop {
            let hit = { eval_criterion(&self.0.lock().unwrap().grid(), &crit).is_ok() };
            if hit {
                self.0.lock().unwrap().steps.push(GenStep::WaitFor(text.clone()));
                return Ok(ToolResult { ok: true, content: json!({ "found": true }), trace: None });
            }
            if Instant::now() >= deadline {
                let screen = self.0.lock().unwrap().grid().text();
                return Ok(ToolResult { ok: false, content: json!({ "found": false, "screen": screen }), trace: None });
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

// --- snapshot ---
pub struct Snapshot(pub Shared);
static SNAP_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Snapshot {
    fn name(&self) -> &str { "snapshot" }
    fn schema(&self) -> &ToolSchema {
        schema(&SNAP_SCHEMA, "snapshot", "Capture the current screen as a golden snapshot for regression. Optional name.", json!({"type":"object","properties":{"name":{"type":"string"}}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let name = a["name"].as_str().map(String::from);
        let used = { self.0.lock().unwrap().capture_snapshot(name).map_err(|e| ToolError::Exec(e.to_string()))? };
        Ok(ToolResult { ok: true, content: json!({ "snapshot": used }), trace: None })
    }
}

// --- done ---
pub struct Done;
static DONE_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Done {
    fn name(&self) -> &str { "done" }
    fn schema(&self) -> &ToolSchema {
        schema(&DONE_SCHEMA, "done", "Call when the test scenario is fully driven and recorded. Ends the session.", json!({"type":"object","properties":{"summary":{"type":"string"}}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::ReadOnly }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let summary = a["summary"].as_str().unwrap_or("done").to_string();
        Ok(ToolResult { ok: true, content: json!({ "done": true, "summary": summary }), trace: None })
    }
}

// --- wait_idle ---
pub struct WaitIdle(pub Shared);
static WAIT_IDLE_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for WaitIdle {
    fn name(&self) -> &str { "wait_idle" }
    fn schema(&self) -> &ToolSchema {
        schema(&WAIT_IDLE_SCHEMA, "wait_idle", "Wait until the app stops producing output for quiet_ms (settle), then record a wait_idle step. Use after sending input to a slow/streaming app.", json!({"type":"object","properties":{"quiet_ms":{"type":"integer"},"timeout_ms":{"type":"integer"}}}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::ReadOnly }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let quiet_ms = a["quiet_ms"].as_u64().unwrap_or(500);
        let timeout_ms = a["timeout_ms"].as_u64().unwrap_or(8000);
        let quiet = Duration::from_millis(quiet_ms);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let idle = { self.0.lock().unwrap().session.idle_for() };
            if idle >= quiet {
                self.0.lock().unwrap().steps.push(GenStep::WaitIdleMs(quiet_ms));
                return Ok(ToolResult { ok: true, content: json!({ "idle": true }), trace: None });
            }
            if Instant::now() >= deadline {
                return Ok(ToolResult { ok: false, content: json!({ "idle": false }), trace: None });
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

// --- resize ---
pub struct Resize(pub Shared);
static RESIZE_SCHEMA: OnceLock<ToolSchema> = OnceLock::new();
#[async_trait]
impl Tool for Resize {
    fn name(&self) -> &str { "resize" }
    fn schema(&self) -> &ToolSchema {
        schema(&RESIZE_SCHEMA, "resize", "Resize the terminal to cols x rows and record a resize step.", json!({"type":"object","properties":{"cols":{"type":"integer"},"rows":{"type":"integer"}},"required":["cols","rows"]}))
    }
    fn risk(&self) -> ToolRisk { ToolRisk::Idempotent }
    async fn invoke(&self, a: serde_json::Value, _w: &mut World) -> Result<ToolResult, ToolError> {
        let cols = a["cols"].as_u64().unwrap_or(80) as u16;
        let rows = a["rows"].as_u64().unwrap_or(24) as u16;
        let mut s = self.0.lock().unwrap();
        s.session.resize(cols, rows).map_err(|e| ToolError::Exec(e.to_string()))?;
        s.steps.push(GenStep::Resize(cols, rows));
        Ok(ToolResult { ok: true, content: json!({ "resized": [cols, rows] }), trace: None })
    }
}

/// All driving tools sharing one session.
pub fn driving_tools(shared: &Shared) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ReadScreen(shared.clone())),
        Arc::new(SendText(shared.clone())),
        Arc::new(SendKeys(shared.clone())),
        Arc::new(WaitFor(shared.clone())),
        Arc::new(WaitIdle(shared.clone())),
        Arc::new(Resize(shared.clone())),
        Arc::new(Snapshot(shared.clone())),
        Arc::new(Done),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::session::AiSession;
    use crate::model::parse_file;
    use crate::session::PtySession;

    fn shared_for(cmd_yaml: &str, dir: &std::path::Path) -> Shared {
        let f = parse_file(cmd_yaml).unwrap();
        let sess = PtySession::spawn(&f).unwrap();
        Arc::new(Mutex::new(AiSession::new(sess, dir.join("gen.tui.snap"))))
    }

    #[tokio::test]
    async fn wait_for_and_snapshot_record_steps() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared_for("name: t\ncmd: [sh, -c, \"printf 'READY>'\"]\nsize: [20, 3]\nsteps: []\n", dir.path());
        let mut world = harness_context::default_world(dir.path());

        let wait = WaitFor(shared.clone());
        let r = wait.invoke(json!({ "text": "READY" }), &mut world).await.unwrap();
        assert!(r.ok, "should find READY");

        let snap = Snapshot(shared.clone());
        snap.invoke(json!({ "name": "main" }), &mut world).await.unwrap();

        let steps = &shared.lock().unwrap().steps;
        assert!(steps.iter().any(|s| matches!(s, GenStep::WaitFor(_))));
        assert!(steps.iter().any(|s| matches!(s, GenStep::Snapshot(_))));
        assert!(dir.path().join("gen.tui.snap/main.txt").exists());
    }

    #[tokio::test]
    async fn wait_idle_records_step() {
        let dir = tempfile::tempdir().unwrap();
        let shared = shared_for("name: t\ncmd: [sh, -c, \"printf hi; sleep 0.05\"]\nsize: [20, 3]\nsteps: []\n", dir.path());
        let mut world = harness_context::default_world(dir.path());

        let wait = WaitIdle(shared.clone());
        let r = wait.invoke(json!({ "quiet_ms": 100, "timeout_ms": 3000 }), &mut world).await.unwrap();
        assert!(r.ok, "should settle to idle");

        let steps = &shared.lock().unwrap().steps;
        assert!(steps.iter().any(|s| matches!(s, GenStep::WaitIdleMs(_))));
    }
}
