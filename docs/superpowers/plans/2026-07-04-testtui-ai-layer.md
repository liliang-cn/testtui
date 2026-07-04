# testtui AI Layer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add an optional `ai` feature to `testtui` that uses the local `harness-rs` agent framework to (1) generate `.tui.yaml` tests by driving a real TUI, (2) generate a test toward a natural-language goal, (3) explore a TUI for bugs, and (4) triage failing snapshots (intended change vs. regression).

**Architecture:** The deterministic core (`PtySession` + `Grid`) is reused as-is. A small set of manual `harness_core::Tool` impls share one `Arc<Mutex<AiSession>>` (a live `PtySession` plus a recorder). An `AgentLoop` (DeepSeek/OpenAI-compatible model) drives those tools; each tool call is recorded, and the recorded sequence is transcribed into deterministic YAML — the LLM authors tests, it is never needed to replay them. Everything is behind a default-on `ai` cargo feature so the core keeps zero model deps.

**Tech Stack:** `harness-rs-core/-loop/-models/-context` (path deps to `../harness/crates`), `tokio`, `async-trait`, `serde_json`, `serde_yaml`. Provider default: DeepSeek-compatible; test endpoint is aliyun DashScope (`deepseek-v4-flash`).

**Spec:** `docs/superpowers/specs/2026-07-04-testtui-cli-design.md` §8/§10 (AI layer + seam).

---

## Verified harness-rs API facts (authoritative — use exactly these)

- **Deps (path, from outside the harness workspace):**
  ```toml
  harness-core    = { package = "harness-rs-core",    path = "../harness/crates/harness-core" }
  harness-loop    = { package = "harness-rs-loop",    path = "../harness/crates/harness-loop" }
  harness-models  = { package = "harness-rs-models",  path = "../harness/crates/harness-models" }
  harness-context = { package = "harness-rs-context", path = "../harness/crates/harness-context" }
  ```
  Use paths `harness_core`, `harness_loop`, `harness_models`, `harness_context`.
- **Model:** `harness_models::OpenAiCompat::with_key(base_url, model, key)`; request URL is `{base_url}/chat/completions`. Wrap for the loop: `AgentLoop::new(harness_core::DynModel(std::sync::Arc::new(model)))` → loop type `AgentLoop<DynModel>`. (`OpenAiCompat` also impls `Model` directly, but use `DynModel` so the provider is swappable.)
- **Loop:** `harness_loop::AgentLoop::new(model).with_tool(Arc<dyn Tool>).with_streaming(false)`; run: `loop_.run_with_max_iters(task, &mut world, max_iters).await? -> harness_loop::Outcome`. `Outcome::Done { text: Option<String>, .. }` / `Outcome::BudgetExhausted { last_text: Option<String>, .. }` (both `#[non_exhaustive]` — destructure with `..`).
- **Task:** `harness_core::Task { description: String, source: Option<String>, deadline: Option<i64> }` (struct literal, no `::new`).
- **World:** `harness_context::default_world(path) -> harness_core::World`; `run` takes `&mut World`.
- **Tool trait** (`harness_core`): 
  ```rust
  #[async_trait::async_trait]
  pub trait Tool: Send + Sync + 'static {
      fn name(&self) -> &str;
      fn schema(&self) -> &ToolSchema;                 // return a cached &ref (OnceLock)
      fn risk(&self) -> ToolRisk;                       // ReadOnly | Idempotent | Destructive | Network
      async fn invoke(&self, args: serde_json::Value, world: &mut World)
          -> Result<ToolResult, ToolError>;
  }
  // ToolSchema { name: String, description: String, input: serde_json::Value /*JSON Schema*/ }
  // ToolResult { ok: bool, content: serde_json::Value, trace: Option<String> }
  // ToolError variants: NotFound{name}, InvalidArgs{name,reason}, Exec(String), Permission(String)
  ```
- **Async:** everything is async; the binary needs a tokio runtime for AI subcommands only.
- **Gotcha:** never hold a `std::sync::MutexGuard` across an `.await`. In poll loops: lock → read/copy → drop guard → `tokio::time::sleep`.

---

## File structure (new)

