use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Gauge, List, ListItem, Paragraph},
    Terminal,
};
use std::collections::VecDeque;
use std::io::{stdout, Stdout};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPhase {
    Downloading,
    Extracting,
}

pub struct ProgressState {
    pub phase: Mutex<AppPhase>,
    pub archive_name: Mutex<String>,
    pub mode: Mutex<String>,
    pub total_bytes: AtomicU64,
    pub extracted_bytes: AtomicU64,
    pub reclaimed_bytes: AtomicU64,
    pub file_count: AtomicU64,
    pub status: Mutex<String>,
    pub logs: Mutex<VecDeque<String>>,
    pub is_finished: AtomicBool,
    pub no_log: bool,
    pub start_time: Mutex<Instant>,
    // Download tracking metrics
    pub dl_total_bytes: AtomicU64,
    pub dl_bytes: AtomicU64,
    pub dl_session_bytes: AtomicU64,
    pub dl_total_parts: AtomicU64,
    pub dl_done_parts: AtomicU64,
    pub dl_active_files: Mutex<Vec<String>>,
}

impl ProgressState {
    pub fn new(archive_name: String, mode: String, total_bytes: u64, no_log: bool) -> Self {
        Self {
            phase: Mutex::new(AppPhase::Extracting),
            archive_name: Mutex::new(archive_name),
            mode: Mutex::new(mode),
            total_bytes: AtomicU64::new(total_bytes),
            extracted_bytes: AtomicU64::new(0),
            reclaimed_bytes: AtomicU64::new(0),
            file_count: AtomicU64::new(0),
            status: Mutex::new("Initializing...".to_string()),
            logs: Mutex::new(VecDeque::new()),
            is_finished: AtomicBool::new(false),
            no_log,
            start_time: Mutex::new(Instant::now()),
            dl_total_bytes: AtomicU64::new(0),
            dl_bytes: AtomicU64::new(0),
            dl_session_bytes: AtomicU64::new(0),
            dl_total_parts: AtomicU64::new(0),
            dl_done_parts: AtomicU64::new(0),
            dl_active_files: Mutex::new(Vec::new()),
        }
    }

    #[cfg(test)]
    pub fn new_download(source_label: String, total_parts: u64, no_log: bool) -> Self {
        let state = Self::new(String::new(), String::new(), 0, no_log);
        state.begin_download_phase(source_label, total_parts);
        state
    }

    pub fn begin_download_phase(&self, source_label: String, total_parts: u64) {
        if let Ok(mut p) = self.phase.lock() {
            *p = AppPhase::Downloading;
        }
        if let Ok(mut name) = self.archive_name.lock() {
            *name = source_label;
        }
        if let Ok(mut m) = self.mode.lock() {
            *m = "DOWNLOAD".to_string();
        }
        self.dl_total_bytes.store(0, Ordering::Relaxed);
        self.dl_bytes.store(0, Ordering::Relaxed);
        self.dl_session_bytes.store(0, Ordering::Relaxed);
        self.dl_total_parts.store(total_parts, Ordering::Relaxed);
        self.dl_done_parts.store(0, Ordering::Relaxed);
        if let Ok(mut active) = self.dl_active_files.lock() {
            active.clear();
        }
        if let Ok(mut st) = self.start_time.lock() {
            *st = Instant::now();
        }
        self.set_status("Probing URLs...");
    }

    pub fn begin_extraction_phase(&self, archive_name: String, mode: String, total_bytes: u64) {
        if let Ok(mut p) = self.phase.lock() {
            *p = AppPhase::Extracting;
        }
        if let Ok(mut name) = self.archive_name.lock() {
            *name = archive_name;
        }
        if let Ok(mut m) = self.mode.lock() {
            *m = mode;
        }
        self.total_bytes.store(total_bytes, Ordering::Relaxed);
        self.extracted_bytes.store(0, Ordering::Relaxed);
        self.reclaimed_bytes.store(0, Ordering::Relaxed);
        self.file_count.store(0, Ordering::Relaxed);
        if let Ok(mut st) = self.start_time.lock() {
            *st = Instant::now();
        }
        self.set_status("Initializing...");
    }

