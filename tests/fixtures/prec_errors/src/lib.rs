use std::fmt;
use std::sync::{Mutex, RwLock};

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

pub struct Pair {
    pub read: Result<u32, MyErr>,
    pub other: Result<u32, MyErr>,
}

pub fn borrowed_field_other_handled(p: Pair) -> Result<u32, MyErr> {
    let x = p.read.as_ref().map(|v| *v).unwrap_or_default();
    let y = p.other?;
    Ok(x + y)
}

pub fn borrowed_field_discarded(p: Pair) -> u32 {
    let x = p.read.as_ref().map(|v| *v).unwrap_or_default();
    let _ = p.read;
    x
}

pub fn borrowed_result_dropped() -> u32 {
    let r = fallible();
    r.as_ref().map(|v| *v).unwrap_or_default()
}

pub fn borrowed_result_only_is_ok() -> u32 {
    let r = fallible();
    let x = r.as_ref().map(|v| *v).unwrap_or_default();
    if r.is_ok() {
        println!("{x}");
    }
    x
}

pub fn closure_bound_to_local(items: &[u32]) -> usize {
    let waits = |o: &&u32| **o > 0 && fallible().unwrap_or_default() > 0;
    items.iter().filter(waits).count()
}

pub fn format_fallback() -> String {
    format!("{}", fallible().unwrap_or_default())
}

pub fn println_fallback() {
    println!("{}", fallible().unwrap_or_default());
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

pub fn once_lock_set(cell: &std::sync::OnceLock<String>) {
    let _ = cell.set("first".to_owned());
}

pub fn once_cell_set(cell: &std::cell::OnceCell<String>) {
    let _ = cell.set("first".to_owned());
}

pub fn system_time_since_epoch() -> std::time::Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
}

pub fn borrowed_result_matched_later() -> Result<u32, MyErr> {
    let r = fallible();
    let x = r.as_ref().map(|v| *v).unwrap_or_default();
    match r {
        Ok(v) => Ok(v + x),
        Err(e) => Err(e),
    }
}

pub fn borrowed_result_propagated_later() -> Result<u32, MyErr> {
    let r = fallible();
    let x = r.as_ref().map(|v| *v).unwrap_or(0);
    let v = r?;
    Ok(v + x)
}

pub fn borrowed_result_if_let_err_later() -> u32 {
    let r = fallible();
    let x = r.as_ref().map(|v| *v).unwrap_or_default();
    if let Err(e) = r {
        println!("{e}");
    }
    x
}

pub fn borrowed_field_matched_later(p: Pair) -> Result<u32, MyErr> {
    let x = p.read.as_ref().map(|v| *v).unwrap_or_default();
    match p.read {
        Ok(v) => Ok(v + x),
        Err(e) => Err(e),
    }
}

pub fn borrowed_result_copied_matched_later() -> Result<u32, MyErr> {
    let r = fallible();
    let x = r.as_ref().copied().unwrap_or_default();
    match r {
        Ok(v) => Ok(v + x),
        Err(e) => Err(e),
    }
}

pub fn sort_by_key_borrowed_result(
    mut out: Vec<(&'static str, Result<u32, MyErr>)>,
) -> Vec<(&'static str, Result<u32, MyErr>)> {
    out.sort_by_key(|(_, q)| std::cmp::Reverse(q.as_ref().copied().unwrap_or_default()));
    out
}

pub fn min_by_key_borrowed_field(items: &[Pair]) -> Option<&Pair> {
    items
        .iter()
        .min_by_key(|p| p.read.as_ref().copied().unwrap_or(u32::MAX))
}

pub fn sort_by_key_fresh_fallible(mut xs: Vec<u32>) -> Vec<u32> {
    xs.sort_by_key(|_| fallible().unwrap_or_default());
    xs
}

pub fn sort_by_key_outer_borrowed_unhandled(mut xs: Vec<u32>) -> Vec<u32> {
    let r = fallible();
    xs.sort_by_key(|_| r.as_ref().copied().unwrap_or_default());
    xs
}

pub fn poison_if_let_lock(m: &Mutex<u32>) {
    if let Ok(guard) = m.lock() {
        println!("{}", *guard);
    }
}

pub fn poison_if_let_read(m: &RwLock<u32>) {
    if let Ok(guard) = m.read() {
        println!("{}", *guard);
    }
}

pub fn poison_if_let_write(m: &RwLock<u32>) {
    if let Ok(mut guard) = m.write() {
        *guard += 1;
    }
}

pub fn poison_ok_into_if_let_some(m: &Mutex<u32>) {
    if let Some(guard) = m.lock().ok() {
        println!("{}", *guard);
    }
}

pub fn poison_ok_dropped(m: &Mutex<u32>) {
    m.lock().ok();
}

pub fn poison_let_wild(m: &Mutex<u32>) {
    let _ = m.lock();
}

pub fn poison_if_let_with_else(m: &Mutex<u32>) -> u32 {
    if let Ok(guard) = m.lock() {
        *guard
    } else {
        0
    }
}

pub fn poison_match_handled(m: &Mutex<u32>) -> u32 {
    match m.lock() {
        Ok(guard) => *guard,
        Err(poisoned) => *poisoned.into_inner(),
    }
}

pub fn poison_question_mark(m: &Mutex<u32>) -> Option<u32> {
    let guard = m.lock().ok()?;
    Some(*guard)
}

pub fn poison_expect(m: &Mutex<u32>) -> u32 {
    *m.lock().expect("poisoned")
}

pub fn try_lock_ignored(m: &Mutex<u32>) {
    let _ = m.try_lock();
}

pub fn try_lock_if_let(m: &Mutex<u32>) {
    if let Ok(guard) = m.try_lock() {
        println!("{}", *guard);
    }
}

pub fn try_read_write_if_let(m: &RwLock<u32>) {
    if let Ok(guard) = m.try_read() {
        println!("{}", *guard);
    }
    if let Ok(mut guard) = m.try_write() {
        *guard += 1;
    }
}

pub fn non_poison_if_let_stays_skipped() {
    if let Ok(v) = fallible() {
        println!("{v}");
    }
    if let Some(v) = fallible().ok() {
        println!("{v}");
    }
}
