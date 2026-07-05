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
