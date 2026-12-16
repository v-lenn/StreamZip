use crate::archive;
use crate::config::AppConfig;
use crate::download;
use crate::journal;
use crate::rar;
use crate::safety;
use crate::sevenz;
use crate::ui::ProgressState;
use crate::volume;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Rar,
    Zip,
    TarGz,
    SevenZip,
}

impl ArchiveKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rar => "RAR",
            Self::Zip => "ZIP",
            Self::TarGz => "TAR.GZ",
            Self::SevenZip => "7Z",
        }
    }
}

#[derive(Debug, Clone)]
pub enum PlanSource {
    LocalArchive(PathBuf),
    Download {
        urls_file: Option<PathBuf>,
        url_pattern: Option<String>,
        inline_urls: Vec<String>,
        read_clipboard: bool,
    },
}

#[derive(Debug, Clone)]
pub struct ExecutionPlan {
    pub source: PlanSource,
    pub output: Option<PathBuf>,
    pub download_dir: Option<PathBuf>,
    pub concurrency: usize,
    pub chunk_size: u64,
    pub password: Option<String>,
    pub verify_first: bool,
    pub keep: bool,
    pub clean: bool,
    pub keep_journal: bool,
    pub no_log: bool,
    pub no_tui: bool,
}

#[derive(Debug, Clone)]
pub struct ExecutionSummary {
    pub output_dir: PathBuf,
    pub files_count: u64,
    pub reclaimed_bytes: u64,
    pub kept_download_dir: Option<PathBuf>,
}

pub fn clean_path_display(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{}", unc)
    } else if let Some(stripped) = s.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        s.to_string()
    }
}

pub fn detect_format_by_magic(p: &Path) -> Option<String> {
    if let Ok(mut f) = std::fs::File::open(p) {
        let mut buf = [0u8; 8];
        let n = f.read(&mut buf).unwrap_or(0);
        if n >= 4 {
            if buf[0] == 0x50 && buf[1] == 0x4B && buf[2] == 0x03 && buf[3] == 0x04 {
                return Some("ZIP".to_string());
            }
            if buf[0] == 0x52 && buf[1] == 0x61 && buf[2] == 0x72 && buf[3] == 0x21 {
                return Some("RAR".to_string());
            }
            if buf[0] == 0x37 && buf[1] == 0x7A && buf[2] == 0xBC && buf[3] == 0xAF {
                return Some("7Z".to_string());
            }
            if buf[0] == 0x1F && buf[1] == 0x8B {
                return Some("GZIP".to_string());
            }
        }
    }
    None
}

fn is_rar_volume_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".rar") {
        return true;
    }
    if let Some((_, ext)) = lower.rsplit_once('.') {
        return (ext.starts_with('r') || ext.starts_with('s'))
            && ext.len() >= 2
            && ext[1..].chars().all(|c| c.is_ascii_digit());
    }
    false
}

fn is_7z_volume_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".7z") {
        return true;
    }
    if let Some((stem, ext)) = lower.rsplit_once('.') {
        return stem.ends_with(".7z")
            && !ext.is_empty()
            && ext.chars().all(|c| c.is_ascii_digit());
    }
    false
}

pub fn detect_archive_kind(archive_path: &Path, fname: &str, vols: &[PathBuf]) -> ArchiveKind {
    let fname_lower = fname.to_ascii_lowercase();
    let is_tar_gz_ext = fname_lower.ends_with(".tar.gz") || fname_lower.ends_with(".tgz");
    let magic_fmt = detect_format_by_magic(archive_path);

    match magic_fmt.as_deref() {
        Some("RAR") => return ArchiveKind::Rar,
        Some("ZIP") => return ArchiveKind::Zip,
        Some("7Z") => return ArchiveKind::SevenZip,
        Some("GZIP") => return ArchiveKind::TarGz,
        _ => {}
    }

    if is_tar_gz_ext {
        return ArchiveKind::TarGz;
    }

    if is_7z_volume_filename(&fname_lower)
        || vols.iter().any(|v| {
            v.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(is_7z_volume_filename)
        })
    {
        return ArchiveKind::SevenZip;
    }

    if is_rar_volume_filename(&fname_lower)
        || vols.iter().any(|v| {
            v.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(is_rar_volume_filename)
        })
    {
        return ArchiveKind::Rar;
    }

    ArchiveKind::Zip
}

pub fn default_out_folder_name(fname: &str) -> String {
    let base = volume::robust_basename_split(fname);
    if base == fname {
        format!("{}_extracted", base)
    } else {
        base
    }
}

