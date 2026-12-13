use std::collections::HashMap;
use std::fmt;
use std::io;
use std::time::Duration;

use tokio::task::{JoinHandle, JoinSet};

#[derive(Debug)]
pub struct SyncError(String);

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SyncError {}

pub struct Worker {
    id: u64,
}

impl Worker {
    async fn run(self) -> Result<(), SyncError> {
        tokio::time::sleep(Duration::from_millis(self.id)).await;
        if self.id == 0 {
            return Err(SyncError("worker without id".to_owned()));
        }
        Ok(())
    }
}

async fn fetch(id: u32) -> Result<u32, SyncError> {
    if id > 100 {
        return Err(SyncError(format!("id {id} out of range")));
    }
    Ok(id)
}

// Detached: the error of each of these tasks vanishes.

async fn statement_spawn() {
    tokio::spawn(async move {
        fetch(1).await?;
        Ok::<(), SyncError>(())
    });
}

async fn let_underscore() {
    let _ = tokio::spawn(Worker { id: 2 }.run());
}

async fn unused_binding() {
    let _handle = tokio::task::spawn(fetch(3));
}

fn runtime_handle(runtime: &tokio::runtime::Handle) {
    runtime.spawn_blocking(|| std::fs::read("state.bin"));
}

fn thread_statement() {
    std::thread::spawn(|| std::fs::write("out.txt", b"x"));
}

fn builder_question_mark() -> io::Result<()> {
    std::thread::Builder::new()
        .name("cleaner".to_owned())
        .spawn(|| std::fs::remove_file("stale.tmp"))?;
    Ok(())
}

fn dropped_explicitly() {
    drop(std::thread::spawn(|| std::fs::read_to_string("notes.txt")));
}

async fn option_as_failure(cache: HashMap<u32, u32>) {
    tokio::spawn(async move {
        let hit = cache.get(&1)?;
        println!("cached {hit}");
        Some(())
    });
}

async fn branch_values(flag: bool) {
    if flag {
        tokio::spawn(fetch(4))
    } else {
        tokio::spawn(fetch(5))
    };
}

fn detached_task() {
    let (runnable, task) = async_task::spawn(fetch(6), |runnable: async_task::Runnable| {
        runnable.run();
    });
    runnable.schedule();
    task.detach();
}

// Kept: the handle is awaited, joined, stored, returned or the task handles its error.

async fn awaited() -> Result<u32, SyncError> {
    match tokio::spawn(fetch(7)).await {
        Ok(result) => result,
        Err(error) => Err(SyncError(error.to_string())),
    }
}

fn stored(handles: &mut Vec<JoinHandle<Result<u32, SyncError>>>) {
    handles.push(tokio::spawn(fetch(8)));
}

fn returned() -> JoinHandle<Result<u32, SyncError>> {
    tokio::spawn(fetch(9))
}

async fn join_set() -> u32 {
    let mut set = JoinSet::new();
    set.spawn(fetch(10));
    let mut sum = 0;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok(value)) => sum += value,
            Ok(Err(error)) => eprintln!("fetch failed: {error}"),
            Err(error) => eprintln!("task panicked: {error}"),
        }
    }
    sum
}

async fn handles_inside() {
    tokio::spawn(async move {
        if let Err(error) = fetch(11).await {
            eprintln!("fetch failed: {error}");
        }
    });
}

async fn unit_task() {
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(1)).await;
    });
}

fn joined_thread() -> io::Result<Vec<u8>> {
    let reader = std::thread::spawn(|| std::fs::read("input.bin"));
    match reader.join() {
        Ok(result) => result,
        Err(_) => Err(io::Error::other("reader panicked")),
    }
}

fn infallible() {
    std::thread::spawn(|| -> Result<(), std::convert::Infallible> { Ok(()) });
}

fn channel_send() -> u32 {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(1));
    match rx.recv() {
        Ok(value) => value,
        Err(error) => {
            eprintln!("sender gone: {error}");
            0
        }
    }
}

async fn underscore_but_used() {
    let _handle = tokio::spawn(fetch(12));
    _handle.abort();
}

fn option_without_try() {
    std::thread::spawn(|| Some(1));
}

fn generic_output<F>(future: F)
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(future);
}

#[tokio::main]
async fn main() {
    statement_spawn().await;
    let_underscore().await;
    unused_binding().await;
    runtime_handle(&tokio::runtime::Handle::current());
    thread_statement();
    if let Err(error) = builder_question_mark() {
        eprintln!("{error}");
    }
    dropped_explicitly();
    option_as_failure(HashMap::new()).await;
    branch_values(true).await;
    detached_task();
    if let Err(error) = awaited().await {
        eprintln!("{error}");
    }
    let mut handles = vec![returned()];
    stored(&mut handles);
    println!("{} handles, sum {}", handles.len(), join_set().await);
    handles_inside().await;
    unit_task().await;
    match joined_thread() {
        Ok(bytes) => println!("{}", bytes.len()),
        Err(error) => eprintln!("{error}"),
    }
    infallible();
    println!("{}", channel_send());
    underscore_but_used().await;
    option_without_try();
    generic_output(fetch(13));
}

#[cfg(test)]
mod tests {
    #[test]
    fn spawns_in_tests_are_ignored() {
        std::thread::spawn(|| std::fs::read("fixture.bin"));
    }
}
