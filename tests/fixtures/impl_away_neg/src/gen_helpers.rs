use crate::gen_cornucopia::QueryRow;
use crate::gen_typify::GenRecord;

impl GenRecord {
    pub fn next_id(&self) -> u32 {
        self.id.saturating_add(1)
    }
}

impl QueryRow {
    pub fn next_id(&self) -> u32 {
        self.id.saturating_add(1)
    }
}
