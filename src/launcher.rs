use crate::config::{AppConfig, LaunchMode};
use crate::download;
use crate::volume;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Terminal;
use std::io::{self, IsTerminal, Stdout};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum InteractiveOutcome {
    Run(LaunchRequest),
    OpenGui,
    Exit,
}

#[derive(Debug, Clone)]
pub enum LaunchSelection {
    Archive(PathBuf),
    Download {
        urls_file: Option<PathBuf>,
        url_pattern: Option<String>,
        inline_urls: Vec<String>,
    },
}

#[derive(Debug, Clone)]
pub struct LaunchRequest {
    pub selection: LaunchSelection,
    pub output: Option<PathBuf>,
    pub password: Option<String>,
    pub verify_first: bool,
    pub keep: bool,
    pub no_log: bool,
    pub concurrency: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    MainMenu,
    InputPath,
    InputUrls,
    ConfigureJob,
    Settings,
}

#[derive(Debug, Clone)]
enum Feedback {
    Info(String),
    Error(String),
}

struct TuiTerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TuiTerminalGuard {
    fn enter() -> anyhow::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(e) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(e.into());
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(terminal) => {
                crate::safety::TUI_ACTIVE.store(true, Ordering::SeqCst);
                Ok(Self { terminal })
            }
            Err(e) => {
                let _ = execute!(io::stdout(), LeaveAlternateScreen);
                let _ = disable_raw_mode();
                Err(e.into())
            }
        }
    }
}

impl Drop for TuiTerminalGuard {
    fn drop(&mut self) {
        crate::safety::TUI_ACTIVE.store(false, Ordering::SeqCst);
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
    }
}

