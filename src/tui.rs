//! Live terminal UI built on ratatui + crossterm.

use std::io::{self, Stdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Sparkline};
use ratatui::Terminal;

use crate::args::Args;
use crate::engine::run_test;
use crate::report::RunStats;
use crate::util::*;

pub type Tui = Terminal<CrosstermBackend<Stdout>>;

pub fn setup_terminal() -> Result<Tui> {
    enable_raw_mode()?;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen)?;
    Ok(Terminal::new(CrosstermBackend::new(out))?)
}

pub fn restore_terminal() -> Result<()> {
    disable_raw_mode()?;
    execute!(io::stdout(), LeaveAlternateScreen)?;
    Ok(())
}

/// Run the load test with the live TUI. On natural completion the report is
/// written automatically; otherwise it waits for the user to quit.
pub async fn run_with_tui(args: Arc<Args>) -> Result<RunStats> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_ui = stop.clone();

    // Start the engine as a background task.
    let engine_args = args.clone();
    let engine_stop = stop.clone();
    let engine_task = tokio::spawn(async move { run_test(engine_args, engine_stop).await });

    let terminal = setup_terminal()?;
    let res = render_loop(terminal, args, stop_ui, engine_task).await;
    restore_terminal()?;
    res
}

async fn render_loop(
    mut terminal: Tui,
    args: Arc<Args>,
    stop: Arc<AtomicBool>,
    engine_task: tokio::task::JoinHandle<Result<RunStats>>,
) -> Result<RunStats> {
    let mut engine_task = Some(engine_task);
    let mut last_render = Instant::now();
    let mut final_stats: Option<RunStats> = None;
    let start = Instant::now();

    loop {
        // Poll for key presses (non-blocking).
        if event::poll(Duration::from_millis(0))? {
            if let Event::Key(key) = event::read()? {
                let quit = matches!(
                    key.code,
                    KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc
                ) || (key.code == KeyCode::Char('c')
                    && key.modifiers.contains(KeyModifiers::CONTROL));
                if quit {
                    stop.store(true, Ordering::Relaxed);
                    // Engine stops; await it to obtain partial stats.
                    if let Some(task) = engine_task.take() {
                        final_stats = Some(task.await??);
                    }
                    break;
                }
            }
        }

        // Detect natural completion (no quit).
        if final_stats.is_none() {
            if let Some(task) = engine_task.as_ref() {
                if task.is_finished() {
                    let task = engine_task.take().unwrap();
                    final_stats = Some(task.await??);
                }
            }
        }

        // Throttle rendering to ~20 FPS.
        let now = Instant::now();
        if now.duration_since(last_render) >= Duration::from_millis(50) {
            let view = build_view(args.as_ref(), start, &final_stats);
            last_render = now;
            terminal.draw(|f| draw(f, &view))?;
        }

        if final_stats.is_some() {
            // Keep showing the finished screen until the user presses q.
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    Ok(final_stats.expect("stats must be produced"))
}

/// Build a snapshot for rendering. When the run is finished we already have the
/// final stats; otherwise we show a lightweight live progress screen driven by
/// the elapsed wall-clock and concurrency.
fn build_view(args: &Args, start: Instant, final_stats: &Option<RunStats>) -> ViewModel {
    match final_stats {
        Some(s) => ViewModel::Finished {
            stats: s.clone(),
        },
        None => ViewModel::Running {
            elapsed: start.elapsed().as_secs_f64(),
            concurrency: args.concurrency,
            method: args.method.clone(),
            url: args.url.clone(),
            requests: args.requests,
        },
    }
}

enum ViewModel {
    Running {
        elapsed: f64,
        concurrency: usize,
        method: String,
        url: String,
        requests: Option<u64>,
    },
    Finished {
        stats: RunStats,
    },
}

fn draw(f: &mut ratatui::Frame<'_>, view: &ViewModel) {
    let size = f.area();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Length(7),
            Constraint::Length(9),
            Constraint::Min(2),
        ])
        .split(size);

    match view {
        ViewModel::Running {
            elapsed,
            concurrency,
            method,
            url,
            requests,
        } => {
            let title = Paragraph::new(Line::from(vec![
                Span::styled(" mltf ", Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
                Span::raw(" running "),
                Span::styled(
                    format!(" {method} {url}"),
                    Style::default().fg(Color::Gray),
                ),
            ]))
            .block(Block::default().borders(Borders::ALL));
            f.render_widget(title, chunks[0]);

            let progress = format!(
                "Elapsed: {}   Concurrency: {}   Target: {} requests",
                fmt_dur(*elapsed),
                concurrency,
                requests.map(fmt_num).unwrap_or_else(|| "unlimited".into())
            );
            let body = Paragraph::new(progress).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Progress "),
            );
            f.render_widget(body, chunks[1]);

            let help = Paragraph::new(Line::from(vec![
                Span::styled(" [q]", Style::default().fg(Color::Yellow)),
                Span::raw(" quit & save report   "),
                Span::styled(" [Esc]", Style::default().fg(Color::Yellow)),
                Span::raw(" quit & save report"),
            ]))
            .block(Block::default().borders(Borders::ALL).title(" Controls "));
            f.render_widget(help, chunks[2]);

            let status = Paragraph::new(Line::from(vec![
                Span::styled(" Press ", Style::default().fg(Color::Gray)),
                Span::styled("q", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::styled(" to stop the test and generate the HTML report.", Style::default().fg(Color::Gray)),
            ]))
            .alignment(Alignment::Center);
            f.render_widget(status, chunks[3]);
        }
        ViewModel::Finished { stats } => {
            let success_rate = if stats.total > 0 {
                (stats.success as f64 / stats.total as f64) * 100.0
            } else {
                0.0
            };
            let title = Paragraph::new(Line::from(vec![
                Span::styled(" mltf ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                Span::raw(" finished — report generated"),
            ]))
            .block(Block::default().borders(Borders::ALL));
            f.render_widget(title, chunks[0]);

            let lines = vec![
                stat_line("Total requests", fmt_num(stats.total)),
                stat_line("Success", format!("{} ({success_rate:.1}%)", fmt_num(stats.success))),
                stat_line("Failed", fmt_num(stats.failed)),
                stat_line("Throughput", format!("{} req/s", fmt_rps(stats.rps()))),
                stat_line("Duration", fmt_dur(stats.duration_sec)),
                stat_line("Avg latency", fmt_ms(stats.latency_avg_ms)),
                stat_line("p95 latency", fmt_ms(stats.p95)),
                stat_line("p99 latency", fmt_ms(stats.p99)),
                stat_line("Max latency", fmt_ms(stats.latency_max_ms)),
                stat_line("Data received", fmt_bytes(stats.bytes)),
                stat_line("Data sent", fmt_bytes(stats.bytes_sent)),
            ];
            let body = Paragraph::new(lines).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Results "),
            );
            f.render_widget(body, chunks[1]);

            // Latency-over-time sparkline from the timeline (avg latency per second).
            let spark_data: Vec<u64> = stats
                .timeline
                .iter()
                .map(|b| if b.count > 0 { (b.lat_sum / b.count as f64) as u64 } else { 0 })
                .collect();
            let max_val = spark_data.iter().copied().max().unwrap_or(1).max(1);
            let spark = Sparkline::default()
                .block(Block::default().borders(Borders::ALL).title(" Avg latency / sec (ms) "))
                .data(&spark_data)
                .max(max_val)
                .style(Style::default().fg(Color::Yellow));
            f.render_widget(spark, chunks[2]);

            let help = Paragraph::new(Line::from(vec![
                Span::styled(" [q]", Style::default().fg(Color::Yellow)),
                Span::raw(" exit and open the report"),
            ]))
            .block(Block::default().borders(Borders::ALL).title(" Controls "));
            f.render_widget(help, chunks[3]);
        }
    }
}

fn stat_line(label: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("{:<16}", label),
            Style::default().fg(Color::Gray),
        ),
        Span::styled(value, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
    ])
}