pub fn resolve_output_dir(
    explicit: Option<PathBuf>,
    cfg: &AppConfig,
    fallback_parent: &Path,
    base_folder: &str,
) -> PathBuf {
    if let Some(d) = explicit {
        return d;
    }
    if let Some(ref def_base) = cfg.default_output_dir {
        return def_base.join(base_folder);
    }
    fallback_parent.join(base_folder)
}

pub fn execute_extraction(
    archive_path: &Path,
    vols: &[PathBuf],
    out_dir: &Path,
    kind: ArchiveKind,
    plan: &ExecutionPlan,
    state: &ProgressState,
) -> anyhow::Result<journal::Journal> {
    if plan.clean {
        let jpath = journal::Journal::get_jpath(archive_path);
        if jpath.exists() {
            match std::fs::remove_file(&jpath) {
                Ok(()) => state.add_log("cleaned previous journal session"),
                Err(e) => state.add_log(&format!("warning: failed to remove journal: {}", e)),
            }
        }
    }

    let pass = plan.password.as_deref();

    if plan.verify_first {
        state.set_status("Verifying...");
        state.add_log("running pre-flight verification scan...");
        if plan.no_tui {
            println!("running pre-flight verification scan...");
        }
        match kind {
            ArchiveKind::Rar => {
                safety::verify_rar(archive_path, pass)?;
                state.add_log("pre-flight rar verification passed OK");
            }
            ArchiveKind::TarGz => {
                safety::verify_tar_gz(archive_path)?;
                state.add_log("pre-flight tar.gz verification passed OK");
            }
            ArchiveKind::SevenZip => {
                safety::verify_7z(vols, pass)?;
                state.add_log("pre-flight 7z verification passed OK");
            }
            ArchiveKind::Zip => {
                if vols.len() > 1 {
                    for vol in vols {
                        if vol.exists() {
                            safety::verify_zip(vol, pass)?;
                        }
                    }
                    state.add_log("pre-flight multi-zip verification passed OK");
                } else {
                    safety::verify_zip(archive_path, pass)?;
                    state.add_log("pre-flight zip verification passed OK");
                }
            }
        }
        state.reset_timer();
    }

    state.set_status("Extracting...");

    let mut j = journal::Journal::load_or_create(archive_path)?;
    if !plan.clean && !j.extracted.is_empty() {
        state.add_log(&format!(
            "resuming previous session ({} files done)",
            j.extracted.len()
        ));
    }

    let chunk_bytes = plan.chunk_size * 1024 * 1024;

    match kind {
        ArchiveKind::Rar => rar::extract_rar(vols, out_dir, pass, &mut j, state, plan.keep)?,
        ArchiveKind::TarGz => {
            archive::extract_tar_gz(archive_path, out_dir, &mut j, state, plan.keep)?
        }
        ArchiveKind::SevenZip => {
            sevenz::extract_7z(vols, out_dir, pass, &mut j, state, plan.keep)?
        }
        ArchiveKind::Zip => {
            if vols.len() > 1 {
                archive::extract_zip_multi(vols, out_dir, pass, &mut j, state, plan.keep)?;
            } else {
                archive::extract_zip_single(
                    archive_path,
                    out_dir,
                    pass,
                    chunk_bytes,
                    &mut j,
                    state,
                    plan.keep,
                )?;
            }
        }
    }

    Ok(j)
}

