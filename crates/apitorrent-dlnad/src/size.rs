//! Sizes as people write them: `500 GB`.

use std::str::FromStr;

use serde::de::{Deserialize, Deserializer, Error, Visitor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size(pub u64);

const UNITS: [(&str, u64); 9] = [
    ("B", 1),
    ("KB", 1000),
    ("MB", 1000 * 1000),
    ("GB", 1000 * 1000 * 1000),
    ("TB", 1000 * 1000 * 1000 * 1000),
    ("KiB", 1 << 10),
    ("MiB", 1 << 20),
    ("GiB", 1 << 30),
    ("TiB", 1 << 40),
];

impl FromStr for Size {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let wrong = || format!("`{s}` isn't a size, such as `500 GB` or `1.5 TiB`");
        let trimmed = s.trim();
        let digits = trimmed
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(trimmed.len());
        let (number, unit) = trimmed.split_at(digits);
        let unit = unit.trim();
        let known = UNITS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(unit));
        let (_, unit) = known.ok_or_else(wrong)?;
        // In whole numbers, so that every byte is right.
        let (whole, part) = number.split_once('.').unwrap_or((number, "0"));
        if part.is_empty() || part.len() > 6 {
            return Err(wrong());
        }
        let scale = 10u128.pow(u32::try_from(part.len()).expect("at most 6"));
        let whole: u64 = whole.parse().map_err(|_| wrong())?;
        let part: u32 = part.parse().map_err(|_| wrong())?;
        let unit = u128::from(*unit);
        let bytes = u128::from(whole) * unit + u128::from(part) * unit / scale;
        u64::try_from(bytes).map(Self).map_err(|_| wrong())
    }
}

impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Written;
        impl Visitor<'_> for Written {
            type Value = Size;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a size with its unit, such as \"500 GB\"")
            }

            fn visit_str<E: Error>(self, s: &str) -> Result<Size, E> {
                s.parse().map_err(E::custom)
            }
        }
        d.deserialize_str(Written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        for (s, bytes) in [
            ("500 GB", 500_000_000_000),
            ("500gb", 500_000_000_000),
            (" 1.5 TiB ", 3 << 39),
            ("5 GiB", 5 << 30),
            ("0.000001 MB", 1),
            ("12 B", 12),
        ] {
            assert_eq!(s.parse(), Ok(Size(bytes)), "{s}");
        }
        for bad in [
            "",
            "GB",
            "5",
            "5 G",
            "-5 GB",
            "5,5 GB",
            "1.2.3 GB",
            ".5 GB",
            "5. GB",
            "99999999999 TB",
        ] {
            assert!(bad.parse::<Size>().is_err(), "{bad}");
        }
    }
}
