# testtui MCP Server Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add a `testtui mcp` subcommand that runs an MCP stdio server exposing testtui's PTY-driving, declarative-run, and AI (`gen`/`explore`) capabilities as tools an agent (Claude Code, Cursor, Codex) can call.

**Architecture:** Reuse the local `harness-rs-mcp` `McpServer`, which speaks MCP JSON-RPC over stdio and dispatches to `harness_core::Tool` impls. A new `src/mcp/` module holds a shared `Arc<Mutex<McpState>>` (an optional live `PtySession`), a set of interactive `Tool`s, and three wrapper `Tool`s over existing `runner`/`ai` code. Behind a `mcp` cargo feature that implies `ai`.

**Tech Stack:** `harness-rs-mcp` (path dep), plus the existing `ai`-feature stack (`harness-rs-core/-loop/-models/-context`, `tokio`, `async-trait`, `serde_json`, `serde_yaml`).

**Spec:** `docs/superpowers/specs/2026-07-05-testtui-mcp-design.md`

---

## Verified harness-rs-mcp API facts (authoritative)

- Dep: `harness-mcp = { package = "harness-rs-mcp", path = "../harness/crates/harness-mcp", optional = true }` → use path `harness_mcp`.
- Server:
  ```rust
  use harness_mcp::McpServer;
  McpServer::new(name, version)          // impl Into<String>, impl Into<String>
      .with_tools(Vec<Arc<dyn harness_core::Tool>>)   // also .with_tool(Arc<dyn Tool>)
      .serve_stdio(&mut harness_core::World).await -> anyhow::Result<()>;
  ```
- Unit-test entry: `server.handle_line(line: &str, &mut World).await -> JsonRpcResponse` where `resp.result: Option<serde_json::Value>` and `resp.error: Option<{ code, .. }>`.
- `tools/call` result JSON: `result["isError"]` (bool) and `result["content"][0]["text"]` (string) — the string is the tool's `ToolResult.content` rendered as text.
- JSON-RPC request lines used in tests:
  - `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}`
  - `{"jsonrpc":"2.0","id":2,"method":"tools/list"}`
  - `{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"<tool>","arguments":{...}}}`
- `Tool` trait (from the AI layer, unchanged): `name(&self) -> &str`, `schema(&self) -> &ToolSchema` (cache in `OnceLock`), `risk(&self) -> ToolRisk`, `async fn invoke(&self, args: serde_json::Value, world: &mut World) -> Result<ToolResult, ToolError>`. `ToolResult { ok, content: serde_json::Value, trace: Option<String> }`.
- **Concurrency rule:** never hold a `std::sync::MutexGuard` across `.await` (lock → copy → drop → `tokio::time::sleep`).

---

## File structure (new)

```
src/mcp/
├── mod.rs      # feature-gated: pub mod state/tools/wrap/serve
├── state.rs    # McpState + Shared + spawn_session() + screen_text()
├── tools.rs    # interactive Tool impls (spawn, read_screen, send_text, send_keys,
│               #   wait_for, wait_idle, assert_text, resize, snapshot, stop) + interactive_tools()
├── wrap.rs     # run_test / gen / explore Tool impls + wrapper_tools()
└── serve.rs    # all_tools() + run(snap_dir)
```
Modified: `Cargo.toml` (feature + dep), `src/cli.rs` (`Mcp` subcommand), `src/main.rs` (dispatch).

---

## Task M1: feature + McpState + spawn/read_screen/stop + serve + CLI

**Files:**
- Modify: `Cargo.toml`, `src/main.rs`, `src/cli.rs`
- Create: `src/mcp/mod.rs`, `src/mcp/state.rs`, `src/mcp/tools.rs`, `src/mcp/serve.rs`

- [ ] **Step 1: Cargo feature + dep**

