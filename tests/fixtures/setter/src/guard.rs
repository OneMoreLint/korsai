pub struct MoveGuard {
    loaded: bool,
    pending_teleport: Option<i32>,
    ticks: u32,
}

impl MoveGuard {
    pub fn new() -> Self {
        Self { loaded: false, pending_teleport: None, ticks: 0 }
    }

    pub fn teleport_sent(&mut self, id: i32) {
        self.pending_teleport = Some(id);
    }

    pub fn ticks_mut(&mut self) -> &mut u32 {
        &mut self.ticks
    }

    pub fn counted(&self) -> bool {
        self.loaded && self.pending_teleport.is_none() && self.ticks > 0
    }
}
