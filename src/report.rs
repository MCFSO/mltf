//! Final aggregated statistics plus the self-contained HTML report generator.

use crate::util::*;

/// Outcome of a single HTTP request, sent from workers to the aggregator.
#[derive(Debug)]
pub enum RequestOutcome {
    Success {
        status: u16,
        latency_ms: f64,
        bytes: u64,
        bytes_sent: u64,
    },
}

impl RequestOutcome {
    pub fn latency_ms(&self) -> f64 {
        match self {
            RequestOutcome::Success { latency_ms, .. } => *latency_ms,
        }
    }
}

/// Aggregated statistics for a single 1-second window.
#[derive(Clone, Debug)]
pub struct SecondBucket {
    pub second: u64,
    pub count: u64,
    pub errors: u64,
    pub lat_sum: f64,
    pub lat_max: f64,
}

/// Complete, finalized statistics for a completed (or stopped) test run.
#[derive(Debug, Clone)]
pub struct RunStats {
    pub url: String,
    pub method: String,
    pub concurrency: usize,
    pub total: u64,
    pub success: u64,
    pub failed: u64,
    pub duration_sec: f64,
    pub bytes: u64,
    pub bytes_sent: u64,
    pub latency_min_ms: f64,
    pub latency_avg_ms: f64,
    pub latency_max_ms: f64,
    pub p50: f64,
    pub p90: f64,
    pub p95: f64,
    pub p99: f64,
    pub histogram: Vec<(f64, f64, u64)>,
    pub status_buckets: Vec<(u16, u64)>,
    pub error_buckets: Vec<(String, u64)>,
    pub timeline: Vec<SecondBucket>,
}

impl RunStats {
    pub fn rps(&self) -> f64 {
        if self.duration_sec > 0.0 {
            self.total as f64 / self.duration_sec
        } else {
            0.0
        }
    }
}

/// Write the report to `path`. Returns the number of bytes written.
pub fn write_report(stats: &RunStats, path: &str) -> std::io::Result<usize> {
    let html = build_report(stats);
    std::fs::write(path, &html)?;
    Ok(html.len())
}

/// Build the full HTML document as a String.
pub fn build_report(s: &RunStats) -> String {
    let css = include_str!("report.css");
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<title>mltf Load Test Report</title>\n<style>\n");
    out.push_str(&css);
    out.push_str("\n</style>\n</head>\n<body>\n");

    out.push_str(&header(s));
    out.push_str(&summary_cards(s));
    out.push_str(&charts(s));
    out.push_str(&tables(s));
    out.push_str(&footer());

    out.push_str("</body>\n</html>\n");
    out
}

fn header(s: &RunStats) -> String {
    format!(
        "<header><div class=\"brand\">mltf</div>\
         <div class=\"sub\">Load Test Report</div>\
         <div class=\"meta\">{} &middot; {} &middot; {} concurrent</div></header>",
        esc(&s.url),
        esc(&s.method),
        s.concurrency
    )
}

fn card(label: &str, value: &str, accent: &str) -> String {
    format!(
        "<div class=\"card\" style=\"--accent:{accent}\">\
         <div class=\"card-label\">{label}</div>\
         <div class=\"card-value\">{value}</div></div>"
    )
}

fn summary_cards(s: &RunStats) -> String {
    let success_rate = if s.total > 0 {
        (s.success as f64 / s.total as f64) * 100.0
    } else {
        0.0
    };
    let cards = [
        card("Total Requests", &fmt_num(s.total), "#4f8cff"),
        card("Throughput", &format!("{} req/s", fmt_rps(s.rps())), "#22c55e"),
        card("Duration", &fmt_dur(s.duration_sec), "#a78bfa"),
        card("Success Rate", &format!("{success_rate:.1}%"), "#22c55e"),
        card("Avg Latency", &fmt_ms(s.latency_avg_ms), "#f59e0b"),
        card("p95 Latency", &fmt_ms(s.p95), "#ef4444"),
        card("Max Latency", &fmt_ms(s.latency_max_ms), "#ef4444"),
        card("Data Received", &fmt_bytes(s.bytes), "#06b6d4"),
        card("Data Sent", &fmt_bytes(s.bytes_sent), "#06b6d4"),
    ];
    format!(
        "<section class=\"cards\">{}</section>",
        cards.join("\n")
    )
}

fn status_color(code: u16) -> &'static str {
    match code {
        200..=299 => "#22c55e",
        300..=399 => "#4f8cff",
        400..=499 => "#f59e0b",
        500..=599 => "#ef4444",
        _ => "#94a3b8",
    }
}

fn charts(s: &RunStats) -> String {
    let hist = svg_histogram(&s.histogram, 900, 280);
    let ts = svg_timeline(&s.timeline, 900, 240);
    format!(
        "<section class=\"panel\">\
           <h2>Latency Distribution</h2>{hist}</section>\
         <section class=\"panel\">\
           <h2>Requests per Second &amp; Latency over Time</h2>{ts}</section>"
    )
}

