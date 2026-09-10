//! Command-line argument parsing via clap.

use clap::Parser;

/// mltf — single-machine high-concurrency HTTP load tester with a live TUI
/// and an auto-generated HTML report when the test finishes.
#[derive(Parser, Debug, Clone)]
#[command(
    name = "mltf",
    version,
    about = "High-concurrency HTTP stress tester with live TUI and HTML report"
)]
pub struct Args {
    /// Target URL.
    #[arg(short, long)]
    pub url: String,

    /// Number of virtual users (concurrent workers).
    #[arg(short, long, default_value_t = 50)]
    pub concurrency: usize,

    /// Total number of requests to send. If omitted, --duration is required.
    #[arg(short = 'n', long)]
    pub requests: Option<u64>,

    /// Duration of the test in seconds. Ignored if --requests is given.
    #[arg(long, default_value_t = 30)]
    pub duration: u64,

    /// HTTP method.
    #[arg(short, long, default_value = "GET")]
    pub method: String,

    /// Custom HTTP header (repeatable). Format: "Key: Value".
    #[arg(short = 'H', long = "header", value_name = "HEADER")]
    pub headers: Vec<String>,

    /// API key sent as the X-Api-Key request header.
    #[arg(long, value_name = "KEY")]
    pub api_key: Option<String>,

    /// Request body (plain text). Implies Content-Type: text/plain unless overridden.
    /// Alias: -d/--data. Mutually exclusive with --json and --body-file.
    #[arg(long, short = 'd', visible_alias = "data", conflicts_with_all = ["json", "body_file"])]
    pub body: Option<String>,

    /// Request body as JSON. Sets Content-Type: application/json automatically
    /// (overridable via -H). Mutually exclusive with --body and --body-file.
    #[arg(long, conflicts_with_all = ["body", "body_file"])]
    pub json: Option<String>,

    /// Read the request body from a file (text or binary). The MIME type is not
    /// guessed; set Content-Type explicitly via -H if needed. Mutually exclusive
    /// with --body and --json.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["body", "json"])]
    pub body_file: Option<String>,

    /// Per-request timeout in seconds.
    #[arg(long, default_value_t = 30)]
    pub timeout: u64,

    /// Disable HTTP keep-alive (open a new connection per request).
    #[arg(long, default_value_t = false)]
    pub no_keepalive: bool,

    /// Follow HTTP 3xx redirects.
    #[arg(long, default_value_t = false)]
    pub follow: bool,

    /// Output HTML report path.
    #[arg(short, long, default_value = "mltf_report.html")]
    pub output: String,

    /// Run without the live TUI (just print progress and write the report).
    #[arg(long, default_value_t = false)]
    pub no_tui: bool,
}

impl Args {
    /// Ensure the three body sources are not combined. clap already forbids the
    /// same flag twice; this guards against mixing distinct sources.
    pub fn validate_body_sources(&self) -> anyhow::Result<()> {
        let count = [
            self.body.is_some(),
            self.json.is_some(),
            self.body_file.is_some(),
        ]
        .iter()
        .filter(|b| **b)
        .count();
        if count > 1 {
            anyhow::bail!(
                "only one of --body/--data, --json, or --body-file may be used at a time"
            );
        }
        Ok(())
    }

    /// Return the canonical request body: --json takes precedence, then the
    /// plain body (--body-file is loaded into `body` by main.rs beforehand).
    pub fn resolved_body(&self) -> Option<String> {
        self.json.clone().or_else(|| self.body.clone())
    }

    /// Whether the resolved body came from --json (and so should imply
    /// Content-Type: application/json when no explicit header overrides it).
    pub fn is_json_body(&self) -> bool {
        self.json.is_some()
    }

    /// Parse raw header strings ("Key: Value") into (name, value) tuples.
    pub fn parsed_headers(&self) -> Vec<(String, String)> {
        self.headers
            .iter()
            .filter_map(|h| {
                let mut it = h.splitn(2, ':');
                let k = it.next()?.trim();
                let v = it.next()?.trim();
                if k.is_empty() {
                    None
                } else {
                    Some((k.to_string(), v.to_string()))
                }
            })
            .collect()
    }
}