```
src/ai/
├── mod.rs        # feature-gated: pub use of gen/explore/heal entry fns; shared re-exports
├── provider.rs   # AiConfig + build_model() -> Arc<dyn harness_core::Model>
├── record.rs     # GenStep enum + steps_to_yaml() (pure; no PTY)  ← unit-tested
├── session.rs    # AiSession { session: PtySession, steps: Vec<GenStep>, snap_dir, snap_n }
├── tools.rs      # SendTextTool, SendKeysTool, WaitForTool, ReadScreenTool, SnapshotTool, ResizeTool, DoneTool
├── agent.rs      # build_loop(model, tools) + system prompts + run helpers
├── gen.rs        # `gen` / `gen --goal`: drive → transcribe → validate
├── explore.rs    # `explore`: bug-hunt → findings.md
└── heal.rs       # snapshot triage (intended vs regression)
```

Core files touched: `Cargo.toml` (feature + optional deps), `src/main.rs` (feature-gated `mod ai;` + tokio runtime dispatch for AI subcommands), `src/cli.rs` (feature-gated `Gen`/`Explore` subcommands + `--heal` flag).

---

## Task A1: `ai` cargo feature + provider

**Files:**
- Modify: `Cargo.toml`
- Create: `src/ai/mod.rs`, `src/ai/provider.rs`
- Modify: `src/main.rs`

- [ ] **Step 1: Add the feature + optional deps to `Cargo.toml`**

Add to `[dependencies]` (optional):
```toml
harness-core    = { package = "harness-rs-core",    path = "../harness/crates/harness-core",    optional = true }
harness-loop    = { package = "harness-rs-loop",    path = "../harness/crates/harness-loop",    optional = true }
harness-models  = { package = "harness-rs-models",  path = "../harness/crates/harness-models",  optional = true }
harness-context = { package = "harness-rs-context", path = "../harness/crates/harness-context", optional = true }
tokio       = { version = "1", features = ["macros", "rt-multi-thread", "time"], optional = true }
async-trait = { version = "0.1", optional = true }
```
Add a features table:
```toml
[features]
default = ["ai"]
ai = ["dep:harness-core", "dep:harness-loop", "dep:harness-models", "dep:harness-context", "dep:tokio", "dep:async-trait"]
```

- [ ] **Step 2: Provider config + builder with a failing test**

`src/ai/provider.rs`:
```rust
use std::sync::Arc;

/// Resolved model endpoint. `provider` picks defaults; explicit fields/env override.
#[derive(Debug, Clone)]
pub struct AiConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

/// Resolve config from explicit CLI values (each optional) falling back to env.
/// Precedence for each field: explicit arg > provider-specific env > provider default.
/// Provider default is DeepSeek. Errors if no API key is found.
pub fn resolve(
    provider: Option<&str>,
    base_url: Option<&str>,
    model: Option<&str>,
) -> Result<AiConfig, String> {
    let provider = provider
        .map(str::to_string)
        .or_else(|| std::env::var("TESTTUI_PROVIDER").ok())
        .unwrap_or_else(|| "deepseek".to_string());

    let (def_base, def_model, key_envs): (&str, &str, &[&str]) = match provider.as_str() {
        "deepseek" => ("https://api.deepseek.com", "deepseek-chat", &["DEEPSEEK_API_KEY", "HARNESS_API_KEY"]),
        "openai" => ("https://api.openai.com/v1", "gpt-4o-mini", &["OPENAI_API_KEY", "HARNESS_API_KEY"]),
        "dashscope" => ("https://dashscope.aliyuncs.com/compatible-mode/v1", "deepseek-v4-flash", &["DASHSCOPE_API_KEY", "HARNESS_API_KEY"]),
        "ollama" => ("http://localhost:11434/v1", "qwen2.5-coder:7b", &["OLLAMA_API_KEY"]),
        other => return Err(format!("unknown provider {other:?} (use deepseek|openai|dashscope|ollama)")),
    };

    let base = base_url.map(str::to_string)
        .or_else(|| std::env::var("HARNESS_BASE_URL").ok())
        .unwrap_or_else(|| def_base.to_string());
    let model = model.map(str::to_string)
        .or_else(|| std::env::var("HARNESS_MODEL").ok())
        .unwrap_or_else(|| def_model.to_string());
    let key = key_envs.iter().find_map(|e| std::env::var(e).ok())
        .or_else(|| if provider == "ollama" { Some("ollama".to_string()) } else { None })
        .ok_or_else(|| format!("no API key: set one of {key_envs:?}"))?;

    Ok(AiConfig { base_url: base, model, api_key: key })
}

#[cfg(feature = "ai")]
pub fn build_model(cfg: &AiConfig) -> Arc<dyn harness_core::Model> {
    Arc::new(harness_models::OpenAiCompat::with_key(
        cfg.base_url.clone(), cfg.model.clone(), cfg.api_key.clone(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashscope_defaults() {
        // no explicit base/model; force the dashscope provider; supply a key via env
        std::env::set_var("DASHSCOPE_API_KEY", "k");
        let c = resolve(Some("dashscope"), None, None).unwrap();
        assert_eq!(c.base_url, "https://dashscope.aliyuncs.com/compatible-mode/v1");
        assert_eq!(c.model, "deepseek-v4-flash");
        assert_eq!(c.api_key, "k");
        std::env::remove_var("DASHSCOPE_API_KEY");
    }

    #[test]
    fn explicit_overrides_win() {
        std::env::set_var("DEEPSEEK_API_KEY", "k2");
        let c = resolve(Some("deepseek"), Some("http://x/v1"), Some("m")).unwrap();
        assert_eq!(c.base_url, "http://x/v1");
        assert_eq!(c.model, "m");
        std::env::remove_var("DEEPSEEK_API_KEY");
    }

    #[test]
    fn missing_key_errors() {
        // ensure no fallback keys are set in the test env for a fresh provider
        std::env::remove_var("OPENAI_API_KEY");
        std::env::remove_var("HARNESS_API_KEY");
        assert!(resolve(Some("openai"), None, None).is_err());
    }
}
```

