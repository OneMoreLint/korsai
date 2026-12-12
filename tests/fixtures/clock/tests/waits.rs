use std::thread::{self, sleep};
use std::time::{Duration, Instant};

#[test]
fn waits() {
    let start = Instant::now();
    thread::sleep(Duration::from_millis(10));
    sleep(Duration::from_millis(10));
    assert!(start.elapsed() >= Duration::from_millis(20));
}

#[test]
fn yields() {
    thread::sleep(Duration::ZERO);
}

#[tokio::test(start_paused = true)]
async fn starts_paused() {
    tokio::time::sleep(Duration::from_secs(60)).await;
}

#[tokio::test]
async fn pauses() {
    tokio::time::pause();
    tokio::time::sleep(Duration::from_secs(60)).await;
}

#[tokio::test]
async fn ticks() {
    tokio::time::sleep(Duration::from_secs(1)).await;
}

mod own {
    fn sleep() {}

    #[test]
    fn calls_its_own() {
        sleep();
    }
}

#[test]
fn reads_a_renamed_clock() {
    let start = clock::Moment::now();
    assert!(start.elapsed().as_secs() < 60);
}
