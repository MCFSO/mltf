//! Shared formatting helpers used by the TUI and the HTML report.

/// Format an integer with thousands separators, e.g. 1234567 -> "1,234,567".
pub fn fmt_num(n: u64) -> String {
    let s = n.to_string();
    let len = s.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Format a duration in seconds, e.g. 12.345 -> "12.35 s".
pub fn fmt_dur(sec: f64) -> String {
    format!("{:.2} s", sec)
}

/// Format a latency in milliseconds, e.g. 3.1415 -> "3.14 ms".
pub fn fmt_ms(v: f64) -> String {
    format!("{:.2} ms", v)
}

/// Format a byte count into a human readable string with binary units.
pub fn fmt_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let f = n as f64;
    if n < 1024 {
        format!("{} B", n)
    } else if f < MB {
        format!("{:.2} KB", f / KB)
    } else if f < GB {
        format!("{:.2} MB", f / MB)
    } else {
        format!("{:.2} GB", f / GB)
    }
}

/// Format a request-per-second value.
pub fn fmt_rps(v: f64) -> String {
    format!("{:.1}", v)
}

/// Escape text for safe inclusion in HTML / SVG markup.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}