    pub fn set_status(&self, s: &str) {
        if let Ok(mut lock) = self.status.lock() {
            *lock = s.to_string();
        }
    }

    pub fn add_log(&self, msg: &str) {
        if self.no_log {
            return;
        }
        if let Ok(mut lock) = self.logs.lock() {
            lock.push_back(msg.to_string());
            if lock.len() > 50 {
                lock.pop_front();
            }
        }
    }

    pub fn inc_bytes(&self, delta: u64) {
        self.extracted_bytes.fetch_add(delta, Ordering::Relaxed);
    }

    pub fn add_reclaimed(&self, bytes: u64) {
        self.reclaimed_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn inc_file_count(&self) {
        self.file_count.fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_dl_total_bytes(&self, total: u64) {
        self.dl_total_bytes.store(total, Ordering::Relaxed);
    }

    pub fn add_dl_total_bytes(&self, delta: u64) {
        self.dl_total_bytes.fetch_add(delta, Ordering::Relaxed);
    }

    pub fn sub_dl_total_bytes(&self, delta: u64) {
        let _ = self
            .dl_total_bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(delta))
            });
    }

    pub fn inc_dl_bytes(&self, delta: u64) {
        self.dl_bytes.fetch_add(delta, Ordering::Relaxed);
    }

    pub fn sub_dl_bytes(&self, delta: u64) {
        // Clamp at 0 using fetch_update to prevent underflow
        let _ = self
            .dl_bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(delta))
            });
    }

    pub fn inc_dl_session_bytes(&self, delta: u64) {
        self.dl_session_bytes.fetch_add(delta, Ordering::Relaxed);
    }

    pub fn inc_dl_done(&self) -> u64 {
        self.dl_done_parts.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn add_active_download(&self, name: &str) {
        if let Ok(mut active) = self.dl_active_files.lock() {
            if !active.iter().any(|x| x == name) {
                active.push(name.to_string());
            }
        }
    }

    pub fn remove_active_download(&self, name: &str) {
        if let Ok(mut active) = self.dl_active_files.lock() {
            active.retain(|x| x != name);
        }
    }

    pub fn reset_timer(&self) {
        if let Ok(mut st) = self.start_time.lock() {
            *st = Instant::now();
        }
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const MB: f64 = 1_048_576.0;
    const GB: f64 = 1_073_741_824.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else {
        format!("{:.2} MB", b / MB)
    }
}

pub fn format_eta(speed_mbs: f64, remaining_bytes: u64) -> String {
    if speed_mbs > 0.01 && remaining_bytes > 0 {
        let eta_sec = ((remaining_bytes as f64 / 1_048_576.0) / speed_mbs) as u64;
        let hrs = eta_sec / 3600;
        let mins = (eta_sec % 3600) / 60;
        let secs = eta_sec % 60;
        if hrs > 0 {
            format!("{:02}:{:02}:{:02}", hrs, mins, secs)
        } else {
            format!("{:02}:{:02}", mins, secs)
        }
    } else {
        "--:--".to_string()
    }
}

pub struct AppUi {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl AppUi {
    pub fn new() -> std::io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = stdout();
        if let Err(e) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(e);
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => {
                crate::safety::TUI_ACTIVE.store(true, Ordering::SeqCst);
                Ok(Self { terminal })
            }
            Err(e) => {
                let _ = execute!(std::io::stdout(), LeaveAlternateScreen);
                let _ = disable_raw_mode();
                Err(e)
            }
        }
    }

    pub fn handle_events(&self) -> bool {
        if event::poll(Duration::from_millis(10)).unwrap_or(false) {
            if let Ok(Event::Key(key)) = event::read() {
                if key.kind == KeyEventKind::Release {
                    return false;
                }
                if key.code == KeyCode::Char('q')
                    || key.code == KeyCode::Char('Q')
                    || (key.code == KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL))
                {
                    return true;
                }
            }
        }
        false
    }

    pub fn render(&mut self, state: &ProgressState) -> std::io::Result<()> {
        self.terminal.draw(|f| {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Min(6),
                    Constraint::Length(1),
                ])
                .split(f.size());

            let phase = state
                .phase
                .lock()
                .map(|p| *p)
                .unwrap_or(AppPhase::Extracting);
            let archive_name = state
                .archive_name
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default();
            let mode = state.mode.lock().map(|s| s.clone()).unwrap_or_default();
            let elapsed_sec = state
                .start_time
                .lock()
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            let status_text = state.status.lock().map(|s| s.clone()).unwrap_or_default();
            let pkg_ver = env!("CARGO_PKG_VERSION");

            match phase {
                AppPhase::Downloading => {
                    let done_parts = state.dl_done_parts.load(Ordering::Relaxed);
                    let total_parts = state.dl_total_parts.load(Ordering::Relaxed);

                    let header = Paragraph::new(format!(
                        " ⚡ StreamZip v{}  │  Source: {}  │  Mode: {}  │  Parts: {}/{}",
                        pkg_ver, archive_name, mode, done_parts, total_parts
                    ))
                    .style(
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    )
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(" Download Info "),
                    );
                    f.render_widget(header, chunks[0]);

                    let dl_b = state.dl_bytes.load(Ordering::Relaxed);
                    let dl_tot = state.dl_total_bytes.load(Ordering::Relaxed);
                    let session_b = state.dl_session_bytes.load(Ordering::Relaxed);

                    let pct = if dl_tot > 0 {
                        ((dl_b as f64 / dl_tot as f64) * 100.0).min(100.0) as u16
                    } else if total_parts > 0 {
                        ((done_parts as f64 / total_parts as f64) * 100.0).min(100.0) as u16
                    } else {
                        0
                    };

                    let speed_mbs = if elapsed_sec > 0.1 {
                        (session_b as f64 / 1_048_576.0) / elapsed_sec
                    } else {
                        0.0
                    };

                    let remaining = dl_tot.saturating_sub(dl_b);
                    let eta_str = format_eta(speed_mbs, remaining);
                    let label = if dl_tot > 0 {
                        format!(
                            " {}% ({} / {} @ {:.1} MB/s)",
                            pct,
                            format_bytes(dl_b),
                            format_bytes(dl_tot),
                            speed_mbs
                        )
                    } else {
                        format!(" {} downloaded @ {:.1} MB/s", format_bytes(dl_b), speed_mbs)
                    };

                    let gauge = Gauge::default()
                        .block(
                            Block::default()
                                .borders(Borders::ALL)
                                .title(format!(" Download Progress (ETA: {}) ", eta_str)),
                        )
                        .gauge_style(
                            Style::default()
                                .fg(Color::Cyan)
                                .bg(Color::DarkGray)
                                .add_modifier(Modifier::BOLD),
                        )
                        .percent(pct)
                        .label(label);
                    f.render_widget(gauge, chunks[1]);

                    let active_str = state
                        .dl_active_files
                        .lock()
                        .map(|list| {
                            if list.is_empty() {
                                "idle".to_string()
                            } else if list.len() == 1 {
                                list[0].clone()
                            } else {
                                format!("{} (+{})", list[0], list.len() - 1)
                            }
                        })
                        .unwrap_or_else(|_| "idle".to_string());

                    let stats_txt = format!(
                        " Status: {:<16} │ Active: {} │ Speed: {:.1} MB/s │ Parts: {}/{}",
                        status_text, active_str, speed_mbs, done_parts, total_parts
                    );
                    let stats = Paragraph::new(stats_txt)
                        .style(Style::default().fg(Color::Green))
                        .block(Block::default().borders(Borders::ALL).title(" Live Stats "));
                    f.render_widget(stats, chunks[2]);

                    let items: Vec<ListItem> = if state.no_log {
                        vec![ListItem::new(
                            "  • Logging disabled (--no-log active)",
                        )]
                    } else {
                        let recent: Vec<String> = state
                            .logs
                            .lock()
                            .map(|l| l.iter().rev().take(12).cloned().collect())
                            .unwrap_or_default();
                        recent
                            .into_iter()
                            .map(|l| ListItem::new(format!("  • {}", l)))
                            .collect()
                    };

                    let log_title = if state.no_log {
                        " Live Download Logs (Disabled via --no-log) "
                    } else {
                        " Live Download Logs "
                    };
                    let list = List::new(items)
                        .block(Block::default().borders(Borders::ALL).title(log_title));
                    f.render_widget(list, chunks[3]);

                    let footer = Paragraph::new(
                        " [Ctrl+C / Q] Safe Stop (Preserves resumable .downloading files)",
                    )
                    .style(Style::default().fg(Color::DarkGray));
                    f.render_widget(footer, chunks[4]);
                }
                AppPhase::Extracting => {
                    let header = Paragraph::new(format!(
                        " ⚡ StreamZip v{}  │  Archive: {}  │  Mode: {}",
                        pkg_ver, archive_name, mode
                    ))
                    .style(
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    )
                    .block(
                        Block::default()
                            .borders(Borders::ALL)
                            .title(" Archive Info "),
                    );
                    f.render_widget(header, chunks[0]);

                    let ext_b = state.extracted_bytes.load(Ordering::Relaxed);
                    let total_bytes = state.total_bytes.load(Ordering::Relaxed);
                    let pct = if total_bytes > 0 {
                        ((ext_b as f64 / total_bytes as f64) * 100.0).min(100.0) as u16
                    } else {
                        0
                    };

                    let speed_mbs = if elapsed_sec > 0.1 {
                        (ext_b as f64 / 1_048_576.0) / elapsed_sec
                    } else {
                        0.0
                    };

                    let remaining_bytes = total_bytes.saturating_sub(ext_b);
                    let eta_str = format_eta(speed_mbs, remaining_bytes);

                    let gauge = Gauge::default()
                        .block(
                            Block::default()
                                .borders(Borders::ALL)
                                .title(format!(" Extraction Progress (ETA: {}) ", eta_str)),
                        )
                        .gauge_style(
                            Style::default()
                                .fg(Color::Cyan)
                                .bg(Color::DarkGray)
                                .add_modifier(Modifier::BOLD),
                        )
                        .percent(pct)
                        .label(format!(
                            " {}% ({:.2} MB / {:.2} MB @ {:.1} MB/s)",
                            pct,
                            ext_b as f64 / 1_048_576.0,
                            total_bytes as f64 / 1_048_576.0,
                            speed_mbs
                        ));
                    f.render_widget(gauge, chunks[1]);

                    let reclaimed_mb =
                        state.reclaimed_bytes.load(Ordering::Relaxed) as f64 / 1_048_576.0;
                    let count = state.file_count.load(Ordering::Relaxed);

                    let stats_txt = format!(
                        " Status: {:<16} │ Files: {:<6} │ Speed: {:.1} MB/s │ Reclaimed: {:.2} MB",
                        status_text, count, speed_mbs, reclaimed_mb
                    );
                    let stats = Paragraph::new(stats_txt)
                        .style(Style::default().fg(Color::Green))
                        .block(Block::default().borders(Borders::ALL).title(" Live Stats "));
                    f.render_widget(stats, chunks[2]);

                    let log_title = if state.no_log {
                        " Live Extraction Logs (Disabled via --no-log) "
                    } else {
                        " Live Extraction Logs "
                    };

                    let items: Vec<ListItem> = if state.no_log {
                        vec![ListItem::new(
                            "  • Logging disabled (--no-log active for maximum extraction speed)",
                        )]
                    } else {
                        let recent: Vec<String> = state
                            .logs
                            .lock()
                            .map(|l| l.iter().rev().take(12).cloned().collect())
                            .unwrap_or_default();
                        recent
                            .into_iter()
                            .map(|l| ListItem::new(format!("  • {}", l)))
                            .collect()
                    };

                    let list = List::new(items)
                        .block(Block::default().borders(Borders::ALL).title(log_title));
                    f.render_widget(list, chunks[3]);

                    let footer = Paragraph::new(" [Ctrl+C / Q] Safe Stop & Save Journal")
                        .style(Style::default().fg(Color::DarkGray));
                    f.render_widget(footer, chunks[4]);
                }
            }
        })?;
        Ok(())
    }

    pub fn restore(&mut self) {
        crate::safety::TUI_ACTIVE.store(false, Ordering::SeqCst);
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
    }
}

impl Drop for AppUi {
    fn drop(&mut self) {
        self.restore();
    }
}
