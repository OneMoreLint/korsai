use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::diagnostic::Error;

const BUILD_SYSROOT: &str = env!("KORSAI_BUILD_SYSROOT");
const TOOLCHAIN: &str = env!("KORSAI_TOOLCHAIN");

pub(super) fn setup(target: Option<&str>) -> Result<(), Error> {
    if let Some(triple) = target
        && !is_target_triple(triple)
    {
        return Err(Error::cli(format!("`{triple}` is not a target triple")));
    }
    if let Some(sysroot) = bundled_sysroot() {
        match target {
            Some(triple) => install_bundled_std(&sysroot, triple)?,
            None => eprintln!("korsai: bundled rustc sysroot is already present; no setup needed"),
        }
        return Ok(());
    }
    eprintln!("korsai: installing `{TOOLCHAIN}` with `rustc-dev` via rustup...");
    run_tool(
        Command::new("rustup").args([
            "toolchain",
            "install",
            TOOLCHAIN,
            "--profile",
            "minimal",
            "--component",
            "rustc-dev",
            "--component",
            "llvm-tools-preview",
        ]),
        &format!("rustup failed to install `{TOOLCHAIN}`"),
    )?;
    if let Some(triple) = target {
        eprintln!("korsai: adding the `{triple}` standard library to `{TOOLCHAIN}` via rustup...");
        run_tool(
            Command::new("rustup").args(["target", "add", "--toolchain", TOOLCHAIN, triple]),
            &format!("rustup failed to add target `{triple}`"),
        )?;
    }
    Ok(())
}

fn is_target_triple(triple: &str) -> bool {
    !triple.is_empty()
        && !triple.starts_with(['.', '-'])
        && triple
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Downloads the pinned nightly's `rust-std` component for `triple` from
/// static.rust-lang.org, checks its SHA-256 and unpacks it into the bundle.
fn install_bundled_std(sysroot: &Path, triple: &str) -> Result<(), Error> {
    let rustlib = sysroot.join("lib").join("rustlib");
    let dest = rustlib.join(triple);
    if dest.join("lib").is_dir() {
        eprintln!("korsai: the `{triple}` standard library is already installed");
        return Ok(());
    }
    let date = TOOLCHAIN.strip_prefix("nightly-").ok_or_else(|| {
        Error::toolchain(format!(
            "cannot download the standard library for toolchain `{TOOLCHAIN}`"
        ))
    })?;
    let name = format!("rust-std-nightly-{triple}");
    let url = format!("https://static.rust-lang.org/dist/{date}/{name}.tar.xz");
    let work = rustlib.join(format!(".korsai-setup-{}", std::process::id()));
    fs::create_dir_all(&work)
        .map_err(|e| Error::io(format!("failed to create `{}`", work.display()), e))?;
    eprintln!("korsai: downloading {url}...");
    let installed = download_std(&url, &work, &name, triple, &dest);
    let cleaned = fs::remove_dir_all(&work)
        .map_err(|e| Error::io(format!("failed to remove `{}`", work.display()), e));
    installed.and(cleaned)?;
    eprintln!("korsai: installed the `{triple}` standard library");
    Ok(())
}

fn download_std(
    url: &str,
    work: &Path,
    name: &str,
    triple: &str,
    dest: &Path,
) -> Result<(), Error> {
    let archive = work.join(format!("{name}.tar.xz"));
    let checksum = work.join(format!("{name}.tar.xz.sha256"));
    for (from, to) in [
        (url.to_owned(), &archive),
        (format!("{url}.sha256"), &checksum),
    ] {
        run_tool(
            Command::new("curl")
                .args(["--proto", "=https", "--tlsv1.2", "-fsSL", "-o"])
                .arg(to)
                .arg(&from),
            &format!("failed to download {from}"),
        )?;
    }
    let expected = fs::read_to_string(&checksum)
        .map_err(|e| Error::io(format!("failed to read `{}`", checksum.display()), e))?;
    let actual = sha256(&archive)?;
    if expected.split_whitespace().next() != Some(actual.as_str()) {
        return Err(Error::toolchain(format!("checksum mismatch for {url}")));
    }
    run_tool(
        Command::new("tar")
            .arg("-xJf")
            .arg(&archive)
            .arg("-C")
            .arg(work),
        &format!("failed to unpack {name}.tar.xz (is `xz` installed?)"),
    )?;
    let unpacked = work
        .join(name)
        .join(format!("rust-std-{triple}"))
        .join("lib")
        .join("rustlib")
        .join(triple);
    fs::rename(&unpacked, dest).map_err(|e| {
        Error::io(
            format!(
                "failed to move `{}` to `{}`",
                unpacked.display(),
                dest.display()
            ),
            e,
        )
    })
}

fn sha256(file: &Path) -> Result<String, Error> {
    let mut last_error: Option<Error> = None;
    for (tool, args) in [("sha256sum", &[][..]), ("shasum", &["-a", "256"][..])] {
        match Command::new(tool).args(args).arg(file).output() {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(hash) = text.split_whitespace().next() {
                    return Ok(hash.to_owned());
                }
                last_error = Some(Error::toolchain(format!(
                    "cannot compute SHA-256 of `{}`: `{tool}` printed no checksum",
                    file.display()
                )));
            }
            Ok(output) => {
                last_error = Some(Error::toolchain(format!(
                    "cannot compute SHA-256 of `{}`: `{tool}` failed: {}",
                    file.display(),
                    output.status
                )));
            }
            Err(error) => {
                last_error = Some(Error::io(
                    format!(
                        "cannot compute SHA-256 of `{}`: failed to run `{tool}`",
                        file.display()
                    ),
                    error,
                ));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| {
        Error::toolchain(format!("cannot compute SHA-256 of `{}`", file.display()))
    }))
}

fn run_tool(command: &mut Command, context: &str) -> Result<(), Error> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .map_err(|e| Error::io(format!("{context}: failed to execute `{program}`"), e))?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::toolchain(format!(
            "{context}: `{program}` exited with {status}"
        )))
    }
}

