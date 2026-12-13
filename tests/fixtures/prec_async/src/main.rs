use std::future::Future;
use std::io::Read as _;
use std::net::ToSocketAddrs as _;
use std::pin::Pin;
use std::sync::{Arc, Barrier, Condvar, Mutex};

// Offloaded: `block_in_place` is the sanctioned way to block on a multi-thread runtime.
async fn sanctioned(p: String) -> usize {
    tokio::task::block_in_place(|| std::fs::read(&p).map(|v| v.len()).unwrap_or(0))
}

// Not `async`, but its body runs on the executor (async_trait-style desugaring).
fn boxed_direct(p: String) -> Pin<Box<dyn Future<Output = usize> + Send>> {
    Box::pin(async move { std::fs::read_to_string(&p).map(|s| s.len()).unwrap_or(0) })
}

fn read_config(p: &str) -> usize {
    std::fs::read(p).map(|v| v.len()).unwrap_or(0)
}

fn boxed_transitive(p: String) -> Pin<Box<dyn Future<Output = usize> + Send>> {
    Box::pin(async move { read_config(&p) })
}

fn future_transitive(p: String) -> impl Future<Output = usize> {
    async move { read_config(&p) }
}

// A plain function that returns no future is not a transitive root.
fn plain_sync(p: &str) -> usize {
    read_config(p)
}

fn async_closure_in_sync(p: String) -> usize {
    let probe = async move || std::path::Path::new(&p).exists();
    drop(probe);
    0
}

async fn path_checks(p: &str) -> bool {
    let path = std::path::Path::new(p);
    path.exists() && path.is_file()
}

async fn waits() -> u32 {
    let (tx, rx) = std::sync::mpsc::channel::<u32>();
    let handle = std::thread::spawn(move || tx.send(1));
    let got = rx.recv().unwrap_or(0);
    let _ = handle.join();
    got
}

async fn file_io(file: &mut std::fs::File) -> usize {
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap_or(0)
}

async fn cursor_io(cursor: &mut std::io::Cursor<Vec<u8>>) -> usize {
    let mut text = String::new();
    cursor.read_to_string(&mut text).unwrap_or(0)
}

async fn resolves(host: &str) -> usize {
    host.to_socket_addrs().map(Iterator::count).unwrap_or(0)
}

async fn syncs(pair: Arc<(Mutex<bool>, Condvar)>, barrier: Arc<Barrier>) -> bool {
    barrier.wait();
    let (lock, cvar) = &*pair;
    let guard = lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let guard = cvar.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner);
    *guard
}

// `Mutex::lock` alone stays out: too noisy.
async fn locks(m: &Mutex<u32>) -> u32 {
    m.lock().map(|g| *g).unwrap_or(0)
}

#[tokio::main]
async fn main() {
    let cfg = std::fs::read_to_string("config.toml").unwrap_or_default();
    println!("{cfg}");
    println!("{}", sanctioned("a".into()).await);
    println!("{}", boxed_direct("b".into()).await);
    println!("{}", boxed_transitive("c".into()).await);
    println!("{}", future_transitive("d".into()).await);
    println!("{}", plain_sync("e"));
    println!("{}", async_closure_in_sync("f".into()));
    println!("{}", path_checks("g").await);
    println!("{}", waits().await);
    if let Ok(mut file) = std::fs::File::open("h") {
        println!("{}", file_io(&mut file).await);
    }
    println!("{}", cursor_io(&mut std::io::Cursor::new(Vec::new())).await);
    println!("{}", resolves("localhost:80").await);
    let pair = Arc::new((Mutex::new(false), Condvar::new()));
    println!("{}", syncs(pair, Arc::new(Barrier::new(1))).await);
    println!("{}", locks(&Mutex::new(1)).await);
}
