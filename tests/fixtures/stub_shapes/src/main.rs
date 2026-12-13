use std::collections::{BTreeSet, HashMap};

use serde_json::{json, Value};

#[derive(Debug, Default)]
pub struct Quote {
    pub price: f64,
}

pub struct Feed;

// Placeholders an agent left behind.

impl Feed {
    pub fn notify(&self, message: &str) -> Result<(), String> {
        // TODO: really send it
        tracing::info!("would send {message}");
        Ok(())
    }

    pub fn archive(&self, id: u64) -> Result<(), String> {
        // TODO: move it to cold storage
        tracing::info_span!("archive");
        Ok(())
    }

    pub fn price(&self, symbol: &str) -> Result<f64, String> {
        // placeholder until the price feed is wired
        Ok(0.0)
    }

    pub fn names(&self, ids: &[u64]) -> Result<HashMap<u64, String>, String> {
        // todo: batch lookup
        Ok(HashMap::new())
    }

    pub fn watched(&self, owner: u64) -> BTreeSet<String> {
        // FIXME
        BTreeSet::new()
    }

    pub fn quote(&self, pair: &str) -> Option<Quote> {
        // TODO real lookup
        Some(Quote::default())
    }

    pub fn status(&self, query: &str) -> Result<Value, String> {
        // Simulated response
        Ok(json!({}))
    }

    pub fn details(&self, id: u64) -> Value {
        // In production this would call the explorer API.
        Value::Null
    }

    pub fn is_banned(&self, user: u64) -> Result<bool, String> {
        // For now nobody is banned.
        Ok(false)
    }

    #[cfg(feature = "live")]
    pub fn settle(&self, amount: u64) -> Result<(), String> {
        // TODO: call the settlement service
        Ok(())
    }
}

// Silent: the comment uses a marker word for something else, or a platform or switched-off
// variant does nothing on purpose.

impl Feed {
    pub fn check_bundle(&self, bundle: &[u8]) -> Result<(), String> {
        // eth_callBundle simulation is run by the relay itself; nothing to check locally.
        Ok(())
    }

    pub fn pending(&self, owner: u64) -> Option<u64> {
        // The wallet's executor todo is read lazily by the loop.
        None
    }

    pub fn reachable(&self, url: &str) -> bool {
        // In production the proxy always answers.
        true
    }

    pub fn tracked(&self, id: u64) -> bool {
        // TODOs live in the tracker, not here; every id is tracked.
        true
    }

    pub fn mockup(&self, width: u32) -> u32 {
        // Size of the mockups' frame border.
        0
    }

    #[cfg(unix)]
    pub fn set_mode(&self, path: &str) -> Result<(), String> {
        // TODO: set permissions
        Ok(())
    }

    #[cfg(not(feature = "metrics"))]
    pub fn record(&self, name: &str) -> Result<(), String> {
        // stub: metrics are compiled out
        Ok(())
    }
}

fn main() {
    let feed = Feed;
    println!(
        "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        feed.notify("up"),
        feed.price("ETH"),
        feed.names(&[1]),
        feed.watched(1),
        feed.quote("ETH/USD"),
        feed.status("q"),
        feed.details(1),
        feed.is_banned(1),
        feed.settle(1),
        feed.archive(1),
    );
    println!(
        "{:?} {:?} {} {} {}",
        feed.check_bundle(b"x"),
        feed.pending(1),
        feed.reachable("http://x"),
        feed.tracked(1),
        feed.mockup(1),
    );
    #[cfg(unix)]
    println!("{:?}", feed.set_mode("/tmp/x"));
    println!("{:?}", feed.record("hits"));
}