fn strip_drag_quotes(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn compute_suggested_output(selection: &LaunchSelection, cfg: &AppConfig) -> Option<PathBuf> {
    let first_name = match selection {
        LaunchSelection::Archive(p) => p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("extracted")
            .to_string(),
        LaunchSelection::Download {
            urls_file,
            url_pattern,
            inline_urls,
        } => {
            let sample = if !inline_urls.is_empty() {
                Some(inline_urls[0].clone())
            } else if let Some(pat) = url_pattern {
                download::expand_url_pattern(pat)
                    .ok()
                    .and_then(|v| v.into_iter().next())
            } else if let Some(f) = urls_file {
                download::parse_url_file(f)
                    .ok()
                    .and_then(|v| v.into_iter().next())
            } else {
                None
            };
            sample
                .as_deref()
                .and_then(|u| download::derive_filename_from_url(u).ok())
                .unwrap_or_else(|| "extracted".to_string())
        }
    };

    let base = volume::robust_basename_split(&first_name);
    let base_folder = if base == first_name {
        format!("{}_extracted", base)
    } else {
        base
    };

    if let Some(ref def_dir) = cfg.default_output_dir {
        return Some(def_dir.join(&base_folder));
    }
    match selection {
        LaunchSelection::Archive(p) => {
            let parent = p
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            Some(parent.join(&base_folder))
        }
        LaunchSelection::Download { .. } => std::env::current_dir()
            .ok()
            .map(|cwd| cwd.join(&base_folder)),
    }
}

fn build_selection_from_path(raw: &str) -> anyhow::Result<LaunchSelection> {
    let cleaned = strip_drag_quotes(raw);
    if cleaned.is_empty() {
        anyhow::bail!("enter an archive path or .txt URL file");
    }
    let path = PathBuf::from(&cleaned);
    if !path.exists() {
        anyhow::bail!("file does not exist: {}", path.display());
    }
    if download::looks_like_url_list_file(&path) {
        Ok(LaunchSelection::Download {
            urls_file: Some(path),
            url_pattern: None,
            inline_urls: Vec::new(),
        })
    } else {
        Ok(LaunchSelection::Archive(path))
    }
}

fn parse_urls_or_pattern(raw: &str) -> anyhow::Result<LaunchSelection> {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();

    if lines.is_empty() {
        anyhow::bail!("paste one or more links or a numbered pattern");
    }
    if lines.len() == 1
        && lines[0].contains('{')
        && lines[0].contains("..")
        && lines[0].contains('}')
    {
        let pat = lines[0].to_string();
        let preview = download::expand_url_pattern(&pat)?;
        if preview.is_empty() {
            anyhow::bail!("URL pattern produced zero URLs");
        }
        return Ok(LaunchSelection::Download {
            urls_file: None,
            url_pattern: Some(pat),
            inline_urls: Vec::new(),
        });
    }

    let mut urls = Vec::new();
    for line in lines {
        if line.contains('{') && line.contains("..") && line.contains('}') {
            urls.extend(download::expand_url_pattern(line)?);
        } else {
            let found = download::extract_urls_from_text(line);
            if found.is_empty() {
                if line.starts_with("http://") || line.starts_with("https://") {
                    urls.push(line.to_string());
                }
            } else {
                urls.extend(found);
            }
        }
    }

    if urls.is_empty() {
        anyhow::bail!("no valid HTTP/HTTPS URLs were detected");
    }
    Ok(LaunchSelection::Download {
        urls_file: None,
        url_pattern: None,
        inline_urls: urls,
    })
}

struct TuiLauncherState {
    screen: Screen,
    menu_state: ListState,
    cb_urls: Vec<String>,
    feedback: Option<Feedback>,

    // Path / URL text input buffers
    input_buf: String,

    // Job options screen
    selection: Option<LaunchSelection>,
    job_focus: usize,
    output_buf: String,
    password_buf: String,
    verify_first: bool,
    keep_source: bool,

    // Settings screen
    settings_focus: usize,
    default_out_buf: String,
}

impl TuiLauncherState {
    fn new(cfg: &AppConfig) -> Self {
        let mut menu_state = ListState::default();
        menu_state.select(Some(0));
        Self {
            screen: Screen::MainMenu,
            menu_state,
            cb_urls: download::peek_clipboard_urls(),
            feedback: None,
            input_buf: String::new(),
            selection: None,
            job_focus: 4, // Default highlight on "Start StreamZip"
            output_buf: String::new(),
            password_buf: String::new(),
            verify_first: cfg.default_verify_first,
            keep_source: cfg.default_keep,
            settings_focus: 0,
            default_out_buf: cfg
                .default_output_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        }
    }

    fn enter_configure_job(&mut self, sel: LaunchSelection, cfg: &AppConfig) {
        self.output_buf = compute_suggested_output(&sel, cfg)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.password_buf.clear();
        self.verify_first = cfg.default_verify_first;
        self.keep_source = cfg.default_keep;
        self.selection = Some(sel);
        self.job_focus = 4;
        self.feedback = None;
        self.screen = Screen::ConfigureJob;
    }

    fn refresh_clipboard(&mut self) {
        self.cb_urls = download::peek_clipboard_urls();
        self.feedback = Some(if self.cb_urls.is_empty() {
            Feedback::Info("Clipboard checked: no HTTP/HTTPS links found yet.".to_string())
        } else {
            Feedback::Info(format!(
                "Clipboard refreshed: {} unique link(s) detected.",
                self.cb_urls.len()
            ))
        });
    }
}

pub fn run_interactive(cfg: &mut AppConfig) -> anyhow::Result<InteractiveOutcome> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        anyhow::bail!("interactive TUI requires an interactive terminal");
    }

    let mut guard = TuiTerminalGuard::enter()?;
    let mut state = TuiLauncherState::new(cfg);

    loop {
        guard.terminal.draw(|f| draw_launcher_ui(f, &mut state, cfg))?;

        if !event::poll(Duration::from_millis(80))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }

        // Global Ctrl+C / Q on non-typing menus
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Ok(InteractiveOutcome::Exit);
        }

        match state.screen {
            Screen::MainMenu => {
                if let Some(outcome) = handle_main_menu_key(key.code, &mut state, cfg) {
                    return Ok(outcome);
                }
            }
            Screen::InputPath => handle_input_path_key(key.code, &mut state, cfg),
            Screen::InputUrls => handle_input_urls_key(key.code, key.modifiers, &mut state, cfg),
            Screen::ConfigureJob => {
                if let Some(outcome) = handle_configure_job_key(key.code, &mut state, cfg) {
                    return Ok(outcome);
                }
            }
            Screen::Settings => handle_settings_key(key.code, &mut state, cfg),
        }
    }
}

