#[derive(Debug, Default)]
pub(crate) struct Inner {
    strict: bool,
}

impl Inner {
    pub(crate) fn parse_date(&self, text: &str) -> Option<u32> {
        text.split('-').next()?.parse().ok().filter(|_| !self.strict || text.len() == 10)
    }

    pub(crate) fn parse_time(&self, text: &str) -> Option<u32> {
        text.split(':').next()?.parse().ok().filter(|_| !self.strict || text.len() == 8)
    }

    pub(crate) fn parse_zone(&self, text: &str) -> Option<u32> {
        text.strip_prefix('+')?.parse().ok().filter(|_| !self.strict)
    }
}