In `Cargo.toml` add to `[dependencies]`:
```toml
harness-mcp = { package = "harness-rs-mcp", path = "../harness/crates/harness-mcp", optional = true }
```
Update `[features]`:
```toml
[features]
default = ["ai", "mcp"]
ai  = ["dep:harness-core", "dep:harness-loop", "dep:harness-models", "dep:harness-context", "dep:tokio", "dep:async-trait"]
mcp = ["ai", "dep:harness-mcp"]
```

- [ ] **Step 2: McpState**

`src/mcp/state.rs`:
```rust
use crate::model::parse_file;
use crate::screen::Grid;
use crate::session::PtySession;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// One live TUI at a time, shared across all interactive MCP tools.
pub struct McpState {
    pub session: Option<PtySession>,
    pub size: [u16; 2],
    pub snap_dir: PathBuf,
    pub snap_n: usize,
}

pub type Shared = Arc<Mutex<McpState>>;

impl McpState {
    pub fn new(snap_dir: PathBuf) -> Self {
        McpState { session: None, size: [80, 24], snap_dir, snap_n: 0 }
    }

    pub fn grid(&self) -> Option<Grid> {
        self.session.as_ref().map(|s| s.grid())
    }

    pub fn screen_text(&self) -> String {
        match &self.session {
            Some(s) => s.grid().text(),
            None => "(no session — call spawn first)".to_string(),
        }
    }

    /// Spawn `cmd` in a fresh PTY, replacing any running session.
    pub fn spawn_session(&mut self, cmd: &[String], size: [u16; 2], env: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        if cmd.is_empty() {
            return Err("cmd must be a non-empty command".into());
        }
        let env_obj: serde_json::Value = json!(env);
        let doc = json!({ "name": "mcp", "cmd": cmd, "size": size, "env": env_obj, "steps": [] });
        let yaml = serde_yaml::to_string(&doc).map_err(|e| e.to_string())?;
        let tf = parse_file(&yaml).map_err(|e| e.to_string())?;
        let sess = PtySession::spawn(&tf).map_err(|e| e.to_string())?;
        self.session = Some(sess); // dropping the old one kills it
        self.size = size;
        Ok(())
    }
}
```

- [ ] **Step 3: A schema helper + spawn / read_screen / stop tools**

`src/mcp/tools.rs`:
```rust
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
```

- [ ] **Step 4: serve glue**

`src/mcp/serve.rs`:
```rust
use crate::mcp::state::{McpState, Shared};
use crate::mcp::tools::interactive_tools;
use harness_core::Tool;
use harness_mcp::McpServer;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// All tools the server exposes (wrappers added in Task M3).
pub fn all_tools(shared: &Shared) -> Vec<Arc<dyn Tool>> {
    interactive_tools(shared)
}

pub async fn run(snap_dir: PathBuf) -> anyhow::Result<()> {
    let shared: Shared = Arc::new(Mutex::new(McpState::new(snap_dir)));
    let mut world = harness_context::default_world(std::env::current_dir()?);
    McpServer::new("testtui-mcp", env!("CARGO_PKG_VERSION"))
        .with_tools(all_tools(&shared))
        .serve_stdio(&mut world)
        .await
}
```

`src/mcp/mod.rs`:
```rust
pub mod serve;
pub mod state;
pub mod tools;
```

- [ ] **Step 5: Wire module + CLI + dispatch**

In `src/main.rs`, near other module decls:
```rust
#[cfg(feature = "mcp")]
mod mcp;
```
In `src/cli.rs` `Command` enum:
```rust
    /// (mcp) Run an MCP stdio server exposing testtui to agents.
    #[cfg(feature = "mcp")]
    Mcp(McpArgs),
```
Args:
```rust
#[cfg(feature = "mcp")]
#[derive(Parser)]
pub struct McpArgs {
    /// Directory where the `snapshot` tool writes goldens.
    #[arg(long, default_value = ".testtui-mcp-snap")]
    pub snap_dir: String,
}
```
In `src/main.rs` match:
```rust
        #[cfg(feature = "mcp")]
        Command::Mcp(args) => {
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
            if let Err(e) = rt.block_on(mcp::serve::run(std::path::PathBuf::from(&args.snap_dir))) {
                eprintln!("mcp server error: {e}");
                std::process::exit(1);
            }
        }
```

