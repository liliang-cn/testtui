# testtui CLI Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `testtui`, a single-binary CLI that spawns terminal programs in a PTY, emulates a VT100 terminal, and asserts against the rendered screen from declarative YAML test files — able to test TUIs, plain CLIs, and non-deterministic agentic CLIs (cap, Claude Code, Codex, opencode).

**Architecture:** `portable-pty` spawns the target; a background thread pumps its output into a shared `vt100::Parser` (behind a mutex) and stamps a last-byte timestamp for idle/quiescence detection. The main-thread `runner` polls the parsed `Screen`, drives input, and evaluates steps (wait/assert/snapshot). Pure modules (`keys`, `matcher`, `snapshot`, `model`, `dur`) are unit-tested without a PTY; `session`/`runner` are covered by integration tests against tiny fixture programs.

**Tech Stack:** Rust 1.92, `portable-pty 0.9`, `vt100 0.16`, `serde` + `serde_yaml 0.9`, `clap 4`, `regex 1`, `owo-colors 4`, `anyhow 1`, `glob 0.3`.

**Spec:** `docs/superpowers/specs/2026-07-04-testtui-cli-design.md`

---

## File structure

```
testtui/
├── Cargo.toml
└── src/
    ├── main.rs        # entry: parse CLI, dispatch, set process exit code
    ├── cli.rs         # clap definitions + RunArgs
    ├── dur.rs         # Dur newtype: parse "500ms"/"3s", serde Deserialize
    ├── model.rs       # TestFile, Step, Criterion, StyleAssert, CursorAssert, SnapSpec, Mask
    ├── keys.rs        # key-name -> bytes
    ├── session.rs     # PtySession: spawn, background reader, write, resize, idle clock, exit
    ├── screen.rs      # Grid: snapshot of vt100::Screen -> text/region/cell/cursor/ansi dump
    ├── matcher.rs     # evaluate Criterion / StyleAssert / CursorAssert against a Grid
    ├── snapshot.rs    # capture (region crop + mask), load/compare/update golden files, diff
    ├── runner.rs      # execute a TestFile: step loop, polling, quiescence, wait_idle, results
    └── report.rs      # StepOutcome/FileOutcome + human & json reporters
tests/
├── fixtures/          # tiny target programs (shell scripts + a rust fixture bin)
└── integration.rs     # run real .tui.yaml files through the harness
examples/cap/          # opt-in real-target example (not run in CI)
```

**Key shared types (defined in Task 3, referenced everywhere):**

- `Grid` (Task 5): an owned snapshot of the screen — `rows: Vec<Vec<CellSnap>>`, `cursor: (u16,u16)`, `cols/rows` dims. `CellSnap { ch: String, fg: Color, bg: Color, bold: bool, underline: bool, inverse: bool }`. `Color` is a re-export/mirror of `vt100::Color`.
- `Criterion { text, regex, not, line, region, timeout }` — used by `wait_for`, `assert_text`, `expect_stdout`, `expect_stderr`.
- Coordinates in YAML are **1-based**; `region = [top,left,bottom,right]` with bottom/right **exclusive**.

---

## Task 0: Project scaffold

**Files:**
- Create: `Cargo.toml`
- Create: `src/main.rs`

- [ ] **Step 1: Create the Cargo manifest**

`Cargo.toml`:

```toml
[package]
name = "testtui"
version = "0.1.0"
edition = "2021"
description = "Test TUIs, CLIs and agentic terminal apps via PTY + VT100 emulation and declarative YAML"

[[bin]]
name = "testtui"
path = "src/main.rs"

[dependencies]
portable-pty = "0.9"
vt100 = "0.16"
serde = { version = "1", features = ["derive"] }
serde_yaml = "0.9"
clap = { version = "4", features = ["derive"] }
regex = "1"
owo-colors = "4"
anyhow = "1"
glob = "0.3"
serde_json = "1"

[dev-dependencies]
tempfile = "3"
```

- [ ] **Step 2: Create a placeholder main so it compiles**

`src/main.rs`:

```rust
fn main() {
    println!("testtui");
}
```

- [ ] **Step 3: Verify it builds**

Run: `cargo build`
Expected: compiles, produces `target/debug/testtui`.

- [ ] **Step 4: Commit**

```bash
git add Cargo.toml src/main.rs
git commit -m "chore: scaffold testtui crate"
```

---

## Task 1: Duration parsing (`dur.rs`)

**Files:**
- Create: `src/dur.rs`
- Modify: `src/main.rs` (add `mod dur;`)

- [ ] **Step 1: Write failing tests**

Append to `src/dur.rs`:

```rust
use std::time::Duration;

/// A duration parsed from strings like "500ms", "3s", "2m". Bare integers = milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dur(pub Duration);

impl Dur {
    pub fn get(self) -> Duration {
        self.0
    }
}

pub fn parse_dur(s: &str) -> Result<Duration, String> {
    let s = s.trim();
    let (num, unit) = match s.find(|c: char| c.is_alphabetic()) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, "ms"),
    };
    let n: u64 = num.trim().parse().map_err(|_| format!("bad duration number: {s:?}"))?;
    let d = match unit.trim() {
        "ms" => Duration::from_millis(n),
        "s" => Duration::from_secs(n),
        "m" => Duration::from_secs(n * 60),
        other => return Err(format!("bad duration unit: {other:?}")),
    };
    Ok(d)
}

impl<'de> serde::Deserialize<'de> for Dur {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        parse_dur(&s).map(Dur).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_units() {
        assert_eq!(parse_dur("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_dur("3s").unwrap(), Duration::from_secs(3));
        assert_eq!(parse_dur("2m").unwrap(), Duration::from_secs(120));
        assert_eq!(parse_dur("250").unwrap(), Duration::from_millis(250));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_dur("abc").is_err());
        assert!(parse_dur("10x").is_err());
    }
}
```

Add to top of `src/main.rs`:

```rust
mod dur;

fn main() {
    println!("testtui");
}
```

- [ ] **Step 2: Run tests, expect fail-then-pass check**

Run: `cargo test dur::`
Expected: PASS (this task is self-contained). If a compile error appears, fix before continuing.

- [ ] **Step 3: Commit**

```bash
git add src/dur.rs src/main.rs
git commit -m "feat: duration parsing for YAML timeouts"
```

---

## Task 2: Key names → bytes (`keys.rs`)

**Files:**
- Create: `src/keys.rs`
- Modify: `src/main.rs` (add `mod keys;`)

- [ ] **Step 1: Write failing tests + implementation**

`src/keys.rs`:

```rust
/// Translate a key name ("Enter", "C-c", "Down", "F1", "Esc", "Tab") into the
/// bytes a terminal would send. Single printable chars pass through as UTF-8.
pub fn key_bytes(name: &str) -> Result<Vec<u8>, String> {
    // Control modifier: "C-x"
    if let Some(rest) = name.strip_prefix("C-") {
        let mut chars = rest.chars();
        let (c, more) = (chars.next(), chars.next());
        if let (Some(c), None) = (c, more) {
            let up = c.to_ascii_uppercase();
            if up.is_ascii_alphabetic() {
                return Ok(vec![(up as u8) - b'A' + 1]); // C-a = 0x01
            }
        }
        return Err(format!("unsupported control key: {name:?}"));
    }

    let bytes: &[u8] = match name {
        "Enter" | "Return" => b"\r",
        "Tab" => b"\t",
        "Esc" | "Escape" => b"\x1b",
        "Space" => b" ",
        "Backspace" => b"\x7f",
        "Up" => b"\x1b[A",
        "Down" => b"\x1b[B",
        "Right" => b"\x1b[C",
        "Left" => b"\x1b[D",
        "Home" => b"\x1b[H",
        "End" => b"\x1b[F",
        "PageUp" => b"\x1b[5~",
        "PageDown" => b"\x1b[6~",
        "Delete" => b"\x1b[3~",
        "F1" => b"\x1bOP",
        "F2" => b"\x1bOQ",
        "F3" => b"\x1bOR",
        "F4" => b"\x1bOS",
        _ => {
            // single printable character
            let mut it = name.chars();
            if let (Some(c), None) = (it.next(), it.next()) {
                return Ok(c.to_string().into_bytes());
            }
            return Err(format!("unknown key: {name:?}"));
        }
    };
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_keys() {
        assert_eq!(key_bytes("Enter").unwrap(), b"\r");
        assert_eq!(key_bytes("Tab").unwrap(), b"\t");
        assert_eq!(key_bytes("Down").unwrap(), b"\x1b[B");
        assert_eq!(key_bytes("Esc").unwrap(), b"\x1b");
    }

    #[test]
    fn control_keys() {
        assert_eq!(key_bytes("C-c").unwrap(), vec![0x03]);
        assert_eq!(key_bytes("C-a").unwrap(), vec![0x01]);
    }

    #[test]
    fn single_char() {
        assert_eq!(key_bytes("y").unwrap(), b"y");
        assert_eq!(key_bytes("A").unwrap(), b"A");
    }

    #[test]
    fn rejects_unknown() {
        assert!(key_bytes("Nonsense").is_err());
    }
}
```

