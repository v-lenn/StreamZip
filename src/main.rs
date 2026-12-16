mod archive;
mod config;
mod download;
mod gui;
mod journal;
mod launcher;
mod pipeline;
mod rar;
mod safety;
mod sevenz;
mod truncate;
mod ui;
mod volume;

use clap::{ArgGroup, Parser};
use config::LaunchMode;
use pipeline::{clean_path_display, ExecutionPlan, PlanSource};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use ui::{AppUi, ProgressState};

fn parse_concurrency(s: &str) -> Result<usize, String> {
    let n: usize = s
        .parse()
        .map_err(|_| format!("invalid concurrency '{}': expected positive integer", s))?;
    if n == 0 || n > 64 {
        return Err("concurrency must be between 1 and 64".to_string());
    }
    Ok(n)
}

#[derive(Parser, Debug)]
#[command(
    name = "strzip",
    author,
    version,
    about = "Streaming extractor with delete-as-you-go disk space optimization",
    group(
        ArgGroup::new("input")
            .required(true)
            .multiple(true)
            .args(["archive", "urls", "url_pattern", "clipboard", "config_path", "gui", "tui"])
    )
)]
struct Args {
    /// path to main archive, first volume, or dragged .txt URL list
    #[arg(conflicts_with_all = ["urls", "url_pattern", "clipboard", "config_path", "tui"])]
    archive: Option<PathBuf>,

    /// path to a text file containing download URLs (one per line, ignoring blank lines and # comments)
    #[arg(long, value_name = "FILE")]
    urls: Option<PathBuf>,

    /// numbered URL pattern to download (e.g. "https://example.com/File.part{01..76}.rar")
    #[arg(long, value_name = "PATTERN")]
    url_pattern: Option<String>,

    /// grab HTTP/HTTPS download links from the system clipboard
    #[arg(long)]
    clipboard: bool,

    /// print the user config file path (initializing defaults if absent) and exit
    #[arg(long)]
    config_path: bool,

    /// launch the StreamZip desktop GUI (optionally preloading an archive/URLs input)
    #[arg(long, conflicts_with = "tui")]
    gui: bool,

    /// force the interactive terminal launcher
    #[arg(long, conflicts_with_all = ["gui", "archive", "urls", "url_pattern", "clipboard", "config_path"])]
    tui: bool,

    /// directory for downloaded archive parts (defaults to <output>/.strzip_downloads)
    #[arg(long, value_name = "DIR")]
    download_dir: Option<PathBuf>,

    /// number of parallel downloads (defaults to config value or 4)
    #[arg(long, value_name = "N", value_parser = parse_concurrency)]
    concurrency: Option<usize>,

    /// chunk size in MB for truncation
    #[arg(short = 'c', long, default_value_t = 512)]
    chunk_size: u64,

    /// archive password
    #[arg(short = 'p', long)]
    password: Option<String>,

    /// output directory (defaults to configured default_output_dir or parent_dir/archive_basename)
    #[arg(short = 'o', long)]
    output: Option<PathBuf>,

    /// verify integrity before starting extraction
    #[arg(long)]
    verify_first: bool,

    /// keep archive files (do not delete while extracting)
    #[arg(short = 'k', long)]
    keep: bool,

    /// ignore previous session journal and force fresh start from scratch
    #[arg(long)]
    clean: bool,

    /// keep journal file after successful extraction
    #[arg(long)]
    keep_journal: bool,

    /// disable live per-file logging to maximize extraction speed on archives with thousands of small files
    #[arg(long)]
    no_log: bool,

    /// disable full TUI dashboard and use plain terminal text
    #[arg(long)]
    no_tui: bool,
}

