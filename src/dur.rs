use std::time::Duration;

/// A duration parsed from strings like "500ms", "3s", "2m". Bare integers = milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dur(pub Duration);

impl Dur {
    pub fn get(self) -> Duration {
        self.0
    }
}

pub fn parse_dur(s: &str) -> Result<Duration, String> {
    let s = s.trim();
    let (num, unit) = match s.find(|c: char| c.is_alphabetic()) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, "ms"),
    };
    let n: u64 = num.trim().parse().map_err(|_| format!("bad duration number: {s:?}"))?;
    let d = match unit.trim() {
        "ms" => Duration::from_millis(n),
        "s" => Duration::from_secs(n),
        "m" => Duration::from_secs(n * 60),
        other => return Err(format!("bad duration unit: {other:?}")),
    };
    Ok(d)
}

impl<'de> serde::Deserialize<'de> for Dur {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        parse_dur(&s).map(Dur).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_units() {
        assert_eq!(parse_dur("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_dur("3s").unwrap(), Duration::from_secs(3));
        assert_eq!(parse_dur("2m").unwrap(), Duration::from_secs(120));
        assert_eq!(parse_dur("250").unwrap(), Duration::from_millis(250));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_dur("abc").is_err());
        assert!(parse_dur("10x").is_err());
    }
}
