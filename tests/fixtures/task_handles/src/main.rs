use std::fmt;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;

#[derive(Debug)]
pub struct SyncError(String);

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SyncError {}

async fn fetch(id: u32) -> Result<u32, SyncError> {
    if id > 100 {
        return Err(SyncError(format!("id {id} out of range")));
    }
    Ok(id)
}

// Lost: the handle is bound, moved or collected, but nothing awaits it.

async fn named_unused() {
    let handle = tokio::spawn(fetch(1));
}

async fn named_dropped_later() {
    let handle = tokio::spawn(fetch(2));
    println!("spawned");
    drop(handle);
}

async fn only_checked() {
    let handle = tokio::spawn(fetch(3));
    if handle.is_finished() {
        println!("done");
    }
}

async fn pushed_never_joined() {
    let mut tasks = Vec::new();
    for id in 0..3 {
        tasks.push(tokio::spawn(fetch(id)));
    }
    println!("{} tasks", tasks.len());
}

async fn collected_never_joined() {
    let tasks: Vec<_> = (0..3).map(|id| tokio::spawn(fetch(id))).collect();
    println!("{} tasks", tasks.len());
}

async fn moved_then_dropped() {
    let handle = tokio::spawn(fetch(4));
    let moved = handle;
    std::mem::drop(moved);
}

async fn tuple_pattern() {
    let (first, _) = (tokio::spawn(fetch(5)), tokio::spawn(fetch(6)));
}

async fn shadowed() {
    let handle = tokio::spawn(fetch(7));
    let handle = 5;
    println!("{handle}");
}

// Kept: some use awaits, joins, aborts, returns, passes or stores the handle.

async fn pushed_and_joined() -> u32 {
    let mut tasks = Vec::new();
    for id in 10..13 {
        tasks.push(tokio::spawn(fetch(id)));
    }
    let mut sum = 0;
    for task in tasks {
        if let Ok(Ok(value)) = task.await {
            sum += value;
        }
    }
    sum
}

async fn collected_and_joined() -> usize {
    let tasks: Vec<_> = (13..15).map(|id| tokio::spawn(fetch(id))).collect();
    let mut ok = 0;
    for task in tasks {
        if matches!(task.await, Ok(Ok(_))) {
            ok += 1;
        }
    }
    ok
}

async fn moved_and_awaited() -> bool {
    let handle = tokio::spawn(fetch(15));
    let moved = handle;
    matches!(moved.await, Ok(Ok(_)))
}

async fn checked_then_awaited() -> bool {
    let handle = tokio::spawn(fetch(16));
    if !handle.is_finished() {
        println!("still running");
    }
    matches!(handle.await, Ok(Ok(_)))
}

fn aborted() {
    let handle = tokio::spawn(fetch(17));
    handle.abort();
}

pub struct Supervisor {
    task: JoinHandle<Result<u32, SyncError>>,
}

fn stored_in_struct() -> Supervisor {
    let task = tokio::spawn(fetch(18));
    Supervisor { task }
}

fn sent_away(tx: &mpsc::UnboundedSender<JoinHandle<Result<u32, SyncError>>>) {
    let handle = tokio::spawn(fetch(19));
    if tx.send(handle).is_err() {
        eprintln!("supervisor gone");
    }
}

fn returned_through_tuple() -> (JoinHandle<Result<u32, SyncError>>, u32) {
    let (handle, id) = (tokio::spawn(fetch(20)), 20);
    (handle, id)
}

async fn unit_task_bound() {
    let handle = tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    });
}

#[tokio::main]
async fn main() {
    named_unused().await;
    named_dropped_later().await;
    only_checked().await;
    pushed_never_joined().await;
    collected_never_joined().await;
    moved_then_dropped().await;
    tuple_pattern().await;
    shadowed().await;
    println!("{}", pushed_and_joined().await);
    println!("{}", collected_and_joined().await);
    println!("{}", moved_and_awaited().await);
    println!("{}", checked_then_awaited().await);
    aborted();
    let supervisor = stored_in_struct();
    supervisor.task.abort();
    let (tx, mut rx) = mpsc::unbounded_channel();
    sent_away(&tx);
    if let Some(handle) = rx.recv().await {
        handle.abort();
    }
    let (handle, id) = returned_through_tuple();
    handle.abort();
    println!("{id}");
    unit_task_bound().await;
}
