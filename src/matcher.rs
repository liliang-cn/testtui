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
        let cells = &g.cells[row as usize];
        let line: String = (cmin..cmax)
            .map(|c| cells[c as usize].ch.as_str())
            .collect();
        if let Some(off) = line.find(&a.text) {
            // `line` concatenates one `ch` per cell, so a BYTE offset is not a
            // column. Map it back to a column by walking the cells we used and
            // finding the one whose byte range contains `off` (handles non-ASCII
            // cells like box-drawing chars, which are multi-byte).
            let mut acc = 0usize;
            let mut col_opt = None;
            for c in cmin..cmax {
                let len = cells[c as usize].ch.len();
                if off < acc + len {
                    col_opt = Some(c as usize);
                    break;
                }
                acc += len;
            }
            let Some(col) = col_opt else {
                // Offset didn't land in any cell; treat as not found rather than
                // indexing out of range.
                continue;
            };
            let cell = &cells[col];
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

    #[test]
    fn style_on_line_with_box_drawing() {
        // A box-drawing "│" (3 bytes) + space, then bold green "OK".
        // The byte offset of "OK" (4) differs from its column (2); the matcher
        // must map bytes -> columns and must not panic on out-of-range indexing.
        let g = grid("\u{2502} \x1b[1;32mOK\x1b[0m".as_bytes(), 1, 10);
        let a = StyleAssert {
            text: "OK".into(), fg: Some("green".into()), bg: None,
            bold: Some(true), underline: None, inverse: None,
            region: None, timeout: None,
        };
        assert!(eval_style(&g, &a).is_ok());
    }
}
