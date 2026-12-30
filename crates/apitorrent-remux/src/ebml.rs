//! EBML, which Matroska is written in: elements with an id, a size, and content that can be more
//! elements.

/// The start of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Head {
    pub id: u32,
    /// How long its content is. Some programs don't know it when they write the head.
    pub size: Option<u64>,
    /// How long the head itself is.
    pub len: usize,
}

/// The longest head there is.
pub(crate) const LONGEST_HEAD: usize = 12;

impl Head {
    /// `None` when `b` doesn't start with one. With [`LONGEST_HEAD`] bytes there is nothing more to
    /// wait for.
    pub fn parse(b: &[u8]) -> Option<Self> {
        let first = *b.first()?;
        let id_len = first.leading_zeros() as usize + 1;
        if id_len > 4 {
            return None;
        }
        let id = b.get(..id_len)?.iter();
        let id = id.fold(0u32, |n, b| n << 8 | u32::from(*b));
        let (size, len) = number(b.get(id_len..)?)?;
        Some(Self {
            id,
            // All ones mean that it isn't known.
            size: (size != (1 << (7 * len)) - 1).then_some(size),
            len: id_len + len,
        })
    }
}

/// A number whose first byte says how long it is, and that length.
pub(crate) fn number(b: &[u8]) -> Option<(u64, usize)> {
    let first = *b.first()?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let rest = b.get(1..len)?;
    let mask = (1u64 << (8 - len)) - 1;
    let first = u64::from(first) & mask;
    let n = rest.iter().fold(first, |n, b| n << 8 | u64::from(*b));
    Some((n, len))
}

/// The elements in the content of another. It ends at the first that isn't whole.
pub(crate) struct Elements<'a>(pub &'a [u8]);

impl<'a> Iterator for Elements<'a> {
    type Item = (u32, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let head = Head::parse(self.0)?;
        let rest = &self.0[head.len..];
        let size = usize::try_from(head.size?).ok()?;
        let content = rest.get(..size)?;
        self.0 = &rest[size..];
        Some((head.id, content))
    }
}

pub(crate) fn unsigned(b: &[u8]) -> Option<u64> {
    (b.len() <= 8).then(|| b.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
}

pub(crate) fn float(b: &[u8]) -> Option<f64> {
    let n = match b.len() {
        0 => 0.0,
        4 => f64::from(f32::from_be_bytes(b.try_into().ok()?)),
        8 => f64::from_be_bytes(b.try_into().ok()?),
        _ => return None,
    };
    n.is_finite().then_some(n)
}

/// Text, which may be filled up with zeros.
pub(crate) fn text(b: &[u8]) -> String {
    let end = b.iter().position(|b| *b == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads() {
        let head = |b: &[u8]| Head::parse(b).map(|h| (h.id, h.size, h.len));
        assert_eq!(head(&[0xA3, 0x85]), Some((0xA3, Some(5), 2)));
        assert_eq!(
            head(&[0x1F, 0x43, 0xB6, 0x75, 0x40, 0x02]),
            Some((0x1F43_B675, Some(2), 6))
        );
        let unknown = [
            0x1F, 0x43, 0xB6, 0x75, 0x01, 255, 255, 255, 255, 255, 255, 255,
        ];
        assert_eq!(head(&unknown), Some((0x1F43_B675, None, 12)));
        for bad in [&[][..], &[0], &[0xA3], &[0xA3, 0x40], &[0xA3, 0]] {
            assert_eq!(head(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn elements_end_where_one_is_cut() {
        let all: Vec<_> = Elements(&[0xEC, 0x81, 7, 0xBF, 0x80, 0xA3, 0x82, 1]).collect();
        assert_eq!(all, [(0xEC, &[7][..]), (0xBF, &[][..])]);
    }
}
