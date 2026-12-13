fn main() {
    println!("cargo::rustc-env=GEN_VALUE={}", table::shared());
}
