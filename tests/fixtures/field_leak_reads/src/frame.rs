use std::collections::HashMap;
use std::sync::Arc;

pub struct Noise {
    pub min_y: i32,
}

pub struct Frame {
    pub kinds: HashMap<u32, u32>,
    pub origins: Arc<[u32]>,
    pub noise: Noise,
    pub label: String,
    hosts: Vec<fn(&mut Frame)>,
    ticks: u32,
}

impl Frame {
    pub fn new() -> Frame {
        Frame {
            kinds: HashMap::new(),
            origins: Arc::from(Vec::new()),
            noise: Noise { min_y: 0 },
            label: String::new(),
            hosts: Vec::new(),
            ticks: 0,
        }
    }

    pub fn fit(&mut self, kind: u32) {
        self.ticks += 1;
        self.kinds.insert(kind, self.ticks);
        self.label.push('x');
        self.hosts.push(|frame| frame.ticks += 1);
    }

    pub fn hosts(&self) -> &[fn(&mut Frame)] {
        &self.hosts
    }
}
