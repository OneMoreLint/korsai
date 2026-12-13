use std::fmt::Write as _;

fn main() {
    let Some(out) = std::env::var_os("OUT_DIR") else {
        return;
    };
    let mut generated = String::new();
    for at in 0..3 {
        let _ = writeln!(generated, "pub fn generated_{at}() -> u32 {{ {at} }}");
    }
    std::fs::write(std::path::Path::new(&out).join("gen.rs"), generated).expect("write gen.rs");
}