fn handle_main_menu_key(
    code: KeyCode,
    state: &mut TuiLauncherState,
    cfg: &AppConfig,
) -> Option<InteractiveOutcome> {
    let idx = state.menu_state.selected().unwrap_or(0);
    match code {
        KeyCode::Up | KeyCode::Char('k') => {
            let next = if idx == 0 { 5 } else { idx - 1 };
            state.menu_state.select(Some(next));
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let next = (idx + 1) % 6;
            state.menu_state.select(Some(next));
        }
        KeyCode::Char('r') | KeyCode::Char('R') => {
            state.refresh_clipboard();
        }
        KeyCode::Char('1') => {
            state.input_buf.clear();
            state.feedback = None;
            state.screen = Screen::InputPath;
        }
        KeyCode::Char('2') => {
            activate_clipboard_selection(state, cfg);
        }
        KeyCode::Char('3') => {
            state.input_buf.clear();
            state.feedback = None;
            state.screen = Screen::InputUrls;
        }
        KeyCode::Char('4') => {
            state.default_out_buf = cfg
                .default_output_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            state.settings_focus = 0;
            state.feedback = None;
            state.screen = Screen::Settings;
        }
        KeyCode::Char('g') | KeyCode::Char('G') => {
            return Some(InteractiveOutcome::OpenGui);
        }
        KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => {
            return Some(InteractiveOutcome::Exit);
        }
        KeyCode::Enter => match idx {
            0 => {
                state.input_buf.clear();
                state.feedback = None;
                state.screen = Screen::InputPath;
            }
            1 => activate_clipboard_selection(state, cfg),
            2 => {
                state.input_buf.clear();
                state.feedback = None;
                state.screen = Screen::InputUrls;
            }
            3 => {
                state.default_out_buf = cfg
                    .default_output_dir
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                state.settings_focus = 0;
                state.feedback = None;
                state.screen = Screen::Settings;
            }
            4 => return Some(InteractiveOutcome::OpenGui),
            _ => return Some(InteractiveOutcome::Exit),
        },
        _ => {}
    }
    None
}

fn activate_clipboard_selection(state: &mut TuiLauncherState, cfg: &AppConfig) {
    match download::read_clipboard_urls() {
        Ok(urls) => {
            state.cb_urls = urls.clone();
            state.enter_configure_job(
                LaunchSelection::Download {
                    urls_file: None,
                    url_pattern: None,
                    inline_urls: urls,
                },
                cfg,
            );
        }
        Err(e) => {
            state.cb_urls.clear();
            state.feedback = Some(Feedback::Error(format!("Clipboard: {e}")));
        }
    }
}

fn handle_input_path_key(code: KeyCode, state: &mut TuiLauncherState, cfg: &AppConfig) {
    match code {
        KeyCode::Esc => {
            state.feedback = None;
            state.screen = Screen::MainMenu;
        }
        KeyCode::F(2) => {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter(
                    "Supported Archives & URL Lists",
                    &["rar", "zip", "7z", "gz", "tgz", "txt", "urls"],
                )
                .add_filter("All Files", &["*"])
                .pick_file()
            {
                state.input_buf = path.display().to_string();
                match build_selection_from_path(&state.input_buf) {
                    Ok(sel) => state.enter_configure_job(sel, cfg),
                    Err(e) => state.feedback = Some(Feedback::Error(e.to_string())),
                }
            }
        }
        KeyCode::Backspace => {
            state.input_buf.pop();
        }
        KeyCode::Enter => match build_selection_from_path(&state.input_buf) {
            Ok(sel) => state.enter_configure_job(sel, cfg),
            Err(e) => state.feedback = Some(Feedback::Error(e.to_string())),
        },
        KeyCode::Char(c) => {
            state.input_buf.push(c);
        }
        _ => {}
    }
}

