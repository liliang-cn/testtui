# testtui MCP Server — Design Spec

Date: 2026-07-05
Status: Approved for planning

## 1. Purpose

Expose `testtui` to AI agents (Claude Code, Cursor, Codex) as an MCP (Model
Context Protocol) stdio server, so an agent can **test and drive terminal UIs
itself**: spawn a TUI in a PTY, send input, read the rendered screen, assert,
snapshot, run declarative `.tui.yaml` suites, and invoke the AI `gen`/`explore`
features — all as MCP tools.

New entry point: `testtui mcp` (serves JSON-RPC 2.0 over stdio). Behind a `mcp`
cargo feature that implies `ai`; default-on so it works out of the box.

## 2. Approach

Reuse the local `harness-rs-mcp` crate, whose `McpServer` already speaks the MCP
JSON-RPC framing (`initialize`, `tools/list`, `tools/call`) over stdio and
dispatches to `harness_core::Tool` impls:

```rust
McpServer::new("testtui-mcp", env!("CARGO_PKG_VERSION"))
    .with_tools(all_tools)      // Vec<Arc<dyn Tool>>
    .serve_stdio(&mut world).await?;
```

So the work is: (a) a small shared-state + interactive `Tool` set that drives a
live `PtySession`, (b) three wrapper `Tool`s over existing `runner`/`ai` code,
(c) the `serve` glue + CLI subcommand.

Rejected: hand-rolling JSON-RPC over stdio (reinvents harness-mcp); using `rmcp`
directly (more boilerplate; harness-mcp already wraps it).

## 3. Module layout (new)

```
src/mcp/
├── mod.rs      # feature-gated; pub use serve entry
├── state.rs    # McpState + Shared alias; lifecycle (spawn/stop) helpers
├── tools.rs    # interactive Tool impls over Shared
├── wrap.rs     # run_test / gen / explore wrapper Tool impls
└── serve.rs    # assemble McpServer with all tools, serve_stdio
```
Core files touched: `Cargo.toml` (feature + `harness-mcp` optional dep),
`src/cli.rs` (`Mcp` subcommand, feature-gated), `src/main.rs` (dispatch → tokio
runtime → `mcp::serve::run()`).

## 4. Shared state

```rust
// src/mcp/state.rs
pub struct McpState {
    pub session: Option<crate::session::PtySession>,
    pub size: [u16; 2],          // current cols,rows (default 80,24)
    pub snap_dir: std::path::PathBuf, // where `snapshot` tool writes goldens
}
pub type Shared = std::sync::Arc<std::sync::Mutex<McpState>>;
```

- One live TUI at a time. `spawn` replaces any existing session (drops → kills).
- A tool needing a session but finding `None` returns
  `ToolError::Exec("no session: call `spawn` first")` — never panics.
- **Concurrency rule (same as the AI layer):** never hold the `std::sync::Mutex`
  guard across an `.await`. Poll loops lock → copy → drop guard → `tokio::sleep`.

## 5. Interactive tools (`src/mcp/tools.rs`)

Every interactive tool returns the resulting **screen text** in its content so the
agent sees the effect of its action and can decide the next step.

| Tool | Args | Behavior / returns |
|---|---|---|
| `spawn` | `cmd` (array or string), `size?` ([cols,rows]), `env?` (obj) | Kills any running session, spawns the target in a PTY, waits briefly for first paint, returns `{ screen }`. Risk: Network (spawns a process). |
| `read_screen` | — | `{ screen }` current rendered grid text. ReadOnly. |
| `send_text` | `text` | Types literal text (`\n`,`\t`,`\r` honored). Returns `{ screen }` after a short settle. Idempotent. |
| `send_keys` | `keys` (array of names: Enter, Tab, Esc, Up, C-c, F1, single chars) | Sends named keys via `crate::keys::key_bytes`. Returns `{ screen }`. Idempotent. |
| `wait_for` | `text`, `timeout_ms?` (default 8000) | Polls until substring appears or timeout. Returns `{ found: bool, screen }`. ReadOnly. |
| `wait_idle` | `quiet_ms?` (default 500), `timeout_ms?` (default 8000) | Waits until output settles. Returns `{ idle: bool, screen }`. ReadOnly. |
| `assert_text` | `text`, `present?` (default true) | Checks substring presence. Returns `{ ok: bool, screen }`. ReadOnly. |
| `resize` | `cols`, `rows` | Resizes PTY. Returns `{ screen }`. Idempotent. |
| `snapshot` | `name?` | Writes `|line|`-delimited golden to `snap_dir/<name>.txt`; returns `{ path, screen }`. Idempotent. |
| `stop` | — | Kills the session, clears state. Returns `{ stopped: true }`. Idempotent. |

