pub mod guide;
pub mod motion;
pub mod smooth_scroll;
pub mod theme;
pub mod views;

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use iced::mouse::ScrollDelta;
use iced::widget::operation::{self, AbsoluteOffset, RelativeOffset};
use iced::widget::{text_editor, Id};
use iced::window;
use iced::{Element, Size, Subscription, Task, Theme};

use crate::config::{AppConfig, LaunchMode};
use crate::download;
use crate::pipeline::{self, ExecutionPlan, ExecutionSummary, PlanSource};
use crate::safety;
use crate::ui::{format_eta, AppPhase, ProgressState};

use self::motion::{ControlId, GuiMotion, GUIDE_SECTION_COUNT};

pub fn main_scroll_id() -> Id {
    Id::new("streamzip_main_scroll")
}

pub fn logs_scroll_id() -> Id {
    Id::new("streamzip_logs_scroll")
}

#[derive(Debug, Clone, Default)]
pub struct GuiBootOptions {
    pub initial_archive: Option<PathBuf>,
    pub initial_urls_file: Option<PathBuf>,
    pub initial_url_pattern: Option<String>,
    pub initial_clipboard: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPage {
    Unpacker,
    GuideFaq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputTab {
    DropArchive = 0,
    Clipboard = 1,
    UrlsOrPattern = 2,
}

impl InputTab {
    fn index(self) -> f32 {
        match self {
            Self::DropArchive => 0.0,
            Self::Clipboard => 1.0,
            Self::UrlsOrPattern => 2.0,
        }
    }
}

#[derive(Debug, Clone)]
pub enum JobStatusSnapshot {
    Idle,
    Running,
    Completed {
        #[allow(dead_code)]
        output_dir: PathBuf,
        files_count: u64,
        reclaimed_bytes: u64,
        kept_download_dir: Option<PathBuf>,
    },
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct LiveSnapshot {
    pub phase: AppPhase,
    pub archive_name: String,
    pub status_line: String,
    pub total_bytes: u64,
    pub extracted_bytes: u64,
    pub reclaimed_bytes: u64,
    pub file_count: u64,
    pub dl_total_bytes: u64,
    pub dl_bytes: u64,
    pub dl_session_bytes: u64,
    pub dl_total_parts: u64,
    pub dl_done_parts: u64,
    pub logs: Vec<String>,
    pub eta_label: String,
}

impl Default for LiveSnapshot {
    fn default() -> Self {
        Self {
            phase: AppPhase::Extracting,
            archive_name: String::new(),
            status_line: String::new(),
            total_bytes: 0,
            extracted_bytes: 0,
            reclaimed_bytes: 0,
            file_count: 0,
            dl_total_bytes: 0,
            dl_bytes: 0,
            dl_session_bytes: 0,
            dl_total_parts: 0,
            dl_done_parts: 0,
            logs: Vec::new(),
            eta_label: String::from("estimating..."),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick(Instant),
    WindowEvent(window::Id, window::Event),
    WindowMaximized(bool),
    DwmChromeStyled(bool),
    DragWindow,
    DragResizeWindow(window::Direction),
    MinimizeWindow,
    ToggleMaximize,
    RequestCloseWindow,
    WheelMain(ScrollDelta),
    WheelLogs(ScrollDelta),
    SelectTab(InputTab),
    HoverControl(ControlId, bool),
    ToggleGuide,
    ToggleFullGuideView(bool),
    ToggleFaqSection(usize),
    SetAllFaqSections(bool),
    CopyTextSnippet(usize, String),
    TogglePreferences,
    SetDefaultLaunchMode(LaunchMode),
    SwitchToTerminalMode,
    PickArchiveFile,
    ArchiveFilePicked(Option<PathBuf>),
    ClearArchive,
    PickUrlsFile,
    UrlsFilePicked(Option<PathBuf>),
    ClearUrlsFile,
    RefreshClipboard,
    UsePatternExample,
    EditUrlsContent(text_editor::Action),
    OutputDirChanged(String),
    BrowseOutputDir,
    OutputDirPicked(Option<PathBuf>),
    PasswordChanged(String),
    ToggleVerifyFirst(bool),
    ToggleKeepSource(bool),
    ToggleKeepJournal(bool),
    ToggleNoLog(bool),
    ConcurrencyChanged(String),
    SaveConfigDefaultDir,
    ClearDefaultDir,
    StartPipeline,
    CancelPipeline,
    PipelineFinished(Result<ExecutionSummary, String>),
    OpenOutputFolder,
    ConfirmCancelAndQuit,
    DismissClosePrompt,
}

pub struct StreamZipGui {
    pub config: AppConfig,
    pub window_id: Option<window::Id>,
    pub window_maximized: bool,
    pub dwm_border_applied: bool,
    pub active_page: AppPage,
    pub active_tab: InputTab,
    pub guide_open: bool,
    pub prefs_open: bool,
    pub file_drag_over: bool,
    pub logs_hovered: bool,
    pub editor_hovered: bool,
    pub selected_archive: Option<PathBuf>,
    pub selected_urls_file: Option<PathBuf>,
    pub urls_editor: text_editor::Content,
    pub clipboard_urls: Vec<String>,
    pub clipboard_error: Option<String>,
    pub output_dir_text: String,
    pub password_text: String,
    pub verify_first: bool,
    pub keep_source: bool,
    pub keep_journal: bool,
    pub no_log: bool,
    pub concurrency_input: String,
    pub status_notice: Option<String>,
    pub copy_notice: Option<String>,
    pub copied_cmd_idx: Option<usize>,
    pub last_output_dir: Option<PathBuf>,

    pub progress_state: Arc<ProgressState>,
    pub snapshot: LiveSnapshot,
    pub job_active: bool,
    pub job_status: JobStatusSnapshot,

    speed_phase: Option<AppPhase>,
    speed_last_bytes: u64,
    speed_last_at: Option<Instant>,
    speed_instant_mbps: f32,

    pub motion: GuiMotion,
    last_frame_at: Option<Instant>,
    pub close_confirm: bool,
    pending_close: bool,
}

#[cfg(windows)]
fn spawn_fresh_tui_console(exe: &std::path::Path) -> anyhow::Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, CREATE_NEW_CONSOLE, PROCESS_INFORMATION, STARTUPINFOW,
    };

    let cmdline = format!("\"{}\" --tui", exe.display());
    let mut cmd_w: Vec<u16> = OsStr::new(&cmdline).encode_wide().chain(Some(0)).collect();
    let app_w: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();

    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

    let ok = unsafe {
        CreateProcessW(
            app_w.as_ptr(),
            cmd_w.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NEW_CONSOLE,
            std::ptr::null(),
            std::ptr::null(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    unsafe {
        if pi.hProcess != 0 {
            let _ = CloseHandle(pi.hProcess);
        }
        if pi.hThread != 0 {
            let _ = CloseHandle(pi.hThread);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn spawn_fresh_tui_console(exe: &std::path::Path) -> anyhow::Result<()> {
    Command::new(exe).arg("--tui").spawn()?;
    Ok(())
}

#[cfg(windows)]
fn apply_windows_chrome_style(win: &dyn window::Window) -> bool {
    use window::raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWCP_ROUND, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE,
    };

    if let Ok(handle) = win.window_handle() {
        if let RawWindowHandle::Win32(h) = handle.as_raw() {
            let hwnd = h.hwnd.get();
            let corner_pref: i32 = DWMWCP_ROUND;
            let border_color: u32 = theme::DWM_BORDER_COLORREF;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                    &corner_pref as *const _ as *const _,
                    std::mem::size_of::<i32>() as u32,
                );
                let hr = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_BORDER_COLOR as u32,
                    &border_color as *const _ as *const _,
                    std::mem::size_of::<u32>() as u32,
                );
                return hr == 0;
            }
        }
    }
    false
}

#[cfg(not(windows))]
fn apply_windows_chrome_style(_win: &dyn window::Window) -> bool {
    false
}

fn scroll_delta_to_px(delta: ScrollDelta) -> f32 {
    match delta {
        ScrollDelta::Lines { y, .. } => -y * 44.0,
        ScrollDelta::Pixels { y, .. } => -y,
    }
}

impl StreamZipGui {
    fn boot(opts: GuiBootOptions, cfg: AppConfig) -> (Self, Task<Message>) {
        let mut active_tab = InputTab::DropArchive;
        let mut selected_archive = None;
        let mut selected_urls_file = opts.initial_urls_file.clone();
        let mut initial_text = String::new();

        if let Some(pat) = opts.initial_url_pattern {
            active_tab = InputTab::UrlsOrPattern;
            initial_text = pat;
        } else if selected_urls_file.is_some() {
            active_tab = InputTab::UrlsOrPattern;
        } else if opts.initial_clipboard {
            active_tab = InputTab::Clipboard;
        } else if let Some(path) = opts.initial_archive {
            if download::looks_like_url_list_file(&path) {
                active_tab = InputTab::UrlsOrPattern;
                selected_urls_file = Some(path);
            } else {
                active_tab = InputTab::DropArchive;
                selected_archive = Some(path);
            }
        }

        let guide_open = selected_archive.is_none()
            && selected_urls_file.is_none()
            && initial_text.is_empty()
            && !opts.initial_clipboard;

        let clipboard_urls = download::peek_clipboard_urls();
        let output_dir_text = cfg
            .default_output_dir
            .as_ref()
            .map(|p| pipeline::clean_path_display(p))
            .unwrap_or_default();
        let concurrency_input = cfg.default_concurrency.unwrap_or(4).to_string();
        let verify_first = cfg.default_verify_first;
        let keep_source = cfg.default_keep;
        let no_log = cfg.default_no_log;

        let mut motion = GuiMotion::new();
        motion.tab_slider.snap(active_tab.index());
        motion.guide_open.snap(if guide_open { 1.0 } else { 0.0 });
        motion.toggle_verify.snap(if verify_first { 1.0 } else { 0.0 });
        motion.toggle_keep.snap(if keep_source { 1.0 } else { 0.0 });
        motion.toggle_no_log.snap(if no_log { 1.0 } else { 0.0 });
        motion.toggle_journal.snap(0.0);

        let gui = Self {
            config: cfg,
            window_id: None,
            window_maximized: false,
            dwm_border_applied: false,
            active_page: AppPage::Unpacker,
            active_tab,
            guide_open,
            prefs_open: false,
            file_drag_over: false,
            logs_hovered: false,
            editor_hovered: false,
            selected_archive,
            selected_urls_file,
            urls_editor: text_editor::Content::with_text(&initial_text),
            clipboard_urls,
            clipboard_error: None,
            output_dir_text,
            password_text: String::new(),
            verify_first,
            keep_source,
            keep_journal: false,
            no_log,
            concurrency_input,
            status_notice: None,
            copy_notice: None,
            copied_cmd_idx: None,
            last_output_dir: None,
            progress_state: Arc::new(ProgressState::new(
                String::new(),
                String::new(),
                0,
                no_log,
            )),
            snapshot: LiveSnapshot::default(),
            job_active: false,
            job_status: JobStatusSnapshot::Idle,
            speed_phase: None,
            speed_last_bytes: 0,
            speed_last_at: None,
            speed_instant_mbps: 0.0,
            motion,
            last_frame_at: None,
            close_confirm: false,
            pending_close: false,
        };

        (gui, Task::none())
    }

    pub fn is_ready_to_start(&self) -> bool {
        if self.job_active {
            return false;
        }
        match self.active_tab {
            InputTab::DropArchive => self.selected_archive.is_some(),
            InputTab::Clipboard => !self.clipboard_urls.is_empty(),
            InputTab::UrlsOrPattern => {
                self.selected_urls_file.is_some() || !self.urls_editor.text().trim().is_empty()
            }
        }
    }

    fn reset_frame_clock(&mut self) {
        self.last_frame_at = None;
    }

    fn build_plan(&self) -> Result<ExecutionPlan, String> {
        let source = match self.active_tab {
            InputTab::DropArchive => {
                let path = self.selected_archive.clone().ok_or_else(|| {
                    "Choose or drop an archive (.rar, .zip, .7z, .tar.gz) or link list first."
                        .to_string()
                })?;
                if download::looks_like_url_list_file(&path) {
                    PlanSource::Download {
                        urls_file: Some(path),
                        url_pattern: None,
                        inline_urls: Vec::new(),
                        read_clipboard: false,
                    }
                } else {
                    PlanSource::LocalArchive(path)
                }
            }
            InputTab::Clipboard => {
                if self.clipboard_urls.is_empty() {
                    return Err(
                        "No links found on clipboard. Copy download links in your browser and click Check Clipboard Again."
                            .to_string(),
                    );
                }
                PlanSource::Download {
                    urls_file: None,
                    url_pattern: None,
                    inline_urls: self.clipboard_urls.clone(),
                    read_clipboard: false,
                }
            }
            InputTab::UrlsOrPattern => {
                let raw = self.urls_editor.text();
                let mut inline_urls = Vec::new();
                let mut url_pattern = None;

                let lines: Vec<&str> = raw
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && !l.starts_with('#'))
                    .collect();

                if lines.len() == 1
                    && self.selected_urls_file.is_none()
                    && lines[0].contains('{')
                    && lines[0].contains("..")
                    && lines[0].contains('}')
                {
                    url_pattern = Some(lines[0].to_string());
                } else {
                    for line in &lines {
                        if line.contains('{') && line.contains("..") && line.contains('}') {
                            let expanded = download::expand_url_pattern(line)
                                .map_err(|e| format!("Invalid URL pattern '{line}': {e}"))?;
                            inline_urls.extend(expanded);
                        } else {
                            let found = download::extract_urls_from_text(line);
                            if !found.is_empty() {
                                inline_urls.extend(found);
                            } else if line.starts_with("http://") || line.starts_with("https://") {
                                inline_urls.push((*line).to_string());
                            }
                        }
                    }
                }

                if self.selected_urls_file.is_none()
                    && url_pattern.is_none()
                    && inline_urls.is_empty()
                {
                    return Err(
                        "Paste one or more download links, enter a {01..N} pattern, or attach a .txt file."
                            .to_string(),
                    );
                }

                PlanSource::Download {
                    urls_file: self.selected_urls_file.clone(),
                    url_pattern,
                    inline_urls,
                    read_clipboard: false,
                }
            }
        };

        let out_trim = self.output_dir_text.trim();
        let output = if out_trim.is_empty() {
            None
        } else {
            Some(PathBuf::from(out_trim))
        };

        let concurrency = self
            .concurrency_input
            .trim()
            .parse::<usize>()
            .unwrap_or_else(|_| self.config.default_concurrency.unwrap_or(4))
            .clamp(1, 16);

        let password = if self.password_text.is_empty() {
            None
        } else {
            Some(self.password_text.clone())
        };

        Ok(ExecutionPlan {
            source,
            output,
            download_dir: None,
            concurrency,
            chunk_size: 512,
            password,
            verify_first: self.verify_first,
            keep: self.keep_source,
            clean: !self.keep_source,
            keep_journal: self.keep_journal,
            no_log: self.no_log,
            no_tui: false,
        })
    }

    fn sync_live_snapshot(&mut self, now: Instant) {
        let state = &self.progress_state;
        let phase = state
            .phase
            .try_lock()
            .map(|p| *p)
            .unwrap_or(self.snapshot.phase);

        if let Ok(name) = state.archive_name.try_lock() {
            self.snapshot.archive_name = name.clone();
        }
        if let Ok(st) = state.status.try_lock() {
            self.snapshot.status_line = st.clone();
        }
        if let Ok(logs) = state.logs.try_lock() {
            self.snapshot.logs = logs.iter().cloned().collect();
        }

        self.snapshot.phase = phase;
        self.snapshot.total_bytes = state.total_bytes.load(Ordering::Relaxed);
        self.snapshot.extracted_bytes = state.extracted_bytes.load(Ordering::Relaxed);
        self.snapshot.reclaimed_bytes = state.reclaimed_bytes.load(Ordering::Relaxed);
        self.snapshot.file_count = state.file_count.load(Ordering::Relaxed);
        self.snapshot.dl_total_bytes = state.dl_total_bytes.load(Ordering::Relaxed);
        self.snapshot.dl_bytes = state.dl_bytes.load(Ordering::Relaxed);
        self.snapshot.dl_session_bytes = state.dl_session_bytes.load(Ordering::Relaxed);
        self.snapshot.dl_total_parts = state.dl_total_parts.load(Ordering::Relaxed);
        self.snapshot.dl_done_parts = state.dl_done_parts.load(Ordering::Relaxed);

        let elapsed = state
            .start_time
            .try_lock()
            .map(|s| s.elapsed().as_secs_f64())
            .unwrap_or(0.0);

        let (done_bytes, total_bytes, avg_bytes_per_sec, tracked_bytes) = match phase {
            AppPhase::Downloading => {
                let dl = self.snapshot.dl_bytes;
                let tot = self.snapshot.dl_total_bytes;
                let sess = self.snapshot.dl_session_bytes;
                let rate = if elapsed > 0.1 {
                    sess as f64 / elapsed
                } else {
                    0.0
                };
                (dl, tot, rate, sess)
            }
            AppPhase::Extracting => {
                let ext = self.snapshot.extracted_bytes;
                let tot = self.snapshot.total_bytes;
                let rate = if elapsed > 0.1 {
                    ext as f64 / elapsed
                } else {
                    0.0
                };
                (ext, tot, rate, ext)
            }
        };

        let fraction = if total_bytes > 0 {
            (done_bytes as f64 / total_bytes as f64).clamp(0.0, 1.0) as f32
        } else if phase == AppPhase::Downloading && self.snapshot.dl_total_parts > 0 {
            (self.snapshot.dl_done_parts as f64 / self.snapshot.dl_total_parts as f64)
                .clamp(0.0, 1.0) as f32
        } else {
            0.0
        };

        if self.speed_phase != Some(phase) {
            self.speed_phase = Some(phase);
            self.speed_last_bytes = tracked_bytes;
            self.speed_last_at = Some(now);
            self.speed_instant_mbps = (avg_bytes_per_sec / 1_048_576.0) as f32;
        } else if let Some(prev_at) = self.speed_last_at {
            let dt = now.duration_since(prev_at).as_secs_f64();
            if dt >= 0.25 {
                let delta = tracked_bytes.saturating_sub(self.speed_last_bytes);
                let win_mbps = (delta as f64 / dt / 1_048_576.0) as f32;
                let avg_mbps = (avg_bytes_per_sec / 1_048_576.0) as f32;
                self.speed_instant_mbps = (win_mbps * 0.72 + avg_mbps * 0.28).max(0.0);
                self.speed_last_bytes = tracked_bytes;
                self.speed_last_at = Some(now);
            }
        }

        let remaining = total_bytes.saturating_sub(done_bytes);
        self.snapshot.eta_label = if avg_bytes_per_sec > 1024.0 && total_bytes > 0 {
            format_eta(avg_bytes_per_sec, remaining)
        } else {
            "estimating...".to_string()
        };

        self.motion.progress_fill.set_target(fraction);
        self.motion.count_pct.set_target(fraction * 100.0);
        self.motion
            .count_reclaimed_mb
            .set_target(self.snapshot.reclaimed_bytes as f32 / 1_048_576.0);
        self.motion
            .count_processed_mb
            .set_target(done_bytes as f32 / 1_048_576.0);
        self.motion
            .count_files
            .set_target(self.snapshot.file_count as f32);

        let reclaim_ratio = if total_bytes > 0 {
            (self.snapshot.reclaimed_bytes as f64 / total_bytes as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        self.motion.reclaim_fill.set_target(reclaim_ratio);
        self.motion
            .throughput_mbps
            .set_target(self.speed_instant_mbps);
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick(now) => {
                let dt = self
                    .last_frame_at
                    .map(|prev| now.duration_since(prev).as_secs_f32())
                    .unwrap_or(1.0 / 60.0);
                self.last_frame_at = Some(now);

                if self.job_active {
                    self.sync_live_snapshot(now);
                }

                let (main_dy, logs_dy) = self.motion.consume_scroll_step(dt);
                self.motion.step(dt, self.job_active);

                let mut scroll_tasks = Vec::new();
                if main_dy.abs() > 0.001 {
                    scroll_tasks.push(operation::scroll_by(
                        main_scroll_id(),
                        AbsoluteOffset { x: 0.0, y: main_dy },
                    ));
                }
                if logs_dy.abs() > 0.001 {
                    scroll_tasks.push(operation::scroll_by(
                        logs_scroll_id(),
                        AbsoluteOffset { x: 0.0, y: logs_dy },
                    ));
                }

                if scroll_tasks.is_empty() {
                    Task::none()
                } else {
                    Task::batch(scroll_tasks)
                }
            }

            Message::WheelMain(delta) => {
                let px = scroll_delta_to_px(delta);
                if px.abs() > 0.01 {
                    self.motion.push_scroll_impulse(false, px);
                    self.reset_frame_clock();
                }
                Task::none()
            }

            Message::WheelLogs(delta) => {
                let px = scroll_delta_to_px(delta);
                if px.abs() > 0.01 {
                    self.motion.push_scroll_impulse(true, px);
                    self.reset_frame_clock();
                }
                Task::none()
            }

            Message::WindowEvent(id, event) => {
                self.window_id = Some(id);
                match event {
                    window::Event::Opened { .. } => {
                        window::run(id, apply_windows_chrome_style).map(Message::DwmChromeStyled)
                    }
                    window::Event::Resized(_) => {
                        window::is_maximized(id).map(Message::WindowMaximized)
                    }
                    window::Event::FileHovered(_) => {
                        self.file_drag_over = true;
                        self.motion.dropzone_hover.set_target(1.0);
                        self.reset_frame_clock();
                        Task::none()
                    }
                    window::Event::FilesHoveredLeft => {
                        self.file_drag_over = false;
                        self.motion.dropzone_hover.set_target(0.0);
                        self.reset_frame_clock();
                        Task::none()
                    }
                    window::Event::FileDropped(path) => {
                        self.file_drag_over = false;
                        self.motion.dropzone_hover.set_target(0.0);
                        self.reset_frame_clock();
                        if !self.job_active {
                            self.selected_archive = Some(path);
                            self.active_page = AppPage::Unpacker;
                            self.active_tab = InputTab::DropArchive;
                            self.motion.tab_slider.set_target(InputTab::DropArchive.index());
                            if matches!(self.job_status, JobStatusSnapshot::Failed(_)) {
                                self.job_status = JobStatusSnapshot::Idle;
                            }
                        }
                        Task::none()
                    }
                    window::Event::CloseRequested => Task::done(Message::RequestCloseWindow),
                    _ => Task::none(),
                }
            }

            Message::WindowMaximized(is_max) => {
                self.window_maximized = is_max;
                Task::none()
            }

            Message::DwmChromeStyled(applied) => {
                self.dwm_border_applied = applied;
                Task::none()
            }

            Message::DragWindow => {
                if let Some(id) = self.window_id {
                    window::drag(id)
                } else {
                    window::oldest().and_then(window::drag)
                }
            }

            Message::DragResizeWindow(dir) => {
                if let Some(id) = self.window_id {
                    window::drag_resize(id, dir)
                } else {
                    Task::none()
                }
            }

            Message::MinimizeWindow => {
                if let Some(id) = self.window_id {
                    window::minimize(id, true)
                } else {
                    window::oldest().and_then(|id| window::minimize(id, true))
                }
            }

            Message::ToggleMaximize => {
                if let Some(id) = self.window_id {
                    window::toggle_maximize(id)
                        .chain(window::is_maximized(id).map(Message::WindowMaximized))
                } else {
                    window::oldest().and_then(window::toggle_maximize)
                }
            }

            Message::RequestCloseWindow => {
                if self.job_active {
                    self.close_confirm = true;
                    Task::none()
                } else {
                    iced::exit()
                }
            }

            Message::SelectTab(tab) => {
                if !self.job_active {
                    self.active_tab = tab;
                    self.motion.tab_slider.set_target(tab.index());
                    self.reset_frame_clock();
                    if tab == InputTab::Clipboard {
                        return Task::done(Message::RefreshClipboard);
                    }
                }
                Task::none()
            }

            Message::HoverControl(id, hovered) => {
                if id == ControlId::LogsBox {
                    self.logs_hovered = hovered;
                } else if id == ControlId::UrlsEditor {
                    self.editor_hovered = hovered;
                }
                self.motion.set_hover(id, hovered);
                self.reset_frame_clock();
                Task::none()
            }

            Message::ToggleGuide => {
                if self.active_page == AppPage::GuideFaq {
                    self.active_page = AppPage::Unpacker;
                    self.copy_notice = None;
                    self.guide_open = true;
                    self.motion.guide_open.set_target(1.0);
                    self.motion.scroll_main_remaining = 0.0;
                    self.motion.trigger_page_transition();
                    self.reset_frame_clock();
                    return operation::snap_to(main_scroll_id(), RelativeOffset::START);
                }
                self.guide_open = !self.guide_open;
                self.motion
                    .guide_open
                    .set_target(if self.guide_open { 1.0 } else { 0.0 });
                self.reset_frame_clock();
                Task::none()
            }

            Message::ToggleFullGuideView(open) => {
                let next_page = if open {
                    AppPage::GuideFaq
                } else {
                    AppPage::Unpacker
                };
                if self.active_page != next_page {
                    self.active_page = next_page;
                    if !open {
                        self.copy_notice = None;
                        self.copied_cmd_idx = None;
                    }
                    self.motion.scroll_main_remaining = 0.0;
                    self.motion.trigger_page_transition();
                    self.reset_frame_clock();
                    return operation::snap_to(main_scroll_id(), RelativeOffset::START);
                }
                Task::none()
            }

            Message::ToggleFaqSection(idx) => {
                if idx < GUIDE_SECTION_COUNT {
                    let is_open = self.motion.guide_sections[idx].target > 0.5;
                    self.motion.guide_sections[idx]
                        .set_target(if is_open { 0.0 } else { 1.0 });
                    self.reset_frame_clock();
                }
                Task::none()
            }

            Message::SetAllFaqSections(open) => {
                let target = if open { 1.0 } else { 0.0 };
                for sec in &mut self.motion.guide_sections {
                    sec.set_target(target);
                }
                self.reset_frame_clock();
                Task::none()
            }

            Message::CopyTextSnippet(idx, snippet) => {
                self.copied_cmd_idx = Some(idx);
                self.copy_notice = Some(format!("Copied command to clipboard: {snippet}"));
                self.motion.trigger_copy_feedback();
                self.reset_frame_clock();
                iced::clipboard::write(snippet)
            }

            Message::TogglePreferences => {
                if self.active_page == AppPage::GuideFaq {
                    self.active_page = AppPage::Unpacker;
                    self.copy_notice = None;
                    self.prefs_open = true;
                    self.motion.prefs_open.set_target(1.0);
                    self.motion.scroll_main_remaining = 0.0;
                    self.motion.trigger_page_transition();
                    self.reset_frame_clock();
                    return operation::snap_to(main_scroll_id(), RelativeOffset::START);
                }
                self.prefs_open = !self.prefs_open;
                self.motion
                    .prefs_open
                    .set_target(if self.prefs_open { 1.0 } else { 0.0 });
                self.reset_frame_clock();
                Task::none()
            }

            Message::SetDefaultLaunchMode(mode) => {
                self.config.default_launch_mode = mode;
                if let Err(e) = self.config.save() {
                    self.status_notice = Some(format!("Failed to save preferences: {e}"));
                } else {
                    self.status_notice = Some(match mode {
                        LaunchMode::Gui => {
                            "Saved: opening StreamZip now launches the Desktop Window by default."
                                .to_string()
                        }
                        LaunchMode::Tui => {
                            "Saved: opening StreamZip now launches the Terminal UI by default."
                                .to_string()
                        }
                    });
                }
                Task::none()
            }

            Message::SwitchToTerminalMode => {
                if self.job_active {
                    self.close_confirm = true;
                    self.status_notice = Some(
                        "Stop or wait for the current unpack to finish before switching views."
                            .to_string(),
                    );
                    return Task::none();
                }

                let Ok(exe) = std::env::current_exe() else {
                    self.status_notice = Some("Could not locate strzip executable.".to_string());
                    return Task::none();
                };

                match spawn_fresh_tui_console(&exe) {
                    Ok(()) => iced::exit(),
                    Err(e) => {
                        self.status_notice = Some(format!("Could not open Terminal View: {e}"));
                        Task::none()
                    }
                }
            }

            Message::PickArchiveFile => {
                if self.job_active {
                    return Task::none();
                }
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(|| {
                            rfd::FileDialog::new()
                                .add_filter(
                                    "Supported Archives & Link Lists",
                                    &["rar", "zip", "7z", "gz", "tgz", "txt", "urls"],
                                )
                                .add_filter("All Files", &["*"])
                                .pick_file()
                        })
                        .await
                        .ok()
                        .flatten()
                    },
                    Message::ArchiveFilePicked,
                )
            }

            Message::ArchiveFilePicked(maybe_path) => {
                if let Some(p) = maybe_path {
                    self.selected_archive = Some(p);
                    if matches!(self.job_status, JobStatusSnapshot::Failed(_)) {
                        self.job_status = JobStatusSnapshot::Idle;
                    }
                }
                Task::none()
            }

            Message::ClearArchive => {
                self.selected_archive = None;
                Task::none()
            }

            Message::PickUrlsFile => {
                if self.job_active {
                    return Task::none();
                }
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(|| {
                            rfd::FileDialog::new()
                                .add_filter("Link List Files", &["txt", "urls", "lst"])
                                .add_filter("All Files", &["*"])
                                .pick_file()
                        })
                        .await
                        .ok()
                        .flatten()
                    },
                    Message::UrlsFilePicked,
                )
            }

            Message::UrlsFilePicked(maybe_path) => {
                if let Some(p) = maybe_path {
                    if self.active_tab == InputTab::DropArchive {
                        self.selected_archive = Some(p);
                    } else {
                        self.selected_urls_file = Some(p);
                    }
                }
                Task::none()
            }

            Message::ClearUrlsFile => {
                self.selected_urls_file = None;
                Task::none()
            }

            Message::RefreshClipboard => {
                match download::read_clipboard_urls() {
                    Ok(urls) => {
                        self.clipboard_urls = urls;
                        self.clipboard_error = None;
                    }
                    Err(e) => {
                        self.clipboard_urls.clear();
                        self.clipboard_error = Some(e.to_string());
                    }
                }
                Task::none()
            }

            Message::UsePatternExample => {
                if !self.job_active {
                    self.urls_editor = text_editor::Content::with_text(
                        "https://example.com/Archive.part{01..24}.rar",
                    );
                }
                Task::none()
            }

            Message::EditUrlsContent(action) => {
                if !self.job_active {
                    self.urls_editor.perform(action);
                }
                Task::none()
            }

            Message::OutputDirChanged(val) => {
                self.output_dir_text = val;
                Task::none()
            }

            Message::BrowseOutputDir => {
                if self.job_active {
                    return Task::none();
                }
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(|| rfd::FileDialog::new().pick_folder())
                            .await
                            .ok()
                            .flatten()
                    },
                    Message::OutputDirPicked,
                )
            }

            Message::OutputDirPicked(maybe_dir) => {
                if let Some(dir) = maybe_dir {
                    self.output_dir_text = pipeline::clean_path_display(&dir);
                }
                Task::none()
            }

            Message::PasswordChanged(p) => {
                self.password_text = p;
                Task::none()
            }

            Message::ToggleVerifyFirst(val) => {
                self.verify_first = val;
                self.motion
                    .toggle_verify
                    .set_target(if val { 1.0 } else { 0.0 });
                self.config.default_verify_first = val;
                let _ = self.config.save();
                self.reset_frame_clock();
                Task::none()
            }

            Message::ToggleKeepSource(val) => {
                self.keep_source = val;
                self.motion
                    .toggle_keep
                    .set_target(if val { 1.0 } else { 0.0 });
                self.config.default_keep = val;
                let _ = self.config.save();
                self.reset_frame_clock();
                Task::none()
            }

            Message::ToggleKeepJournal(val) => {
                self.keep_journal = val;
                self.motion
                    .toggle_journal
                    .set_target(if val { 1.0 } else { 0.0 });
                self.reset_frame_clock();
                Task::none()
            }

            Message::ToggleNoLog(val) => {
                self.no_log = val;
                self.motion
                    .toggle_no_log
                    .set_target(if val { 1.0 } else { 0.0 });
                self.config.default_no_log = val;
                let _ = self.config.save();
                self.status_notice = Some(if val {
                    "Saved: per-file logging disabled by default for maximum speed.".to_string()
                } else {
                    "Saved: recent extracted files will be shown in activity log.".to_string()
                });
                self.reset_frame_clock();
                Task::none()
            }

            Message::ConcurrencyChanged(val) => {
                self.concurrency_input = val.chars().filter(|c| c.is_ascii_digit()).collect();
                if let Ok(n) = self.concurrency_input.parse::<usize>() {
                    if (1..=16).contains(&n) {
                        self.config.default_concurrency = Some(n);
                        let _ = self.config.save();
                    }
                }
                Task::none()
            }

            Message::SaveConfigDefaultDir => {
                let trim = self.output_dir_text.trim();
                self.config.default_output_dir = if trim.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(trim))
                };
                match self.config.save() {
                    Ok(()) => {
                        self.status_notice = Some(if trim.is_empty() {
                            "Cleared default destination folder; StreamZip will unpack next to each archive."
                                .to_string()
                        } else {
                            format!("Default destination remembered: {trim}")
                        });
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("Failed to save config: {e}"));
                    }
                }
                Task::none()
            }

            Message::ClearDefaultDir => {
                self.config.default_output_dir = None;
                self.output_dir_text.clear();
                match self.config.save() {
                    Ok(()) => {
                        self.status_notice = Some(
                            "Default destination reset to Automatic (unpack next to each file)."
                                .to_string(),
                        );
                    }
                    Err(e) => {
                        self.status_notice = Some(format!("Failed to save config: {e}"));
                    }
                }
                Task::none()
            }

            Message::StartPipeline => {
                if self.job_active {
                    return Task::none();
                }

                let plan = match self.build_plan() {
                    Ok(p) => p,
                    Err(e) => {
                        self.job_status = JobStatusSnapshot::Failed(e);
                        return Task::none();
                    }
                };

                safety::CANCELLED.store(false, Ordering::SeqCst);
                let fresh_state = Arc::new(ProgressState::new(
                    String::from("Starting..."),
                    String::new(),
                    0,
                    self.no_log,
                ));
                fresh_state.set_status("Preparing files and checking available space...");

                self.progress_state = Arc::clone(&fresh_state);
                self.snapshot = LiveSnapshot::default();
                self.snapshot.status_line =
                    "Preparing files and checking available space...".to_string();
                self.job_active = true;
                self.job_status = JobStatusSnapshot::Running;
                self.speed_phase = None;
                self.speed_last_bytes = 0;
                self.speed_last_at = Some(Instant::now());
                self.speed_instant_mbps = 0.0;
                self.motion.reset_for_new_job();
                self.reset_frame_clock();

                let cfg = self.config.clone();
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            pipeline::run_with_shared_state(&plan, &cfg, fresh_state, false)
                                .map_err(|e| format!("{e:#}"))
                        })
                        .await
                        .map_err(|e| format!("Background task error: {e}"))?
                    },
                    Message::PipelineFinished,
                )
            }

            Message::CancelPipeline => {
                if self.job_active {
                    safety::CANCELLED.store(true, Ordering::SeqCst);
                    self.progress_state.set_status("Stopping safely...");
                    self.snapshot.status_line = "Stopping safely...".to_string();
                }
                Task::none()
            }

            Message::PipelineFinished(res) => {
                self.job_active = false;
                let cancelled = safety::CANCELLED.load(Ordering::SeqCst);
                self.sync_live_snapshot(Instant::now());

                if self.pending_close {
                    return iced::exit();
                }

                if cancelled {
                    self.motion.job_active_blend.set_target(0.0);
                    self.motion.throughput_mbps.set_target(0.0);
                    self.job_status = JobStatusSnapshot::Cancelled;
                } else {
                    match res {
                        Ok(summary) => {
                            self.last_output_dir = Some(summary.output_dir.clone());
                            self.snapshot.eta_label = "Finished".to_string();
                            let done_bytes = self
                                .snapshot
                                .total_bytes
                                .max(self.snapshot.extracted_bytes)
                                .max(self.snapshot.dl_bytes);
                            self.motion.trigger_completion(
                                summary.files_count,
                                summary.reclaimed_bytes,
                                done_bytes,
                            );
                            self.job_status = JobStatusSnapshot::Completed {
                                output_dir: summary.output_dir,
                                files_count: summary.files_count,
                                reclaimed_bytes: summary.reclaimed_bytes,
                                kept_download_dir: summary.kept_download_dir,
                            };
                        }
                        Err(e) => {
                            self.motion.job_active_blend.set_target(0.0);
                            self.motion.throughput_mbps.set_target(0.0);
                            self.job_status = JobStatusSnapshot::Failed(e);
                        }
                    }
                }
                self.reset_frame_clock();
                Task::none()
            }

            Message::OpenOutputFolder => {
                if let Some(dir) = &self.last_output_dir {
                    let clean = pipeline::clean_path_display(dir);
                    #[cfg(windows)]
                    {
                        let _ = Command::new("explorer.exe").arg(clean).spawn();
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let _ = Command::new("open").arg(clean).spawn();
                    }
                    #[cfg(all(unix, not(target_os = "macos")))]
                    {
                        let _ = Command::new("xdg-open").arg(clean).spawn();
                    }
                }
                Task::none()
            }

            Message::ConfirmCancelAndQuit => {
                self.close_confirm = false;
                if self.job_active {
                    safety::CANCELLED.store(true, Ordering::SeqCst);
                    self.pending_close = true;
                    self.progress_state
                        .set_status("Stopping cleanly before closing...");
                    Task::none()
                } else {
                    iced::exit()
                }
            }

            Message::DismissClosePrompt => {
                self.close_confirm = false;
                Task::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        views::render_app(self)
    }

    fn subscription(&self) -> Subscription<Message> {
        let win_events = window::events().map(|(id, ev)| Message::WindowEvent(id, ev));
        if self.motion.is_animating(self.job_active) {
            Subscription::batch([win_events, window::frames().map(Message::Tick)])
        } else {
            win_events
        }
    }

    fn theme(&self) -> Theme {
        theme::streamzip_theme()
    }
}

