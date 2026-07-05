use crate::model::parse_file;
use crate::screen::Grid;
use crate::session::PtySession;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// One live TUI at a time, shared across all interactive MCP tools.
pub struct McpState {
    pub session: Option<PtySession>,
    pub size: [u16; 2],
    pub snap_dir: PathBuf,
    pub snap_n: usize,
}

pub type Shared = Arc<Mutex<McpState>>;

impl McpState {
    pub fn new(snap_dir: PathBuf) -> Self {
        McpState { session: None, size: [80, 24], snap_dir, snap_n: 0 }
    }

    pub fn grid(&self) -> Option<Grid> {
        self.session.as_ref().map(|s| s.grid())
    }

    pub fn screen_text(&self) -> String {
        match &self.session {
            Some(s) => s.grid().text(),
            None => "(no session — call spawn first)".to_string(),
        }
    }

    /// Spawn `cmd` in a fresh PTY, replacing any running session.
    pub fn spawn_session(&mut self, cmd: &[String], size: [u16; 2], env: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        if cmd.is_empty() {
            return Err("cmd must be a non-empty command".into());
        }
        let env_obj: serde_json::Value = json!(env);
        let doc = json!({ "name": "mcp", "cmd": cmd, "size": size, "env": env_obj, "steps": [] });
        let yaml = serde_yaml::to_string(&doc).map_err(|e| e.to_string())?;
        let tf = parse_file(&yaml).map_err(|e| e.to_string())?;
        let sess = PtySession::spawn(&tf).map_err(|e| e.to_string())?;
        self.session = Some(sess); // dropping the old one kills it
        self.size = size;
        Ok(())
    }
}
