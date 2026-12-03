use std::io::{self, Write};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

pub const CONNECT_DEADLINE: Duration = Duration::from_secs(5);
pub const CONNECT_POLL: Duration = Duration::from_millis(5);

#[cfg(feature = "json")]
pub const TCP_HARNESS: &str = "ito-tcp-json";
#[cfg(not(feature = "json"))]
pub const TCP_HARNESS: &str = "ito-tcp";
#[cfg(feature = "json")]
pub const HTTP_HARNESS: &str = "ito-http-json";
#[cfg(not(feature = "json"))]
pub const HTTP_HARNESS: &str = "ito-http-tyx";

#[derive(Clone)]
pub struct BenchConfig {
    pub duration_ms: u64,
    pub concurrency: usize,
    pub payload_bytes: usize,
    pub warmup_requests: usize,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self { duration_ms: 3_000, concurrency: 16, payload_bytes: 64, warmup_requests: 200 }
    }
}

impl BenchConfig {
    pub fn duration(&self) -> Duration {
        Duration::from_millis(self.duration_ms)
    }

    pub fn make_payload(&self) -> String {
        "x".repeat(self.payload_bytes)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EchoPayload {
    pub id: u64,
    pub payload: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EchoReply {
    pub id: u64,
    pub payload: String,
    pub ok: bool,
}

#[derive(Clone, Copy)]
pub struct Timer {
    started: Instant,
    deadline: Instant,
}

impl Timer {
    pub fn start(config: &BenchConfig) -> Self {
        let started = Instant::now();
        Self { started, deadline: started + config.duration() }
    }
    pub fn is_over(&self) -> bool {
        Instant::now() >= self.deadline
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
}

#[derive(Default)]
pub struct Samples {
    latencies_us: Vec<u64>,
    errors: u64,
}

impl Samples {
    pub fn failed() -> Self {
        Self { latencies_us: Vec::new(), errors: 1 }
    }

    pub fn record(&mut self, started: Instant, is_ok: bool) {
        if is_ok {
            self.latencies_us.push(started.elapsed().as_micros() as u64);
        } else {
            self.errors += 1;
        }
    }

    fn merge(&mut self, other: Self) {
        self.latencies_us.extend(other.latencies_us);
        self.errors += other.errors;
    }
}

pub async fn join(handles: Vec<JoinHandle<Samples>>) -> Samples {
    let mut samples = Samples::default();
    for handle in handles {
        if let Ok(worker) = handle.await {
            samples.merge(worker);
        }
    }
    samples
}

pub struct BenchResult {
    pub name: String,
    pub requests: u64,
    pub errors: u64,
    pub req_per_sec: f64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
}

impl Samples {
    pub fn summarize(mut self, name: &str, elapsed: Duration) -> BenchResult {
        self.latencies_us.sort_unstable();
        let requests = self.latencies_us.len() as u64;
        let req_per_sec = requests as f64 / elapsed.as_secs_f64().max(1e-9);
        BenchResult {
            name: name.to_owned(),
            requests,
            errors: self.errors,
            req_per_sec,
            p50_us: percentile(&self.latencies_us, 50.0),
            p95_us: percentile(&self.latencies_us, 95.0),
            p99_us: percentile(&self.latencies_us, 99.0),
        }
    }
}

fn percentile(sorted: &[u64], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((pct / 100.0) * (sorted.len() - 1) as f64).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

pub const NOTES: &[(&str, &str)] = &[
    #[cfg(feature = "json")]
    (TCP_HARNESS, "persistent multiplexed JSON connection, binary framing"),
    #[cfg(not(feature = "json"))]
    (TCP_HARNESS, "persistent multiplexed tyx connection, binary framing"),
    #[cfg(feature = "json")]
    (HTTP_HARNESS, "pooled HTTP/1.1 keep-alive connections, JSON body"),
    #[cfg(not(feature = "json"))]
    (HTTP_HARNESS, "pooled HTTP/1.1 keep-alive connections, tyx binary body"),
    ("capnp-rpc", "single persistent connection, level 1 two-party protocol"),
    ("tonic", "gRPC over HTTP/2 with a shared multiplexed client channel"),
    ("axum|ntex|volo-http", "HTTP/1.1 keep-alive, one JSON body per request"),
];

pub fn print_table(config: &BenchConfig, results: &[BenchResult]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "\nBenchmark: duration={}ms, concurrency={}, payload={}B, warmup={}",
        config.duration_ms, config.concurrency, config.payload_bytes, config.warmup_requests
    )?;
    writeln!(
        out,
        "{:<16} {:>12} {:>10} {:>8} {:>10} {:>10} {:>10}",
        "Framework", "Req/s", "Requests", "Errors", "p50 (us)", "p95 (us)", "p99 (us)"
    )?;
    writeln!(out, "{}", "-".repeat(82))?;
    for r in results {
        writeln!(
            out,
            "{:<16} {:>12.1} {:>10} {:>8} {:>10} {:>10} {:>10}",
            r.name, r.req_per_sec, r.requests, r.errors, r.p50_us, r.p95_us, r.p99_us
        )?;
    }
    writeln!(out)?;
    writeln!(out, "Notes:")?;
    for (framework, note) in NOTES {
        writeln!(out, "  {framework}: {note}")?;
    }
    writeln!(out)?;
    Ok(())
}
