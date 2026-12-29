//! Names in the order a person puts them in: `9` before `10`.

/// A run of digits (compared as a number) or of other characters (compared ignoring case).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Chunk {
    /// Digits sort before text at the same position. Leading zeros are dropped for the
    /// value; the digit count breaks ties so `07` and `7` stay distinct.
    Num(u128, usize),
    Text(String),
}

pub fn natural(text: &str) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_digits = false;
    let flush = |cur: &mut String, in_digits: bool, out: &mut Vec<Chunk>| {
        if cur.is_empty() {
            return;
        }
        if in_digits {
            let trimmed = cur.trim_start_matches('0');
            let value =
                trimmed
                    .parse::<u128>()
                    .unwrap_or(if trimmed.is_empty() { 0 } else { u128::MAX });
            out.push(Chunk::Num(value, cur.len()));
        } else {
            out.push(Chunk::Text(cur.to_lowercase()));
        }
        cur.clear();
    };
    for c in text.chars() {
        let d = c.is_ascii_digit();
        if d != in_digits {
            flush(&mut cur, in_digits, &mut out);
            in_digits = d;
        }
        cur.push(c);
    }
    flush(&mut cur, in_digits, &mut out);
    out
}
