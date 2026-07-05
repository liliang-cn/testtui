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
    /// (ai) Generate a .tui.yaml test by driving a real TUI with an LLM agent.
    #[cfg(feature = "ai")]
    Gen(GenArgs),
    /// (ai) Explore a TUI autonomously to hunt for bugs.
    #[cfg(feature = "ai")]
    Explore(ExploreArgs),
    /// (mcp) Run an MCP stdio server exposing testtui to agents.
    #[cfg(feature = "mcp")]
    Mcp(McpArgs),
}

#[cfg(feature = "mcp")]
#[derive(Parser)]
pub struct McpArgs {
    /// Directory where the `snapshot` tool writes goldens.
    #[arg(long, default_value = ".testtui-mcp-snap")]
    pub snap_dir: String,
}

#[cfg(feature = "ai")]
#[derive(Parser)]
pub struct GenArgs {
    /// Command to launch (everything after `--`), e.g. -- myapp --tui
    #[arg(last = true, required = true)]
    pub cmd: Vec<String>,
    /// Natural-language goal to steer generation.
    #[arg(long)]
    pub goal: Option<String>,
    /// Test name (file becomes <name>.tui.yaml).
    #[arg(long, default_value = "generated")]
    pub name: String,
    /// Output directory.
    #[arg(long, default_value = "tests")]
    pub out: String,
    /// Terminal size cols,rows.
    #[arg(long, default_value = "80,24")]
    pub size: String,
    /// Max agent steps (cost guard).
    #[arg(long, default_value_t = 20)]
    pub max_steps: u32,
    /// Provider (deepseek|openai|dashscope|ollama).
    #[arg(long)]
    pub provider: Option<String>,
    /// Model name override.
    #[arg(long)]
    pub model: Option<String>,
    /// Base URL override.
    #[arg(long)]
    pub base_url: Option<String>,
}

#[cfg(feature = "ai")]
#[derive(Parser)]
pub struct ExploreArgs {
    #[arg(last = true, required = true)]
    pub cmd: Vec<String>,
    #[arg(long, default_value = "test-findings")]
    pub out: String,
    #[arg(long, default_value = "80,24")]
    pub size: String,
    #[arg(long, default_value_t = 25)]
    pub max_steps: u32,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub base_url: Option<String>,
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
    /// (ai) On snapshot failure, ask an LLM to triage intended-change vs regression.
    #[cfg(feature = "ai")]
    #[arg(long)]
    pub heal: bool,
    #[cfg(feature = "ai")]
    #[arg(long)]
    pub provider: Option<String>,
}

#[derive(Copy, Clone, ValueEnum)]
pub enum Format {
    Human,
    Json,
}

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