fn spawn_ui_thread(state: &Arc<ProgressState>, no_tui: bool) -> Option<thread::JoinHandle<()>> {
    if no_tui {
        return None;
    }
    let state_clone = Arc::clone(state);
    Some(thread::spawn(move || {
        if let Ok(mut ui) = AppUi::new() {
            while !state_clone.is_finished.load(Ordering::Relaxed) && !safety::is_cancelled() {
                let _ = ui.render(&state_clone);
                if ui.handle_events() {
                    safety::CANCELLED.store(true, Ordering::SeqCst);
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            ui.restore();
        }
    }))
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if safety::TUI_ACTIVE.swap(false, Ordering::SeqCst) {
            let _ = crossterm::terminal::disable_raw_mode();
            let _ = crossterm::execute!(
                std::io::stdout(),
                crossterm::terminal::LeaveAlternateScreen
            );
        }
        default_hook(info);
    }));
}

fn build_plan_from_args(args: Args, cfg: &config::AppConfig) -> ExecutionPlan {
    let concurrency = args
        .concurrency
        .or(cfg.default_concurrency)
        .unwrap_or(4);
    let verify_first = args.verify_first || cfg.default_verify_first;
    let no_log = args.no_log || cfg.default_no_log;
    let keep = args.keep || cfg.default_keep;

    let source = if args.urls.is_some() || args.url_pattern.is_some() || args.clipboard {
        PlanSource::Download {
            urls_file: args.urls,
            url_pattern: args.url_pattern,
            inline_urls: Vec::new(),
            read_clipboard: args.clipboard,
        }
    } else if let Some(arch) = args.archive {
        if download::looks_like_url_list_file(&arch) {
            PlanSource::Download {
                urls_file: Some(arch),
                url_pattern: None,
                inline_urls: Vec::new(),
                read_clipboard: false,
            }
        } else {
            PlanSource::LocalArchive(arch)
        }
    } else {
        unreachable!("clap enforces at least one input source");
    };

    ExecutionPlan {
        source,
        output: args.output,
        download_dir: args.download_dir,
        concurrency,
        chunk_size: args.chunk_size,
        password: args.password,
        verify_first,
        keep,
        clean: args.clean,
        keep_journal: args.keep_journal,
        no_log,
        no_tui: args.no_tui,
    }
}

fn execute_plan(plan: ExecutionPlan, cfg: &config::AppConfig) -> anyhow::Result<bool> {
    let state = Arc::new(ProgressState::new(
        String::new(),
        String::from("STARTING"),
        0,
        plan.no_log,
    ));
    let ui_thread = spawn_ui_thread(&state, plan.no_tui);

    let res = pipeline::run_with_shared_state(&plan, cfg, Arc::clone(&state), plan.no_tui);

    state.is_finished.store(true, Ordering::Relaxed);
    if let Some(t) = ui_thread {
        let _ = t.join();
    }

    match res {
        Ok(summary) => {
            let display_out = clean_path_display(&summary.output_dir);
            let reclaimed = summary.reclaimed_bytes as f64 / 1_048_576.0;

            println!("\n=======================================================");
            println!(" 🎉 EXTRACTION COMPLETE");
            println!("=======================================================");
            println!(" 📁 Output Folder : {}", display_out);
            println!(" 📄 Files Count   : {}", summary.files_count);
            println!(" 🗑️ Disk Reclaimed: {:.2} MB", reclaimed);
            if let Some(kept) = summary.kept_download_dir {
                println!(" 📦 Downloaded    : {}", clean_path_display(&kept));
            }
            println!("=======================================================\n");
            Ok(true)
        }
        Err(e) => {
            eprintln!("❌ Operation stopped: {}", e);
            Ok(false)
        }
    }
}

