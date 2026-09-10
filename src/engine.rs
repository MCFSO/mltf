//! The load-test engine: spawns concurrent workers, collects per-request
//! outcomes through a channel, and aggregates them into final statistics.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::Client;
use tokio::sync::mpsc;

use crate::args::Args;
use crate::report::{RequestOutcome, RunStats, SecondBucket};
use crate::types::percentile_sorted;

/// Outcome with a boxed error string (cheap to send across the channel).
type ResultOutcome = Result<RequestOutcome, String>;

/// Run the full load test. `stop` is an externally controlled flag (e.g. set by
/// the TUI when the user quits). Returns the finalized statistics.
pub async fn run_test(args: Arc<Args>, stop: Arc<AtomicBool>) -> Result<RunStats> {
    let concurrency = args.concurrency.max(1);
    let (tx, mut rx) = mpsc::channel::<ResultOutcome>(concurrency.max(1024));

    // Build HTTP client.
    let mut builder = Client::builder()
        .timeout(Duration::from_secs(args.timeout))
        .redirect(if args.follow { Policy::limited(10) } else { Policy::none() });
    if args.no_keepalive {
        builder = builder.pool_max_idle_per_host(0);
    } else {
        builder = builder.pool_max_idle_per_host(concurrency);
    }
    let client = Arc::new(builder.build()?);

    // Build headers.
    let mut headers = HeaderMap::new();
    for (k, v) in args.parsed_headers() {
        let name: HeaderName = k.parse()?;
        let value: HeaderValue = v.parse()?;
        headers.insert(name, value);
    }
    if let Some(key) = &args.api_key {
        headers.insert("X-Api-Key", HeaderValue::from_str(key)?);
    }
    // A --json body implies Content-Type: application/json unless the user set
    // it explicitly via -H.
    if args.is_json_body() && !headers.contains_key(reqwest::header::CONTENT_TYPE) {
        headers.insert(
            reqwest::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
    }

    let method = args.method.clone();
    let url = args.url.clone();
    let body = args.resolved_body();
    let requests = args.requests;

    let issued = Arc::new(AtomicU64::new(0));
    let start = Instant::now();

    // Spawn workers.
    let mut handles = Vec::with_capacity(concurrency);
    for _ in 0..concurrency {
        let tx = tx.clone();
        let client = client.clone();
        let headers = headers.clone();
        let method = method.clone();
        let url = url.clone();
        let body = body.clone();
        let stop = stop.clone();
        let issued = issued.clone();
        handles.push(tokio::spawn(async move {
            worker(
                client, method, url, headers, body, stop, issued, requests, tx,
            )
            .await;
        }));
    }
    drop(tx); // so the receiver closes once all workers finish

    // Aggregator runs on the same task (we own rx here).
    let stats = aggregate(
        &mut rx, start, concurrency, &args.url, &args.method,
    )
    .await;

    // Wait for all workers (they may have exited via stop / request limit).
    for h in handles {
        let _ = h.await;
    }

    Ok(stats)
}

async fn worker(
    client: Arc<Client>,
    method: String,
    url: String,
    headers: HeaderMap,
    body: Option<String>,
    stop: Arc<AtomicBool>,
    issued: Arc<AtomicU64>,
    requests: Option<u64>,
    tx: mpsc::Sender<ResultOutcome>,
) {
    let req_method = match reqwest::Method::from_bytes(method.to_uppercase().as_bytes()) {
        Ok(m) => m,
        Err(e) => {
            // Method is validated by clap; this should not happen.
            let _ = tx.send(Err(format!("invalid method: {e}"))).await;
            return;
        }
    };

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        // Enforce total request budget.
        if let Some(total) = requests {
            let prev = issued.fetch_add(1, Ordering::Relaxed);
            if prev >= total {
                // Roll back the over-count and exit.
                issued.fetch_sub(1, Ordering::Relaxed);
                break;
            }
        }

        let t0 = Instant::now();
        let outcome = perform(&client, &req_method, &url, &headers, &body).await;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let mapped = match outcome {
            Ok((status, bytes, sent)) => Ok(RequestOutcome::Success {
                status,
                latency_ms: elapsed_ms,
                bytes,
                bytes_sent: sent,
            }),
            Err(e) => Err(e),
        };
        if tx.send(mapped).await.is_err() {
            break; // aggregator gone
        }
    }
}

async fn perform(
    client: &Client,
    method: &reqwest::Method,
    url: &str,
    headers: &HeaderMap,
    body: &Option<String>,
) -> Result<(u16, u64, u64), String> {
    let sent = body.as_ref().map(|b| b.len() as u64).unwrap_or(0);
    let mut req = client.request(method.clone(), url).headers(headers.clone());
    if let Some(b) = body.as_ref() {
        req = req.body(b.clone());
    }
    let resp = req.send().await.map_err(|e| classify(&e))?;
    let status = resp.status().as_u16();
    // Stream the body to count bytes without buffering it all.
    let mut bytes = 0u64;
    let mut resp = resp;
    while let Some(chunk) = resp.chunk().await.map_err(|e| classify(&e))? {
        bytes += chunk.len() as u64;
    }
    Ok((status, bytes, sent))
}