`src/ai/mod.rs`:
```rust
pub mod provider;
```

- [ ] **Step 3: Feature-gate the module in `main.rs`**

Add near the other `mod` lines in `src/main.rs`:
```rust
#[cfg(feature = "ai")]
mod ai;
```

- [ ] **Step 4: Run tests (both feature states)**

Run: `cargo test ai::provider::`
Expected: 3 pass.
Run: `cargo build --no-default-features` then `cargo build` — both compile (the core must still build without `ai`).

- [ ] **Step 5: Commit**
```bash
git add Cargo.toml src/ai/mod.rs src/ai/provider.rs src/main.rs
git commit -m "feat(ai): ai cargo feature + provider resolution"
```

---

## Task A2: Recorder → YAML (pure)

**Files:**
- Create: `src/ai/record.rs`
- Modify: `src/ai/mod.rs`

- [ ] **Step 1: Define GenStep + steps_to_yaml with a failing test**

`src/ai/record.rs`:
```rust
use serde_json::{json, Value};

/// One recorded action the agent performed while driving the TUI.
#[derive(Debug, Clone, PartialEq)]
pub enum GenStep {
    WaitFor(String),
    WaitForRegex(String),
    Send(String),
    SendKeys(Vec<String>),
    WaitIdleMs(u64),
    Snapshot(String),
    Resize(u16, u16),
    ExpectExit(i32),
}

fn step_value(s: &GenStep) -> Value {
    match s {
        GenStep::WaitFor(t) => json!({ "wait_for": t }),
        GenStep::WaitForRegex(r) => json!({ "wait_for": { "regex": r } }),
        GenStep::Send(t) => json!({ "send": t }),
        GenStep::SendKeys(k) => json!({ "send_keys": k }),
        GenStep::WaitIdleMs(ms) => json!({ "wait_idle": format!("{ms}ms") }),
        GenStep::Snapshot(n) => json!({ "snapshot": n }),
        GenStep::Resize(c, r) => json!({ "resize": [c, r] }),
        GenStep::ExpectExit(c) => json!({ "expect_exit": c }),
    }
}

/// Build a complete .tui.yaml document from recorded steps.
pub fn steps_to_yaml(name: &str, cmd: &[String], size: [u16; 2], steps: &[GenStep]) -> String {
    let doc = json!({
        "name": name,
        "cmd": cmd,
        "size": size,
        "default_timeout": "10s",
        "steps": steps.iter().map(step_value).collect::<Vec<_>>(),
    });
    // serde_yaml renders the single-key step maps exactly as our parser expects.
    let mut header = String::from("# generated by `testtui gen`\n");
    header.push_str(&serde_yaml::to_string(&doc).expect("yaml"));
    header
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_file;

    #[test]
    fn yaml_round_trips_through_parser() {
        let steps = vec![
            GenStep::WaitFor("Username".into()),
            GenStep::Send("admin\\t".into()),
            GenStep::SendKeys(vec!["Enter".into()]),
            GenStep::WaitIdleMs(500),
            GenStep::Snapshot("main".into()),
            GenStep::ExpectExit(0),
        ];
        let yaml = steps_to_yaml("login", &["myapp".into(), "--tui".into()], [80, 24], &steps);
        let parsed = parse_file(&yaml).expect("must parse");
        assert_eq!(parsed.name, "login");
        assert_eq!(parsed.cmd.argv(), vec!["myapp", "--tui"]);
        assert_eq!(parsed.steps.len(), 6);
    }
}
```

