mod billing;
mod store;

use std::fmt;
use std::io;
use std::path::Path;

#[derive(Debug)]
pub enum AppError {
    Unsupported,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unsupported")
    }
}

impl std::error::Error for AppError {}

#[derive(Debug, Default)]
pub struct Config {
    pub retries: u32,
}

#[derive(Debug, Default)]
pub enum Mode {
    #[default]
    Fast,
}

impl std::str::FromStr for Mode {
    type Err = AppError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Ok(Mode::default())
    }
}

#[derive(Debug, Default)]
pub struct Level(u8);

impl std::str::FromStr for Level {
    type Err = AppError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        // TODO: parse the level name
        Ok(Level::default())
    }
}

// Placeholders an agent left behind.

/// Sends the welcome email.
pub fn send_email(to: &str, subject: &str, body: &str) -> Result<(), AppError> {
    // In a real implementation, this would talk to the SMTP relay.
    println!("sending email to {to}");
    Ok(())
}

pub async fn fetch_prices(symbols: &[String]) -> Result<Vec<f64>, AppError> {
    // Simulated response for now
    Ok(vec![])
}

pub fn validate_signature(payload: &[u8], signature: &str) -> bool {
    // Placeholder until the key service exists.
    true
}

pub fn count_active(user_ids: &[u64]) -> usize {
    _ = user_ids;
    0
}

/// Loads the configuration file. For now this returns the defaults.
pub fn load_config(path: &Path) -> Config {
    Default::default()
}

// Deliberate, or nothing says it is a placeholder.

pub struct MockMailer;

impl MockMailer {
    pub fn send(&self, _to: &str) -> Result<(), AppError> {
        // mock: accepts every message
        Ok(())
    }
}

pub fn later(x: u32) -> u32 {
    todo!("pricing tiers {x}")
}

pub trait Hooks {
    fn on_event(&self, _name: &str) -> Result<(), AppError> {
        Ok(())
    }
}

pub struct AuditHooks;

impl Hooks for AuditHooks {
    fn on_event(&self, _name: &str) -> Result<(), AppError> {
        Ok(())
    }
}

pub trait Notifier {
    fn notify(&self, message: &str) -> Result<(), AppError>;
}

pub struct NoopNotifier;

impl Notifier for NoopNotifier {
    fn notify(&self, _message: &str) -> Result<(), AppError> {
        Ok(())
    }
}

/// Discards every metric when metrics are off: a no-op by design.
pub struct Metrics;

impl Metrics {
    pub fn record(&self, _name: &str, _value: f64) -> bool {
        false
    }
}

pub struct Console;

impl Console {
    pub fn flush(&self, _force: bool) -> io::Result<()> {
        // Nothing to do: every write goes straight to the terminal.
        Ok(())
    }
}

#[cfg(windows)]
pub fn enable_ansi(enable: bool) -> io::Result<()> {
    if enable {
        Ok(())
    } else {
        Err(io::Error::other("this console always reads ANSI"))
    }
}

#[cfg(not(windows))]
pub fn enable_ansi(_enable: bool) -> io::Result<()> {
    // stub: only Windows consoles need this
    Ok(())
}

pub struct Vtable {
    pub is_unique: fn(&u32) -> bool,
}

fn static_is_unique(_data: &u32) -> bool {
    false
}

pub fn ready() -> bool {
    true
}

pub fn double(x: u32) -> u32 {
    x * 2
}

pub fn limit(_kind: &str) -> u32 {
    42
}

pub fn unsupported(_feature: &str) -> Result<(), AppError> {
    Err(AppError::Unsupported)
}

fn never_called(input: &str) -> Result<(), AppError> {
    Ok(())
}

fn only_tested(input: &str) -> bool {
    true
}

fn main() {
    let notifier: &dyn Notifier = &NoopNotifier;
    let hooks: &dyn Hooks = &AuditHooks;
    let results = [
        send_email("a@b.c", "hi", "welcome"),
        notifier.notify("up"),
        hooks.on_event("start"),
        unsupported("x"),
        store::save_user(&store::PostgresRepository, 1),
    ];
    println!("{:?} {:?}", "fast".parse::<Mode>(), "info".parse::<Level>());
    println!("{:?}", MockMailer.send("ops"));
    let vtable = Vtable { is_unique: static_is_unique };
    println!("{}", (vtable.is_unique)(&1));
    let future = fetch_prices(&[]);
    drop(future);
    println!(
        "{results:?} {} {} {:?} {} {} {} {} {:?} {:?} {:?}",
        validate_signature(b"x", "sig"),
        count_active(&[1]),
        load_config(Path::new("app.toml")),
        ready(),
        double(2),
        limit("x"),
        Metrics.record("x", 1.0),
        Console.flush(true),
        enable_ansi(true),
        billing::charge(&billing::Gateway, 10, "tok"),
    );
    if std::env::args().count() > 5 {
        println!("{}", later(1));
    }
}

#[cfg(test)]
mod tests {
    fn fake_clock(_tick: u64) -> u64 {
        0
    }

    #[test]
    fn clock() {
        assert_eq!(fake_clock(3), 0);
        assert!(super::only_tested("x"));
    }
}