Add `mod keys;` to `src/main.rs`.

- [ ] **Step 2: Run tests**

Run: `cargo test keys::`
Expected: PASS.

- [ ] **Step 3: Commit**

```bash
git add src/keys.rs src/main.rs
git commit -m "feat: key name to terminal byte translation"
```

---

## Task 3: YAML model (`model.rs`)

**Files:**
- Create: `src/model.rs`
- Modify: `src/main.rs` (add `mod model;`)

- [ ] **Step 1: Write the model types**

`src/model.rs`:

```rust
use crate::dur::Dur;
use serde::Deserialize;

fn default_size() -> [u16; 2] { [80, 24] }
fn default_true() -> bool { true }
fn default_timeout() -> Dur { Dur(std::time::Duration::from_secs(5)) }
fn default_quiescence() -> Dur { Dur(std::time::Duration::from_millis(100)) }

#[derive(Debug, Deserialize)]
pub struct TestFile {
    pub name: String,
    pub cmd: Cmd,
    #[serde(default = "default_size")]
    pub size: [u16; 2], // [cols, rows]
    #[serde(default = "default_true")]
    pub pty: bool,
    #[serde(default = "default_true")]
    pub env_inherit: bool,
    #[serde(default)]
    pub env_clear: bool,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    pub cwd: Option<String>,
    #[serde(default = "default_timeout")]
    pub default_timeout: Dur,
    #[serde(default = "default_quiescence")]
    pub quiescence: Dur,
    pub steps: Vec<Step>,
}

/// argv as a list, or a single string split on whitespace.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Cmd {
    List(Vec<String>),
    Line(String),
}

impl Cmd {
    pub fn argv(&self) -> Vec<String> {
        match self {
            Cmd::List(v) => v.clone(),
            Cmd::Line(s) => s.split_whitespace().map(String::from).collect(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    WaitFor(Criterion),
    WaitIdle(Idle),
    Send(String),
    SendKeys(Vec<String>),
    AssertText(Criterion),
    AssertStyle(StyleAssert),
    AssertCursor(CursorAssert),
    Snapshot(SnapSpec),
    Resize([u16; 2]),
    Sleep(Dur),
    ExpectExit(i32),
    ExpectStdout(Criterion),
    ExpectStderr(Criterion),
}

/// A text/regex criterion. `String` shorthand means "substring must be present".
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Criterion {
    Substr(String),
    Detailed(CritSpec),
}

#[derive(Debug, Deserialize)]
pub struct CritSpec {
    pub text: Option<String>,
    pub regex: Option<String>,
    pub not: Option<String>,
    pub line: Option<u16>,             // 1-based row
    pub region: Option<[u16; 4]>,      // [top,left,bottom,right] 1-based, excl. end
    pub timeout: Option<Dur>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Idle {
    Quiet(Dur),
    Detailed { quiet: Option<Dur>, timeout: Option<Dur> },
}

#[derive(Debug, Deserialize)]
pub struct StyleAssert {
    pub text: String,
    pub fg: Option<String>,
    pub bg: Option<String>,
    #[serde(default)]
    pub bold: Option<bool>,
    #[serde(default)]
    pub underline: Option<bool>,
    #[serde(default)]
    pub inverse: Option<bool>,
    pub region: Option<[u16; 4]>,
    pub timeout: Option<Dur>,
}

#[derive(Debug, Deserialize)]
pub struct CursorAssert {
    pub line: u16, // 1-based
    pub col: u16,  // 1-based
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum SnapSpec {
    Name(String),
    Detailed(SnapDetail),
}

#[derive(Debug, Deserialize)]
pub struct SnapDetail {
    pub name: String,
    #[serde(default)]
    pub mode: SnapMode,
    pub region: Option<[u16; 4]>,
    #[serde(default)]
    pub mask: Vec<Mask>,
}

#[derive(Debug, Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SnapMode {
    #[default]
    Plain,
    Ansi,
}

#[derive(Debug, Deserialize)]
pub struct Mask {
    pub regex: String,
    pub with: String,
}

pub fn parse_file(text: &str) -> anyhow::Result<TestFile> {
    // serde_yaml 0.9 serializes externally-tagged enums (Step) as `!tag` and
    // rejects the single-key-map form our YAML uses; singleton_map_recursive
    // accepts `- wait_for: "hi"` and still handles the untagged inner enums.
    let de = serde_yaml::Deserializer::from_str(text);
    Ok(serde_yaml::with::singleton_map_recursive::deserialize(de)?)
}
```

Add `mod model;` to `src/main.rs`.

- [ ] **Step 2: Write failing tests**

Append to `src/model.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal() {
        let y = r#"
name: t
cmd: [echo, hi]
steps:
  - wait_for: "hi"
  - expect_exit: 0
"#;
        let f = parse_file(y).unwrap();
        assert_eq!(f.name, "t");
        assert_eq!(f.cmd.argv(), vec!["echo", "hi"]);
        assert_eq!(f.size, [80, 24]);
        assert!(f.pty);
        assert_eq!(f.steps.len(), 2);
        assert!(matches!(f.steps[0], Step::WaitFor(_)));
        assert!(matches!(f.steps[1], Step::ExpectExit(0)));
    }

    #[test]
    fn parses_detailed_steps() {
        let y = r#"
name: t
cmd: "myapp --tui"
size: [100, 30]
steps:
  - wait_for: { regex: "User:", line: 3, timeout: 60s }
  - wait_idle: 500ms
  - send_keys: ["a", "Enter"]
  - assert_text: { not: "error", region: [1, 1, 30, 100] }
  - snapshot: { name: bar, region: [23, 1, 24, 100], mask: [ { regex: "\\d+ms", with: "<dur>" } ] }
"#;
        let f = parse_file(y).unwrap();
        assert_eq!(f.cmd.argv(), vec!["myapp", "--tui"]);
        assert_eq!(f.size, [100, 30]);
        assert!(matches!(f.steps[1], Step::WaitIdle(_)));
        assert!(matches!(f.steps[2], Step::SendKeys(_)));
    }
}
```

- [ ] **Step 3: Run tests**

Run: `cargo test model::`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add src/model.rs src/main.rs
git commit -m "feat: YAML test-file model + parser"
```

---

## Task 4: Screen snapshot (`screen.rs`)

Extract an owned `Grid` from a `vt100::Screen` so `matcher`/`snapshot` never touch vt100 directly. This is pure given a `vt100::Screen`, so we build one in tests by feeding bytes to a `vt100::Parser`.

**Files:**
- Create: `src/screen.rs`
- Modify: `src/main.rs` (add `mod screen;`)

- [ ] **Step 1: Write the Grid + extraction**

`src/screen.rs`:

```rust
pub use vt100::Color;

#[derive(Debug, Clone, PartialEq)]
pub struct CellSnap {
    pub ch: String,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub underline: bool,
    pub inverse: bool,
}

#[derive(Debug, Clone)]
pub struct Grid {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<Vec<CellSnap>>, // [row][col]
    pub cursor: (u16, u16),        // (row, col), 0-based
}

