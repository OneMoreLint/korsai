use core_lib::model::Compression as Direct;
use facade::{Compression, Window};

fn main() {
    let shimmed = Compression::new(1);
    let direct = Direct::new(2);
    let window = Window::new(3);
    facade::cleanup("x");
    println!(
        "{} {} {} {}",
        shimmed.level(),
        direct.level(),
        window.size(),
        facade::wire::store("y")
    );
}
