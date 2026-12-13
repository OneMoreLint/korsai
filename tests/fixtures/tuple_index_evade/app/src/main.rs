use fx_core::grid::{Grid, origin};

fn main() {
    let size = Grid.size();
    let start = origin();
    let total = size.1 + u32::try_from(start.0).unwrap_or(0);
    println!("{total}");
}