impl Grid {
    pub fn from_vt100(screen: &vt100::Screen) -> Grid {
        let (rows, cols) = screen.size();
        let mut cells = Vec::with_capacity(rows as usize);
        for r in 0..rows {
            let mut row = Vec::with_capacity(cols as usize);
            for c in 0..cols {
                let cell = screen.cell(r, c);
                row.push(match cell {
                    Some(cell) => CellSnap {
                        ch: {
                            let s = cell.contents(); // &str in vt100 0.16
                            if s.is_empty() { " ".to_string() } else { s.to_string() }
                        },
                        fg: cell.fgcolor(),
                        bg: cell.bgcolor(),
                        bold: cell.bold(),
                        underline: cell.underline(),
                        inverse: cell.inverse(),
                    },
                    None => CellSnap {
                        ch: " ".to_string(),
                        fg: Color::Default,
                        bg: Color::Default,
                        bold: false,
                        underline: false,
                        inverse: false,
                    },
                });
            }
            cells.push(row);
        }
        Grid { cols, rows, cells, cursor: screen.cursor_position() }
    }

    /// Full visible text, one line per row, trailing spaces preserved.
    pub fn text(&self) -> String {
        self.cells
            .iter()
            .map(|row| row.iter().map(|c| c.ch.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Text within a 1-based [top,left,bottom,right] region (bottom/right exclusive).
    pub fn region_text(&self, region: [u16; 4]) -> String {
        let [top, left, bottom, right] = region;
        let (t, l) = (top.saturating_sub(1), left.saturating_sub(1));
        let (b, r) = (bottom.saturating_sub(1), right.saturating_sub(1));
        let mut out = Vec::new();
        for row in t..b.min(self.rows) {
            let line: String = (l..r.min(self.cols))
                .map(|c| self.cells[row as usize][c as usize].ch.as_str())
                .collect();
            out.push(line);
        }
        out.join("\n")
    }
}
```

Add `mod screen;` to `src/main.rs`.

- [ ] **Step 2: Write failing tests**

Append to `src/screen.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn grid_from(bytes: &[u8], rows: u16, cols: u16) -> Grid {
        let mut p = vt100::Parser::new(rows, cols, 0);
        p.process(bytes);
        Grid::from_vt100(p.screen())
    }

    #[test]
    fn plain_text_roundtrip() {
        let g = grid_from(b"hello", 2, 10);
        assert!(g.text().starts_with("hello"));
        assert_eq!(g.rows, 2);
        assert_eq!(g.cols, 10);
    }

    #[test]
    fn captures_style() {
        // bold + red foreground "Hi"
        let g = grid_from(b"\x1b[1;31mHi\x1b[0m", 1, 5);
        assert_eq!(g.cells[0][0].ch, "H");
        assert!(g.cells[0][0].bold);
        assert_eq!(g.cells[0][0].fg, Color::Idx(1));
    }

    #[test]
    fn region_text_crops() {
        // two rows: "ab" then "cd"
        let g = grid_from(b"ab\r\ncd", 2, 2);
        assert_eq!(g.region_text([2, 1, 3, 3]), "cd");
    }

    #[test]
    fn cursor_position() {
        let g = grid_from(b"abc", 1, 10);
        assert_eq!(g.cursor, (0, 3));
    }
}
```

- [ ] **Step 3: Run tests**

Run: `cargo test screen::`
Expected: PASS. (If `Color::Idx(1)` mismatches, adjust to whatever `vt100 0.16` returns for ANSI red — run the test to see the actual value and align the assertion.)

- [ ] **Step 4: Commit**

```bash
git add src/screen.rs src/main.rs
git commit -m "feat: owned Grid snapshot from vt100 screen"
```

---

## Task 5: Matching (`matcher.rs`)

**Files:**
- Create: `src/matcher.rs`
- Modify: `src/main.rs` (add `mod matcher;`)

- [ ] **Step 1: Write the matchers**

`src/matcher.rs`:

```rust
use crate::model::{Criterion, CritSpec, CursorAssert, StyleAssert};
use crate::screen::{Color, Grid};

/// The text a criterion should be evaluated against, respecting `line`/`region`.
fn scoped_text(g: &Grid, spec_line: Option<u16>, region: Option<[u16; 4]>) -> String {
    if let Some(region) = region {
        return g.region_text(region);
    }
    if let Some(line) = spec_line {
        let idx = line.saturating_sub(1) as usize;
        if idx < g.cells.len() {
            return g.cells[idx].iter().map(|c| c.ch.as_str()).collect();
        }
        return String::new();
    }
    g.text()
}

/// Returns Ok(()) if the criterion is currently satisfied, else Err(reason).
pub fn eval_criterion(g: &Grid, crit: &Criterion) -> Result<(), String> {
    let (text, regex, not, line, region) = match crit {
        Criterion::Substr(s) => (Some(s.clone()), None, None, None, None),
        Criterion::Detailed(CritSpec { text, regex, not, line, region, .. }) => {
            (text.clone(), regex.clone(), not.clone(), *line, *region)
        }
    };
    let hay = scoped_text(g, line, region);

    if let Some(sub) = &text {
        if !hay.contains(sub) {
            return Err(format!("expected substring {sub:?} not found"));
        }
    }
    if let Some(pat) = &regex {
        let re = regex::Regex::new(pat).map_err(|e| format!("bad regex {pat:?}: {e}"))?;
        if !re.is_match(&hay) {
            return Err(format!("regex {pat:?} did not match"));
        }
    }
    if let Some(sub) = &not {
        if hay.contains(sub) {
            return Err(format!("forbidden substring {sub:?} was present"));
        }
    }
    if text.is_none() && regex.is_none() && not.is_none() {
        return Err("criterion has no text/regex/not".to_string());
    }
    Ok(())
}

pub fn eval_cursor(g: &Grid, c: &CursorAssert) -> Result<(), String> {
    let want = (c.line.saturating_sub(1), c.col.saturating_sub(1));
    if g.cursor == want {
        Ok(())
    } else {
        Err(format!("cursor at {:?}, expected {:?}", g.cursor, want))
    }
}

fn parse_color(s: &str) -> Option<Color> {
    let named = |i| Some(Color::Idx(i));
    match s.to_ascii_lowercase().as_str() {
        "default" => Some(Color::Default),
        "black" => named(0), "red" => named(1), "green" => named(2), "yellow" => named(3),
        "blue" => named(4), "magenta" => named(5), "cyan" => named(6), "white" => named(7),
        other => {
            if let Some(hex) = other.strip_prefix('#') {
                if hex.len() == 6 {
                    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                    let gc = u8::from_str_radix(&hex[2..4], 16).ok()?;
                    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                    return Some(Color::Rgb(r, gc, b));
                }
            }
            other.parse::<u8>().ok().map(Color::Idx)
        }
    }
}

pub fn eval_style(g: &Grid, a: &StyleAssert) -> Result<(), String> {
    // Find the first cell where `a.text` starts (row-by-row), within region if given.
    let (rmin, cmin, rmax, cmax) = match a.region {
        Some([t, l, b, r]) => (
            t.saturating_sub(1), l.saturating_sub(1),
            b.saturating_sub(1).min(g.rows), r.saturating_sub(1).min(g.cols),
        ),
        None => (0, 0, g.rows, g.cols),
    };
    for row in rmin..rmax {
        let line: String = (cmin..cmax)
            .map(|c| g.cells[row as usize][c as usize].ch.as_str())
            .collect();
        if let Some(off) = line.find(&a.text) {
            let col = cmin as usize + off; // byte offset ~ col for ASCII targets
            let cell = &g.cells[row as usize][col];
            if let Some(fg) = &a.fg {
                let want = parse_color(fg).ok_or_else(|| format!("bad color {fg:?}"))?;
                if cell.fg != want {
                    return Err(format!("fg {:?}, expected {:?}", cell.fg, want));
                }
            }
            if let Some(bg) = &a.bg {
                let want = parse_color(bg).ok_or_else(|| format!("bad color {bg:?}"))?;
                if cell.bg != want {
                    return Err(format!("bg {:?}, expected {:?}", cell.bg, want));
                }
            }
            if let Some(b) = a.bold { if cell.bold != b { return Err(format!("bold={}, expected {}", cell.bold, b)); } }
            if let Some(u) = a.underline { if cell.underline != u { return Err(format!("underline={}, expected {}", cell.underline, u)); } }
            if let Some(inv) = a.inverse { if cell.inverse != inv { return Err(format!("inverse={}, expected {}", cell.inverse, inv)); } }
            return Ok(());
        }
    }
    Err(format!("text {:?} not found for style assertion", a.text))
}
```

Add `mod matcher;` to `src/main.rs`.

- [ ] **Step 2: Write failing tests**

Append to `src/matcher.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn grid(bytes: &[u8], rows: u16, cols: u16) -> Grid {
        let mut p = vt100::Parser::new(rows, cols, 0);
        p.process(bytes);
        Grid::from_vt100(p.screen())
    }

    #[test]
    fn substr_and_not() {
        let g = grid(b"Dashboard ready", 1, 20);
        assert!(eval_criterion(&g, &Criterion::Substr("Dashboard".into())).is_ok());
        let not = Criterion::Detailed(CritSpec {
            text: None, regex: None, not: Some("error".into()),
            line: None, region: None, timeout: None,
        });
        assert!(eval_criterion(&g, &not).is_ok());
    }

    #[test]
    fn regex_on_line() {
        let g = grid(b"row1\r\nUser: bob", 2, 20);
        let c = Criterion::Detailed(CritSpec {
            text: None, regex: Some("User: \\w+".into()), not: None,
            line: Some(2), region: None, timeout: None,
        });
        assert!(eval_criterion(&g, &c).is_ok());
    }

    #[test]
    fn cursor_check() {
        let g = grid(b"abc", 1, 10);
        assert!(eval_cursor(&g, &CursorAssert { line: 1, col: 4 }).is_ok());
        assert!(eval_cursor(&g, &CursorAssert { line: 1, col: 1 }).is_err());
    }

    #[test]
    fn style_fg_bold() {
        let g = grid(b"\x1b[1;32mOK\x1b[0m", 1, 5);
        let a = StyleAssert {
            text: "OK".into(), fg: Some("green".into()), bg: None,
            bold: Some(true), underline: None, inverse: None,
            region: None, timeout: None,
        };
        assert!(eval_style(&g, &a).is_ok());
    }
}
```

- [ ] **Step 3: Run tests**

Run: `cargo test matcher::`
Expected: PASS. If `parse_color("green")` disagrees with vt100's ANSI index, align `parse_color` and the test to vt100's actual `Color::Idx` values.

- [ ] **Step 4: Commit**

```bash
git add src/matcher.rs src/main.rs
git commit -m "feat: text/regex/style/cursor matchers with region scoping"
```

---

## Task 6: Snapshots (`snapshot.rs`)

**Files:**
- Create: `src/snapshot.rs`
- Modify: `src/main.rs` (add `mod snapshot;`)

- [ ] **Step 1: Write capture + compare + mask**

`src/snapshot.rs`:

```rust
use crate::model::{Mask, SnapDetail, SnapMode, SnapSpec};
use crate::screen::Grid;
use std::path::{Path, PathBuf};

pub struct Snap {
    pub name: String,
    pub mode: SnapMode,
    pub region: Option<[u16; 4]>,
    pub masks: Vec<Mask>,
}

impl Snap {
    pub fn from_spec(spec: &SnapSpec) -> Snap {
        match spec {
            SnapSpec::Name(n) => Snap { name: n.clone(), mode: SnapMode::Plain, region: None, masks: vec![] },
            SnapSpec::Detailed(SnapDetail { name, mode, region, mask }) => Snap {
                name: name.clone(),
                mode: match mode { SnapMode::Plain => SnapMode::Plain, SnapMode::Ansi => SnapMode::Ansi },
                region: *region,
                masks: mask.iter().map(|m| Mask { regex: m.regex.clone(), with: m.with.clone() }).collect(),
            },
        }
    }
}

/// Render the grid to the snapshot string: region crop, `|line|` delimiters, masks applied.
pub fn render(grid: &Grid, snap: &Snap) -> Result<String, String> {
    // NOTE: v1 always renders plain text; SnapMode::Ansi is captured via grid text too
    // until per-cell SGR re-emission lands (tracked separately). Delimiters guard whitespace.
    let body = match snap.region {
        Some(region) => grid.region_text(region),
        None => grid.text(),
    };
    let mut lines: Vec<String> = body.lines().map(|l| format!("|{l}|")).collect();
    for m in &snap.masks {
        let re = regex::Regex::new(&m.regex).map_err(|e| format!("bad mask regex {:?}: {e}", m.regex))?;
        for line in &mut lines {
            *line = re.replace_all(line, m.with.as_str()).into_owned();
        }
    }
    Ok(lines.join("\n") + "\n")
}

pub fn golden_path(snap_dir: &Path, name: &str) -> PathBuf {
    snap_dir.join(format!("{name}.txt"))
}

pub enum SnapResult {
    Passed,
    Updated,
    Mismatch { expected: String, actual: String },
}

/// Compare rendered output against the golden file, honoring `update`.
pub fn compare(snap_dir: &Path, snap: &Snap, rendered: &str, update: bool) -> std::io::Result<SnapResult> {
    let path = golden_path(snap_dir, &snap.name);
    let existing = std::fs::read_to_string(&path).ok();
    match existing {
        Some(prev) if prev == rendered && !update => Ok(SnapResult::Passed),
        Some(prev) if update => {
            if prev != rendered {
                std::fs::create_dir_all(snap_dir)?;
                std::fs::write(&path, rendered)?;
                Ok(SnapResult::Updated)
            } else {
                Ok(SnapResult::Passed)
            }
        }
        Some(prev) => Ok(SnapResult::Mismatch { expected: prev, actual: rendered.to_string() }),
        None => {
            // first run OR update: write and report Updated
            std::fs::create_dir_all(snap_dir)?;
            std::fs::write(&path, rendered)?;
            Ok(SnapResult::Updated)
        }
    }
}

/// Simple line-by-line diff for the human reporter.
pub fn diff(expected: &str, actual: &str) -> String {
    let mut out = String::new();
    let e: Vec<&str> = expected.lines().collect();
    let a: Vec<&str> = actual.lines().collect();
    for i in 0..e.len().max(a.len()) {
        let el = e.get(i).copied().unwrap_or("");
        let al = a.get(i).copied().unwrap_or("");
        if el == al {
            out.push_str(&format!("  {el}\n"));
        } else {
            out.push_str(&format!("- {el}\n+ {al}\n"));
        }
    }
    out
}
```

Add `mod snapshot;` to `src/main.rs`.

- [ ] **Step 2: Write failing tests**

Append to `src/snapshot.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn grid(bytes: &[u8], rows: u16, cols: u16) -> Grid {
        let mut p = vt100::Parser::new(rows, cols, 0);
        p.process(bytes);
        Grid::from_vt100(p.screen())
    }

