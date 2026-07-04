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
