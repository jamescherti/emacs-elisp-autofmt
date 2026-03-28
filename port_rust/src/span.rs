/// Byte range into the input buffer. Uses `u32` to keep nodes compact.
/// No `.el` file exceeds 4 GB. The `u32 -> usize` widening on buffer
/// indexing is a zero-cost no-op on 64-bit.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Span {
    pub beg: u32,
    pub end: u32,
}

impl Span {
    #[must_use]
    pub const fn new(beg: usize, end: usize) -> Self {
        Self {
            beg: beg as u32,
            end: end as u32,
        }
    }

    #[must_use]
    pub fn as_str<'a>(&self, buf: &'a str) -> &'a str {
        &buf[self.beg as usize..self.end as usize]
    }

    #[must_use]
    pub fn as_bytes<'a>(&self, buf: &'a [u8]) -> &'a [u8] {
        &buf[self.beg as usize..self.end as usize]
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.beg == self.end
    }

    #[must_use]
    pub const fn len(&self) -> u32 {
        self.end - self.beg
    }

    /// Return true when the span text starts with the given byte.
    /// Avoids constructing a `&str`.
    #[must_use]
    pub fn starts_with_byte(&self, buf: &[u8], b: u8) -> bool {
        self.beg < self.end && buf[self.beg as usize] == b
    }

    /// Return the first byte, or None if empty.
    #[must_use]
    pub fn first_byte(&self, buf: &[u8]) -> Option<u8> {
        if self.beg < self.end {
            Some(buf[self.beg as usize])
        } else {
            None
        }
    }
}

impl std::fmt::Debug for Span {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Span({}..{})", self.beg, self.end)
    }
}