    #[test]
    fn render_masks_volatile() {
        let g = grid(b"done in 1234ms", 1, 20);
        let snap = Snap {
            name: "x".into(), mode: SnapMode::Plain, region: None,
            masks: vec![Mask { regex: "\\d+ms".into(), with: "<dur>".into() }],
        };
        let out = render(&g, &snap).unwrap();
        assert!(out.contains("done in <dur>"), "got: {out}");
        assert!(out.starts_with('|'));
    }

    #[test]
    fn compare_creates_then_matches() {
        let dir = tempfile::tempdir().unwrap();
        let g = grid(b"hello", 1, 10);
        let snap = Snap { name: "s".into(), mode: SnapMode::Plain, region: None, masks: vec![] };
        let rendered = render(&g, &snap).unwrap();
        // first run -> Updated (file created)
        assert!(matches!(compare(dir.path(), &snap, &rendered, false).unwrap(), SnapResult::Updated));
        // second run -> Passed
        assert!(matches!(compare(dir.path(), &snap, &rendered, false).unwrap(), SnapResult::Passed));
        // changed content -> Mismatch
        assert!(matches!(compare(dir.path(), &snap, "|different|\n", false).unwrap(), SnapResult::Mismatch { .. }));
    }
}
```

- [ ] **Step 3: Run tests**

Run: `cargo test snapshot::`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add src/snapshot.rs src/main.rs
git commit -m "feat: snapshot capture, region crop, masks, compare/update, diff"
```

---

## Task 7: PTY session (`session.rs`)

**Files:**
- Create: `src/session.rs`
- Modify: `src/main.rs` (add `mod session;`)

- [ ] **Step 1: Write the session**

`src/session.rs`:

