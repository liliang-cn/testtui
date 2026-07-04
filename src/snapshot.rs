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
    if snap.mode == SnapMode::Ansi {
        return Err("snapshot mode: ansi is not implemented in v1; use plain mode".into());
    }
    // Delimiters guard leading/trailing whitespace in each line.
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
    fn ansi_mode_is_explicit_error() {
        let g = grid(b"hi", 1, 5);
        let snap = Snap { name: "x".into(), mode: SnapMode::Ansi, region: None, masks: vec![] };
        let err = render(&g, &snap).unwrap_err();
        assert!(err.contains("ansi is not implemented"), "got: {err}");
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
