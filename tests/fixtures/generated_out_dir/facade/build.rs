use std::path::Path;

// Writes code korsai must not report: it is regenerated on every build.
fn main() {
    let Some(out) = std::env::var_os("OUT_DIR") else {
        return;
    };
    let out = Path::new(&out);
    let exports = "pub use core_lib::model::Compression;\n";
    std::fs::write(out.join("exports.rs"), exports).expect("write exports.rs");
    let wire = "\
pub fn store(path: &str) -> u32 {
    let _ = std::fs::remove_file(path);
    super::checksum(path)
}

fn unused_generated() -> u32 {
    7
}
";
    std::fs::write(out.join("wire.rs"), wire).expect("write wire.rs");
}