```rust
use crate::model::TestFile;
use crate::screen::Grid;
use anyhow::Result;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Shared terminal state written by the reader thread, read by the runner.
struct Shared {
    parser: vt100::Parser,
    last_byte: Instant,
    closed: bool,
}

pub struct PtySession {
    shared: Arc<Mutex<Shared>>,
    writer: Box<dyn std::io::Write + Send>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    cols: u16,
    rows: u16,
}

impl PtySession {
    pub fn spawn(test: &TestFile) -> Result<PtySession> {
        let [cols, rows] = test.size;
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;

        let argv = test.cmd.argv();
        let mut cmd = CommandBuilder::new(&argv[0]);
        for a in &argv[1..] {
            cmd.arg(a);
        }
        if let Some(cwd) = &test.cwd {
            cmd.cwd(cwd);
        } else if let Ok(cwd) = std::env::current_dir() {
            // portable-pty defaults an unset cwd to $HOME; inherit the harness's
            // cwd instead so relative `cmd` paths resolve as authors expect.
            cmd.cwd(cwd);
        }
        if test.env_clear || !test.env_inherit {
            cmd.env_clear();
        }
        // sane terminal env, unless user overrides
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLUMNS", cols.to_string());
        cmd.env("LINES", rows.to_string());
        for (k, v) in &test.env {
            let expanded = expand_env(v);
            cmd.env(k, expanded);
        }

        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let shared = Arc::new(Mutex::new(Shared {
            parser: vt100::Parser::new(rows, cols, 0),
            last_byte: Instant::now(),
            closed: false,
        }));

        let reader_shared = Arc::clone(&shared);
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let mut s = reader_shared.lock().unwrap();
                        s.closed = true;
                        break;
                    }
                    Ok(n) => {
                        let mut s = reader_shared.lock().unwrap();
                        s.parser.process(&buf[..n]);
                        s.last_byte = Instant::now();
                    }
                }
            }
        });

        Ok(PtySession { shared, writer, master: pair.master, child, cols, rows })
    }

    /// Current screen as an owned Grid.
    pub fn grid(&self) -> Grid {
        let s = self.shared.lock().unwrap();
        Grid::from_vt100(s.parser.screen())
    }

    /// Milliseconds since the last byte arrived from the child.
    pub fn idle_for(&self) -> Duration {
        let s = self.shared.lock().unwrap();
        s.last_byte.elapsed()
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()?;
        Ok(())
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
        self.cols = cols;
        self.rows = rows;
        Ok(())
    }

    /// Poll for process exit; returns Some(code) if exited.
    pub fn try_exit_code(&mut self) -> Option<i32> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(status.exit_code() as i32),
            _ => None,
        }
    }

    /// Wait up to `timeout` for exit; returns the code or None on timeout.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<i32> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = self.try_exit_code() {
                return Some(code);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Expand ${VAR} references from the current process environment.
fn expand_env(v: &str) -> String {
    let re = regex::Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}").unwrap();
    re.replace_all(v, |caps: &regex::Captures| {
        std::env::var(&caps[1]).unwrap_or_default()
    })
    .into_owned()
}
```

Add `mod session;` to `src/main.rs`.

- [ ] **Step 2: Write an integration-style unit test**

Append to `src/session.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_file;

    #[test]
    fn spawns_and_reads_output() {
        let f = parse_file("name: t\ncmd: [sh, -c, \"printf hello\"]\nsize: [20, 3]\nsteps: []\n").unwrap();
        let sess = PtySession::spawn(&f).unwrap();
        // poll up to 2s for the text
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if sess.grid().text().contains("hello") {
                break;
            }
            assert!(Instant::now() < deadline, "never saw 'hello'");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn reports_exit_code() {
        let f = parse_file("name: t\ncmd: [sh, -c, \"exit 3\"]\nsteps: []\n").unwrap();
        let mut sess = PtySession::spawn(&f).unwrap();
        assert_eq!(sess.wait_exit(Duration::from_secs(2)), Some(3));
    }
}
```

- [ ] **Step 3: Run tests**

Run: `cargo test session::`
Expected: PASS. (These spawn real `sh`; they work on macOS/Linux.)

- [ ] **Step 4: Commit**

```bash
git add src/session.rs src/main.rs
git commit -m "feat: PtySession with background reader, idle clock, resize, exit"
```

---

## Task 8: Runner (`runner.rs`)

Executes a `TestFile` step-by-step: polling waits/asserts to their timeout, quiescence before snapshots, `wait_idle`, and collecting per-step outcomes.

**Files:**
- Create: `src/report.rs` (outcome types first, so runner can use them)
- Create: `src/runner.rs`
- Modify: `src/main.rs` (add `mod report; mod runner;`)

- [ ] **Step 1: Define outcome types in `report.rs`**

`src/report.rs`:

```rust
use serde::Serialize;

#[derive(Debug, Serialize, PartialEq)]
pub enum Status {
    Passed,
    Updated,
    Failed,
    Error,
}

#[derive(Debug, Serialize)]
pub struct StepOutcome {
    pub index: usize,
    pub kind: String,
    pub status: Status,
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>, // full screen dump on failure
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,   // snapshot diff on mismatch
}

#[derive(Debug, Serialize)]
pub struct FileOutcome {
    pub name: String,
    pub path: String,
    pub steps: Vec<StepOutcome>,
    pub status: Status,
}

impl FileOutcome {
    pub fn compute_status(steps: &[StepOutcome]) -> Status {
        if steps.iter().any(|s| s.status == Status::Error) {
            Status::Error
        } else if steps.iter().any(|s| s.status == Status::Failed) {
            Status::Failed
        } else if steps.iter().any(|s| s.status == Status::Updated) {
            Status::Updated
        } else {
            Status::Passed
        }
    }
}
```

- [ ] **Step 2: Write the runner**

`src/runner.rs`:

