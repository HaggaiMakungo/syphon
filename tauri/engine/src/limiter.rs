//! One speed budget across every connection, one more per task, and the cap on connections per server.
//! Ports `BandwidthLimiter` and the transport's per-origin gate. Share one `Limiter` across downloads.

use crate::{DownloadError, Failure};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use uuid::Uuid;

const MINIMUM_RATE: u64 = 1024;
pub const MAXIMUM_RATE: u64 = 1024 * 1024 * 1024;
pub const RATE_LIMIT_MESSAGE: &str = "Choose Unlimited (0), or a speed between 1 KB/s and 1 GB/s.";
const WAIT: Duration = Duration::from_millis(25);

#[derive(Debug)]
struct Bucket {
    rate: u64,
    tokens: f64,
    tick: Instant,
}

impl Bucket {
    fn new(rate: u64) -> Self {
        Self { rate, tokens: 0.0, tick: Instant::now() }
    }

    /// A tenth of a second of burst, and never more than one read at a time.
    fn quantum(&self) -> usize {
        match self.rate {
            0 => 16384,
            rate => (rate / 10).clamp(1024, 16384) as usize,
        }
    }

    fn refill(&mut self, now: Instant) {
        let capacity = (self.rate as f64 / 10.0).max(1024.0);
        self.tokens = capacity.min(self.tokens + now.duration_since(self.tick).as_secs_f64() * self.rate as f64);
        self.tick = now;
    }

    fn covers(&self, count: usize) -> bool {
        self.rate == 0 || self.tokens >= count as f64
    }

    fn spend(&mut self, count: usize) {
        if self.rate > 0 {
            self.tokens -= count as f64;
        }
    }
}

#[derive(Debug)]
struct Buckets {
    global: Bucket,
    tasks: HashMap<Uuid, Bucket>,
}

#[derive(Debug)]
pub struct Limiter {
    buckets: Mutex<Buckets>,
    origins: Mutex<HashMap<String, Arc<Semaphore>>>,
}

fn validate(rate: u64) -> Result<(), DownloadError> {
    if rate != 0 && !(MINIMUM_RATE..=MAXIMUM_RATE).contains(&rate) {
        return Err(DownloadError::new(Failure::InvalidRequest, RATE_LIMIT_MESSAGE));
    }
    Ok(())
}

impl Default for Limiter {
    fn default() -> Self {
        Self { buckets: Mutex::new(Buckets { global: Bucket::new(0), tasks: HashMap::new() }), origins: Mutex::default() }
    }
}

impl Limiter {
    pub fn new() -> Self {
        Self::default()
    }

    fn buckets(&self) -> std::sync::MutexGuard<'_, Buckets> {
        self.buckets.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Bytes per second across every task; 0 is unlimited.
    pub fn set_global(&self, rate: u64) -> Result<(), DownloadError> {
        validate(rate)?;
        let mut buckets = self.buckets();
        if buckets.global.rate != rate {
            buckets.global = Bucket::new(rate);
        }
        Ok(())
    }

    /// Bytes per second for one task, shared by its connections; 0 is unlimited.
    pub fn set_task(&self, id: Uuid, rate: u64) -> Result<(), DownloadError> {
        validate(rate)?;
        let mut buckets = self.buckets();
        if rate == 0 {
            buckets.tasks.remove(&id);
        } else if buckets.tasks.get(&id).is_none_or(|b| b.rate != rate) {
            buckets.tasks.insert(id, Bucket::new(rate));
        }
        Ok(())
    }

    /// Waits until some of `wanted` bytes fit both budgets and returns how many did.
    pub async fn take(&self, id: Uuid, wanted: usize) -> usize {
        loop {
            {
                let mut buckets = self.buckets();
                let Buckets { global, tasks } = &mut *buckets;
                let task = tasks.get_mut(&id);
                if global.rate == 0 && task.is_none() {
                    return wanted;
                }
                let now = Instant::now();
                global.refill(now);
                let mut count = wanted.min(global.quantum());
                match task {
                    Some(task) => {
                        task.refill(now);
                        count = count.min(task.quantum());
                        if global.covers(count) && task.covers(count) {
                            global.spend(count);
                            task.spend(count);
                            return count;
                        }
                    }
                    None if global.covers(count) => {
                        global.spend(count);
                        return count;
                    }
                    None => {}
                }
            }
            tokio::time::sleep(WAIT).await;
        }
    }

    /// The slots for one server, shared by every download from it.
    pub(crate) fn origin(&self, url: &str, slots: usize) -> Arc<Semaphore> {
        let origin = reqwest::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_else(|_| url.into());
        let key = format!("{origin} {slots}");
        self.origins.lock().unwrap_or_else(|e| e.into_inner()).entry(key).or_insert_with(|| Arc::new(Semaphore::new(slots.max(1)))).clone()
    }
}
