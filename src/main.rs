//! mltf — single-machine high-concurrency HTTP load tester.
//!
//! Two modes:
//!   * Live TUI (default): shows progress and auto-generates the HTML report.
//!   * `--no-tui`: headless run that prints a summary and writes the report.

mod args;
mod engine;
mod report;
mod tui;
mod types;
mod util;

use std::io::IsTerminal;
use std::sync::Arc;

use anyhow::Result;
use clap::Parser;

use args::Args;
use report::{write_report, RunStats};
use util::*;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = Args::parse();

    // Validate the method early (worker also validates, but fail fast here).
    validate_method(&args.method)?;

    // Ensure the three body sources are not mixed.
    args.validate_body_sources()?;

    // Load --body-file contents into the canonical body field so the engine
    // treats it identically to an inline body.
    if let Some(path) = &args.body_file {
        let contents = std::fs::read_to_string(path)
            .map_err(|e| anyhow::anyhow!("failed to read --body-file {}: {}", path, e))?;
        args.body = Some(contents);
    }

    // Use the TUI only when attached to an interactive terminal. When stdin is
    // a pipe/redirect (CI, `|`, or no TTY), fall back to headless automatically.
    let args = Arc::new(args);
    let use_tui = !args.no_tui && std::io::stdin().is_terminal();
    if use_tui {
        run_tui_mode(args).await
    } else {
        if !args.no_tui {
            eprintln!("(not a TTY — running in headless mode)");
        }
        run_headless(args).await
    }
}

fn validate_method(method: &str) -> Result<()> {
    if reqwest::Method::from_bytes(method.to_uppercase().as_bytes()).is_err() {
        anyhow::bail!("invalid HTTP method: {}", method);
    }
    Ok(())
}

async fn run_headless(args: Arc<Args>) -> Result<()> {
    println!(
        "mltf: {} {}  (concurrency={}, requests={:?}, duration={}s)",
        args.method, args.url, args.concurrency, args.requests, args.duration
    );
    println!("Running... (press Ctrl+C to abort)\n");

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let engine_stop = stop.clone();
    let args2 = args.clone();
    let handle = tokio::spawn(async move { engine::run_test(args2, engine_stop).await });

    // Print periodic progress to stderr.
    let prog_args = args.clone();
    let prog_stop = stop.clone();
    let prog = tokio::spawn(async move {
        let mut last = 0u64;
        loop {
            if prog_stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            // cheap heartbeat; we cannot read live counters without a shared
            // structure, so just indicate activity.
            last += 1;
            let _ = (last, &prog_args);
        }
    });

    let stats = handle.await??;
    prog.abort();

    write_report(&stats, &args.output)?;
    print_summary(&stats, &args.output);
    Ok(())
}

async fn run_tui_mode(args: Arc<Args>) -> Result<()> {
    let stats = tui::run_with_tui(args.clone()).await?;
    write_report(&stats, &args.output)?;
    // Clear the alt-screen and print the summary on the normal terminal.
    print_summary(&stats, &args.output);
    Ok(())
}

fn print_summary(stats: &RunStats, output: &str) {
    let success_rate = if stats.total > 0 {
        (stats.success as f64 / stats.total as f64) * 100.0
    } else {
        0.0
    };
    let rule = "=".repeat(48);
    println!("\n{rule}");
    println!(" mltf load test report");
    println!("{rule}");
    println!(" Target        : {} {}", stats.method, stats.url);
    println!(" Concurrency   : {}", stats.concurrency);
    println!(" Duration      : {}", fmt_dur(stats.duration_sec));
    println!(" Total requests: {}", fmt_num(stats.total));
    println!(" Successful    : {} ({:.1}%)", fmt_num(stats.success), success_rate);
    println!(" Failed        : {}", fmt_num(stats.failed));
    println!(" Throughput    : {} req/s", fmt_rps(stats.rps()));
    println!(" Data received : {}", fmt_bytes(stats.bytes));
    println!(" Data sent     : {}", fmt_bytes(stats.bytes_sent));
    println!(" Latency min   : {}", fmt_ms(stats.latency_min_ms));
    println!(" Latency avg   : {}", fmt_ms(stats.latency_avg_ms));
    println!(" Latency p50   : {}", fmt_ms(stats.p50));
    println!(" Latency p90   : {}", fmt_ms(stats.p90));
    println!(" Latency p95   : {}", fmt_ms(stats.p95));
    println!(" Latency p99   : {}", fmt_ms(stats.p99));
    println!(" Latency max   : {}", fmt_ms(stats.latency_max_ms));
    if !stats.status_buckets.is_empty() {
        println!(" Status codes  :");
        for (code, count) in &stats.status_buckets {
            println!("   {:>3} -> {} ({:.1}%)", code, fmt_num(*count), (*count as f64 / stats.total.max(1) as f64) * 100.0);
        }
    }
    if !stats.error_buckets.is_empty() {
        println!(" Errors        :");
        for (kind, count) in &stats.error_buckets {
            println!("   {:<12} -> {}", kind, fmt_num(*count));
        }
    }
    println!("{rule}");
    println!(" HTML report   : {}", output);
    println!("{rule}\n");
}