```rust
use crate::keys::key_bytes;
use crate::matcher::{eval_criterion, eval_cursor, eval_style};
use crate::model::{Idle, SnapSpec, Step, TestFile};
use crate::report::{FileOutcome, Status, StepOutcome};
use crate::session::PtySession;
use crate::snapshot::{compare, render, Snap, SnapResult};
use std::path::Path;
use std::time::{Duration, Instant};

pub struct RunOpts {
    pub update: bool,
    pub timeout_scale: f64,
}

pub fn run_file(test: &TestFile, path: &Path, opts: &RunOpts) -> FileOutcome {
    let snap_dir = snap_dir_for(path);
    let mut steps_out = Vec::new();

    let mut sess = match PtySession::spawn(test) {
        Ok(s) => s,
        Err(e) => {
            steps_out.push(StepOutcome {
                index: 0, kind: "spawn".into(), status: Status::Error,
                message: Some(format!("spawn failed: {e}")), screen: None, diff: None,
            });
            return FileOutcome {
                name: test.name.clone(), path: path.display().to_string(),
                status: Status::Error, steps: steps_out,
            };
        }
    };

    let default_to = scale(test.default_timeout.get(), opts.timeout_scale);
    let quiescence = test.quiescence.get();

    for (i, step) in test.steps.iter().enumerate() {
        let out = run_step(&mut sess, step, i, default_to, quiescence, opts, &snap_dir);
        let failed = matches!(out.status, Status::Failed | Status::Error);
        steps_out.push(out);
        if failed {
            break; // stop this file on first failure
        }
    }

    let status = FileOutcome::compute_status(&steps_out);
    FileOutcome { name: test.name.clone(), path: path.display().to_string(), status, steps: steps_out }
}

fn run_step(
    sess: &mut PtySession, step: &Step, i: usize,
    default_to: Duration, quiescence: Duration, opts: &RunOpts, snap_dir: &Path,
) -> StepOutcome {
    let kind = step_kind(step);
    match step {
        Step::WaitFor(crit) | Step::AssertText(crit) => {
            let to = crit_timeout(crit).map(|d| scale(d, opts.timeout_scale)).unwrap_or(default_to);
            poll(sess, to, |g| eval_criterion(g, crit), i, kind)
        }
        Step::ExpectStdout(crit) | Step::ExpectStderr(crit) => {
            // In pty mode both streams feed the screen; evaluate against the grid.
            let to = crit_timeout(crit).map(|d| scale(d, opts.timeout_scale)).unwrap_or(default_to);
            poll(sess, to, |g| eval_criterion(g, crit), i, kind)
        }
        Step::AssertCursor(c) => {
            poll(sess, default_to, |g| eval_cursor(g, c), i, kind)
        }
        Step::AssertStyle(a) => {
            let to = a.timeout.map(|d| scale(d.get(), opts.timeout_scale)).unwrap_or(default_to);
            poll(sess, to, |g| eval_style(g, a), i, kind)
        }
        Step::Send(text) => {
            match sess.write_bytes(unescape(text).as_bytes()) {
                Ok(()) => ok(i, kind),
                Err(e) => err(i, kind, format!("write failed: {e}")),
            }
        }
        Step::SendKeys(names) => {
            for name in names {
                match key_bytes(name) {
                    Ok(bytes) => { if let Err(e) = sess.write_bytes(&bytes) { return err(i, kind, format!("write failed: {e}")); } }
                    Err(e) => return err(i, kind, e),
                }
            }
            ok(i, kind)
        }
        Step::WaitIdle(idle) => {
            let (quiet, to) = idle_params(idle, quiescence, default_to, opts.timeout_scale);
            wait_idle(sess, quiet, to, i, kind)
        }
        Step::Snapshot(spec) => run_snapshot(sess, spec, quiescence, opts, snap_dir, i, kind),
        Step::Resize([c, r]) => {
            match sess.resize(*c, *r) {
                Ok(()) => ok(i, kind),
                Err(e) => err(i, kind, format!("resize failed: {e}")),
            }
        }
        Step::Sleep(d) => { std::thread::sleep(d.get()); ok(i, kind) }
        Step::ExpectExit(code) => {
            match sess.wait_exit(default_to) {
                Some(actual) if actual == *code => ok(i, kind),
                Some(actual) => fail(sess, i, kind, format!("exited {actual}, expected {code}")),
                None => fail(sess, i, kind, "process did not exit before timeout".into()),
            }
        }
    }
}

fn run_snapshot(
    sess: &mut PtySession, spec: &SnapSpec, quiescence: Duration,
    opts: &RunOpts, snap_dir: &Path, i: usize, kind: String,
) -> StepOutcome {
    // settle: wait until idle for the quiescence window (best-effort, capped)
    let cap = Instant::now() + Duration::from_secs(5);
    while sess.idle_for() < quiescence && Instant::now() < cap {
        std::thread::sleep(Duration::from_millis(10));
    }
    let snap = Snap::from_spec(spec);
    let grid = sess.grid();
    let rendered = match render(&grid, &snap) {
        Ok(r) => r,
        Err(e) => return err(i, kind, e),
    };
    match compare(snap_dir, &snap, &rendered, opts.update) {
        Ok(SnapResult::Passed) => ok(i, kind),
        Ok(SnapResult::Updated) => StepOutcome { index: i, kind, status: Status::Updated, message: Some(format!("snapshot '{}' written", snap.name)), screen: None, diff: None },
        Ok(SnapResult::Mismatch { expected, actual }) => StepOutcome {
            index: i, kind, status: Status::Failed,
            message: Some(format!("snapshot '{}' mismatch", snap.name)),
            screen: None, diff: Some(crate::snapshot::diff(&expected, &actual)),
        },
        Err(e) => err(i, kind, format!("snapshot io error: {e}")),
    }
}

/// Poll a predicate against the live grid until it passes or the timeout fires.
fn poll(sess: &PtySession, timeout: Duration, mut pred: impl FnMut(&crate::screen::Grid) -> Result<(), String>, i: usize, kind: String) -> StepOutcome {
    let deadline = Instant::now() + timeout;
    let mut last_err = String::from("timed out");
    loop {
        let g = sess.grid();
        match pred(&g) {
            Ok(()) => return ok(i, kind),
            Err(e) => last_err = e,
        }
        if Instant::now() >= deadline {
            return StepOutcome {
                index: i, kind, status: Status::Failed,
                message: Some(last_err), screen: Some(sess.grid().text()), diff: None,
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_idle(sess: &PtySession, quiet: Duration, timeout: Duration, i: usize, kind: String) -> StepOutcome {
    let deadline = Instant::now() + timeout;
    loop {
        if sess.idle_for() >= quiet {
            return ok(i, kind);
        }
        if Instant::now() >= deadline {
            return StepOutcome {
                index: i, kind, status: Status::Failed,
                message: Some(format!("still producing output after {timeout:?}")),
                screen: Some(sess.grid().text()), diff: None,
            };
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// --- helpers ---

fn snap_dir_for(path: &Path) -> std::path::PathBuf {
    // login.tui.yaml -> login.tui.snap/
    let file = path.file_name().and_then(|s| s.to_str()).unwrap_or("test");
    let base = file.strip_suffix(".yaml").or_else(|| file.strip_suffix(".yml")).unwrap_or(file);
    path.with_file_name(format!("{base}.snap"))
}

fn scale(d: Duration, factor: f64) -> Duration {
    if factor <= 0.0 { d } else { Duration::from_secs_f64(d.as_secs_f64() * factor) }
}

fn crit_timeout(c: &crate::model::Criterion) -> Option<Duration> {
    match c {
        crate::model::Criterion::Detailed(spec) => spec.timeout.map(|d| d.get()),
        _ => None,
    }
}

fn idle_params(idle: &Idle, quiescence: Duration, default_to: Duration, scale_f: f64) -> (Duration, Duration) {
    match idle {
        Idle::Quiet(d) => (d.get(), scale(default_to, scale_f)),
        Idle::Detailed { quiet, timeout } => (
            quiet.map(|d| d.get()).unwrap_or(quiescence),
            timeout.map(|d| scale(d.get(), scale_f)).unwrap_or(scale(default_to, scale_f)),
        ),
    }
}

fn step_kind(s: &Step) -> String {
    match s {
        Step::WaitFor(_) => "wait_for", Step::WaitIdle(_) => "wait_idle",
        Step::Send(_) => "send", Step::SendKeys(_) => "send_keys",
        Step::AssertText(_) => "assert_text", Step::AssertStyle(_) => "assert_style",
        Step::AssertCursor(_) => "assert_cursor", Step::Snapshot(_) => "snapshot",
        Step::Resize(_) => "resize", Step::Sleep(_) => "sleep",
        Step::ExpectExit(_) => "expect_exit", Step::ExpectStdout(_) => "expect_stdout",
        Step::ExpectStderr(_) => "expect_stderr",
    }.to_string()
}

/// Interpret \n \r \t escapes in a `send` string.
fn unescape(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\r", "\r").replace("\\t", "\t")
}

fn ok(i: usize, kind: String) -> StepOutcome {
    StepOutcome { index: i, kind, status: Status::Passed, message: None, screen: None, diff: None }
}
fn err(i: usize, kind: String, msg: String) -> StepOutcome {
    StepOutcome { index: i, kind, status: Status::Error, message: Some(msg), screen: None, diff: None }
}
fn fail(sess: &PtySession, i: usize, kind: String, msg: String) -> StepOutcome {
    StepOutcome { index: i, kind, status: Status::Failed, message: Some(msg), screen: Some(sess.grid().text()), diff: None }
}
```

Add `mod report; mod runner;` to `src/main.rs`.

- [ ] **Step 3: Write an integration test for the runner**

Append to `src/runner.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_file;

    fn opts() -> RunOpts { RunOpts { update: false, timeout_scale: 1.0 } }

    #[test]
    fn wait_send_exit_flow() {
        // A shell that echoes a prompt, reads a line, then exits with that as status is complex;
        // keep it simple: print marker, then exit 0.
        let y = "name: t\ncmd: [sh, -c, \"printf ready\"]\nsize: [20, 3]\nsteps:\n  - wait_for: \"ready\"\n  - expect_exit: 0\n";
        let f = parse_file(y).unwrap();
        let out = run_file(&f, std::path::Path::new("/tmp/t.tui.yaml"), &opts());
        assert_eq!(out.status, Status::Passed, "{:?}", out.steps);
    }

    #[test]
    fn wait_for_times_out_and_fails() {
        let y = "name: t\ncmd: [sh, -c, \"printf nope\"]\ndefault_timeout: 300ms\nsteps:\n  - wait_for: \"never\"\n";
        let f = parse_file(y).unwrap();
        let out = run_file(&f, std::path::Path::new("/tmp/t.tui.yaml"), &opts());
        assert_eq!(out.status, Status::Failed);
        assert!(out.steps[0].screen.is_some());
    }
}
```

