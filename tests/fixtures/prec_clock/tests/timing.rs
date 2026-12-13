use std::time::{Duration, Instant};

#[test]
fn reads_the_clock_without_asserting() {
    let started = Instant::now();
    let deadline = started + Duration::from_secs(1);
    let waited = started.elapsed();
    println!("{deadline:?} {waited:?}");
}

#[test]
fn asserts_on_a_stored_measurement() {
    let started = Instant::now();
    let took = started.elapsed().as_millis();
    assert!(took < 500);
}

#[test]
fn asserts_on_a_measurement() {
    let started = prec_clock::stamp();
    let later = Instant::now();
    assert_eq!(later.duration_since(started).as_secs(), 0);
}

fn pause_clock() {
    tokio::time::pause();
}

#[tokio::test]
async fn paused_through_a_helper() {
    pause_clock();
    tokio::time::sleep(Duration::from_secs(60)).await;
}

#[tokio::test]
async fn paused_but_the_thread_sleeps() {
    tokio::time::pause();
    std::thread::sleep(Duration::from_millis(1));
}

#[tokio::test(start_paused = true)]
async fn starts_paused() {
    tokio::time::sleep(Duration::from_secs(60)).await;
}

#[test]
fn sleeps() {
    std::thread::sleep(Duration::from_millis(1));
}
