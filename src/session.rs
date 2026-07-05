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
        let argv = test.cmd.argv();
        if argv.is_empty() {
            anyhow::bail!("cmd is empty: nothing to spawn");
        }

        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;

        let mut cmd = CommandBuilder::new(&argv[0]);
        for a in &argv[1..] {
            cmd.arg(a);
        }
        if let Some(cwd) = &test.cwd {
            cmd.cwd(cwd);
        } else if let Ok(cwd) = std::env::current_dir() {
            // portable-pty defaults an unset cwd to the home directory; inherit
            // the harness's cwd instead so relative cmd paths resolve as expected.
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

    /// True once the child closed the PTY (EOF / read error): no more output.
    pub fn is_closed(&self) -> bool {
        self.shared.lock().unwrap().closed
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

    #[test]
    fn empty_cmd_errors_not_panics() {
        // an empty argv must return an error, never index-panic on argv[0]
        let f = parse_file("name: t\ncmd: []\nsteps: []\n").unwrap();
        assert!(PtySession::spawn(&f).is_err());
    }
}