- [ ] **Step 4: Run tests**

Run: `cargo test runner::`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/report.rs src/runner.rs src/main.rs
git commit -m "feat: step runner with polling, quiescence, wait_idle, timeouts"
```

---

## Task 9: Reporters (`report.rs` additions)

**Files:**
- Modify: `src/report.rs` (add human + json rendering)

- [ ] **Step 1: Add reporter functions**

Append to `src/report.rs`:

```rust
use owo_colors::OwoColorize;

pub fn print_human(files: &[FileOutcome], color: bool) {
    for f in files {
        let mark = match f.status {
            Status::Passed => "PASS".to_string(),
            Status::Updated => "UPDATED".to_string(),
            Status::Failed => "FAIL".to_string(),
            Status::Error => "ERROR".to_string(),
        };
        let header = format!("[{mark}] {} ({})", f.name, f.path);
        if color {
            match f.status {
                Status::Passed => println!("{}", header.green()),
                Status::Updated => println!("{}", header.yellow()),
                _ => println!("{}", header.red()),
            }
        } else {
            println!("{header}");
        }
        for s in &f.steps {
            let symbol = match s.status {
                Status::Passed => "  ✓", Status::Updated => "  ~",
                Status::Failed => "  ✗", Status::Error => "  ‼",
            };
            println!("{symbol} step {} {}", s.index, s.kind);
            if let Some(m) = &s.message {
                println!("      {m}");
            }
            if let Some(d) = &s.diff {
                println!("{d}");
            }
            if let Some(screen) = &s.screen {
                println!("      --- screen ---");
                for line in screen.lines() {
                    println!("      {line}");
                }
            }
        }
    }
}

pub fn print_json(files: &[FileOutcome]) {
    println!("{}", serde_json::to_string_pretty(files).unwrap());
}

/// Process exit code: 0 all pass/updated, 1 any fail, 2 any error.
pub fn exit_code(files: &[FileOutcome]) -> i32 {
    if files.iter().any(|f| f.status == Status::Error) {
        2
    } else if files.iter().any(|f| f.status == Status::Failed) {
        1
    } else {
        0
    }
}
```

- [ ] **Step 2: Write tests**

Append to `src/report.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn step(status: Status) -> StepOutcome {
        StepOutcome { index: 0, kind: "wait_for".into(), status, message: None, screen: None, diff: None }
    }

    #[test]
    fn exit_codes() {
        let pass = FileOutcome { name: "a".into(), path: "a".into(), steps: vec![step(Status::Passed)], status: Status::Passed };
        let failed = FileOutcome { name: "b".into(), path: "b".into(), steps: vec![step(Status::Failed)], status: Status::Failed };
        let errored = FileOutcome { name: "c".into(), path: "c".into(), steps: vec![step(Status::Error)], status: Status::Error };
        assert_eq!(exit_code(&[pass]), 0);
        assert_eq!(exit_code(std::slice::from_ref(&failed)), 1);
        assert_eq!(exit_code(&[failed, errored]), 2);
    }

    #[test]
    fn json_serializes() {
        let f = FileOutcome { name: "a".into(), path: "a".into(), steps: vec![step(Status::Passed)], status: Status::Passed };
        let s = serde_json::to_string(&[f]).unwrap();
        assert!(s.contains("\"Passed\""));
    }
}
```

- [ ] **Step 3: Run tests**

Run: `cargo test report::`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add src/report.rs
git commit -m "feat: human + json reporters and process exit codes"
```

---

## Task 10: CLI wiring (`cli.rs` + `main.rs`)

**Files:**
- Create: `src/cli.rs`
- Modify: `src/main.rs` (dispatch `run`, discovery, parallel jobs, exit code)

- [ ] **Step 1: Define the CLI**

`src/cli.rs`:

```rust
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(name = "testtui", version, about = "Test TUIs/CLIs via PTY + VT100 emulation")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Run one or more .tui.yaml test files (or directories).
    Run(RunArgs),
}

#[derive(Parser)]
pub struct RunArgs {
    /// Files or directories (directories are globbed for **/*.tui.yaml).
    pub paths: Vec<String>,
    /// Accept/refresh snapshots instead of failing.
    #[arg(short, long)]
    pub update: bool,
    /// Only run tests whose name contains this substring.
    #[arg(long)]
    pub filter: Option<String>,
    /// Output format.
    #[arg(long, value_enum, default_value_t = Format::Human)]
    pub format: Format,
    /// Parallel jobs (default: number of CPUs).
    #[arg(long)]
    pub jobs: Option<usize>,
    /// Multiply all timeouts (slow CI machines).
    #[arg(long, default_value_t = 1.0)]
    pub timeout_scale: f64,
    /// Disable colored output.
    #[arg(long)]
    pub no_color: bool,
}

#[derive(Copy, Clone, ValueEnum)]
pub enum Format {
    Human,
    Json,
}
```

- [ ] **Step 2: Add discovery helper with a test**

Append to `src/cli.rs`:

```rust
use std::path::PathBuf;

/// Expand paths into concrete .tui.yaml files. Directories are searched recursively.
pub fn discover(paths: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        let path = PathBuf::from(p);
        if path.is_dir() {
            let pat = format!("{}/**/*.tui.yaml", p.trim_end_matches('/'));
            if let Ok(entries) = glob::glob(&pat) {
                out.extend(entries.filter_map(Result::ok));
            }
        } else if path.exists() {
            out.push(path);
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn discovers_files_in_dir() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.tui.yaml");
        let mut fh = std::fs::File::create(&f).unwrap();
        writeln!(fh, "name: x\ncmd: [true]\nsteps: []").unwrap();
        let found = discover(&[dir.path().display().to_string()]);
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("a.tui.yaml"));
    }
}
```

- [ ] **Step 3: Wire `main.rs`**

Replace `src/main.rs` with:

```rust
mod cli;
mod dur;
mod keys;
mod matcher;
mod model;
mod report;
mod runner;
mod screen;
mod session;
mod snapshot;

use clap::Parser;
use cli::{Cli, Command, Format};

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Run(args) => {
            let files = cli::discover(&args.paths);
            if files.is_empty() {
                eprintln!("no .tui.yaml files found");
                std::process::exit(2);
            }

            let opts_update = args.update;
            let opts_scale = args.timeout_scale;
            let filter = args.filter.clone();

            // Parse + run. Parallelism via a simple scoped thread pool.
            let jobs = args.jobs.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1));
            let outcomes = run_all(&files, jobs, opts_update, opts_scale, filter.as_deref());

            match args.format {
                Format::Human => report::print_human(&outcomes, !args.no_color),
                Format::Json => report::print_json(&outcomes),
            }
            std::process::exit(report::exit_code(&outcomes));
        }
    }
}

fn run_all(
    files: &[std::path::PathBuf], jobs: usize, update: bool, scale: f64, filter: Option<&str>,
) -> Vec<report::FileOutcome> {
    use std::sync::{Arc, Mutex};
    let queue = Arc::new(Mutex::new(files.to_vec()));
    let results = Arc::new(Mutex::new(Vec::new()));
    let mut handles = Vec::new();
    let filter = filter.map(|s| s.to_string());

    for _ in 0..jobs.max(1) {
        let queue = Arc::clone(&queue);
        let results = Arc::clone(&results);
        let filter = filter.clone();
        handles.push(std::thread::spawn(move || loop {
            let next = { queue.lock().unwrap().pop() };
            let Some(path) = next else { break };
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    results.lock().unwrap().push(report::FileOutcome {
                        name: path.display().to_string(), path: path.display().to_string(),
                        status: report::Status::Error,
                        steps: vec![report::StepOutcome { index: 0, kind: "read".into(), status: report::Status::Error, message: Some(format!("{e}")), screen: None, diff: None }],
                    });
                    continue;
                }
            };
            let test = match model::parse_file(&text) {
                Ok(t) => t,
                Err(e) => {
                    results.lock().unwrap().push(report::FileOutcome {
                        name: path.display().to_string(), path: path.display().to_string(),
                        status: report::Status::Error,
                        steps: vec![report::StepOutcome { index: 0, kind: "parse".into(), status: report::Status::Error, message: Some(format!("{e}")), screen: None, diff: None }],
                    });
                    continue;
                }
            };
            if let Some(f) = &filter {
                if !test.name.contains(f.as_str()) { continue; }
            }
            let outcome = runner::run_file(&test, &path, &runner::RunOpts { update, timeout_scale: scale });
            results.lock().unwrap().push(outcome);
        }));
    }
    for h in handles { let _ = h.join(); }
    Arc::try_unwrap(results).unwrap().into_inner().unwrap()
}
```

