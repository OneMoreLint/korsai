/// Used only by xtask, which still counts as a user.
pub fn artifact() -> &'static str {
    "out/app"
}

/// Reported: the findings of other packages stay.
pub fn clean() {
    let _ = std::fs::remove_file(artifact());
}
