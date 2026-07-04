# cap real-target example

This is a manual, opt-in smoke test against the `cap` agentic CLI. It needs a
working model endpoint (API key + base URL in your environment). It is NOT run by
`cargo test`.

Run:

    export HARNESS_API_KEY=...  HARNESS_BASE_URL=...  HARNESS_MODEL=...
    testtui run examples/cap/cap-edit.tui.yaml

The first run writes the `cap_prompt` snapshot; review it, then re-run to check
for regressions. The `region`/`mask`/`wait_idle` features exist precisely so this
non-deterministic target produces a stable assertion.