Append to `src/ai/mod.rs`:
```rust
pub mod record;
```

- [ ] **Step 2: Run test**

Run: `cargo test ai::record::`
Expected: PASS (proves generated YAML is always runnable by the deterministic core).

- [ ] **Step 3: Commit**
```bash
git add src/ai/record.rs src/ai/mod.rs
git commit -m "feat(ai): recorder GenStep -> validated YAML"
```

---

## Task A3: Shared session + PTY tools

**Files:**
- Create: `src/ai/session.rs`, `src/ai/tools.rs`
- Modify: `src/ai/mod.rs`

- [ ] **Step 1: The shared AiSession**

`src/ai/session.rs`:
```rust
use crate::ai::record::GenStep;
use crate::screen::Grid;
use crate::session::PtySession;
use std::path::PathBuf;

/// Live PTY plus the recording of what the agent did, shared across all tools.
pub struct AiSession {
    pub session: PtySession,
    pub steps: Vec<GenStep>,
    pub snap_dir: PathBuf,   // where snapshot goldens are written during gen
    pub snap_n: usize,       // auto-name counter
}

impl AiSession {
    pub fn new(session: PtySession, snap_dir: PathBuf) -> Self {
        AiSession { session, steps: Vec::new(), snap_dir, snap_n: 0 }
    }

    pub fn grid(&self) -> Grid {
        self.session.grid()
    }

    /// Write the current screen (plain text, `|line|` delimited) to a golden and
    /// record a Snapshot step. Returns the snapshot name used.
    pub fn capture_snapshot(&mut self, name: Option<String>) -> std::io::Result<String> {
        let name = name.unwrap_or_else(|| {
            self.snap_n += 1;
            format!("snap{}", self.snap_n)
        });
        let body: Vec<String> = self.grid().text().lines().map(|l| format!("|{l}|")).collect();
        std::fs::create_dir_all(&self.snap_dir)?;
        std::fs::write(self.snap_dir.join(format!("{name}.txt")), body.join("\n") + "\n")?;
        self.steps.push(GenStep::Snapshot(name.clone()));
        Ok(name)
    }
}
```

- [ ] **Step 2: The tools (manual `Tool` impls sharing `Arc<Mutex<AiSession>>`)**

`src/ai/tools.rs`:
```rust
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
pub struct Done(pub Shared);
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

/// All driving tools sharing one session.
pub fn driving_tools(shared: &Shared) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ReadScreen(shared.clone())),
        Arc::new(SendText(shared.clone())),
        Arc::new(SendKeys(shared.clone())),
        Arc::new(WaitFor(shared.clone())),
        Arc::new(Snapshot(shared.clone())),
        Arc::new(Done(shared.clone())),
    ]
}
```

Append to `src/ai/mod.rs`:
```rust
pub mod session;
pub mod tools;
```

- [ ] **Step 3: Compile check + a tool unit test with a real PTY**

Append to `src/ai/tools.rs`:
```rust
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
}
```
Add `tokio = { ... , features = [..., "macros"] }` already includes `macros` (from Task A1) so `#[tokio::test]` works.

