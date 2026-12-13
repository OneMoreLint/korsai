pub struct Pace {
    report: Option<u32>,
    names: Vec<String>,
    changed: bool,
    ticks: u32,
}

impl Pace {
    pub fn new() -> Pace {
        Pace {
            report: None,
            names: Vec::new(),
            changed: false,
            ticks: 0,
        }
    }

    pub fn tick(&mut self) {
        self.ticks += 1;
        if self.ticks % 20 == 0 {
            self.report = Some(self.ticks);
            self.changed = true;
        }
    }

    pub fn take_report(&mut self) -> Option<u32> {
        self.report.take()
    }

    pub fn take_names(&mut self) -> Vec<String> {
        std::mem::take(&mut self.names)
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}
