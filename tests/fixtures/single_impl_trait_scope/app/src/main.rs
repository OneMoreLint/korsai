trait Render {
    fn render(&self) -> String;
}

impl Render for model::Order {
    fn render(&self) -> String {
        format!("#{}: {}", self.id, self.total)
    }
}

struct Receipt {
    lines: u32,
}

trait Summary {
    fn summary(&self) -> String;
}

impl Summary for Receipt {
    fn summary(&self) -> String {
        format!("{} lines", self.lines)
    }
}

fn main() {
    println!("{}", model::Order::new(1, 30).render());
    println!("{}", Receipt { lines: 2 }.summary());
}
