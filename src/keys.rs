/// Translate a key name ("Enter", "C-c", "Down", "F1", "Esc", "Tab") into the
/// bytes a terminal would send. Single printable chars pass through as UTF-8.
pub fn key_bytes(name: &str) -> Result<Vec<u8>, String> {
    // Control modifier: "C-x"
    if let Some(rest) = name.strip_prefix("C-") {
        let mut chars = rest.chars();
        let (c, more) = (chars.next(), chars.next());
        if let (Some(c), None) = (c, more) {
            let up = c.to_ascii_uppercase();
            if up.is_ascii_alphabetic() {
                return Ok(vec![(up as u8) - b'A' + 1]); // C-a = 0x01
            }
        }
        return Err(format!("unsupported control key: {name:?}"));
    }

    let bytes: &[u8] = match name {
        "Enter" | "Return" => b"\r",
        "Tab" => b"\t",
        "Esc" | "Escape" => b"\x1b",
        "Space" => b" ",
        "Backspace" => b"\x7f",
        "Up" => b"\x1b[A",
        "Down" => b"\x1b[B",
        "Right" => b"\x1b[C",
        "Left" => b"\x1b[D",
        "Home" => b"\x1b[H",
        "End" => b"\x1b[F",
        "PageUp" => b"\x1b[5~",
        "PageDown" => b"\x1b[6~",
        "Delete" => b"\x1b[3~",
        "F1" => b"\x1bOP",
        "F2" => b"\x1bOQ",
        "F3" => b"\x1bOR",
        "F4" => b"\x1bOS",
        _ => {
            // single printable character
            let mut it = name.chars();
            if let (Some(c), None) = (it.next(), it.next()) {
                return Ok(c.to_string().into_bytes());
            }
            return Err(format!("unknown key: {name:?}"));
        }
    };
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_keys() {
        assert_eq!(key_bytes("Enter").unwrap(), b"\r");
        assert_eq!(key_bytes("Tab").unwrap(), b"\t");
        assert_eq!(key_bytes("Down").unwrap(), b"\x1b[B");
        assert_eq!(key_bytes("Esc").unwrap(), b"\x1b");
    }

    #[test]
    fn control_keys() {
        assert_eq!(key_bytes("C-c").unwrap(), vec![0x03]);
        assert_eq!(key_bytes("C-a").unwrap(), vec![0x01]);
    }

    #[test]
    fn single_char() {
        assert_eq!(key_bytes("y").unwrap(), b"y");
        assert_eq!(key_bytes("A").unwrap(), b"A");
    }

    #[test]
    fn rejects_unknown() {
        assert!(key_bytes("Nonsense").is_err());
    }
}