fn handle_input_urls_key(
    code: KeyCode,
    mods: KeyModifiers,
    state: &mut TuiLauncherState,
    cfg: &AppConfig,
) {
    match code {
        KeyCode::Esc => {
            state.feedback = None;
            state.screen = Screen::MainMenu;
        }
        KeyCode::F(2) => {
            if let Ok(urls) = download::read_clipboard_urls() {
                state.input_buf = urls.join("\n");
                state.feedback = Some(Feedback::Info(format!(
                    "Inserted {} link(s) from clipboard.",
                    urls.len()
                )));
            } else {
                state.feedback = Some(Feedback::Error(
                    "No HTTP/HTTPS links found in clipboard.".to_string(),
                ));
            }
        }
        KeyCode::Char('s') if mods.contains(KeyModifiers::CONTROL) => {
            submit_urls_buf(state, cfg);
        }
        KeyCode::Enter => {
            let trimmed = state.input_buf.trim();
            let is_pattern = trimmed.contains('{')
                && trimmed.contains("..")
                && trimmed.contains('}')
                && !trimmed.contains('\n');
            if is_pattern || (state.input_buf.ends_with('\n') && !trimmed.is_empty()) {
                submit_urls_buf(state, cfg);
            } else {
                state.input_buf.push('\n');
            }
        }
        KeyCode::Tab => submit_urls_buf(state, cfg),
        KeyCode::Backspace => {
            state.input_buf.pop();
        }
        KeyCode::Char(c) => {
            state.input_buf.push(c);
        }
        _ => {}
    }
}

fn submit_urls_buf(state: &mut TuiLauncherState, cfg: &AppConfig) {
    match parse_urls_or_pattern(&state.input_buf) {
        Ok(sel) => state.enter_configure_job(sel, cfg),
        Err(e) => state.feedback = Some(Feedback::Error(e.to_string())),
    }
}

fn handle_configure_job_key(
    code: KeyCode,
    state: &mut TuiLauncherState,
    cfg: &mut AppConfig,
) -> Option<InteractiveOutcome> {
    match code {
        KeyCode::Esc => {
            state.feedback = None;
            state.screen = Screen::MainMenu;
        }
        KeyCode::Up => {
            state.job_focus = if state.job_focus == 0 { 4 } else { state.job_focus - 1 };
        }
        KeyCode::Down | KeyCode::Tab => {
            state.job_focus = (state.job_focus + 1) % 5;
        }
        KeyCode::F(2) if state.job_focus == 0 => {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                state.output_buf = dir.display().to_string();
            }
        }
        KeyCode::Enter => {
            if state.job_focus == 4 {
                let sel = state.selection.clone()?;
                let clean_out = strip_drag_quotes(&state.output_buf);
                let output = if clean_out.is_empty() {
                    compute_suggested_output(&sel, cfg)
                } else {
                    Some(PathBuf::from(clean_out))
                };
                let password = if state.password_buf.is_empty() {
                    None
                } else {
                    Some(state.password_buf.clone())
                };
                if let Some(ref out_p) = output {
                    cfg.last_output_dir = Some(out_p.clone());
                    let _ = cfg.save();
                }
                return Some(InteractiveOutcome::Run(LaunchRequest {
                    selection: sel,
                    output,
                    password,
                    verify_first: state.verify_first,
                    keep: state.keep_source,
                    no_log: cfg.default_no_log,
                    concurrency: cfg.default_concurrency.unwrap_or(4),
                }));
            } else {
                state.job_focus = (state.job_focus + 1) % 5;
            }
        }
        KeyCode::Char(' ') => match state.job_focus {
            0 => state.output_buf.push(' '),
            1 => state.password_buf.push(' '),
            2 => state.verify_first = !state.verify_first,
            3 => state.keep_source = !state.keep_source,
            _ => {}
        },
        KeyCode::Backspace => match state.job_focus {
            0 => {
                state.output_buf.pop();
            }
            1 => {
                state.password_buf.pop();
            }
            _ => {}
        },
        KeyCode::Char(c) => match state.job_focus {
            0 => state.output_buf.push(c),
            1 => state.password_buf.push(c),
            _ => {}
        },
        _ => {}
    }
    None
}