These reuse `PtySession`, `Grid`, `keys::key_bytes`, `matcher::eval_criterion`.

## 6. Wrapper tools (`src/mcp/wrap.rs`)

| Tool | Args | Behavior / returns |
|---|---|---|
| `run_test` | `path?` (file or dir) OR `yaml?` (inline test content), `update?` (bool) | Runs declarative test(s) via `crate::runner::run_file` (writing inline YAML to a temp file if `yaml` given). Returns structured `{ status, files: [{ name, status, steps: [{ index, kind, status, message? }] }] }`. ReadOnly-ish (Destructive risk: spawns processes / may write snapshots when `update`). |
| `gen` | `cmd`, `goal?`, `name?` (default "generated"), `out?` (default "tests"), `size?`, `max_steps?` (default 20), `provider?`/`model?`/`base_url?` | Calls `crate::ai::gen::gen`. Returns `{ path, yaml }` (the written file + its content). Network. Requires an LLM endpoint (env/args). |
| `explore` | `cmd`, `size?`, `max_steps?` (default 25), `provider?`/`model?`/`base_url?` | Calls `crate::ai::explore::explore`. Returns `{ path, findings }` (findings.md content). Network. |

`gen`/`explore` resolve the provider through the existing `ai::provider::resolve`
(env + optional arg overrides); config errors are returned as `ToolError`.

## 7. Serve glue + CLI

```rust
// src/mcp/serve.rs
pub async fn run(snap_dir: PathBuf) -> anyhow::Result<()> {
    let shared: Shared = Arc::new(Mutex::new(McpState::new(snap_dir)));
    let mut world = harness_context::default_world(std::env::current_dir()?);
    McpServer::new("testtui-mcp", env!("CARGO_PKG_VERSION"))
        .with_tools(all_tools(&shared))   // interactive + wrappers
        .serve_stdio(&mut world).await
}
```
CLI: `testtui mcp [--snap-dir DIR]` (default snap dir: `./.testtui-mcp-snap`).
`main.rs` builds a multi-thread tokio runtime and `block_on(mcp::serve::run(..))`.

## 8. Error handling & robustness

- Missing session → clear `ToolError`, not a panic.
- The server loop continues after any single tool error (harness-mcp returns a
  JSON-RPC error result; the process stays up).
- `spawn` validates a non-empty `cmd`; bad argv → `ToolError::InvalidArgs`.
- On process exit, interactive tools still return the last screen (a dead TUI is
  reported via `read_screen`, not a hang).
- Secret hygiene: provider API key only flows via env/args into `OpenAiCompat`;
  never written to a file or logged; `AiConfig` Debug already redacts it.

## 9. Feature gating

```toml
[features]
default = ["ai", "mcp"]
ai  = ["dep:harness-core", "dep:harness-loop", "dep:harness-models", "dep:harness-context", "dep:tokio", "dep:async-trait"]
mcp = ["ai", "dep:harness-mcp"]
```
`harness-mcp = { package = "harness-rs-mcp", path = "../harness/crates/harness-mcp", optional = true }`.
`cargo build --no-default-features` still builds the deterministic core alone.

## 10. Testing

- **Unit (no network):** drive `McpServer::handle_line(line, &mut world)` directly
  (harness-mcp exposes it):
  1. `initialize` → asserts `serverInfo.name == "testtui-mcp"`.
  2. `tools/list` → asserts the tool names include `spawn`, `read_screen`,
     `send_keys`, `wait_for`, `run_test`, `gen`, `explore`.
  3. `tools/call spawn` with `cmd: ["sh","-c","printf READY>"]` then
     `tools/call wait_for {text:"READY"}` → asserts the returned content screen
     contains `READY`.
  4. `tools/call run_test` with inline `yaml` for a trivial `sh` test → asserts
     `status` is passed.
- **Manual smoke:** register with `claude mcp add testtui -- testtui mcp`, then in
  an agent session ask it to spawn a fixture and drive it; and one `gen` call with
  the dashscope endpoint. Not in CI (needs a client / model).

## 11. Out of scope

No SSE/HTTP transport (stdio only). No auth (local stdio). No changes to the
deterministic core or existing AI commands beyond adding wrappers. `record`,
mouse, ANSI snapshots, real pipe mode remain deferred as before.