fn run_interactive_terminal(cfg: &mut config::AppConfig) -> anyhow::Result<bool> {
    safety::ensure_interactive_console_attached("StreamZip — Interactive TUI");
    match launcher::run_interactive(cfg)? {
        launcher::InteractiveOutcome::Exit => {
            safety::suppress_exit_pause();
            Ok(true)
        }
        launcher::InteractiveOutcome::OpenGui => {
            safety::spawn_detached_gui_process()?;
            safety::suppress_exit_pause();
            Ok(true)
        }
        launcher::InteractiveOutcome::Run(req) => {
            let source = match req.selection {
                launcher::LaunchSelection::Archive(p) => PlanSource::LocalArchive(p),
                launcher::LaunchSelection::Download {
                    urls_file,
                    url_pattern,
                    inline_urls,
                } => PlanSource::Download {
                    urls_file,
                    url_pattern,
                    inline_urls,
                    read_clipboard: false,
                },
            };
            let plan = ExecutionPlan {
                source,
                output: req.output,
                download_dir: None,
                concurrency: req.concurrency,
                chunk_size: 512,
                password: req.password,
                verify_first: req.verify_first,
                keep: req.keep,
                clean: false,
                keep_journal: false,
                no_log: req.no_log,
                no_tui: false,
            };
            execute_plan(plan, cfg)
        }
    }
}

fn run_main() -> anyhow::Result<bool> {
    let mut cfg = config::AppConfig::load();

    // Launch configured default experience when invoked with no arguments (e.g. double-clicking strzip.exe)
    if std::env::args_os().len() <= 1 {
        return match cfg.default_launch_mode {
            LaunchMode::Gui => {
                if safety::is_standalone_console() && safety::spawn_detached_gui_process().is_ok() {
                    safety::suppress_exit_pause();
                    return Ok(true);
                }
                safety::detach_standalone_console_for_gui();
                gui::run_gui(gui::GuiBootOptions::default(), cfg)?;
                Ok(true)
            }
            LaunchMode::Tui => run_interactive_terminal(&mut cfg),
        };
    }

    let args = Args::parse();
    if args.config_path {
        let path = config::AppConfig::config_path()
            .ok_or_else(|| anyhow::anyhow!("could not determine user config path"))?;
        if !path.exists() {
            cfg.save_to(&path)?;
        }
        println!("{}", clean_path_display(&path));
        return Ok(true);
    }

    if args.tui {
        return run_interactive_terminal(&mut cfg);
    }

    if args.gui {
        let opts = gui::GuiBootOptions {
            initial_archive: args.archive,
            initial_urls_file: args.urls,
            initial_url_pattern: args.url_pattern,
            initial_clipboard: args.clipboard,
        };
        safety::detach_standalone_console_for_gui();
        gui::run_gui(opts, cfg)?;
        return Ok(true);
    }

    let plan = build_plan_from_args(args, &cfg);
    execute_plan(plan, &cfg)
}