fn handle_settings_key(code: KeyCode, state: &mut TuiLauncherState, cfg: &mut AppConfig) {
    match code {
        KeyCode::Esc => {
            save_settings_now(state, cfg);
            state.screen = Screen::MainMenu;
        }
        KeyCode::Up => {
            state.settings_focus = if state.settings_focus == 0 {
                6
            } else {
                state.settings_focus - 1
            };
        }
        KeyCode::Down | KeyCode::Tab => {
            state.settings_focus = (state.settings_focus + 1) % 7;
        }
        KeyCode::F(2) if state.settings_focus == 1 => {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                state.default_out_buf = dir.display().to_string();
            }
        }
        KeyCode::Left => match state.settings_focus {
            0 => {
                cfg.default_launch_mode = match cfg.default_launch_mode {
                    LaunchMode::Gui => LaunchMode::Tui,
                    LaunchMode::Tui => LaunchMode::Gui,
                };
            }
            2 => {
                let c = cfg.default_concurrency.unwrap_or(4).saturating_sub(1).max(1);
                cfg.default_concurrency = Some(c);
            }
            _ => {}
        },
        KeyCode::Right => match state.settings_focus {
            0 => {
                cfg.default_launch_mode = match cfg.default_launch_mode {
                    LaunchMode::Gui => LaunchMode::Tui,
                    LaunchMode::Tui => LaunchMode::Gui,
                };
            }
            2 => {
                let c = (cfg.default_concurrency.unwrap_or(4) + 1).min(16);
                cfg.default_concurrency = Some(c);
            }
            _ => {}
        },
        KeyCode::Char(' ') => match state.settings_focus {
            0 => {
                cfg.default_launch_mode = match cfg.default_launch_mode {
                    LaunchMode::Gui => LaunchMode::Tui,
                    LaunchMode::Tui => LaunchMode::Gui,
                };
            }
            1 => state.default_out_buf.push(' '),
            3 => cfg.default_verify_first = !cfg.default_verify_first,
            4 => cfg.default_no_log = !cfg.default_no_log,
            5 => cfg.default_keep = !cfg.default_keep,
            _ => {}
        },
        KeyCode::Enter => {
            if state.settings_focus == 6 {
                save_settings_now(state, cfg);
                state.screen = Screen::MainMenu;
            } else if state.settings_focus == 0 {
                cfg.default_launch_mode = match cfg.default_launch_mode {
                    LaunchMode::Gui => LaunchMode::Tui,
                    LaunchMode::Tui => LaunchMode::Gui,
                };
            } else if matches!(state.settings_focus, 3..=5) {
                match state.settings_focus {
                    3 => cfg.default_verify_first = !cfg.default_verify_first,
                    4 => cfg.default_no_log = !cfg.default_no_log,
                    _ => cfg.default_keep = !cfg.default_keep,
                }
            } else {
                state.settings_focus = (state.settings_focus + 1) % 7;
            }
        }
        KeyCode::Backspace if state.settings_focus == 1 => {
            state.default_out_buf.pop();
        }
        KeyCode::Char(c) if state.settings_focus == 1 => {
            state.default_out_buf.push(c);
        }
        _ => {}
    }
}

fn save_settings_now(state: &mut TuiLauncherState, cfg: &mut AppConfig) {
    let clean = strip_drag_quotes(&state.default_out_buf);
    cfg.default_output_dir = if clean.is_empty() {
        None
    } else {
        Some(PathBuf::from(clean))
    };
    state.feedback = match cfg.save() {
        Ok(()) => Some(Feedback::Info("Preferences saved cleanly.".to_string())),
        Err(e) => Some(Feedback::Error(format!("Failed to save config: {e}"))),
    };
}

