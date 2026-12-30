//! MP4's boxes: a size, a name, and content that can be more boxes.

/// Something that boxes are written to.
#[derive(Default)]
pub(crate) struct Out(pub Vec<u8>);

impl Out {
    pub fn u8(&mut self, n: u8) {
        self.0.push(n);
    }

    pub fn u16(&mut self, n: u16) {
        self.0.extend(n.to_be_bytes());
    }

    pub fn u24(&mut self, n: u32) {
        self.0.extend(&n.to_be_bytes()[1..]);
    }

    pub fn u32(&mut self, n: u32) {
        self.0.extend(n.to_be_bytes());
    }

    pub fn u64(&mut self, n: u64) {
        self.0.extend(n.to_be_bytes());
    }

    pub fn bytes(&mut self, b: &[u8]) {
        self.0.extend(b);
    }

    pub fn zeros(&mut self, n: usize) {
        self.0.resize(self.0.len() + n, 0);
    }

    /// A box with what `content` writes.
    pub fn named(&mut self, name: [u8; 4], content: impl FnOnce(&mut Self)) {
        let at = self.0.len();
        self.u32(0);
        self.bytes(&name);
        content(self);
        let size = u32::try_from(self.0.len() - at).expect("only tables are written here");
        self.0[at..at + 4].copy_from_slice(&size.to_be_bytes());
    }

    /// A box that has a version and flags.
    pub fn full(
        &mut self,
        name: [u8; 4],
        version: u8,
        flags: u32,
        content: impl FnOnce(&mut Self),
    ) {
        self.named(name, |o| {
            o.u32(u32::from(version) << 24 | flags);
            content(o);
        });
    }

    /// What MPEG-4 calls a descriptor: a tag, a size, and content.
    pub fn descriptor(&mut self, tag: u8, content: impl FnOnce(&mut Self)) {
        self.u8(tag);
        let at = self.0.len();
        // The long way to write the size, which every player reads.
        self.zeros(4);
        content(self);
        let size = self.0.len() - at - 4;
        for (i, b) in self.0[at..at + 4].iter_mut().enumerate() {
            let seven = size >> (7 * (3 - i)) & 0x7F;
            *b = u8::try_from(seven).expect("seven bits") | if i < 3 { 0x80 } else { 0 };
        }
    }

    /// The matrix of a picture that isn't turned.
    pub fn upright(&mut self) {
        for n in [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000] {
            self.u32(n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        let mut o = Out::default();
        o.full(*b"abcd", 1, 2, |o| o.named(*b"efgh", |o| o.u16(3)));
        assert_eq!(o.0, *b"\0\0\0\x16abcd\x01\0\0\x02\0\0\0\x0aefgh\0\x03");
        let mut o = Out::default();
        o.descriptor(5, |o| o.zeros(200));
        assert_eq!(o.0[..5], [5, 0x80, 0x80, 0x81, 0x48]);
    }
}