fn main() {
    safety::install_signal_handler();
    install_panic_hook();
    let _keep_awake = safety::KeepAwakeGuard::acquire();

    let ok = match run_main() {
        Ok(success) => success,
        Err(e) => {
            eprintln!("❌ Error: {}", e);
            false
        }
    };

    safety::pause_if_standalone_console();
    if !ok {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline::{detect_archive_kind, resolve_output_dir, ArchiveKind};
    use std::path::Path;

    #[test]
    fn test_cli_arg_validation() {
        assert!(Args::try_parse_from(["strzip", "game.part1.rar"]).is_ok());
        assert!(Args::try_parse_from(["strzip", "--urls", "links.txt"]).is_ok());
        assert!(Args::try_parse_from(["strzip", "--clipboard"]).is_ok());
        assert!(Args::try_parse_from(["strzip", "--config-path"]).is_ok());
        assert!(Args::try_parse_from(["strzip", "--gui"]).is_ok());
        assert!(Args::try_parse_from(["strzip", "--tui"]).is_ok());
        assert!(Args::try_parse_from(["strzip", "game.part1.rar", "--gui"]).is_ok());
        assert!(Args::try_parse_from(["strzip", "--urls", "links.txt", "--gui"]).is_ok());
        assert!(
            Args::try_parse_from(["strzip", "--url-pattern", "https://ex.com/f{01..02}.rar"])
                .is_ok()
        );
        assert!(Args::try_parse_from([
            "strzip",
            "--urls",
            "links.txt",
            "--url-pattern",
            "https://ex.com/f{01..02}.rar",
            "--clipboard",
            "--concurrency",
            "6",
            "--download-dir",
            "dl"
        ])
        .is_ok());

        // Missing source
        assert!(Args::try_parse_from(["strzip"]).is_err());
        // Mutually exclusive flags
        assert!(Args::try_parse_from(["strzip", "--gui", "--tui"]).is_err());
        assert!(Args::try_parse_from(["strzip", "game.rar", "--tui"]).is_err());
        assert!(Args::try_parse_from(["strzip", "game.rar", "--urls", "links.txt"]).is_err());
        assert!(Args::try_parse_from(["strzip", "game.rar", "--clipboard"]).is_err());
        assert!(Args::try_parse_from([
            "strzip",
            "game.rar",
            "--url-pattern",
            "https://ex.com/f{01..02}.rar"
        ])
        .is_err());
        // Invalid concurrency
        assert!(
            Args::try_parse_from(["strzip", "--urls", "links.txt", "--concurrency", "0"]).is_err()
        );
    }

    #[test]
    fn test_clean_path_display_unc_and_local() {
        assert_eq!(
            clean_path_display(Path::new(r"\\?\C:\Games\Test")),
            r"C:\Games\Test"
        );
        assert_eq!(
            clean_path_display(Path::new(r"\\?\UNC\server\share\Game")),
            r"\\server\share\Game"
        );
    }

    #[test]
    fn test_detect_archive_kind_7z_and_avoids_dir_false_positives() {
        let vols = vec![PathBuf::from(r"C:\temp\backup.r01\my.part1.tar.gz")];
        let kind = detect_archive_kind(
            Path::new(r"C:\temp\backup.r01\my.part1.tar.gz"),
            "my.part1.tar.gz",
            &vols,
        );
        assert_eq!(kind, ArchiveKind::TarGz);

        let zip_vols = vec![PathBuf::from(r"C:\temp\backup.r01\game.zip")];
        assert_eq!(
            detect_archive_kind(
                Path::new(r"C:\temp\backup.r01\game.zip"),
                "game.zip",
                &zip_vols,
            ),
            ArchiveKind::Zip
        );

        let sz_vols = vec![PathBuf::from(r"C:\temp\backup.r01\Game.7z.001")];
        assert_eq!(
            detect_archive_kind(
                Path::new(r"C:\temp\backup.r01\Game.7z.001"),
                "Game.7z.001",
                &sz_vols,
            ),
            ArchiveKind::SevenZip
        );
    }

    #[test]
    fn test_build_plan_detects_dragged_url_file_and_applies_config() {
        let dir = std::env::temp_dir().join("strzip_test_drag_plan");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let txt = dir.join("links.txt");
        std::fs::write(&txt, "https://example.com/File.part01.rar\n").unwrap();

        let args = Args::try_parse_from(["strzip", txt.to_str().unwrap()]).unwrap();
        let cfg = config::AppConfig {
            default_launch_mode: LaunchMode::Gui,
            default_output_dir: Some(PathBuf::from(r"E:\Games")),
            last_output_dir: None,
            default_concurrency: Some(8),
            default_verify_first: true,
            default_no_log: true,
            default_keep: false,
        };

        let plan = build_plan_from_args(args, &cfg);
        assert!(matches!(
            plan.source,
            PlanSource::Download {
                urls_file: Some(_),
                ..
            }
        ));
        assert_eq!(plan.concurrency, 8);
        assert!(plan.verify_first);
        assert!(plan.no_log);
        assert!(!plan.keep);

        let out = resolve_output_dir(plan.output, &cfg, Path::new("."), "File");
        assert_eq!(out, PathBuf::from(r"E:\Games\File"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