fn tables(s: &RunStats) -> String {
    // Percentile table
    let pct_rows = [
        ("p50", s.p50),
        ("p90", s.p90),
        ("p95", s.p95),
        ("p99", s.p99),
    ];
    let pct_html: String = pct_rows
        .iter()
        .map(|(name, v)| format!("<tr><td>{name}</td><td>{}</td></tr>", fmt_ms(*v)))
        .collect();

    let lat_rows = format!(
        "<tr><td>min</td><td>{}</td></tr>\
         <tr><td>avg</td><td>{}</td></tr>\
         <tr><td>max</td><td>{}</td></tr>",
        fmt_ms(s.latency_min_ms),
        fmt_ms(s.latency_avg_ms),
        fmt_ms(s.latency_max_ms)
    );

    // Status code table
    let status_html: String = s
        .status_buckets
        .iter()
        .map(|(code, count)| {
            format!(
                "<tr><td><span class=\"dot\" style=\"background:{}\"></span>{}</td>\
                 <td>{}</td><td>{:.1}%</td></tr>",
                status_color(*code),
                code,
                fmt_num(*count),
                if s.total > 0 {
                    (*count as f64 / s.total as f64) * 100.0
                } else {
                    0.0
                }
            )
        })
        .collect();

    // Error table
    let error_html: String = if s.error_buckets.is_empty() {
        "<tr><td colspan=\"2\" class=\"muted\">No errors</td></tr>".to_string()
    } else {
        s.error_buckets
            .iter()
            .map(|(kind, count)| {
                format!(
                    "<tr><td>{}</td><td>{}</td><td>{:.1}%</td></tr>",
                    esc(kind),
                    fmt_num(*count),
                    if s.total > 0 {
                        (*count as f64 / s.total as f64) * 100.0
                    } else {
                        0.0
                    }
                )
            })
            .collect()
    };

    format!(
        "<section class=\"panel\">\
           <h2>Latency Percentiles</h2>\
           <table><thead><tr><th>Metric</th><th>Value</th></tr></thead>\
           <tbody>{pct_html}{lat_rows}</tbody></table>\
         </section>\
         <section class=\"panel\">\
           <h2>Status Codes</h2>\
           <table><thead><tr><th>Code</th><th>Count</th><th>Share</th></tr></thead>\
           <tbody>{status_html}</tbody></table>\
         </section>\
         <section class=\"panel\">\
           <h2>Errors</h2>\
           <table><thead><tr><th>Type</th><th>Count</th><th>Share</th></tr></thead>\
           <tbody>{error_html}</tbody></table>\
         </section>"
    )
}

fn footer() -> String {
    format!(
        "<footer>Generated by mltf &middot; {}</footer>",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    )
}

// ----------------------------- SVG helpers -----------------------------

fn svg_open(w: u32, h: u32) -> String {
    format!(
        "<svg viewBox=\"0 0 {w} {h}\" preserveAspectRatio=\"xMidYMid meet\" \
         style=\"width:100%;height:auto\" class=\"chart\" \
         xmlns=\"http://www.w3.org/2000/svg\" font-family=\"monospace\" font-size=\"11\">"
    )
}

fn svg_placeholder(w: u32, h: u32, msg: &str) -> String {
    format!(
        "{}<text x=\"{}\" y=\"{}\" fill=\"#64748b\" text-anchor=\"middle\">{}</text></svg>",
        svg_open(w, h),
        w / 2,
        h / 2,
        esc(msg)
    )
}

fn svg_histogram(hist: &[(f64, f64, u64)], w: u32, h: u32) -> String {
    if hist.is_empty() {
        return svg_placeholder(w, h, "No data");
    }
    let n = hist.len();
    let maxc = hist.iter().map(|t| t.2).max().unwrap_or(0).max(1) as f64;
    let pad_l = 52.0;
    let pad_r = 12.0;
    let pad_t = 12.0;
    let pad_b = 38.0;
    let iw = (w as f64) - pad_l - pad_r;
    let ih = (h as f64) - pad_t - pad_b;
    let bw = iw / n as f64;

    let mut s = svg_open(w, h);
    // horizontal gridlines + y labels
    for i in 0..=4 {
        let y = pad_t + ih * (i as f64 / 4.0);
        let val = maxc * (1.0 - i as f64 / 4.0);
        s.push_str(&format!(
            "<line x1=\"{pad_l}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"#2a2f45\"/>",
            pad_l + iw
        ));
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{y:.1}\" fill=\"#64748b\" text-anchor=\"end\" dominant-baseline=\"middle\">{:.0}</text>",
            pad_l - 6.0, val
        ));
    }
    // bars
    for (i, (lo, _hi, c)) in hist.iter().enumerate() {
        let x = pad_l + i as f64 * bw;
        let bh = (*c as f64 / maxc) * ih;
        let y = pad_t + ih - bh;
        s.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{y:.1}\" width=\"{:.1}\" height=\"{bh:.1}\" fill=\"#4f8cff\" rx=\"1\"/>",
            x + 0.5,
            bw - 1.0
        ));
        // sparse x labels
        if i == 0 || i == n / 2 || i == n - 1 {
            s.push_str(&format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" fill=\"#64748b\" text-anchor=\"middle\">{:.1}</text>",
                x + bw / 2.0,
                pad_t + ih + 14.0,
                lo
            ));
        }
    }
    s.push_str(&format!(
        "<text x=\"{}\" y=\"{}\" fill=\"#64748b\" text-anchor=\"middle\">ms</text>",
        pad_l + iw / 2.0,
        h as f64 - 4.0
    ));
    s.push_str("</svg>");
    s
}

