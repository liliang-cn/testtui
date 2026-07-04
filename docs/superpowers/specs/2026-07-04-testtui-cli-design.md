# testtui — Design Spec (v1: deterministic CLI core)

Date: 2026-07-04
Status: Approved for planning

## 1. Purpose

`testtui` is a standalone, single-binary CLI for testing terminal programs —
TUIs (ratatui/bubbletea/ncurses/etc.) and plain CLIs alike. It spawns the
**real** target binary in a pseudo-terminal, emulates a VT100/ANSI terminal to
reconstruct the on-screen grid, and asserts against it from **declarative YAML**
test files.

It is language-agnostic (tests any binary, not just Rust), self-contained (no
tmux/expect/Node runtime), and CI-friendly (runs headless).

**First-class target class — agentic CLIs.** A primary use case is testing
long-running, interactive AI coding agents, both local and third-party:

- `cap` and `cap-tui` (this repo's harness-rs examples — CLI REPL and full-screen
  ratatui front-ends),
- Claude Code, Codex CLI, opencode, and similar agentic terminal tools.

These are explicitly in scope and drive several design requirements (§7a): they
produce **non-deterministic** LLM output, have **long/variable latency**, stream
tokens, use the **alternate screen buffer + raw mode**, and gate actions behind
interactive prompts (e.g. `cap`'s `y/N/a`). The harness must let a test assert on
the *stable UI structure* while ignoring volatile model content.

**v1 scope is the deterministic core only.** An optional AI layer (test
generation, NL→test, exploratory bug-hunt, snapshot self-healing) built on
`harness-rs` is planned for **phase 2** and is explicitly out of scope here; the
architecture below reserves a clean seam for it (§10).

## 2. Non-goals (v1)

- No AI / LLM features (deferred to phase 2).
- No `record` subcommand (deferred).
- No mouse input (deferred; keyboard + text only in v1).
- Not tied to any TUI framework — treats the target as an opaque binary.

## 3. The core problem

A PTY yields a raw byte stream with escape codes, not a screen. Any real TUI
test must emulate a terminal to turn those bytes into a cell grid before
asserting. We solve this with `portable-pty` (spawn) + `vt100` (emulate). The
`vt100::Screen` exposes the full cell grid **including** fg/bg color,
bold/underline/reverse, and cursor position — so all assertion families fall out
of one emulation layer.

## 4. Technical approach

Chosen: **`portable-pty` + `vt100` + native snapshot files.**

- `portable-pty` — spawn target in a real PTY (TTY detection, window-size
  negotiation, resize).
- `vt100` — parse the byte stream into a `Screen` (grid + styles + cursor).
- Snapshots — plain-text / ANSI golden files we manage ourselves, with
  `--update` to accept changes.

Rejected: shelling out to `tmux` (not self-contained, awkward style extraction,
slow per-step subprocess calls); low-level `vte` with a hand-rolled screen
(reinvents what `vt100` already does correctly).

## 5. Architecture

Single binary `testtui`, split into focused modules so each is testable in
isolation:

```
testtui/
├── Cargo.toml
└── src/
    ├── main.rs      # CLI entry
    ├── cli.rs       # arg parsing (clap), subcommands, process exit codes
    ├── model.rs     # serde types for the YAML test file (Test, Step, ...)
    ├── session.rs   # PtySession: spawn via portable-pty, background reader thread pumps bytes
    │                #   into vt100 (alt-screen + raw mode aware), write input, resize, idle-clock
    ├── screen.rs    # adapter over vt100::Screen (active buffer): text(), region(), cell(),
    │                #   cursor(), styled dump
    ├── keys.rs      # key-name -> bytes ("Enter","C-c","Tab","Down","F1","Esc",...)
    ├── matcher.rs   # text / regex / color-style / cursor matching, region-scoped, against a Screen
    ├── runner.rs    # executes steps: poll loop, quiescence + wait_idle, per-step timeouts, results
    ├── snapshot.rs  # golden file load / compare / update, region crop + mask redaction, diff
    └── report.rs    # human (colored) + machine (json) output
```

**Data flow:** PTY child → bytes → `vt100::Parser` → `Screen` → `matcher` /
`snapshot` → `report`. Input path: YAML `send`/`send_keys` → `keys` → bytes →
PTY master.

Each module has one job and a narrow interface: `session` owns the child + parser
and hands out `Screen` snapshots; `matcher` is pure (Screen + criterion → bool);
`snapshot` is pure file I/O + diff; `runner` orchestrates. `matcher`, `keys`,
`model`, `snapshot` are pure and unit-testable with no PTY.

## 6. CLI surface

```
testtui run <file-or-dir>...        # run one file, many files, or a dir (glob **/*.tui.yaml)
    --update, -u                    # accept/refresh snapshots instead of failing
    --filter <substr>               # run only tests whose name contains <substr>
    --format human|json             # reporter (default: human)
    --jobs N                        # run test files in parallel (default: num cpus)
    --timeout-scale F               # multiply all timeouts (slow CI machines)
    --no-color
```

Exit codes: `0` all passed · `1` a test assertion failed · `2` config/parse/spawn
error (distinguishes "broken test" from "real regression" for CI).

## 7. YAML test file schema

File naming: `*.tui.yaml`. Snapshots live beside the file in a sibling dir
`<basename>.snap/`.

```yaml
name: login flow                 # required, unique-ish label
cmd: [myapp, --tui]              # argv (no shell); or cmd: "myapp --tui" (split on whitespace)
size: [80, 24]                   # [cols, rows], default [80, 24]
pty: true                        # true (default): real PTY + screen emulation (TUI mode)
                                 # false: spawn with pipes, no emulation — only expect_stdout/
                                 #        expect_stderr/expect_exit are valid (plain-CLI mode)
env_inherit: true                # inherit the parent process env (default true) — needed so
                                 #   agent CLIs see API keys (ANTHROPIC_API_KEY, HARNESS_*, ...)
env_clear: false                 # true = start from an empty env, then apply `env` (default false)
env: { NO_COLOR: "0" }           # extra/override env vars; values allow ${VAR} expansion
cwd: ./fixtures                  # optional working directory
default_timeout: 3s              # per-step wait ceiling (default 5s)
quiescence: 100ms                # settle window before snapshots (default 100ms)

steps:
  - wait_for: "Username"                            # substring anywhere on screen; else timeout->fail
  - wait_for: { regex: "User(name)?:", line: 3 }    # regex, optionally pinned to a row
  - wait_for: { text: "Thinking", timeout: 60s }    # per-step timeout override (long model waits)
  - wait_idle: 500ms                                # wait until output stops streaming for N ms,
                                                    #   i.e. the agent finished responding (has its
                                                    #   own timeout: field; default_timeout otherwise)
  - send: "admin\t"                                 # literal text; \t \n \r honored
  - send_keys: ["p", "w", "Enter"]                  # named keys (Enter, Tab, C-c, Down, F1, Esc, ...)
  - assert_text: { not: "error" }                   # must NOT be present
  - assert_text: "Dashboard"                        # shorthand: must be present (single poll to timeout)
  - assert_text: { text: "y/N/a", region: [22, 0, 24, 80] }   # match only within a rect (see below)
  - assert_style: { text: "OK", fg: green, bold: true }   # style attrs on matched text
  - assert_cursor: { line: 5, col: 12 }
  - snapshot: dashboard                             # golden: <basename>.snap/dashboard.txt (plain grid)
  - snapshot: { name: dash_ansi, mode: ansi }       # capture with SGR styles
  - snapshot:                                       # region + masks: viable for non-deterministic UIs
      name: statusbar
      region: [23, 0, 24, 80]                       # only the bottom bar, ignore the volatile body
      mask:                                         # redact volatile substrings before compare/store
        - { regex: "\\d+ms",   with: "<dur>" }
        - { regex: "\\$\\d+\\.\\d+", with: "<cost>" }
  - resize: [120, 40]
  - sleep: 200ms                                    # escape hatch, discouraged
  - expect_exit: 0                                  # wait for process exit, assert status
  - expect_stdout: { regex: "done" }                # non-TUI mode: assert on raw captured stream
```

### Step semantics

- **Synchronization (the reliability crux):** every `wait_for` / `assert_*`
  **polls the live emulated screen** until the criterion passes or the step's
  timeout fires. `send` / `send_keys` never wait — the author pairs them with a
  following `wait_for`.
- **Quiescence:** before capturing a `snapshot`, the runner auto-waits for
  quiescence — no new bytes from the child for `quiescence` duration — so
  captures never catch a mid-redraw frame. This makes snapshots stable without
  manual sleeps.
- **Durations** parse `ms` / `s` suffixes.
- **`fg`/`bg`** accept the 16 named ANSI colors, `default`, and `#rrggbb` /
  indexed `N` where the target emits them.
- **Indexing:** `line` and `col` in YAML are **1-based** (line 1 = top row,
  col 1 = leftmost) for author friendliness; the runner converts to the
  emulator's 0-based coordinates internally.
- **`region`** is `[top, left, bottom, right]` in 1-based rows/cols, `bottom`/
  `right` exclusive; it scopes a `wait_for`/`assert_*`/`snapshot` to that rect so
  a test can target stable chrome (status bar, input box) and ignore a volatile
  body.
- **`wait_idle`** blocks until no bytes have arrived from the child for the given
  quiet window (or its `timeout`), i.e. streaming has settled — the canonical
  "wait for the agent to finish answering" step.
- **stdout/stderr:** in the default `pty: true` mode the child's stdout and
  stderr are merged into the single PTY stream feeding the emulator, so
  `expect_stdout`/`expect_stderr` are **not** available there (use screen
  assertions). To assert on separated streams, set `pty: false`, which spawns
  with pipes and disables screen emulation.

## 7a. Testing agentic / non-deterministic CLIs (cap, Claude Code, Codex, opencode)

These targets never render the same bytes twice, so the strategy is **assert on
the stable UI contract, mask the rest**:

1. **Match chrome, not content.** Use `wait_for`/`assert_text` against the parts
   that *are* deterministic: the input prompt, the status/hint bar, the approval
   gate (`cap`'s `y/N/a`), spinners, tool-activity labels, error banners. Never
   `wait_for` the model's prose.
2. **Idle-wait instead of sleeps.** After sending a prompt, `wait_idle` until the
   token stream stops, then assert the prompt/gate reappeared. This absorbs
   variable model latency without flaky fixed sleeps.
3. **Region + masked snapshots.** Snapshot only a fixed region (status bar, input
   box) and/or apply `mask` regexes to redact volatile substrings (durations,
   costs, token counts, timestamps) — turning an otherwise-unstable screen into a
   stable golden.
4. **Generous, per-step timeouts.** `default_timeout` stays short for chrome;
   model-response steps set a long per-step `timeout` (e.g. `60s`), and CI can
   apply `--timeout-scale`.
5. **Deterministic backends (author's choice, not our feature).** For fully
   repeatable runs, authors point the agent at a stub/replay LLM endpoint via its
   own env (e.g. `HARNESS_BASE_URL`, `ANTHROPIC_BASE_URL`) set through `env:`.
   `testtui` just spawns the process; it does not provide the mock.

**Terminal fidelity requirements this imposes on `session.rs`:**

- Support the **alternate screen buffer** and **raw mode** (ratatui/crossterm
  apps switch into them); `screen.rs` always reads the currently active buffer.
- Set a sane terminal environment on spawn: `TERM=xterm-256color` (unless
  overridden) plus `COLUMNS`/`LINES` matching `size`, and honor `resize`.
- Keep pumping the PTY on a background reader so streaming output and
  quiescence/idle detection are accurate; never block the parser on a slow child.
- On teardown, send the configured quit (or SIGINT), then SIGKILL after a grace
  period so a stuck agent can't hang the suite.

### Example — smoke-testing `cap` (CLI REPL)

```yaml
name: cap approves an edit
cmd: [cargo, run, -q, -p, cap, --, "add a doc comment to src/lib.rs"]
cwd: /Users/liliang/Things/AI/base-rs/harness/examples/cap
size: [100, 30]
default_timeout: 10s
steps:
  - wait_for: { regex: "hash_edit|write_file", timeout: 90s }  # a tool preview appeared
  - wait_for: "y/N/a"                                          # approval gate is up
  - assert_text: { text: "y/N/a", region: [1, 1, 30, 100] }
  - send_keys: ["a"]                                           # approve-always
  - wait_idle: 2s                                              # let it finish the turn
  - snapshot: { name: cap_prompt, region: [28, 1, 30, 100] }   # just the input line
```

## 8. Snapshots

- Stored beside the test: `login.tui.yaml` → `login.tui.snap/dashboard.txt`.
- **plain** mode (default) = the visible character grid; **ansi** mode re-emits
  SGR codes for style regression.
- Each captured line is wrapped in `|…|` delimiters so leading/trailing
  whitespace survives editors and diffs.
- On mismatch: print a line-by-line colored diff (expected vs. actual).
- On first run (file absent) or with `--update`: write the file and mark the step
  `updated` (not `passed`), so a bare first run doesn't masquerade as a pass.

## 9. Reporting, error handling, reliability

- **human** reporter: a per-file tree with ✓/✗ per step; on failure it prints the
  failing step, the criterion, and the **current full screen dump with the cursor
  marked** — the single most useful artifact for debugging terminal tests — plus
  a diff for snapshot failures.
- **json** reporter: structured results (file, step index, status, message) for
  tooling.
- Every step carries a timeout; expiry includes the current screen dump.
- Spawn / YAML-parse errors are **exit 2**, distinct from assertion failures
  (exit 1).
- `--timeout-scale` absorbs slow machines without editing files.
- The child is always killed and reaped on drop (no zombie PTYs), even on panic.

## 10. Phase-2 seam (informational, not built in v1)

The AI layer will reuse the **same** `PtySession` + `Screen` primitives, wrapped
as `harness-rs` `#[tool]`s driven by an `AgentLoop`, behind an optional `ai`
cargo feature (so the deterministic core keeps zero model/LLM dependencies).
Planned verbs: `gen` (explore a binary → emit `.tui.yaml` + snapshots),
`gen --goal` (NL→test), `explore` (autonomous bug-hunt), `run --heal` (triage a
failed snapshot: intended change vs. regression). Generated output is always
plain deterministic YAML — the LLM authors tests, it is never needed to replay
them. **None of this is implemented in v1**; §5's module layout simply keeps
`session`/`screen`/`keys`/`matcher` independent of the runner so the agent can
call them later.

## 11. Testing the tester

- **Unit (no PTY):** `keys` (name→bytes tables), `matcher` (against synthetic
  `vt100::Screen`s), `model` (YAML round-trip + error cases), `snapshot`
  (diff/update logic), duration parsing.
- **Integration (dogfood):** ship small fixture programs — a `printf`-based fake
  TUI shell script and a tiny Rust bin that draws colored text and moves the
  cursor, enters the alternate screen, and streams delayed output — then run real
  `.tui.yaml` files against them through the full harness, covering
  wait_for/regex, region matches, styles, cursor, `wait_idle`, snapshot
  create+match+diff with region+mask, resize, and exit-code assertions. The
  streaming fixture exercises idle detection without needing a real LLM.
- **Real-target smoke (manual/opt-in):** an example suite under `examples/` that
  points at `cap` (§7a) — not run in CI by default (needs API keys), but proves
  the harness handles a genuine agentic CLI.

## 12. Dependencies (v1)

`portable-pty`, `vt100`, `serde` + `serde_yaml`, `clap`, `regex`, `anyhow`,
plus a small terminal-color crate for the human reporter (e.g. `owo-colors`) and
`glob`/`ignore` for directory discovery. No async runtime required: a dedicated
**background OS thread** drains the PTY into a shared `vt100::Parser` (behind a
mutex) and stamps a last-byte timestamp for quiescence/`wait_idle`; the runner
polls the parsed screen on the main thread. Revisit async only if it simplifies
the reader, not by default.

## 13. Milestones

1. Skeleton: `session` (spawn + background reader + alt-screen/TERM) + `screen`
   (read active grid) with a smoke test.
2. `keys` + `model` + `runner` with `wait_for`/`send`/`expect_exit`.
3. `matcher`: regex, style, cursor, **region scoping** + the `assert_*` steps.
4. `snapshot`: create/compare/update + **region crop + mask**; quiescence and
   `wait_idle` in the runner.
5. `report` (human + json), `run` directory/glob discovery, parallel `--jobs`,
   `env_inherit`/`env` handling, per-step `timeout` + `--timeout-scale`.
6. Fixtures (incl. streaming/alt-screen) + integration suite; opt-in `cap`
   real-target example; polish exit codes and error messages.
