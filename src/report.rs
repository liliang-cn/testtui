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
