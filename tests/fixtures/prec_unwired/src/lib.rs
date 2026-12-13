use std::fmt;

include!(concat!(env!("OUT_DIR"), "/gen.rs"));

// Dead cluster: the two call each other, nothing in production calls either.
fn ping(n: u32) -> u32 {
    if n == 0 { 0 } else { pong(n - 1) }
}

fn pong(n: u32) -> u32 {
    if n == 0 { 1 } else { ping(n - 1) }
}

// Dead type with dead members: one group, not four findings.
pub struct Engine {
    level: u32,
}

impl Engine {
    pub fn new() -> Self {
        Self { level: 0 }
    }

    pub fn run(&self) -> u32 {
        self.step()
    }

    fn step(&self) -> u32 {
        self.level + 1
    }
}

// Live type: its used methods live, an unused one does not live just because the type does.
pub struct Meter {
    total: u32,
}

impl Meter {
    pub fn new() -> Self {
        Self { total: 0 }
    }

    pub fn add(&mut self, n: u32) {
        self.total += n;
    }

    pub fn reset(&mut self) {
        self.total = 0;
    }
}

// Trait impl members of a live type live, and so does what they call.
impl fmt::Display for Meter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", render(self.total))
    }
}

fn render(total: u32) -> String {
    format!("total={total}")
}

// Used only from an impl nested inside a function body.
struct Classifier;

pub fn classify(text: &str) -> usize {
    struct Visitor;
    impl Visitor {
        fn visit(&self, text: &str) -> usize {
            let _ = Classifier;
            text.len()
        }
    }
    Visitor.visit(text)
}

// Only tests reach this group.
pub fn tested_entry() -> u32 {
    tested_helper() + 1
}

fn tested_helper() -> u32 {
    41
}

#[cfg(test)]
mod tests {
    #[test]
    fn checks_tested_entry() {
        assert_eq!(super::tested_entry(), 42);
    }
}