// --- Rendering (Matches AppUi ratatui style cleanly) ---

fn draw_launcher_ui(f: &mut ratatui::Frame<'_>, state: &mut TuiLauncherState, cfg: &AppConfig) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .split(f.size());

    let pkg_ver = env!("CARGO_PKG_VERSION");
    let def_mode = match cfg.default_launch_mode {
        LaunchMode::Gui => "Desktop GUI",
        LaunchMode::Tui => "Terminal TUI",
    };
    let conc = cfg.default_concurrency.unwrap_or(4);
    let header = Paragraph::new(format!(
        " ⚡ StreamZip v{}  │  Interactive Terminal UI  │  Default: {}  │  Concurrency: {}",
        pkg_ver, def_mode, conc
    ))
    .style(
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    )
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(" StreamZip Info "),
    );
    f.render_widget(header, chunks[0]);

    match state.screen {
        Screen::MainMenu => draw_main_menu(f, chunks[1], state, cfg),
        Screen::InputPath => draw_input_path(f, chunks[1], state),
        Screen::InputUrls => draw_input_urls(f, chunks[1], state),
        Screen::ConfigureJob => draw_configure_job(f, chunks[1], state),
        Screen::Settings => draw_settings(f, chunks[1], state, cfg),
    }

    let (status_txt, status_col) = match &state.feedback {
        Some(Feedback::Error(e)) => (format!(" Error: {}", e), Color::Red),
        Some(Feedback::Info(i)) => (format!(" {}", i), Color::Green),
        None => (
            " Ready — choose an action to launch the live StreamZip TUI dashboard.".to_string(),
            Color::Green,
        ),
    };
    let status_box = Paragraph::new(status_txt)
        .style(Style::default().fg(status_col))
        .block(Block::default().borders(Borders::ALL).title(" Status "));
    f.render_widget(status_box, chunks[2]);

    let footer_hint = match state.screen {
        Screen::MainMenu => {
            " [↑/↓] Navigate │ [Enter] Select │ [R] Refresh Clipboard │ [G] Desktop GUI │ [Q] Exit"
        }
        Screen::InputPath => {
            " Type/Drop Path │ [F2] Browse File │ [Enter] Continue │ [Esc] Back"
        }
        Screen::InputUrls => {
            " Paste URLs or {01..N} Pattern │ [F2] Insert Clipboard │ [Ctrl+S / Tab] Continue │ [Esc] Back"
        }
        Screen::ConfigureJob => {
            " [↑/↓/Tab] Field │ [Space] Toggle Option │ [F2] Browse Folder │ [Enter] Start TUI │ [Esc] Back"
        }
        Screen::Settings => {
            " [↑/↓] Field │ [←/→ / Space] Adjust │ [F2] Browse Folder │ [Esc] Save & Return"
        }
    };
    let footer = Paragraph::new(footer_hint).style(Style::default().fg(Color::DarkGray));
    f.render_widget(footer, chunks[3]);
}