Run: `cargo test ai::tools::`
Expected: PASS (spawns real `sh`).

- [ ] **Step 4: Commit**
```bash
git add src/ai/session.rs src/ai/tools.rs src/ai/mod.rs
git commit -m "feat(ai): shared AiSession + PTY-driving harness tools"
```

---

## Task A4: Agent assembly + `gen` command

**Files:**
- Create: `src/ai/agent.rs`, `src/ai/gen.rs`
- Modify: `src/ai/mod.rs`, `src/cli.rs`, `src/main.rs`

- [ ] **Step 1: Agent assembly**

`src/ai/agent.rs`:
```rust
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
         You have tools: read_screen, wait_for(text), send_text(text), send_keys(keys), snapshot(name), done(summary).\n\
         Workflow:\n\
         1. read_screen to see the initial UI.\n\
         2. Before sending input that expects a reaction, call wait_for on a STABLE label that proves the UI is ready (never wait_for volatile model output).\n\
         3. Drive a short, meaningful path through the UI with send_text / send_keys.\n\
         4. After the UI settles at an interesting state, call snapshot to capture a regression golden.\n\
         5. Keep it SHORT (a handful of steps). When the scenario is captured, call done.\n\
         Every tool call is recorded verbatim as a test step, so only take actions you want in the test."
    );
    if let Some(g) = goal {
        p.push_str(&format!("\n\nSpecific goal for this test: {g}"));
    }
    p
}
```

- [ ] **Step 2: `gen` orchestration**

`src/ai/gen.rs`:
```rust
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
```

Append to `src/ai/mod.rs`:
```rust
pub mod agent;
pub mod gen;
```

- [ ] **Step 3: CLI subcommand + tokio dispatch**

In `src/cli.rs`, add to the `Command` enum (feature-gated):
```rust
    /// (ai) Generate a .tui.yaml test by driving a real TUI with an LLM agent.
    #[cfg(feature = "ai")]
    Gen(GenArgs),
```
And the args struct:
```rust
#[cfg(feature = "ai")]
#[derive(Parser)]
pub struct GenArgs {
    /// Command to launch (everything after `--`), e.g. -- myapp --tui
    #[arg(last = true, required = true)]
    pub cmd: Vec<String>,
    /// Natural-language goal to steer generation.
    #[arg(long)]
    pub goal: Option<String>,
    /// Test name (file becomes <name>.tui.yaml).
    #[arg(long, default_value = "generated")]
    pub name: String,
    /// Output directory.
    #[arg(long, default_value = "tests")]
    pub out: String,
    /// Terminal size cols,rows.
    #[arg(long, default_value = "80,24")]
    pub size: String,
    /// Max agent steps (cost guard).
    #[arg(long, default_value_t = 20)]
    pub max_steps: u32,
    /// Provider (deepseek|openai|dashscope|ollama).
    #[arg(long)]
    pub provider: Option<String>,
    /// Model name override.
    #[arg(long)]
    pub model: Option<String>,
    /// Base URL override.
    #[arg(long)]
    pub base_url: Option<String>,
}
```

In `src/main.rs`, handle the new subcommand. Add a helper to parse `"80,24"`:
```rust
#[cfg(feature = "ai")]
fn parse_size(s: &str) -> [u16; 2] {
    let mut it = s.split(',').filter_map(|x| x.trim().parse().ok());
    [it.next().unwrap_or(80), it.next().unwrap_or(24)]
}
```
And in the `match cli.command`:
```rust
        #[cfg(feature = "ai")]
        Command::Gen(args) => {
            let cfg = match ai::provider::resolve(args.provider.as_deref(), args.base_url.as_deref(), args.model.as_deref()) {
                Ok(c) => c,
                Err(e) => { eprintln!("config error: {e}"); std::process::exit(2); }
            };
            let params = ai::gen::GenParams {
                cmd: args.cmd.clone(),
                size: parse_size(&args.size),
                goal: args.goal.clone(),
                name: args.name.clone(),
                out_dir: std::path::PathBuf::from(&args.out),
                max_steps: args.max_steps,
            };
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
            match rt.block_on(ai::gen::gen(&cfg, params)) {
                Ok(path) => {
                    println!("wrote {}", path.display());
                    println!("{}", ai::gen::dry_run(&path));
                }
                Err(e) => { eprintln!("gen failed: {e}"); std::process::exit(1); }
            }
        }
```

