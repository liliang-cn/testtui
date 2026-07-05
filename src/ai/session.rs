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