fn draw_main_menu(
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    state: &mut TuiLauncherState,
    cfg: &AppConfig,
) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
        .split(area);

    let cb_label = if state.cb_urls.is_empty() {
        " [2] Download from Clipboard (no URLs)".to_string()
    } else {
        format!(" [2] Download from Clipboard ({} ready!)", state.cb_urls.len())
    };

    let items = vec![
        ListItem::new(" [1] Extract Archive or URL File (.rar/.zip/.7z/.txt)"),
        ListItem::new(cb_label),
        ListItem::new(" [3] Paste Links or URL Pattern (.part{01..N}.rar)"),
        ListItem::new(" [4] Settings & Defaults"),
        ListItem::new(" [G] Switch to Desktop GUI Window"),
        ListItem::new(" [Q] Exit"),
    ];

    let menu = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Actions "),
        )
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");
    f.render_stateful_widget(menu, cols[0], &mut state.menu_state);

    let sel = state.menu_state.selected().unwrap_or(0);
    let preview_txt = match sel {
        0 => "Supported formats:\n\n  • Multi-part & single RAR (.rar, .part01.rar, .r00)\n  • ZIP & split ZIP (.zip, .z01)\n  • 7-Zip & split 7z (.7z, .7z.001)\n  • Compressed tarballs (.tar.gz, .tgz)\n  • Text file lists of HTTP/HTTPS links (.txt)\n\nMulti-part archives delete completed volumes on the fly to save disk space.".to_string(),
        1 => {
            if state.cb_urls.is_empty() {
                "No HTTP/HTTPS download links are currently detected on the clipboard.\n\nCopy direct download links in your browser, then press [R] to refresh.".to_string()
            } else {
                let first = state.cb_urls.first().map(String::as_str).unwrap_or("");
                let last = state.cb_urls.last().map(String::as_str).unwrap_or("");
                format!(
                    "Detected {} unique download URL(s) on clipboard:\n\n  First: {}\n  Last : {}\n\nPress Enter to configure destination folder and launch live TUI dashboard.",
                    state.cb_urls.len(),
                    first,
                    last
                )
            }
        }
        2 => "Enter a numbered URL range or multiple links:\n\n  Pattern example:\n  https://example.com/Release.part{01..76}.rar\n\nAll matching files will stream cleanly into a staging folder, then unpack into one folder.".to_string(),
        3 => {
            let def_out = cfg
                .default_output_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Auto (next to archive / current dir)".to_string());
            format!(
                "Current Saved Preferences:\n\n  Default Launch : {:?}\n  Default Output : {}\n  Concurrency    : {} parallel downloads\n  Verify First   : {}\n  Keep Sources   : {}\n  No Per-File Log: {}",
                cfg.default_launch_mode,
                def_out,
                cfg.default_concurrency.unwrap_or(4),
                cfg.default_verify_first,
                cfg.default_keep,
                cfg.default_no_log
            )
        }
        4 => "Closes this terminal window and opens the StreamZip animated Desktop GUI.\n\nYou can switch back anytime from Settings or the top bar.".to_string(),
        _ => "Exit StreamZip Terminal UI cleanly.".to_string(),
    };

    let preview = Paragraph::new(preview_txt)
        .wrap(Wrap { trim: false })
        .style(Style::default().fg(Color::White))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Overview & Live Context "),
        );
    f.render_widget(preview, cols[1]);
}

fn draw_input_path(
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    state: &TuiLauncherState,
) {
    let text_body = format!(
        "Type or paste the file path below (or press F2 to browse with Explorer):\n\n  > {}_\n\nSupported: .rar, .zip, .7z, .tar.gz, or .txt link lists.",
        state.input_buf
    );
    let p = Paragraph::new(text_body)
        .wrap(Wrap { trim: false })
        .style(Style::default().fg(Color::Cyan))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Archive or Link File Path "),
        );
    f.render_widget(p, area);
}

fn draw_input_urls(
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    state: &TuiLauncherState,
) {
    let body = format!(
        "Paste direct HTTP/HTTPS URLs (one per line) or a numbered {{01..N}} pattern:\nPress F2 to paste clipboard links, Ctrl+S or Tab when done.\n\n{}_",
        state.input_buf
    );
    let p = Paragraph::new(body)
        .wrap(Wrap { trim: false })
        .style(Style::default().fg(Color::Cyan))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" Direct URLs or Pattern "),
        );
    f.render_widget(p, area);
}