- [ ] **Step 4: Build**

Run: `cargo build`
Expected: compiles with `ai` on. Also `cargo build --no-default-features` still compiles (core only).

- [ ] **Step 5: Real end-to-end smoke test (manual, not CI)**

Build a tiny interactive fixture first:
```bash
cat > /tmp/miniprompt.sh <<'EOF'
#!/bin/sh
printf 'Enter your name: '
read name
printf '\nHello, %s! Press q to quit.\n' "$name"
while :; do
  c=$(dd bs=1 count=1 2>/dev/null)
  [ "$c" = "q" ] && break
done
EOF
```
Run gen against it with the aliyun endpoint (key via env, NOT committed):
```bash
export HARNESS_BASE_URL="https://dashscope.aliyuncs.com/compatible-mode/v1"
export HARNESS_MODEL="deepseek-v4-flash"
export DASHSCOPE_API_KEY="<the-key>"
cargo run -- gen --provider dashscope --name miniprompt --out /tmp/gen -- sh /tmp/miniprompt.sh
```
Expected: prints `wrote /tmp/gen/miniprompt.tui.yaml` and a `dry-run status: ...` line. Open the YAML and confirm it has `wait_for`/`send_*`/`snapshot` steps. Paste the file contents in the report. (Non-deterministic; if the agent produced too few steps, re-run once.)

- [ ] **Step 6: Commit**
```bash
git add src/ai/agent.rs src/ai/gen.rs src/ai/mod.rs src/cli.rs src/main.rs
git commit -m "feat(ai): gen command — drive a TUI and transcribe a validated test"
```

---

## Task A5: `explore` command

**Files:**
- Create: `src/ai/explore.rs`
- Modify: `src/ai/mod.rs`, `src/cli.rs`, `src/main.rs`

- [ ] **Step 1: explore orchestration**

`src/ai/explore.rs`:
```rust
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
```

Append to `src/ai/mod.rs`:
```rust
pub mod explore;
```

- [ ] **Step 2: CLI + dispatch**

In `src/cli.rs` `Command` enum:
```rust
    /// (ai) Explore a TUI autonomously to hunt for bugs.
    #[cfg(feature = "ai")]
    Explore(ExploreArgs),
```
Args:
```rust
#[cfg(feature = "ai")]
#[derive(Parser)]
pub struct ExploreArgs {
    #[arg(last = true, required = true)]
    pub cmd: Vec<String>,
    #[arg(long, default_value = "test-findings")]
    pub out: String,
    #[arg(long, default_value = "80,24")]
    pub size: String,
    #[arg(long, default_value_t = 25)]
    pub max_steps: u32,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub base_url: Option<String>,
}
```
In `src/main.rs` match:
```rust
        #[cfg(feature = "ai")]
        Command::Explore(args) => {
            let cfg = match ai::provider::resolve(args.provider.as_deref(), args.base_url.as_deref(), args.model.as_deref()) {
                Ok(c) => c, Err(e) => { eprintln!("config error: {e}"); std::process::exit(2); }
            };
            let params = ai::explore::ExploreParams {
                cmd: args.cmd.clone(), size: parse_size(&args.size),
                out: std::path::PathBuf::from(&args.out), max_steps: args.max_steps,
            };
            let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
            match rt.block_on(ai::explore::explore(&cfg, params)) {
                Ok(path) => println!("wrote {}", path.display()),
                Err(e) => { eprintln!("explore failed: {e}"); std::process::exit(1); }
            }
        }
```

- [ ] **Step 3: Build + smoke**

Run: `cargo build`.
Smoke (manual, reuse the env exports from Task A4 Step 5):
```bash
cargo run -- explore --provider dashscope --out /tmp/explore -- sh /tmp/miniprompt.sh
```
Expected: prints `wrote /tmp/explore/findings.md`; open it and confirm it contains a markdown report. Paste it.

- [ ] **Step 4: Commit**
```bash
git add src/ai/explore.rs src/ai/mod.rs src/cli.rs src/main.rs
git commit -m "feat(ai): explore command — autonomous bug-hunt findings report"
```

