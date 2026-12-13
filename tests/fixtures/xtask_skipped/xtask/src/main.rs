mod dist;

fn main() -> Result<(), String> {
    lib::clean();
    dist::run(true)
}