fn draw_configure_job(
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    state: &TuiLauncherState,
) {
    let summary = match &state.selection {
        Some(LaunchSelection::Archive(p)) => format!("Archive: {}", p.display()),
        Some(LaunchSelection::Download {
            urls_file: Some(f), ..
        }) => format!("Link File: {}", f.display()),
        Some(LaunchSelection::Download {
            url_pattern: Some(p),
            ..
        }) => format!("URL Pattern: {}", p),
        Some(LaunchSelection::Download { inline_urls, .. }) => {
            format!("Queued {} URL(s) for streaming download", inline_urls.len())
        }
        None => String::new(),
    };

    let masked_pass = "*".repeat(state.password_buf.chars().count());
    let mark = |i: usize| if state.job_focus == i { "▶ " } else { "  " };

    let mut lines = vec![
        ListItem::new(format!("  Source         : {}", summary))
            .style(Style::default().fg(Color::Yellow)),
        ListItem::new(""),
        ListItem::new(format!(
            "{}Output Folder  : {}",
            mark(0),
            if state.output_buf.is_empty() {
                "(auto)"
            } else {
                &state.output_buf
            }
        ))
        .style(if state.job_focus == 0 {
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }),
        ListItem::new(format!(
            "{}Password       : {}",
            mark(1),
            if masked_pass.is_empty() {
                "(none)"
            } else {
                &masked_pass
            }
        ))
        .style(if state.job_focus == 1 {
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }),
        ListItem::new(format!(
            "{}Verify First   : [{}] Check files before deleting",
            mark(2),
            if state.verify_first { "X" } else { " " }
        ))
        .style(if state.job_focus == 2 {
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }),
        ListItem::new(format!(
            "{}Keep Archives  : [{}] Do not delete source parts",
            mark(3),
            if state.keep_source { "X" } else { " " }
        ))
        .style(if state.job_focus == 3 {
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }),
        ListItem::new(""),
    ];

    let start_style = if state.job_focus == 4 {
        Style::default()
            .fg(Color::Black)
            .bg(Color::Green)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Green)
    };
    lines.push(
        ListItem::new(format!("{}[ Start StreamZip TUI ]", mark(4))).style(start_style),
    );

    let list = List::new(lines).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" Configure Extraction / Download "),
    );
    f.render_widget(list, area);
}

fn draw_settings(
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    state: &TuiLauncherState,
    cfg: &AppConfig,
) {
    let mark = |i: usize| if state.settings_focus == i { "▶ " } else { "  " };
    let row_style = |i: usize| {
        if state.settings_focus == i {
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }
    };

    let mode_str = match cfg.default_launch_mode {
        LaunchMode::Gui => "< Desktop GUI Window >",
        LaunchMode::Tui => "< Terminal UI (TUI) >",
    };

    let rows = vec![
        ListItem::new(format!("{}Default Double-Click Mode : {}", mark(0), mode_str))
            .style(row_style(0)),
        ListItem::new(format!(
            "{}Default Output Folder     : {}",
            mark(1),
            if state.default_out_buf.is_empty() {
                "(auto next to archive)"
            } else {
                &state.default_out_buf
            }
        ))
        .style(row_style(1)),
        ListItem::new(format!(
            "{}Parallel Downloads (1-16) : < {} >",
            mark(2),
            cfg.default_concurrency.unwrap_or(4)
        ))
        .style(row_style(2)),
        ListItem::new(format!(
            "{}Verify Before Unpacking   : [{}]",
            mark(3),
            if cfg.default_verify_first { "X" } else { " " }
        ))
        .style(row_style(3)),
        ListItem::new(format!(
            "{}Disable Per-File Log      : [{}]",
            mark(4),
            if cfg.default_no_log { "X" } else { " " }
        ))
        .style(row_style(4)),
        ListItem::new(format!(
            "{}Keep Source Archives      : [{}]",
            mark(5),
            if cfg.default_keep { "X" } else { " " }
        ))
        .style(row_style(5)),
        ListItem::new(""),
        ListItem::new(format!("{}[ Save & Back to Main Menu ]", mark(6))).style(
            if state.settings_focus == 6 {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Green)
            },
        ),
    ];

    let list = List::new(rows).block(
        Block::default()
            .borders(Borders::ALL)
            .title(" StreamZip Preferences "),
    );
    f.render_widget(list, area);
}