---

## Task A6: `--heal` snapshot triage

**Files:**
- Create: `src/ai/heal.rs`
- Modify: `src/ai/mod.rs`, `src/cli.rs`, `src/main.rs`

- [ ] **Step 1: heal logic (operates on a failed run's snapshot diffs)**

`src/ai/heal.rs`:
```rust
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
```
Note: `run_agent` with an empty tools vec + `max_steps: 2` is a plain single-shot completion (the model has no tools, so it answers directly).

Append to `src/ai/mod.rs`:
```rust
pub mod heal;
```

- [ ] **Step 2: Wire `--heal` into `run`**

In `src/cli.rs` `RunArgs`, add (feature-gated so `--no-default-features` still compiles):
```rust
    /// (ai) On snapshot failure, ask an LLM to triage intended-change vs regression.
    #[cfg(feature = "ai")]
    #[arg(long)]
    pub heal: bool,
    #[cfg(feature = "ai")]
    #[arg(long)]
    pub provider: Option<String>,
```
In `src/main.rs`, after computing `outcomes` and BEFORE `std::process::exit`, add:
```rust
            #[cfg(feature = "ai")]
            if args.heal && report::exit_code(&outcomes) == 1 {
                match ai::provider::resolve(args.provider.as_deref(), None, None) {
                    Ok(cfg) => {
                        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
                        match rt.block_on(ai::heal::heal(&cfg, &outcomes)) {
                            Ok(rep) => { println!("\n=== heal triage ===\n{rep}"); }
                            Err(e) => eprintln!("heal failed: {e}"),
                        }
                    }
                    Err(e) => eprintln!("heal config error: {e}"),
                }
            }
```
(Place it where `outcomes` is in scope in the `Command::Run` arm.)

- [ ] **Step 3: Build both feature states**

Run: `cargo build` and `cargo build --no-default-features`. Both compile.
Run the FULL `cargo test` — all prior tests still pass.

- [ ] **Step 4: Smoke (manual)**

Create a deliberately-stale golden and heal it:
```bash
mkdir -p /tmp/heal/t.tui.snap
printf '|OLD CONTENT|\n' > /tmp/heal/t.tui.snap/main.txt
cat > /tmp/heal/t.tui.yaml <<'EOF'
name: heal demo
cmd: [sh, -c, "printf 'NEW CONTENT'"]
size: [20, 3]
steps:
  - wait_for: "NEW"
  - snapshot: main
EOF
cargo run -- run /tmp/heal/t.tui.yaml --no-color --heal --provider dashscope
```
Expected: the run FAILS the snapshot (mismatch), then prints a `=== heal triage ===` section containing `VERDICT: ...`. Paste it.

- [ ] **Step 5: Commit**
```bash
git add src/ai/heal.rs src/ai/mod.rs src/cli.rs src/main.rs
git commit -m "feat(ai): --heal snapshot triage (intended vs regression)"
```

---

## Self-review notes (addressed)

- **Spec §8 coverage:** gen (Task A4), gen --goal (A4, `--goal`), explore (A5), run --heal (A6). Tools = PTY primitives reused (A3). Provider configurable, DeepSeek default (A1). `ai` cargo feature keeps core model-dep-free (A1; verified by `--no-default-features` builds in A4/A6). Generated output is always deterministic YAML validated by `parse_file` (A2/A4) — the LLM authors, never replays.
- **Reused, not rebuilt:** `PtySession`, `Grid`, `keys::key_bytes`, `matcher::eval_criterion`, `model::parse_file`, `runner::run_file` — all consumed by the AI layer, none duplicated.
- **Type consistency:** `Shared = Arc<Mutex<AiSession>>`, `GenStep`, `steps_to_yaml`, `AiConfig`/`resolve`/`build_model`, `run_agent`, `GenParams`/`ExploreParams` names used identically across tasks.
- **Not built (still deferred, per scope):** `record` subcommand, mouse input, true ANSI-mode snapshots, real `pty:false` pipe mode. The heal command is advisory (never writes goldens) by design.
- **Secret hygiene:** the API key is only ever passed via env at test time; no task writes it to a committed file.
