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
                            let s = cell.contents();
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