- [ ] **Step 6: JSON-RPC unit tests**

Append to `src/mcp/serve.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> (McpServer, Shared) {
        let shared: Shared = Arc::new(Mutex::new(McpState::new(std::env::temp_dir().join("testtui-mcp-test"))));
        let s = McpServer::new("testtui-mcp", "test").with_tools(all_tools(&shared));
        (s, shared)
    }

    #[tokio::test]
    async fn initialize_and_list() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        let init = s.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#, &mut world).await;
        assert_eq!(init.result.unwrap()["serverInfo"]["name"], "testtui-mcp");

        let list = s.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#, &mut world).await;
        let names: Vec<String> = list.result.unwrap()["tools"].as_array().unwrap()
            .iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        assert!(names.contains(&"spawn".to_string()));
        assert!(names.contains(&"read_screen".to_string()));
        assert!(names.contains(&"stop".to_string()));
    }

    #[tokio::test]
    async fn spawn_then_read_screen() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        let spawn = s.handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"spawn","arguments":{"cmd":["sh","-c","printf READY>"],"size":[20,3]}}}"#, &mut world).await;
        assert!(spawn.error.is_none(), "{:?}", spawn.error);
        let text = spawn.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("READY"), "spawn screen: {text}");

        let read = s.handle_line(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"read_screen","arguments":{}}}"#, &mut world).await;
        let text2 = read.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text2.contains("READY"), "read screen: {text2}");
    }
}
```

- [ ] **Step 7: Build + test**

Run: `cargo build` (mcp on) and `cargo build --no-default-features` (core only) — both compile.
Run: `cargo test mcp::` — both tests pass (spawn a real `sh`, no network).
Run: `cargo test` — full suite still passes.
Run: `cargo run -- mcp --help` — prints the mcp help (exit 0). `cargo run -- --help` lists `mcp`.

- [ ] **Step 8: Commit**
```bash
git add Cargo.toml src/main.rs src/cli.rs src/mcp/
git commit -m "feat(mcp): MCP stdio server skeleton — spawn/read_screen/stop"
```

---

## Task M2: remaining interactive tools

**Files:**
- Modify: `src/mcp/tools.rs`

- [ ] **Step 1: Add send_text, send_keys, wait_for, wait_idle, assert_text, resize, snapshot**

Insert into `src/mcp/tools.rs` (before `interactive_tools`), reusing existing modules:
```rust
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
```

- [ ] **Step 2: Register them**

Replace `interactive_tools` body with:
```rust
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
```

- [ ] **Step 3: Test the new path via JSON-RPC**

Append to `src/mcp/serve.rs` tests module:
```rust
    #[tokio::test]
    async fn drive_flow_send_and_wait() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        // a fixture that echoes what you type after a prompt
        s.handle_line(r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"spawn","arguments":{"cmd":["sh","-c","printf 'NAME> '; read n; printf 'HELLO %s' \"$n\""],"size":[30,3]}}}"#, &mut world).await;
        s.handle_line(r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"wait_for","arguments":{"text":"NAME"}}}"#, &mut world).await;
        s.handle_line(r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"send_text","arguments":{"text":"bob\n"}}}"#, &mut world).await;
        let w = s.handle_line(r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"wait_for","arguments":{"text":"HELLO"}}}"#, &mut world).await;
        let text = w.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("HELLO bob"), "final screen: {text}");
    }
```

- [ ] **Step 4: Build + test**

Run: `cargo test mcp::` — all 3 pass. `cargo test` — full suite passes. `cargo build --no-default-features` compiles.

