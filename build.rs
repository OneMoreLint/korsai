use std::fs;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    println!("cargo:rerun-if-env-changed=RUSTC");
    println!("cargo:rerun-if-env-changed=KORSAI_PORTABLE_RPATH");
    println!("cargo:rerun-if-changed=rust-toolchain.toml");

    let toolchain = read_pinned_toolchain().unwrap_or_else(|| "nightly".to_owned());
    println!("cargo:rustc-env=KORSAI_TOOLCHAIN={toolchain}");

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
    let portable = std::env::var("KORSAI_PORTABLE_RPATH").ok().as_deref() == Some("1");
    let build_sysroot = if portable { "" } else { sysroot };
    println!("cargo:rustc-env=KORSAI_BUILD_SYSROOT={build_sysroot}");
    println!("cargo:rustc-env=KORSAI_HOST={host}");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_unix = std::env::var_os("CARGO_CFG_UNIX").is_some();

    if target_os == "macos" {
        println!("cargo:rustc-link-arg-bin=korsai-driver=-Wl,-rpath,@executable_path/../lib");
        if !host.is_empty() {
            println!(
                "cargo:rustc-link-arg-bin=korsai-driver=-Wl,-rpath,@executable_path/../lib/rustlib/{host}/lib"
            );
        }
    } else if target_unix {
        println!("cargo:rustc-link-arg-bin=korsai-driver=-Wl,-rpath,$ORIGIN/../lib");
        if !host.is_empty() {
            println!(
                "cargo:rustc-link-arg-bin=korsai-driver=-Wl,-rpath,$ORIGIN/../lib/rustlib/{host}/lib"
            );
        }
    }

    if target_unix && !portable {
        println!("cargo:rustc-link-arg-bin=korsai-driver=-Wl,-rpath,{sysroot}/lib");
        if !host.is_empty() {
            println!(
                "cargo:rustc-link-arg-bin=korsai-driver=-Wl,-rpath,{sysroot}/lib/rustlib/{host}/lib"
            );
        }
    }
    ExitCode::SUCCESS
}

fn read_pinned_toolchain() -> Option<String> {
    let text = fs::read_to_string("rust-toolchain.toml").ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("channel")
            && let Some(value) = rest.trim_start().strip_prefix('=')
        {
            let unquoted = value.trim().trim_matches('"').trim_matches('\'');
            if !unquoted.is_empty() {
                return Some(unquoted.to_owned());
            }
        }
    }
    None
}