/// Executes a download/extraction plan using the provided `ProgressState` so both TUI and GUI
/// can drive the exact same resilient pipeline and observe live metrics.
pub fn run_with_shared_state(
    plan: &ExecutionPlan,
    cfg: &AppConfig,
    state: Arc<ProgressState>,
    announce_plain: bool,
) -> anyhow::Result<ExecutionSummary> {
    let (out_dir, download_cleanup_dir, kept_dl_dir, j) = match &plan.source {
        PlanSource::Download {
            urls_file,
            url_pattern,
            inline_urls,
            read_clipboard,
        } => {
            let mut combined_inline = inline_urls.clone();
            if *read_clipboard {
                combined_inline.extend(download::read_clipboard_urls()?);
            }
            let urls = download::collect_all_urls(
                urls_file.as_deref(),
                url_pattern.as_deref(),
                &combined_inline,
            )?;
            let first_dl_name = download::derive_filename_from_url(&urls[0])?;
            let base_folder = default_out_folder_name(&first_dl_name);
            let cwd = std::env::current_dir()?;
            let out_dir = resolve_output_dir(plan.output.clone(), cfg, &cwd, &base_folder);
            std::fs::create_dir_all(&out_dir)?;

            let (download_dir, auto_staging_dir) = match plan.download_dir.clone() {
                Some(d) => (d, false),
                None => (out_dir.join(".strzip_downloads"), true),
            };
            std::fs::create_dir_all(&download_dir)?;

            state.begin_download_phase(base_folder, urls.len() as u64);

            if announce_plain {
                println!("⚡ StreamZip v{}", env!("CARGO_PKG_VERSION"));
                println!("download parts: {}", urls.len());
                println!("download dir  : {}", clean_path_display(&download_dir));
                println!("output dir    : {}", clean_path_display(&out_dir));
            }

            let downloaded_paths = download::download_all(
                &urls,
                &download_dir,
                plan.concurrency,
                Arc::clone(&state),
                announce_plain,
            )?;

            let first_vol = download::select_first_volume(&downloaded_paths)
                .ok_or_else(|| anyhow::anyhow!("no downloaded archive volumes found"))?;
            let archive_path = first_vol.canonicalize().unwrap_or(first_vol);
            let vols = volume::discover_volumes(&archive_path)?;
            let fname = archive_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("extracted")
                .to_string();
            let kind = detect_archive_kind(&archive_path, &fname, &vols);
            let total_sz: u64 = vols
                .iter()
                .filter_map(|v| std::fs::metadata(v).ok().map(|m| m.len()))
                .sum();

            state.begin_extraction_phase(fname.clone(), kind.label().to_string(), total_sz);

            if let Some(warn) = safety::space_warning(&out_dir, total_sz) {
                state.add_log(&warn);
                if announce_plain {
                    eprintln!("{}", warn);
                }
            }

            if announce_plain {
                println!("\ndownload complete; starting extraction...");
                println!("archive: {:?}", fname);
                println!("found {} volume(s)", vols.len());
                println!("mode: {}", kind.label());
            }

            let j = execute_extraction(&archive_path, &vols, &out_dir, kind, plan, &state)?;

            let cleanup_dir = if !plan.keep && auto_staging_dir {
                Some(download_dir.clone())
            } else {
                None
            };
            let kept_dir = if plan.keep { Some(download_dir) } else { None };
            (out_dir, cleanup_dir, kept_dir, j)
        }
        PlanSource::LocalArchive(raw_archive) => {
            let abs_raw = if raw_archive.is_relative() {
                std::env::current_dir()?.join(raw_archive)
            } else {
                raw_archive.clone()
            };
            let archive_path = abs_raw.canonicalize().unwrap_or(abs_raw);

            let vols = volume::discover_volumes(&archive_path)?;
            let can_resume_deleted_vol1 = !archive_path.exists()
                && !plan.clean
                && journal::Journal::get_jpath(&archive_path).exists()
                && vols.iter().any(|v| v.exists());

            if !archive_path.exists() && !can_resume_deleted_vol1 {
                anyhow::bail!("archive file does not exist: {:?}", archive_path);
            }

            let fname = archive_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("extracted")
                .to_string();
            let base_folder = default_out_folder_name(&fname);
            let parent = archive_path
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let out_dir = resolve_output_dir(plan.output.clone(), cfg, parent, &base_folder);
            std::fs::create_dir_all(&out_dir)?;

            let mode_probe_path = if archive_path.exists() {
                &archive_path
            } else {
                vols.iter().find(|v| v.exists()).unwrap_or(&archive_path)
            };
            let kind = detect_archive_kind(mode_probe_path, &fname, &vols);
            let total_sz: u64 = vols
                .iter()
                .filter_map(|v| std::fs::metadata(v).ok().map(|m| m.len()))
                .sum();

            if let Some(warn) = safety::space_warning(&out_dir, total_sz) {
                state.add_log(&warn);
                if announce_plain {
                    eprintln!("{}", warn);
                }
            }

            state.begin_extraction_phase(fname.clone(), kind.label().to_string(), total_sz);

            if announce_plain {
                println!("⚡ StreamZip v{}", env!("CARGO_PKG_VERSION"));
                println!("archive: {:?}", fname);
                println!("found {} volume(s)", vols.len());
                println!("mode: {}", kind.label());
            }

            let j = execute_extraction(&archive_path, &vols, &out_dir, kind, plan, &state)?;
            (out_dir, None, None, j)
        }
    };

    if !plan.keep_journal {
        j.cleanup()?;
    }
    if let Some(staging) = download_cleanup_dir {
        let _ = std::fs::remove_dir(&staging);
    }

    Ok(ExecutionSummary {
        output_dir: out_dir,
        files_count: state.file_count.load(Ordering::Relaxed),
        reclaimed_bytes: state.reclaimed_bytes.load(Ordering::Relaxed),
        kept_download_dir: kept_dl_dir,
    })
}
