//! Date parsing: a public parser over the internal one.

mod imp;

/// Parses dates; the implementation stays private.
#[derive(Debug, Default)]
pub struct Parser {
    inner: imp::Inner,
}

impl Parser {
    #[must_use]
    pub fn parse_date(&self, text: &str) -> Option<u32> {
        self.inner.parse_date(text)
    }

    #[must_use]
    pub fn parse_time(&self, text: &str) -> Option<u32> {
        self.inner.parse_time(text)
    }

    #[must_use]
    pub fn parse_zone(&self, text: &str) -> Option<u32> {
        self.inner.parse_zone(text)
    }
}
