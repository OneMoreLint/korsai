use codec::{Parsed, Shape, Square};
use std::fmt::Debug;

fn show<T: Debug>(value: T) -> String {
    format!("{value:?}")
}

fn apply<F: Fn() -> u8>(make: F) -> u8 {
    make()
}

fn attempt<T>(run: impl FnOnce() -> Result<T, String>) -> Option<T> {
    run().ok()
}

fn corners<B>(mut corner: impl FnMut(u8) -> B) -> [B; 2] {
    [corner(0), corner(1)]
}

fn count<E: Copy>(parsed: &Parsed<E>) -> usize {
    parsed.size()
}

fn sides<S: Shape>(shape: &S) -> u8 {
    shape.sides()
}

trait Visit {
    fn visit<T: Debug>(&self, value: T) -> String;
}

struct Printer;

struct Quoter;

impl Visit for Printer {
    fn visit<T: Debug>(&self, value: T) -> String {
        show(value)
    }
}

impl Visit for Quoter {
    fn visit<T: Debug>(&self, value: T) -> String {
        format!("'{}'", show(value))
    }
}

fn main() {
    let base = 3;
    let made = apply(|| base);
    attempt(|| Ok(()));
    let tried = attempt(|| Ok(made)).unwrap_or(made);
    let parsed = Parsed::<u8> { errors: vec![1] };
    let sum = corners(|at| at + 1).len() + count(&parsed) + usize::from(sides(&Square));
    println!(
        "{sum}",
    );
    println!(
        "{}{}{}{}",
        show(tried),
        show(String::new()),
        Printer.visit(1u16),
        Quoter.visit(2u32)
    );
}
