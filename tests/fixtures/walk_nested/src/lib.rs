//! Functions nested in a body run on their own: they do not inherit the `drop`,
//! `saturating_*` or `async` context of the function around them.

#[derive(Debug)]
pub struct SaveError;

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("save failed")
    }
}

impl std::error::Error for SaveError {}

fn save() -> Result<(), SaveError> {
    Err(SaveError)
}

fn load() -> Result<u32, SaveError> {
    Ok(1)
}

pub struct Journal;

impl Drop for Journal {
    fn drop(&mut self) {
        // `drop` cannot report an error: discarding it here is not reported.
        let _ = save();

        fn flush_all() {
            let _ = save();
        }
        flush_all();
    }
}

pub struct Session;

impl Drop for Session {
    fn drop(&mut self) {
        let _ = save();
    }
}

pub fn saturating_total(a: u32, b: u32) -> u32 {
    // A `saturating_*` function clamps on purpose.
    let base = load().unwrap_or_default();

    fn extra() -> u32 {
        load().unwrap_or_default()
    }
    a.saturating_add(b).saturating_add(base).saturating_add(extra())
}

pub fn saturating_clamped(a: u32) -> u32 {
    a.saturating_add(load().unwrap_or_default())
}

pub async fn serve() -> usize {
    fn read_config() -> usize {
        // Not async: a blocking call in a nested function is not blocking the executor here.
        std::fs::read("config.toml").map_or(0, |bytes| bytes.len())
    }
    read_config()
}

// Anonymous constants in generic arguments, const parameter defaults, array lengths and
// associated constant bounds are walked with their own type information.
pub struct Buffer<const N: usize = { 2 * 2 }>;

pub trait Sized2 {
    const SIDES: usize;
}

pub fn sized() -> Buffer<{ 1 + 1 }> {
    Buffer
}

pub fn table() -> [u8; { 3 + 1 }] {
    [0; { 2 + 2 }]
}

pub fn lengths<I: Iterator<Item = [u8; { 2 * 2 }]>>(items: I) -> usize {
    items.count()
}
