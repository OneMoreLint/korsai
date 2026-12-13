pub struct Buffer {
    pub bytes: Vec<u8>,
}

pub struct Volume {
    pub pool: Buffer,
    ticks: u32,
}

impl Volume {
    pub fn new() -> Volume {
        Volume {
            pool: Buffer { bytes: Vec::new() },
            ticks: 0,
        }
    }

    pub fn advance(&mut self) {
        self.ticks += 1;
        self.pool.bytes.push(0);
    }
}
