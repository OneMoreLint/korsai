/// Not reported: findings in the xtask package are dropped.
pub fn run(release: bool) -> Result<(), String> {
    let _ = std::fs::remove_dir_all("out");
    if release {
        std::fs::create_dir_all("out").map_err(|error| error.to_string())?;
    }
    std::fs::write(lib::artifact(), b"").map_err(|error| error.to_string())
}
