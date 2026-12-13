// Compiles `src/shared.rs` a second time: same definitions as the library's, one item each.
mod shared;

fn main() {
    println!("{}", app::start());
}
