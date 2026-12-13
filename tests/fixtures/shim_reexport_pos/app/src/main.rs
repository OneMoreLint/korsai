use core_lib::model::Compression as Direct;
use facade::Compression;

fn main() {
    let shimmed = Compression::new(1);
    let direct = Direct::new(2);
    println!("{} {}", facade::describe(shimmed.level()), direct.level());
}