**NOTE:** parallelism is handled by the hand-rolled thread pool in `run_all` — do not add a rayon or other parallelism dependency.

- [ ] **Step 4: Build and run tests**

Run: `cargo build && cargo test`
Expected: builds; all unit + integration tests PASS.

- [ ] **Step 5: Smoke-test the binary manually**

Run:
```bash
cat > /tmp/echo.tui.yaml <<'EOF'
name: echo smoke
cmd: [sh, -c, "printf 'hello world'"]
size: [40, 3]
steps:
  - wait_for: "hello world"
  - expect_exit: 0
EOF
cargo run -- run /tmp/echo.tui.yaml
```
Expected: prints `[PASS] echo smoke ...`, exit code 0. Verify with `echo $?`.

- [ ] **Step 6: Commit**

```bash
git add src/cli.rs src/main.rs
git commit -m "feat: run subcommand, file discovery, parallel execution, exit codes"
```

---

## Task 11: Fixtures + integration suite

**Files:**
- Create: `tests/fixtures/stream.sh` (streams output with a delay — exercises wait_idle)
- Create: `tests/fixtures/colorbox.sh` (draws colored + bold text, moves cursor)
- Create: `tests/integration.rs`
- Create: `tests/cases/*.tui.yaml`

- [ ] **Step 1: Create fixture scripts**

`tests/fixtures/stream.sh`:

```sh
#!/bin/sh
printf 'starting\n'
sleep 0.3
printf 'working...\n'
sleep 0.3
printf 'DONE\n'
```

`tests/fixtures/colorbox.sh`:

```sh
#!/bin/sh
# bold green OK at top-left, then a status line
printf '\033[1;32mOK\033[0m normal text\n'
printf 'status: ready\n'
```

Make them executable in the test (chmod) or invoke via `sh <path>`; the YAML uses `sh` to avoid exec-bit issues:

- [ ] **Step 2: Create test cases**

`tests/cases/stream.tui.yaml`:

```yaml
name: streaming settles
cmd: [sh, tests/fixtures/stream.sh]
size: [40, 6]
default_timeout: 3s
steps:
  - wait_for: "starting"
  - wait_for: "DONE"
  - wait_idle: 400ms
  - expect_exit: 0
```

`tests/cases/color.tui.yaml`:

```yaml
name: color and style
cmd: [sh, tests/fixtures/colorbox.sh]
size: [40, 4]
steps:
  - wait_for: "ready"
  - assert_style: { text: "OK", fg: green, bold: true }
  - assert_text: "status: ready"
  - expect_exit: 0
```

`tests/cases/snapshot.tui.yaml`:

```yaml
name: masked snapshot
cmd: [sh, -c, "printf 'total 42ms\\n'"]
size: [40, 3]
steps:
  - wait_for: "total"
  - snapshot: { name: totals, mask: [ { regex: "\\d+ms", with: "<dur>" } ] }
  - expect_exit: 0
```

- [ ] **Step 3: Write the integration harness**

`tests/integration.rs`:

```rust
use std::process::Command;

/// Run the built binary on a case and return (exit code, stdout).
fn run_case(path: &str, extra: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_testtui"))
        .arg("run")
        .arg(path)
        .args(extra)
        .output()
        .expect("run testtui");
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned())
}

#[test]
fn streaming_case_passes() {
    let (code, out) = run_case("tests/cases/stream.tui.yaml", &["--no-color"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("PASS"));
}

#[test]
fn color_case_passes() {
    let (code, out) = run_case("tests/cases/color.tui.yaml", &["--no-color"]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn snapshot_creates_then_passes() {
    // clean any prior snapshot
    let _ = std::fs::remove_dir_all("tests/cases/snapshot.tui.snap");
    // first run: creates snapshot -> exit 0 (Updated is not a failure)
    let (code1, _) = run_case("tests/cases/snapshot.tui.yaml", &["--no-color"]);
    assert_eq!(code1, 0);
    // second run: matches -> pass
    let (code2, out2) = run_case("tests/cases/snapshot.tui.yaml", &["--no-color"]);
    assert_eq!(code2, 0, "{out2}");
    assert!(out2.contains("PASS"));
    // the golden should have the masked duration
    let golden = std::fs::read_to_string("tests/cases/snapshot.tui.snap/totals.txt").unwrap();
    assert!(golden.contains("<dur>"), "golden: {golden}");
}
```

- [ ] **Step 4: Run the integration suite**

Run: `cargo test --test integration`
Expected: all three PASS. (Tests run relative to the crate root, so the `tests/fixtures/...` paths resolve.)

- [ ] **Step 5: Commit**

```bash
git add tests/
git commit -m "test: fixtures + integration suite (streaming, color, masked snapshot)"
```

---

## Task 12: Opt-in `cap` real-target example

**Files:**
- Create: `examples/cap/cap-edit.tui.yaml`
- Create: `examples/cap/README.md`

- [ ] **Step 1: Create the example test**

`examples/cap/cap-edit.tui.yaml`:

```yaml
name: cap approves an edit
cmd: [cargo, run, -q, -p, cap, --, "add a doc comment to src/lib.rs"]
cwd: /Users/liliang/Things/AI/base-rs/harness/examples/cap
size: [100, 30]
default_timeout: 10s
env_inherit: true
steps:
  - wait_for: { regex: "hash_edit|write_file", timeout: 120s }
  - wait_for: "y/N/a"
  - assert_text: { text: "y/N/a", region: [1, 1, 30, 100] }
  - send_keys: ["a"]
  - wait_idle: 3s
  - snapshot: { name: cap_prompt, region: [28, 1, 30, 100] }
```

- [ ] **Step 2: Document how to run it**

`examples/cap/README.md`:

```markdown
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
```

- [ ] **Step 3: Verify it at least parses (no run)**

Run:
```bash
cargo run -- run examples/cap/cap-edit.tui.yaml --no-color || true
```
Expected: it attempts to spawn `cargo run -p cap`; without keys it may fail the wait — that's fine, this task only proves the file is valid YAML and the harness drives it. Do NOT gate CI on this.

- [ ] **Step 4: Commit**

```bash
git add examples/
git commit -m "docs: opt-in cap real-target example"
```

---

## Self-review notes (addressed)

- **Spec coverage:** all four assertion families (text/regex → Task 5; style/cursor → Task 5; snapshot → Task 6; exit/stdout/stderr → Task 8), poll+quiescence+wait_idle (Task 8), region+mask (Tasks 4/6), env inherit/clear/expand (Task 7), alt-screen/TERM/background reader (Task 7), human+json reporters + exit codes (Task 9), discovery + parallel jobs + timeout-scale (Task 10), agentic-CLI support proven by the streaming fixture (Task 11) and cap example (Task 12).
- **Deferred deliberately (matches spec non-goals):** AI layer, `record` subcommand, mouse input, and true per-cell ANSI snapshot re-emission (`SnapMode::Ansi` currently renders plain text with a documented note in Task 6 — a follow-up can add SGR re-emission via `vt100`'s `contents_formatted`).
- **Type consistency:** `Grid`, `CellSnap`, `Color`, `Criterion`/`CritSpec`, `StyleAssert`, `CursorAssert`, `Snap`/`SnapSpec`, `StepOutcome`/`FileOutcome`/`Status`, `RunOpts` names are used identically across tasks.
- **pty:false mode:** the model carries the `pty` flag; v1 runner treats stdout/stderr assertions against the screen grid (works in PTY mode). Genuine pipe-mode separation is a small follow-up (spawn without a PTY, capture pipes) — flagged here, not silently dropped.
