use std::fmt;
use std::sync::Mutex;

#[derive(Debug)]
pub struct MyErr;

impl fmt::Display for MyErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("my error")
    }
}

impl std::error::Error for MyErr {}

/// Not a `std::error::Error`.
pub struct Opaque;

fn fallible() -> Result<u32, MyErr> {
    Ok(1)
}

fn opaque() -> Result<u32, Opaque> {
    Ok(1)
}

// A logging macro compiled out when its feature is off.
macro_rules! trace {
    ($($arg:tt)*) => {};
}

// ---- reported ----

pub fn unused_underscore_binding() {
    let _pending = fallible();
}

pub fn dropped() {
    drop(fallible());
}

pub fn success_on_failure() -> Result<u32, MyErr> {
    let value = match fallible() {
        Ok(v) => v,
        Err(_) => return Ok(0),
    };
    Ok(value)
}

pub fn default_on_failure() -> Vec<u32> {
    let value = match fallible() {
        Ok(v) => v,
        Err(_) => return Default::default(),
    };
    vec![value]
}

pub fn if_let_without_else() {
    if let Ok(text) = std::fs::read_to_string("config.toml") {
        println!("{text}");
    }
}

pub fn empty_err_arm() {
    match fallible() {
        Ok(v) => println!("{v}"),
        Err(_) => {}
    }
}

/// Named like a channel sender, but not one: its errors count.
pub struct Sender;

impl Sender {
    pub fn send(&self, _value: u32) -> Result<(), MyErr> {
        Ok(())
    }

    pub fn flush(&self) -> Result<(), MyErr> {
        Ok(())
    }
}

pub fn lookalike_sender(tx: &Sender) {
    let _ = tx.send(1);
}

pub fn lookalike_flush(tx: &Sender) {
    let _ = tx.flush();
}

/// Named like `std::sync::mpsc::SendError`, but local.
pub struct SendError;

fn local_send() -> Result<(), SendError> {
    Ok(())
}

pub fn lookalike_send_error() {
    let _ = local_send();
}

// A comment that narrates the code instead of stating intent is not an excuse.
pub fn narrating_comment_above() {
    // Try to read the config
    let _ = fallible();
}

pub fn narrating_comment_after() {
    let _ = fallible(); // update the cache
}

pub fn narrating_comment_in_arm() {
    match fallible() {
        Ok(v) => println!("{v}"),
        Err(_) => {
            // Handle the error
        }
    }
}

// ---- not reported ----

pub fn underscore_binding_used() -> bool {
    let _pending = fallible();
    _pending.is_ok()
}

pub fn logged_in_compiled_out_macro() {
    match fallible() {
        Ok(v) => println!("{v}"),
        Err(_err) => {
            trace!("failed: {_err}");
        }
    }
}

pub fn commented_arm() {
    match fallible() {
        Ok(v) => println!("{v}"),
        Err(_) => {
            // Ignored: fall back to the defaults.
        }
    }
}

pub fn ok_if_it_fails() {
    // OK if this fails: the cache is optional.
    let _ = fallible();
}

pub fn korsai_allow_comment() {
    let _ = fallible(); // korsai: allow(silent-error) — the caller retries on the next tick
}

pub fn korsai_allow_without_reason() {
    // korsai: allow(silent-error)
    let _ = fallible();
}

pub fn korsai_ignore_comment() {
    let _ = fallible(); // korsai-ignore[silent-error]: the caller retries on the next tick
}

pub fn korsai_ignore_without_reason() {
    // korsai-ignore[silent-error]
    let _ = fallible();
}

pub fn comment_on_same_line() {
    let _ = fallible(); // best effort: the cache is rebuilt on next start
}

pub fn comment_on_line_above() {
    // Swallow broken pipe errors
    let _ = fallible();
}

pub fn try_lock_contention(m: &Mutex<u32>) -> u32 {
    for _ in 0..3 {
        let guard = match m.try_lock() {
            Err(_) => continue,
            Ok(guard) => guard,
        };
        return *guard;
    }
    0
}

#[cold]
fn cold_error_path() -> u32 {
    fallible().unwrap_or(0)
}

pub fn uses_cold() -> u32 {
    cold_error_path()
}

pub fn builds_error() -> MyErr {
    let _code = fallible().unwrap_or(0);
    MyErr
}

pub fn cleanup_before_returning_error() -> Result<(), MyErr> {
    let _ = fallible();
    Err(MyErr)
}

pub fn cleanup_in_error_handler() -> Result<u32, MyErr> {
    fallible().inspect_err(|_| {
        let _ = fallible();
    })
}

fn joined() -> Result<Result<u32, MyErr>, MyErr> {
    Ok(Ok(1))
}

pub fn wrapper_failure_becomes_error() -> Result<u32, MyErr> {
    joined().unwrap_or(Err(MyErr))
}

pub fn wrapper_failure_becomes_error_lazily() -> Result<u32, MyErr> {
    joined().unwrap_or_else(|_| Err(MyErr))
}

pub fn none_on_failure(text: &str) -> Option<u32> {
    let n = match text.parse::<u32>() {
        Ok(n) => n,
        Err(_) => return None,
    };
    Some(n)
}

pub fn if_let_with_else() -> u32 {
    if let Ok(v) = fallible() {
        v
    } else {
        0
    }
}

pub fn if_let_read_dir() -> usize {
    let mut count = 0;
    if let Ok(entries) = std::fs::read_dir("cache") {
        count = entries.count();
    }
    count
}

pub fn if_let_non_error_type() {
    if let Ok(v) = opaque() {
        println!("{v}");
    }
}

pub fn std_channel(tx: &std::sync::mpsc::Sender<u32>) {
    let _ = tx.send(1);
}

pub fn std_flush() {
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
}