- [ ] **Step 5: Commit**
```bash
git add src/mcp/tools.rs src/mcp/serve.rs
git commit -m "feat(mcp): full interactive tool set (send/wait/assert/resize/snapshot)"
```

---

## Task M3: wrapper tools (run_test / gen / explore)

**Files:**
- Create: `src/mcp/wrap.rs`
- Modify: `src/mcp/mod.rs`, `src/mcp/serve.rs`

- [ ] **Step 1: Wrapper tools**

`src/mcp/wrap.rs`:
```rust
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
        Ok(ToolResult { ok: true, content: serde_json::to_value(&out).unwrap_or(json!({})), trace: None })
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
        let path = gen(&cfg, params).await.map_err(|e| ToolError::Exec(e))?;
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
        let path = explore(&cfg, params).await.map_err(|e| ToolError::Exec(e))?;
        let findings = std::fs::read_to_string(&path).unwrap_or_default();
        Ok(ToolResult { ok: true, content: json!({ "path": path.display().to_string(), "findings": findings }), trace: None })
    }
}

pub fn wrapper_tools() -> Vec<Arc<dyn Tool>> {
    vec![Arc::new(RunTest), Arc::new(Gen), Arc::new(Explore)]
}
```

Note: `run_test` uses `tempfile`, currently a dev-dependency. Move it to a normal dependency guarded by the `mcp` feature: in `Cargo.toml` add under `[dependencies]`:
```toml
tempfile = { version = "3", optional = true }
```
and add `"dep:tempfile"` to the `mcp` feature list. (Keep the existing `tempfile` under `[dev-dependencies]` too — that's fine, or remove the dev one since the dep now covers tests.)

- [ ] **Step 2: Register wrappers**

In `src/mcp/mod.rs` add `pub mod wrap;`.
In `src/mcp/serve.rs`, update `all_tools`:
```rust
pub fn all_tools(shared: &Shared) -> Vec<Arc<dyn Tool>> {
    let mut v = interactive_tools(shared);
    v.extend(crate::mcp::wrap::wrapper_tools());
    v
}
```

- [ ] **Step 3: Test run_test via JSON-RPC (no network)**

Append to `src/mcp/serve.rs` tests:
```rust
    #[tokio::test]
    async fn run_test_inline_yaml_passes() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        let req = r#"{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"run_test","arguments":{"yaml":"name: t\ncmd: [sh, -c, \"printf ready\"]\nsteps:\n  - wait_for: \"ready\"\n  - expect_exit: 0\n"}}}"#;
        let resp = s.handle_line(req, &mut world).await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
        let text = resp.result.unwrap()["content"][0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("Passed"), "run_test result: {text}");
    }

    #[tokio::test]
    async fn tools_list_includes_wrappers() {
        let mut world = harness_context::default_world(".");
        let (s, _sh) = server();
        let list = s.handle_line(r#"{"jsonrpc":"2.0","id":21,"method":"tools/list"}"#, &mut world).await;
        let names: Vec<String> = list.result.unwrap()["tools"].as_array().unwrap()
            .iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        for n in ["run_test", "gen", "explore"] {
            assert!(names.contains(&n.to_string()), "missing {n}");
        }
    }
```

- [ ] **Step 4: Build + test**

Run: `cargo test mcp::` — all 5 pass. `cargo test` — full suite passes. `cargo build --no-default-features` compiles.

- [ ] **Step 5: Commit**
```bash
git add src/mcp/wrap.rs src/mcp/mod.rs src/mcp/serve.rs Cargo.toml
git commit -m "feat(mcp): run_test/gen/explore wrapper tools"
```

---

## Task M4: README with usage + MCP install

**Files:**
- Create: `README.md`

- [ ] **Step 1: Write the README**

`README.md`:
```markdown
# testtui

Test terminal apps — TUIs, plain CLIs, and agentic CLIs (cap, Claude Code, Codex, opencode) — by
running them in a real PTY, emulating a VT100 terminal, and asserting on the rendered screen from
declarative YAML. Optional AI layer (built on harness-rs) generates and explores tests for you, and
an MCP server exposes it all to coding agents.

## Install

    cargo install --path .        # or: cargo build --release  → target/release/testtui

## Run declarative tests

Write `login.tui.yaml`:

    name: login
    cmd: [myapp, --tui]
    size: [80, 24]
    steps:
      - wait_for: "Username"
      - send: "admin\t"
      - send: "secret\n"
      - wait_for: "Dashboard"
      - assert_style: { text: "OK", fg: green, bold: true }
      - snapshot: dashboard
      - expect_exit: 0

    testtui run login.tui.yaml          # run one file
    testtui run tests/                  # run a directory (**/*.tui.yaml)
    testtui run tests/ -u               # update snapshots
    testtui run tests/ --format json --jobs 4

Exit codes: 0 pass · 1 assertion failed · 2 config error.

Key step types: `wait_for` (text/regex, `line`/`region` scoped), `send`, `send_keys`,
`assert_text`/`assert_style`/`assert_cursor`, `snapshot` (with `region` + `mask`), `wait_idle`,
`resize`, `expect_exit`. For non-deterministic apps, snapshot a fixed `region` and `mask` volatile
text.

## AI layer

Set a provider endpoint, then:

    export HARNESS_BASE_URL="https://dashscope.aliyuncs.com/compatible-mode/v1"
    export HARNESS_MODEL="deepseek-v4-flash"
    export DASHSCOPE_API_KEY="…"

    testtui gen --provider dashscope --name login -- myapp --tui   # write a replayable test
    testtui gen --provider dashscope --goal "wrong password" -- myapp --tui
    testtui explore --provider dashscope -- myapp --tui            # bug-hunt → findings.md
    testtui run tests/ --heal --provider dashscope                 # triage snapshot failures

Generated tests are plain YAML — replaying them needs no model.

## MCP server

Expose testtui to an agent (Claude Code, Cursor, Codex):

    claude mcp add testtui -- testtui mcp

Tools: `spawn`, `read_screen`, `send_text`, `send_keys`, `wait_for`, `wait_idle`, `assert_text`,
`resize`, `snapshot`, `stop` (drive a live TUI), plus `run_test`, `gen`, `explore`.

## Build without AI/MCP

    cargo build --no-default-features   # deterministic core only, no model/MCP deps
```

- [ ] **Step 2: Commit**
```bash
git add README.md
git commit -m "docs: README with usage, AI layer, MCP install"
```

---

## Self-review notes (addressed)

- **Spec coverage:** interactive tools (M1 spawn/read/stop, M2 send/wait/assert/resize/snapshot), wrappers run_test/gen/explore (M3), serve+CLI (M1), feature gating with `--no-default-features` verified (every task), JSON-RPC tests via `handle_line` (M1/M2/M3), README/install (M4). No-session → `ToolError` not panic (M2 tools). Secret hygiene: provider key only via env/args (M3 reuses `resolve`).
- **Reused, not rebuilt:** `PtySession`, `Grid`, `keys::key_bytes`, `matcher::eval_criterion`, `model::parse_file`, `runner::run_file`, `ai::gen::gen`, `ai::explore::explore`, `ai::provider::resolve` — all consumed, none duplicated.
- **Type consistency:** `McpState`/`Shared`, `interactive_tools`/`wrapper_tools`/`all_tools`, `mk_schema`, and the harness `Tool`/`ToolResult`/`ToolError` shapes are used identically across tasks. `GenParams`/`ExploreParams` field names match the AI-layer definitions.
- **Concurrency:** every interactive tool locks in a narrow scope and drops the guard before `tokio::time::sleep().await` (no guard across await).
- **Not built (out of scope):** SSE/HTTP transport, auth, changes to the core/AI commands beyond wrappers.
```