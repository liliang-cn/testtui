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
    // serde_yaml 0.9 represents externally-tagged enums with `!tag` syntax by
    // default; the design's YAML uses single-key maps (e.g. `- wait_for: "hi"`),
    // so we deserialize through singleton_map_recursive to accept that form.
    let de = serde_yaml::Deserializer::from_str(text);
    Ok(serde_yaml::with::singleton_map_recursive::deserialize(de)?)
}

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