pub(super) fn find_driver() -> Result<PathBuf, Error> {
    if let Some(explicit) = std::env::var_os("KORSAI_DRIVER")
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
        return Err(Error::toolchain(format!(
            "KORSAI_DRIVER `{}` does not exist or is not a file",
            path.display()
        )));
    }
    let name = if cfg!(windows) {
        "korsai-driver.exe"
    } else {
        "korsai-driver"
    };
    if let Ok(exe) = std::env::current_exe() {
        // Fine if it fails: the unresolved path is still where the executable runs from.
        let resolved = crate::wire::canonicalize(&exe).unwrap_or(exe);
        for dir in resolved.ancestors().skip(1).take(6) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    Err(Error::toolchain(format!(
        "could not locate `{name}` next to the `korsai` executable (set KORSAI_DRIVER to override)"
    )))
}

pub(super) fn resolve_sysroot() -> Result<PathBuf, Error> {
    if let Some(explicit) = std::env::var_os("KORSAI_SYSROOT")
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        if is_valid_sysroot(&path) {
            return Ok(path);
        }
        return Err(Error::toolchain(format!(
            "KORSAI_SYSROOT `{}` does not contain `bin/rustc`",
            path.display()
        )));
    }
    if let Some(sysroot) = local_sysroot() {
        return Ok(sysroot);
    }
    if let Some(via_rustup) = rustup_sysroot(TOOLCHAIN) {
        return Ok(via_rustup);
    }
    Err(Error::toolchain(format!(
        "could not locate the `{TOOLCHAIN}` rustc sysroot; run `korsai setup` (requires rustup) or install a standalone release bundle"
    )))
}

/// Resolves the `rustc` binary using `KORSAI_SYSROOT`, the bundled sysroot next to the
/// executable, `KORSAI_BUILD_SYSROOT`, `RUSTC`, or a plain `rustc` fallback.
pub(crate) fn rustc_path() -> PathBuf {
    if let Some(explicit) = std::env::var_os("KORSAI_SYSROOT")
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        if is_valid_sysroot(&path) {
            return tool_path(&path, "rustc");
        }
    }
    if let Some(sysroot) = local_sysroot() {
        return tool_path(&sysroot, "rustc");
    }
    if let Some(rustc) = std::env::var_os("RUSTC")
        && !rustc.is_empty()
    {
        return PathBuf::from(rustc);
    }
    PathBuf::from(if cfg!(windows) { "rustc.exe" } else { "rustc" })
}

fn local_sysroot() -> Option<PathBuf> {
    if let Some(bundled) = bundled_sysroot() {
        return Some(bundled);
    }
    if !BUILD_SYSROOT.is_empty() {
        let build_sysroot = PathBuf::from(BUILD_SYSROOT);
        if is_valid_sysroot(&build_sysroot) {
            return Some(build_sysroot);
        }
    }
    None
}

fn bundled_sysroot() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // Fine if it fails: the unresolved path is still where the executable runs from.
    let resolved = crate::wire::canonicalize(&exe).unwrap_or(exe);
    let prefix = resolved.parent()?.parent()?;
    is_valid_sysroot(prefix).then(|| prefix.to_path_buf())
}

fn is_valid_sysroot(dir: &Path) -> bool {
    tool_path(dir, "rustc").is_file() && dir.join("lib").is_dir()
}

fn rustup_sysroot(toolchain: &str) -> Option<PathBuf> {
    let output = Command::new("rustup")
        .args(["run", toolchain, "rustc", "--print", "sysroot"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    is_valid_sysroot(&path).then_some(path)
}

pub(super) fn cargo_path(sysroot: &Path) -> PathBuf {
    let bundled = tool_path(sysroot, "cargo");
    if bundled.is_file() {
        bundled
    } else {
        PathBuf::from(if cfg!(windows) { "cargo.exe" } else { "cargo" })
    }
}

pub(super) fn tool_path(sysroot: &Path, name: &str) -> PathBuf {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    sysroot.join("bin").join(file)
}