fn classify(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timeout".into()
    } else if e.is_connect() {
        "connection".into()
    } else if e.is_request() {
        "request".into()
    } else if e.is_decode() {
        "decode".into()
    } else if e.is_redirect() {
        "redirect".into()
    } else {
        e.to_string()
    }
}

async fn aggregate(
    rx: &mut mpsc::Receiver<ResultOutcome>,
    start: Instant,
    concurrency: usize,
    url: &str,
    method: &str,
) -> RunStats {
    let mut latencies: Vec<f64> = Vec::new();
    let mut total: u64 = 0;
    let mut success: u64 = 0;
    let mut failed: u64 = 0;
    let mut bytes_total: u64 = 0;
    let mut bytes_sent_total: u64 = 0;
    let mut lat_min = f64::MAX;
    let mut lat_max = 0.0;
    let mut lat_sum = 0.0;
    let mut status_buckets: std::collections::HashMap<u16, u64> =
        std::collections::HashMap::new();
    let mut error_buckets: std::collections::HashMap<String, u64> =
        std::collections::HashMap::new();
    let mut timeline: Vec<SecondBucket> = Vec::new();

    // Drain channel; the channel closes when all senders are dropped.
    while let Some(item) = rx.recv().await {
        let (latency_ms, ok) = match &item {
            Ok(outcome) => (outcome.latency_ms(), true),
            Err(_) => (0.0, false),
        };
        total += 1;
        match item {
            Ok(outcome) => {
                let (status, bytes, bytes_sent) = match outcome {
                    RequestOutcome::Success {
                        status, bytes, bytes_sent, ..
                    } => (status, bytes, bytes_sent),
                };
                success += 1;
                bytes_total += bytes;
                bytes_sent_total += bytes_sent;
                lat_sum += latency_ms;
                if latency_ms < lat_min {
                    lat_min = latency_ms;
                }
                if latency_ms > lat_max {
                    lat_max = latency_ms;
                }
                latencies.push(latency_ms);
                *status_buckets.entry(status).or_insert(0) += 1;
                record_second(&mut timeline, start, latency_ms, true);
                let _ = ok;
            }
            Err(kind) => {
                failed += 1;
                *error_buckets.entry(kind).or_insert(0) += 1;
                record_second(&mut timeline, start, latency_ms, false);
            }
        }
    }

    let duration_sec = start.elapsed().as_secs_f64();
    latencies.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let avg = if total > 0 {
        lat_sum / total as f64
    } else {
        0.0
    };
    let mut status_sorted: Vec<(u16, u64)> =
        status_buckets.into_iter().collect();
    status_sorted.sort_by_key(|a| a.0);
    let mut error_sorted: Vec<(String, u64)> = error_buckets.into_iter().collect();
    error_sorted.sort_by(|a, b| b.1.cmp(&a.1));

    RunStats {
        url: url.to_string(),
        method: method.to_string(),
        concurrency,
        total,
        success,
        failed,
        duration_sec,
        bytes: bytes_total,
        bytes_sent: bytes_sent_total,
        latency_min_ms: if success > 0 { lat_min } else { 0.0 },
        latency_avg_ms: avg,
        latency_max_ms: lat_max,
        p50: percentile_sorted(&latencies, 50.0),
        p90: percentile_sorted(&latencies, 90.0),
        p95: percentile_sorted(&latencies, 95.0),
        p99: percentile_sorted(&latencies, 99.0),
        histogram: build_histogram(&latencies),
        status_buckets: status_sorted,
        error_buckets: error_sorted,
        timeline,
    }
}

fn record_second(
    timeline: &mut Vec<SecondBucket>,
    start: Instant,
    latency_ms: f64,
    ok: bool,
) {
    let sec = start.elapsed().as_secs();
    if let Some(b) = timeline.last_mut() {
        if b.second == sec {
            b.count += 1;
            b.lat_sum += latency_ms;
            if latency_ms > b.lat_max {
                b.lat_max = latency_ms;
            }
            if !ok {
                b.errors += 1;
            }
            return;
        }
    }
    timeline.push(SecondBucket {
        second: sec,
        count: 1,
        errors: if ok { 0 } else { 1 },
        lat_sum: latency_ms,
        lat_max: latency_ms,
    });
}

/// Build ~40 equal-width latency buckets; outliers above p99.9 collapse into
/// the final bucket so the histogram stays readable.
fn build_histogram(samples: &[f64]) -> Vec<(f64, f64, u64)> {
    if samples.is_empty() {
        return Vec::new();
    }
    let p999 = percentile_sorted(samples, 99.9);
    let maxv = samples.iter().copied().fold(0.0_f64, f64::max);
    let upper = if p999 > 0.0 { p999 } else { maxv.max(1.0) };
    let buckets = 40usize;
    let width = (upper / buckets as f64).max(f64::EPSILON);
    let mut hist: Vec<(f64, f64, u64)> = (0..buckets)
        .map(|i| (i as f64 * width, (i as f64 + 1.0) * width, 0))
        .collect();
    for &s in samples {
        let mut idx = (s / width) as usize;
        if idx >= buckets {
            idx = buckets - 1;
        }
        hist[idx].2 += 1;
    }
    hist
}