pub fn run_gui(opts: GuiBootOptions, cfg: AppConfig) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    let platform_specific = window::settings::PlatformSpecific {
        drag_and_drop: true,
        skip_taskbar: false,
        undecorated_shadow: true,
        corner_preference: window::settings::platform::CornerPreference::Round,
    };
    #[cfg(not(target_os = "windows"))]
    let platform_specific = window::settings::PlatformSpecific::default();

    let win_settings = window::Settings {
        size: Size::new(1120.0, 750.0),
        min_size: Some(Size::new(920.0, 620.0)),
        position: window::Position::Centered,
        decorations: false,
        exit_on_close_request: false,
        platform_specific,
        ..Default::default()
    };

    iced::application(
        move || StreamZipGui::boot(opts.clone(), cfg.clone()),
        StreamZipGui::update,
        StreamZipGui::view,
    )
    .window(win_settings)
    .antialiasing(true)
    .font(theme::FONT_REGULAR_BYTES)
    .font(theme::FONT_MEDIUM_BYTES)
    .font(theme::FONT_SEMIBOLD_BYTES)
    .font(theme::FONT_BOLD_BYTES)
    .default_font(theme::FONT_REGULAR)
    .title(|_state: &StreamZipGui| "StreamZip".to_string())
    .theme(StreamZipGui::theme)
    .style(|_state, _theme| iced::theme::Style {
        background_color: theme::BG,
        text_color: theme::INK,
    })
    .subscription(StreamZipGui::subscription)
    .run()
    .map_err(|e| anyhow::anyhow!("GUI runtime failed: {e}"))
}
