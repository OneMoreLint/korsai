use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    println!("cargo:rerun-if-env-changed=RUSTC");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_owned());
    let Ok(sysroot_out) = Command::new(&rustc).args(["--print", "sysroot"]).output() else {
        eprintln!("korsai build.rs: failed to query rustc sysroot");
        return ExitCode::FAILURE;
    };
    if !sysroot_out.status.success() {
        eprintln!("korsai build.rs: rustc --print sysroot failed");
        return ExitCode::FAILURE;
    }
    let Ok(stdout) = String::from_utf8(sysroot_out.stdout) else {
        eprintln!("korsai build.rs: sysroot path is not UTF-8");
        return ExitCode::FAILURE;
    };
    let sysroot = stdout.trim();

    let host = std::env::var("HOST").unwrap_or_default();
    println!("cargo:rustc-env=KORSAI_SYSROOT={sysroot}");
    println!("cargo:rustc-env=KORSAI_HOST={host}");

    if cfg!(unix) {
        println!("cargo:rustc-link-arg-bin=korsai-driver=-Wl,-rpath,{sysroot}/lib");
        if !host.is_empty() {
            println!(
                "cargo:rustc-link-arg-bin=korsai-driver=-Wl,-rpath,{sysroot}/lib/rustlib/{host}/lib"
            );
        }
    }
    ExitCode::SUCCESS
}