fn svg_timeline(seconds: &[SecondBucket], w: u32, h: u32) -> String {
    if seconds.is_empty() {
        return svg_placeholder(w, h, "No data");
    }
    let rps: Vec<f64> = seconds.iter().map(|b| b.count as f64).collect();
    let lat: Vec<f64> = seconds
        .iter()
        .map(|b| if b.count > 0 { b.lat_sum / b.count as f64 } else { 0.0 })
        .collect();
    let max_rps = rps.iter().cloned().fold(0.0_f64, f64::max).max(1.0);
    let max_lat = lat.iter().cloned().fold(0.0_f64, f64::max).max(1.0);

    let pad_l = 52.0;
    let pad_r = 52.0;
    let pad_t = 14.0;
    let pad_b = 28.0;
    let iw = (w as f64) - pad_l - pad_r;
    let ih = (h as f64) - pad_t - pad_b;
    let n = rps.len().max(1) as f64;

    let x = |i: usize| pad_l + (i as f64 / (n - 1.0).max(1.0)) * iw;
    let yr = |v: f64| pad_t + ih - (v / max_rps) * ih;
    let yl = |v: f64| pad_t + ih - (v / max_lat) * ih;

    let mut s = svg_open(w, h);
    // gridlines (shared)
    for i in 0..=4 {
        let y = pad_t + ih * (i as f64 / 4.0);
        s.push_str(&format!(
            "<line x1=\"{pad_l}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"#2a2f45\"/>",
            pad_l + iw
        ));
        let rval = max_rps * (1.0 - i as f64 / 4.0);
        let lval = max_lat * (1.0 - i as f64 / 4.0);
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{y:.1}\" fill=\"#22c55e\" text-anchor=\"end\" dominant-baseline=\"middle\">{:.0}</text>",
            pad_l - 6.0, rval
        ));
        s.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{y:.1}\" fill=\"#f59e0b\" text-anchor=\"start\" dominant-baseline=\"middle\">{:.1}</text>",
            pad_l + iw + 6.0, lval
        ));
    }
    // RPS area + line
    let mut area = format!("M {:.1} {:.1}", x(0), yr(rps[0]));
    let mut line = format!("M {:.1} {:.1}", x(0), yr(rps[0]));
    for i in 1..rps.len() {
        area.push_str(&format!(" L {:.1} {:.1}", x(i), yr(rps[i])));
        line.push_str(&format!(" L {:.1} {:.1}", x(i), yr(rps[i])));
    }
    area.push_str(&format!(
        " L {:.1} {:.1} L {:.1} {:.1} Z",
        x(rps.len() - 1),
        pad_t + ih,
        x(0),
        pad_t + ih
    ));
    s.push_str(&format!(
        "<path d=\"{area}\" fill=\"rgba(34,197,94,0.12)\" stroke=\"none\"/>"
    ));
    s.push_str(&format!("<path d=\"{line}\" fill=\"none\" stroke=\"#22c55e\" stroke-width=\"2\"/>"));
    // Latency line
    let mut latline = format!("M {:.1} {:.1}", x(0), yl(lat[0]));
    for i in 1..lat.len() {
        latline.push_str(&format!(" L {:.1} {:.1}", x(i), yl(lat[i])));
    }
    s.push_str(&format!("<path d=\"{latline}\" fill=\"none\" stroke=\"#f59e0b\" stroke-width=\"2\"/>"));
    // x labels
    let last = seconds.len().saturating_sub(1);
    s.push_str(&format!(
        "<text x=\"{:.1}\" y=\"{:.1}\" fill=\"#64748b\" text-anchor=\"middle\">0s</text>",
        x(0), h as f64 - 6.0
    ));
    s.push_str(&format!(
        "<text x=\"{:.1}\" y=\"{:.1}\" fill=\"#64748b\" text-anchor=\"middle\">{}s</text>",
        x(last), h as f64 - 6.0, last
    ));
    s.push_str("</svg>");
    s
}
