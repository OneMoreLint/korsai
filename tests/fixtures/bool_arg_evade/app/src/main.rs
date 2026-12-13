use fx_core::draw::{Brush, outline, render, shade};

const YES: bool = true;

fn main() {
    let flag = true;
    let off = false;
    let again = off;
    let total = render(1, flag) + outline(2, YES) + shade(3, again) + Brush.paint();
    println!("{total}");
}
