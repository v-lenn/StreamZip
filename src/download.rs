use crate::safety::{is_cancelled, space_warning};
use crate::ui::{format_bytes, format_eta, ProgressState};
use crate::volume::natural_sort_key;
use anyhow::Context;
use regex::Regex;
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE, RETRY_AFTER};
use reqwest::{Client, StatusCode};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, IsTerminal, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{Mutex as AsyncMutex, RwLock, Semaphore};
use tokio::task::JoinSet;
use url::Url;

const MAX_PATTERN_COUNT: u64 = 10_000;
const MAX_SERVER_FAILURES: u32 = 20;
const MAX_FILENAME_BYTES: usize = 240;
const WRITE_BUF_CAPACITY: usize = 256 * 1024;
const NETWORK_BACKOFF_CAP_SECS: u64 = 30;
const SERVER_BACKOFF_CAP_SECS: u64 = 60;

#[derive(Debug, Clone)]
struct DownloadTask {
    index: usize,
    url: String,
    filename: String,
    final_path: PathBuf,
    part_path: PathBuf,
    expected_len: Option<u64>,
}

struct ActiveDownloadGuard {
    state: Arc<ProgressState>,
    name: String,
}

impl ActiveDownloadGuard {
    fn new(state: Arc<ProgressState>, name: String) -> Self {
        state.add_active_download(&name);
        Self { state, name }
    }
}

impl Drop for ActiveDownloadGuard {
    fn drop(&mut self) {
        self.state.remove_active_download(&self.name);
    }
}

struct OfflineWaitGuard {
    waiting_count: Arc<AtomicUsize>,
    state: Arc<ProgressState>,
    normal_status: String,
    active: bool,
}

impl OfflineWaitGuard {
    fn new(waiting_count: Arc<AtomicUsize>, state: Arc<ProgressState>, normal_status: String) -> Self {
        Self {
            waiting_count,
            state,
            normal_status,
            active: false,
        }
    }

    fn set_waiting(&mut self, waiting: bool) {
        if waiting && !self.active {
            self.waiting_count.fetch_add(1, Ordering::Relaxed);
            self.state.set_status("Waiting for net...");
            self.active = true;
        } else if !waiting && self.active {
            let prev = self.waiting_count.fetch_sub(1, Ordering::Relaxed);
            if prev <= 1 {
                self.state.set_status(&self.normal_status);
            }
            self.active = false;
        }
    }
}

impl Drop for OfflineWaitGuard {
    fn drop(&mut self) {
        self.set_waiting(false);
    }
}

fn build_http_client() -> anyhow::Result<Client> {
    Client::builder()
        .user_agent(concat!("strzip/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .tcp_keepalive(Some(Duration::from_secs(15)))
        .pool_idle_timeout(Some(Duration::from_secs(15)))
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()
        .context("failed to build HTTP client")
}

/// Shared HTTP client that safely rebuilds connections on network drops/IP changes
/// so stale pooled sockets don't block recovery.
struct ClientHolder {
    gen: AtomicU64,
    client: RwLock<Client>,
    rebuild_lock: AsyncMutex<()>,
}

impl ClientHolder {
    fn new() -> anyhow::Result<Self> {
        Ok(Self {
            gen: AtomicU64::new(0),
            client: RwLock::new(build_http_client()?),
            rebuild_lock: AsyncMutex::new(()),
        })
    }

    async fn current(&self) -> (u64, Client) {
        let g = self.gen.load(Ordering::Acquire);
        let c = self.client.read().await.clone();
        (g, c)
    }

    async fn refresh_if_stale(&self, seen_gen: u64) {
        let _guard = self.rebuild_lock.lock().await;
        if self.gen.load(Ordering::Acquire) != seen_gen {
            return;
        }
        if let Ok(fresh) = build_http_client() {
            let mut w = self.client.write().await;
            *w = fresh;
            self.gen.fetch_add(1, Ordering::Release);
        }
    }
}

struct PlainOutput {
    enabled: bool,
    is_tty: bool,
    line_dirty: Mutex<bool>,
}

impl PlainOutput {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            is_tty: std::io::stdout().is_terminal(),
            line_dirty: Mutex::new(false),
        }
    }

    fn println(&self, msg: &str) {
        if !self.enabled {
            return;
        }
        if let Ok(mut dirty) = self.line_dirty.lock() {
            if *dirty && self.is_tty {
                print!("\r{: <96}\r", "");
                *dirty = false;
            }
            println!("{}", msg);
            let _ = std::io::stdout().flush();
        }
    }

    fn update_status_line(&self, line: &str) {
        if !self.enabled || !self.is_tty {
            return;
        }
        if let Ok(mut dirty) = self.line_dirty.lock() {
            print!("\r{:<96}", line);
            let _ = std::io::stdout().flush();
            *dirty = true;
        }
    }

    fn clear_status_line(&self) {
        if !self.enabled || !self.is_tty {
            return;
        }
        if let Ok(mut dirty) = self.line_dirty.lock() {
            if *dirty {
                print!("\r{: <96}\r", "");
                let _ = std::io::stdout().flush();
                *dirty = false;
            }
        }
    }
}

pub fn validate_http_url(raw: &str) -> anyhow::Result<Url> {
    let parsed = Url::parse(raw).with_context(|| format!("invalid URL: {}", raw))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        other => anyhow::bail!("unsupported URL scheme '{}' in {}", other, raw),
    }
}

pub fn parse_url_file(path: &Path) -> anyhow::Result<Vec<String>> {
    let file = File::open(path)
        .with_context(|| format!("failed to open URL list file: {}", path.display()))?;
    let reader = BufReader::new(file);
    let mut urls = Vec::new();

    for (line_no, line_res) in reader.lines().enumerate() {
        let line = line_res.with_context(|| {
            format!(
                "failed reading line {} in {}",
                line_no + 1,
                path.display()
            )
        })?;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        validate_http_url(trimmed).with_context(|| {
            format!("invalid URL on line {} of {}", line_no + 1, path.display())
        })?;
        urls.push(trimmed.to_string());
    }

    if urls.is_empty() {
        anyhow::bail!("no URLs found in {}", path.display());
    }

    Ok(urls)
}

pub fn expand_url_pattern(pattern: &str) -> anyhow::Result<Vec<String>> {
    static RE_PATTERN: OnceLock<Regex> = OnceLock::new();
    let re = RE_PATTERN.get_or_init(|| Regex::new(r"\{(\d+)\.\.(\d+)\}").expect("valid pattern regex"));
    let matches: Vec<_> = re.captures_iter(pattern).collect();
    if matches.is_empty() {
        anyhow::bail!(
            "URL pattern must contain a numeric range like {{01..76}}: {}",
            pattern
        );
    }
    if matches.len() > 1 {
        anyhow::bail!(
            "URL pattern supports only one {{start..end}} range: {}",
            pattern
        );
    }

    let caps = &matches[0];
    let full = caps.get(0).unwrap();
    let start_str = caps.get(1).unwrap().as_str();
    let end_str = caps.get(2).unwrap().as_str();

    let start: u64 = start_str
        .parse()
        .with_context(|| format!("invalid range start '{}' in pattern", start_str))?;
    let end: u64 = end_str
        .parse()
        .with_context(|| format!("invalid range end '{}' in pattern", end_str))?;

    if start > end {
        anyhow::bail!(
            "invalid URL pattern range {{{}..{}}}: start must be <= end",
            start_str,
            end_str
        );
    }

    let count = end - start + 1;
    if count > MAX_PATTERN_COUNT {
        anyhow::bail!(
            "URL pattern expands to {} URLs (max supported: {})",
            count,
            MAX_PATTERN_COUNT
        );
    }

    let width = if start_str.starts_with('0') && start_str.len() > 1 {
        start_str.len()
    } else if end_str.starts_with('0') && end_str.len() > 1 {
        end_str.len()
    } else {
        1
    };

    let prefix = &pattern[..full.start()];
    let suffix = &pattern[full.end()..];

    let mut urls = Vec::with_capacity(count as usize);
    for n in start..=end {
        let num_str = if width > 1 {
            format!("{:0width$}", n, width = width)
        } else {
            n.to_string()
        };
        let url = format!("{}{}{}", prefix, num_str, suffix);
        validate_http_url(&url)?;
        urls.push(url);
    }

    Ok(urls)
}

pub fn collect_all_urls(
    urls_file: Option<&Path>,
    url_pattern: Option<&str>,
    extra_urls: &[String],
) -> anyhow::Result<Vec<String>> {
    let mut combined = Vec::new();
    let mut seen = HashSet::new();

    if let Some(file) = urls_file {
        for u in parse_url_file(file)? {
            if seen.insert(u.clone()) {
                combined.push(u);
            }
        }
    }

    if let Some(pat) = url_pattern {
        for u in expand_url_pattern(pat)? {
            if seen.insert(u.clone()) {
                combined.push(u);
            }
        }
    }

    for u in extra_urls {
        let trimmed = u.trim();
        if !trimmed.is_empty() {
            validate_http_url(trimmed)?;
            if seen.insert(trimmed.to_string()) {
                combined.push(trimmed.to_string());
            }
        }
    }

    if combined.is_empty() {
        anyhow::bail!("no valid download URLs provided");
    }

    Ok(combined)
}

/// Extracts, validates, deduplicates, and naturally sorts HTTP/HTTPS archive links from arbitrary text.
pub fn extract_urls_from_text(raw: &str) -> Vec<String> {
    static RE_URL: OnceLock<Regex> = OnceLock::new();
    let re = RE_URL.get_or_init(|| {
        Regex::new(r#"https?://[^\s<>"'\]`]+"#).expect("valid URL extractor regex")
    });

    let mut seen = HashSet::new();
    let mut found: Vec<(Vec<crate::volume::Part>, String)> = Vec::new();

    for m in re.find_iter(raw) {
        let mut s = m.as_str().trim_end_matches([',', ';', '.', '!', '?', '\'', '"', '>', ']']);
        while s.ends_with(')') {
            let opens = s.bytes().filter(|&b| b == b'(').count();
            let closes = s.bytes().filter(|&b| b == b')').count();
            if closes > opens {
                s = &s[..s.len() - 1];
                s = s.trim_end_matches([',', ';', '.', '\'', '"']);
            } else {
                break;
            }
        }

        if validate_http_url(s).is_ok() {
            if let Ok(fname) = derive_filename_from_url(s) {
                if seen.insert(s.to_string()) {
                    found.push((natural_sort_key(&PathBuf::from(fname)), s.to_string()));
                }
            }
        }
    }

    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    found.into_iter().map(|(_, u)| u).collect()
}

pub fn read_clipboard_urls() -> anyhow::Result<Vec<String>> {
    let mut cb = arboard::Clipboard::new()
        .map_err(|e| anyhow::anyhow!("failed to access system clipboard: {}", e))?;
    let text = cb
        .get_text()
        .map_err(|e| anyhow::anyhow!("clipboard does not contain readable text: {}", e))?;
    let urls = extract_urls_from_text(&text);
    if urls.is_empty() {
        anyhow::bail!("no valid HTTP/HTTPS download URLs found in clipboard");
    }
    Ok(urls)
}

pub fn peek_clipboard_urls() -> Vec<String> {
    arboard::Clipboard::new()
        .ok()
        .and_then(|mut cb| cb.get_text().ok())
        .map(|text| extract_urls_from_text(&text))
        .unwrap_or_default()
}

/// Detects whether a dropped/passed file path is a text URL list rather than a binary archive.
pub fn looks_like_url_list_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if matches!(
            ext.to_ascii_lowercase().as_str(),
            "txt" | "urls" | "list"
        ) {
            return true;
        }
    }
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() == 0 || meta.len() > 2 * 1024 * 1024 {
        return false;
    }
    let Ok(mut f) = File::open(path) else {
        return false;
    };
    let mut head = [0u8; 4096];
    let n = std::io::Read::read(&mut f, &mut head).unwrap_or(0);
    if n < 7 {
        return false;
    }
    let slice = &head[..n];
    // Reject known binary archive signatures immediately
    if slice.starts_with(b"PK\x03\x04")
        || slice.starts_with(b"Rar!")
        || slice.starts_with(b"7z\xBC\xAF")
        || slice.starts_with(b"\x1F\x8B")
    {
        return false;
    }
    let Ok(text) = std::str::from_utf8(slice) else {
        return false;
    };
    text.lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .is_some_and(|first| validate_http_url(first).is_ok())
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn derive_filename_from_url(raw_url: &str) -> anyhow::Result<String> {
    let url = validate_http_url(raw_url)?;
    let raw_seg = url
        .path_segments()
        .and_then(|segs| segs.rev().find(|s| !s.is_empty()))
        .ok_or_else(|| anyhow::anyhow!("URL does not contain a filename segment: {}", raw_url))?;

    let decoded = percent_decode_lossy(raw_seg);
    let sanitized: String = decoded
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();

    let trimmed = sanitized.trim().trim_end_matches(['.', ' ']).to_string();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        anyhow::bail!("could not derive a safe filename from URL: {}", raw_url);
    }

    let capped = if trimmed.len() > MAX_FILENAME_BYTES {
        if let Some((stem, ext)) = trimmed.rsplit_once('.') {
            if ext.len() < 32 {
                let max_stem = MAX_FILENAME_BYTES.saturating_sub(ext.len() + 1);
                let mut end = max_stem.min(stem.len());
                while !stem.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}.{}", &stem[..end], ext)
            } else {
                let mut end = MAX_FILENAME_BYTES.min(trimmed.len());
                while !trimmed.is_char_boundary(end) {
                    end -= 1;
                }
                trimmed[..end].to_string()
            }
        } else {
            let mut end = MAX_FILENAME_BYTES.min(trimmed.len());
            while !trimmed.is_char_boundary(end) {
                end -= 1;
            }
            trimmed[..end].to_string()
        }
    } else {
        trimmed
    };

    let upper_stem = capped
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    let is_reserved_win = matches!(
        upper_stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );

    if is_reserved_win {
        Ok(format!("dl_{}", capped))
    } else {
        Ok(capped)
    }
}

pub fn select_first_volume(paths: &[PathBuf]) -> Option<PathBuf> {
    static PART_RE: OnceLock<Regex> = OnceLock::new();
    static PART_ANY_RE: OnceLock<Regex> = OnceLock::new();
    static R_VOL_RE: OnceLock<Regex> = OnceLock::new();

    if paths.is_empty() {
        return None;
    }

    let mut sorted = paths.to_vec();
    sorted.sort_by_cached_key(|a| natural_sort_key(a));

    let part_re =
        PART_RE.get_or_init(|| Regex::new(r"(?i)\.part0*1\.rar$").expect("valid part1 regex"));
    if let Some(p1) = sorted.iter().find(|p| {
        p.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| part_re.is_match(n))
    }) {
        return Some(p1.clone());
    }

    // Old-style split RAR (.rar + .r00, .r01, ...): natural sort places .r00 before .rar,
    // but unrar expects the .rar main volume first.
    let part_any_re =
        PART_ANY_RE.get_or_init(|| Regex::new(r"(?i)\.part\d+\.rar$").expect("valid part regex"));
    let r_vol_re =
        R_VOL_RE.get_or_init(|| Regex::new(r"(?i)\.(r\d+|s\d+)$").expect("valid r-vol regex"));
    let has_r_vols = sorted.iter().any(|p| {
        p.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| r_vol_re.is_match(n))
    });
    if has_r_vols {
        if let Some(main_rar) = sorted.iter().find(|p| {
            p.file_name().and_then(|s| s.to_str()).is_some_and(|n| {
                n.to_ascii_lowercase().ends_with(".rar") && !part_any_re.is_match(n)
            })
        }) {
            return Some(main_rar.clone());
        }
    }

    // Split ZIP (.zip.001 or .z01) or generic natural-sorted first file
    sorted.into_iter().next()
}

/// Parses HTTP `Content-Range` header values:
/// - `bytes <start>-<end>/<total>` -> Some((start, Some(end), Some(total)))
/// - `bytes <start>-<end>/*` -> Some((start, Some(end), None))
/// - `bytes */<total>` -> Some((0, None, Some(total)))
pub fn parse_content_range(val: &str) -> Option<(u64, Option<u64>, Option<u64>)> {
    let rest = val.trim().strip_prefix("bytes ")?.trim();
    let (range_part, total_part) = rest.split_once('/')?;

    let total = if total_part.trim() == "*" {
        None
    } else {
        Some(total_part.trim().parse::<u64>().ok()?)
    };

    if range_part.trim() == "*" {
        return Some((0, None, total));
    }

    let (start_s, end_s) = range_part.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if start > end {
        return None;
    }

    Some((start, Some(end), total))
}

async fn wait_for_cancel(local_cancel: Arc<AtomicBool>) {
    while !is_cancelled() && !local_cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn sleep_cancellable(dur: Duration, local_cancel: &Arc<AtomicBool>) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(dur) => false,
        _ = wait_for_cancel(Arc::clone(local_cancel)) => true,
    }
}

async fn cancellable<F, T>(fut: F, local_cancel: &Arc<AtomicBool>) -> anyhow::Result<T>
where
    F: std::future::Future<Output = T>,
{
    tokio::select! {
        res = fut => Ok(res),
        _ = wait_for_cancel(Arc::clone(local_cancel)) => anyhow::bail!("download cancelled by user"),
    }
}

fn is_retryable_status(status: StatusCode) -> bool {
    status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_EARLY
        || status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
}

fn retry_delay(
    attempt: u32,
    retry_after_secs: Option<u64>,
    cap_secs: u64,
    task_index: usize,
    test_cap_ms: Option<u64>,
) -> Duration {
    if let Some(cap_ms) = test_cap_ms {
        return Duration::from_millis(cap_ms.max(1));
    }
    if let Some(secs) = retry_after_secs {
        return Duration::from_secs(secs.clamp(1, 120));
    }
    let exp = 2u64.saturating_pow(attempt.min(5)).min(cap_secs);
    let jitter_ms = ((task_index as u64 * 137 + attempt as u64 * 53) % 900) + 100;
    Duration::from_secs(exp) + Duration::from_millis(jitter_ms)
}

fn should_log_retry(attempt: u32) -> bool {
    attempt <= 2 || attempt == 4 || attempt.is_multiple_of(5)
}

fn header_content_length(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn log_msg(state: &ProgressState, plain: &PlainOutput, msg: &str) {
    state.add_log(msg);
    plain.println(msg);
}

fn rename_atomic(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) => {
            if to.exists() {
                let _ = fs::remove_file(to);
                fs::rename(from, to)
            } else {
                Err(e)
            }
        }
    }
}

async fn probe_single_url(
    client: &Client,
    url: &str,
    cancel: &Arc<AtomicBool>,
) -> Option<u64> {
    for attempt in 0..2 {
        match cancellable(client.head(url).send(), cancel).await {
            Ok(Ok(resp)) => {
                if resp.status().is_success() {
                    if let Some(len) = header_content_length(resp.headers()).filter(|&n| n > 0) {
                        return Some(len);
                    }
                }
                if !matches!(
                    resp.status(),
                    StatusCode::FORBIDDEN
                        | StatusCode::METHOD_NOT_ALLOWED
                        | StatusCode::NOT_IMPLEMENTED
                ) && resp.status().is_client_error()
                {
                    return None;
                }
                break;
            }
            Ok(Err(_)) => {
                if attempt == 0 && !sleep_cancellable(Duration::from_secs(1), cancel).await {
                    continue;
                }
                return None;
            }
            Err(_) => return None,
        }
    }

    if is_cancelled() || cancel.load(Ordering::Relaxed) {
        return None;
    }

    let get_resp = cancellable(
        client.get(url).header(RANGE, "bytes=0-0").send(),
        cancel,
    )
    .await
    .ok()?
    .ok()?;

    if get_resp.status() == StatusCode::PARTIAL_CONTENT {
        get_resp
            .headers()
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range)
            .and_then(|(_, _, tot)| tot)
            .filter(|&n| n > 0)
    } else if get_resp.status().is_success() {
        // Server ignored Range and replied 200 OK; read header and drop body immediately.
        header_content_length(get_resp.headers()).filter(|&n| n > 0)
    } else {
        None
    }
}

async fn probe_metadata(
    client: &Client,
    tasks: &mut [DownloadTask],
    concurrency: usize,
    local_cancel: &Arc<AtomicBool>,
) -> anyhow::Result<()> {
    let sem = Arc::new(Semaphore::new(concurrency.clamp(2, 8)));
    let mut handles = Vec::with_capacity(tasks.len());

    for task in tasks.iter() {
        let client = client.clone();
        let sem = Arc::clone(&sem);
        let url = task.url.clone();
        let idx = task.index;
        let cancel = Arc::clone(local_cancel);

        handles.push(tokio::spawn(async move {
            let _permit = cancellable(sem.acquire_owned(), &cancel).await.ok()?;
            if is_cancelled() || cancel.load(Ordering::Relaxed) {
                return None;
            }
            let len = probe_single_url(&client, &url, &cancel).await;
            Some((idx, len))
        }));
    }

    for h in handles {
        if is_cancelled() || local_cancel.load(Ordering::Relaxed) {
            anyhow::bail!("download cancelled by user");
        }
        if let Ok(Some((idx, len))) = h.await {
            if let Some(task) = tasks.get_mut(idx) {
                task.expected_len = len;
            }
        }
    }

    Ok(())
}

fn reconcile_dl_total(state: &ProgressState, recorded: &mut Option<u64>, new_total: u64) {
    match *recorded {
        Some(prev) if prev == new_total => {}
        Some(prev) => {
            if new_total > prev {
                state.add_dl_total_bytes(new_total - prev);
            } else {
                state.sub_dl_total_bytes(prev - new_total);
            }
            *recorded = Some(new_total);
        }
        None => {
            state.add_dl_total_bytes(new_total);
            *recorded = Some(new_total);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_one(
    clients: Arc<ClientHolder>,
    task: DownloadTask,
    total_parts: usize,
    state: Arc<ProgressState>,
    plain: Arc<PlainOutput>,
    local_cancel: Arc<AtomicBool>,
    waiting_net: Arc<AtomicUsize>,
    normal_status: String,
    test_cap_ms: Option<u64>,
) -> anyhow::Result<PathBuf> {
    if is_cancelled() || local_cancel.load(Ordering::Relaxed) {
        anyhow::bail!("download cancelled by user");
    }

    let mut known_total = task.expected_len;
    let mut recorded_total: Option<u64> = known_total;

    // Handle pre-existing final file
    if task.final_path.exists() {
        let len = fs::metadata(&task.final_path)?.len();
        match known_total {
            Some(exp) if len == exp && exp > 0 => {
                if task.part_path.exists() {
                    let _ = fs::remove_file(&task.part_path);
                }
                state.inc_dl_bytes(len);
                let done = state.inc_dl_done();
                log_msg(
                    &state,
                    &plain,
                    &format!(
                        "[{}/{}] skipped existing: {} ({})",
                        done,
                        total_parts,
                        task.filename,
                        format_bytes(len)
                    ),
                );
                return Ok(task.final_path);
            }
            Some(exp) if len > 0 && len < exp => {
                if !task.part_path.exists() {
                    let _ = fs::rename(&task.final_path, &task.part_path);
                } else {
                    let _ = fs::remove_file(&task.final_path);
                }
            }
            Some(_) => {
                let _ = fs::remove_file(&task.final_path);
            }
            None if len > 0 => {
                if task.part_path.exists() {
                    let _ = fs::remove_file(&task.part_path);
                }
                state.add_dl_total_bytes(len);
                state.inc_dl_bytes(len);
                let done = state.inc_dl_done();
                log_msg(
                    &state,
                    &plain,
                    &format!(
                        "[{}/{}] skipped existing: {} ({})",
                        done,
                        total_parts,
                        task.filename,
                        format_bytes(len)
                    ),
                );
                return Ok(task.final_path);
            }
            None => {
                let _ = fs::remove_file(&task.final_path);
            }
        }
    }

    // Check existing .downloading file
    let mut initial_offset = if task.part_path.exists() {
        fs::metadata(&task.part_path)?.len()
    } else {
        0
    };

    if let Some(exp) = known_total {
        if exp > 0 && initial_offset == exp {
            rename_atomic(&task.part_path, &task.final_path)?;
            state.inc_dl_bytes(exp);
            let done = state.dl_done_parts.fetch_add(1, Ordering::Relaxed) + 1;
            log_msg(
                &state,
                &plain,
                &format!(
                    "[{}/{}] finalized cached part: {} ({})",
                    done,
                    total_parts,
                    task.filename,
                    format_bytes(exp)
                ),
            );
            return Ok(task.final_path);
        } else if initial_offset > exp {
            let _ = fs::remove_file(&task.part_path);
            initial_offset = 0;
        }
    }

    let mut accounted_offset = initial_offset;
    if accounted_offset > 0 {
        state.inc_dl_bytes(accounted_offset);
        log_msg(
            &state,
            &plain,
            &format!(
                "resuming {} from {}",
                task.filename,
                format_bytes(accounted_offset)
            ),
        );
    }

    let _guard = ActiveDownloadGuard::new(Arc::clone(&state), task.filename.clone());
    let mut offline_guard =
        OfflineWaitGuard::new(waiting_net, Arc::clone(&state), normal_status);
    let mut network_outage_attempts = 0u32;
    let mut server_failures = 0u32;
    let mut was_offline = false;

    loop {
        if is_cancelled() || local_cancel.load(Ordering::Relaxed) {
            anyhow::bail!("download cancelled by user");
        }

        let offset = if task.part_path.exists() {
            fs::metadata(&task.part_path)?.len()
        } else {
            0
        };

        let (client_gen, client) = clients.current().await;
        let mut req = client.get(&task.url);
        if offset > 0 {
            req = req.header(RANGE, format!("bytes={}-", offset));
        }

        let resp_res = cancellable(req.send(), &local_cancel).await?;
        let mut resp = match resp_res {
            Ok(r) => r,
            Err(e) => {
                // Transport / DNS / timeout / connection drop: refresh client pool and wait continuously
                // until connectivity returns (or user presses Ctrl+C / Q).
                clients.refresh_if_stale(client_gen).await;
                network_outage_attempts = network_outage_attempts.saturating_add(1);
                was_offline = true;
                offline_guard.set_waiting(true);
                let delay = retry_delay(
                    network_outage_attempts - 1,
                    None,
                    NETWORK_BACKOFF_CAP_SECS,
                    task.index,
                    test_cap_ms,
                );
                if should_log_retry(network_outage_attempts) {
                    log_msg(
                        &state,
                        &plain,
                        &format!(
                            "network unavailable on {} ({}), retrying in {}s [Ctrl+C/Q to stop]",
                            task.filename,
                            e,
                            delay.as_secs()
                        ),
                    );
                }
                if sleep_cancellable(delay, &local_cancel).await {
                    anyhow::bail!("download cancelled by user");
                }
                continue;
            }
        };

        let status = resp.status();

        if status == StatusCode::RANGE_NOT_SATISFIABLE {
            let content_range_total = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range)
                .and_then(|(_, _, tot)| tot);
            let expected = content_range_total.or(known_total);
            if let Some(exp) = expected {
                if exp > 0 && offset == exp {
                    offline_guard.set_waiting(false);
                    reconcile_dl_total(&state, &mut recorded_total, exp);
                    rename_atomic(&task.part_path, &task.final_path)?;
                    let done = state.inc_dl_done();
                    log_msg(
                        &state,
                        &plain,
                        &format!(
                            "[{}/{}] downloaded {} ({})",
                            done,
                            total_parts,
                            task.filename,
                            format_bytes(exp)
                        ),
                    );
                    return Ok(task.final_path);
                }
            }
            // Stale or mismatched .downloading file; reset and restart from 0 with backoff
            let _ = fs::remove_file(&task.part_path);
            if accounted_offset > 0 {
                state.sub_dl_bytes(accounted_offset);
                accounted_offset = 0;
            }
            server_failures += 1;
            if server_failures > MAX_SERVER_FAILURES {
                anyhow::bail!(
                    "repeated HTTP 416 Range mismatch downloading {}",
                    task.url
                );
            }
            let delay = retry_delay(
                server_failures - 1,
                None,
                SERVER_BACKOFF_CAP_SECS,
                task.index,
                test_cap_ms,
            );
            if sleep_cancellable(delay, &local_cancel).await {
                anyhow::bail!("download cancelled by user");
            }
            continue;
        }

        if !status.is_success() {
            if is_retryable_status(status) {
                server_failures += 1;
                if server_failures > MAX_SERVER_FAILURES {
                    anyhow::bail!(
                        "HTTP {} downloading {} after {} retries",
                        status,
                        task.url,
                        MAX_SERVER_FAILURES
                    );
                }
                let retry_after = parse_retry_after(resp.headers());
                let delay = retry_delay(
                    server_failures - 1,
                    retry_after,
                    SERVER_BACKOFF_CAP_SECS,
                    task.index,
                    test_cap_ms,
                );
                if should_log_retry(server_failures) {
                    log_msg(
                        &state,
                        &plain,
                        &format!(
                            "HTTP {} on {}, retrying in {}s...",
                            status,
                            task.filename,
                            delay.as_secs()
                        ),
                    );
                }
                if sleep_cancellable(delay, &local_cancel).await {
                    anyhow::bail!("download cancelled by user");
                }
                continue;
            }
            anyhow::bail!("HTTP {} for {}", status, task.url);
        }

        offline_guard.set_waiting(false);
        if was_offline {
            log_msg(
                &state,
                &plain,
                &format!(
                    "reconnected: resuming {} at {}",
                    task.filename,
                    format_bytes(offset)
                ),
            );
            was_offline = false;
        }
        network_outage_attempts = 0;

        let file = if status == StatusCode::PARTIAL_CONTENT && offset > 0 {
            let cr = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(parse_content_range);

            match cr {
                Some((start, _, total_opt)) if start == offset => {
                    if let Some(tot) = total_opt {
                        reconcile_dl_total(&state, &mut recorded_total, tot);
                        known_total = Some(tot);
                    }
                    let mut f = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(false)
                        .open(&task.part_path)?;
                    f.set_len(offset)?;
                    f.seek(SeekFrom::Start(offset))?;
                    f
                }
                _ => {
                    // Server returned unexpected Content-Range; restart cleanly from 0 with backoff
                    log_msg(
                        &state,
                        &plain,
                        &format!(
                            "unexpected Content-Range for {}, restarting from 0",
                            task.filename
                        ),
                    );
                    let _ = fs::remove_file(&task.part_path);
                    if accounted_offset > 0 {
                        state.sub_dl_bytes(accounted_offset);
                        accounted_offset = 0;
                    }
                    server_failures += 1;
                    if server_failures > MAX_SERVER_FAILURES {
                        anyhow::bail!("invalid Content-Range responses for {}", task.url);
                    }
                    let delay = retry_delay(
                        server_failures - 1,
                        None,
                        SERVER_BACKOFF_CAP_SECS,
                        task.index,
                        test_cap_ms,
                    );
                    if sleep_cancellable(delay, &local_cancel).await {
                        anyhow::bail!("download cancelled by user");
                    }
                    continue;
                }
            }
        } else {
            // 200 OK: starting from byte 0 (or server ignored Range)
            if accounted_offset > 0 {
                state.sub_dl_bytes(accounted_offset);
                accounted_offset = 0;
            }
            if let Some(cl) = header_content_length(resp.headers()).or_else(|| resp.content_length()) {
                reconcile_dl_total(&state, &mut recorded_total, cl);
                known_total = Some(cl);
            }
            OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&task.part_path)?
        };

        let mut writer = BufWriter::with_capacity(WRITE_BUF_CAPACITY, file);
        let mut bytes_this_attempt = 0u64;
        let mut stream_err: Option<reqwest::Error> = None;

        loop {
            match cancellable(resp.chunk(), &local_cancel).await {
                Err(cancel_err) => {
                    let _ = writer.flush();
                    drop(writer);
                    return Err(cancel_err);
                }
                Ok(Ok(Some(chunk))) => {
                    writer.write_all(&chunk)?;
                    let n = chunk.len() as u64;
                    bytes_this_attempt += n;
                    accounted_offset += n;
                    state.inc_dl_bytes(n);
                    state.inc_dl_session_bytes(n);
                }
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    stream_err = Some(e);
                    break;
                }
            }
        }

        writer.flush()?;
        let inner_file = writer
            .into_inner()
            .map_err(|e| anyhow::anyhow!("flush error for {}: {}", task.filename, e.error()))?;

        if let Some(e) = stream_err {
            drop(inner_file);
            clients.refresh_if_stale(client_gen).await;
            if bytes_this_attempt > 0 {
                network_outage_attempts = 0;
                server_failures = 0;
                log_msg(
                    &state,
                    &plain,
                    &format!(
                        "stream interrupted on {} after +{} ({}), resuming...",
                        task.filename,
                        format_bytes(bytes_this_attempt),
                        e
                    ),
                );
                continue;
            }
            network_outage_attempts = network_outage_attempts.saturating_add(1);
            was_offline = true;
            offline_guard.set_waiting(true);
            let delay = retry_delay(
                network_outage_attempts - 1,
                None,
                NETWORK_BACKOFF_CAP_SECS,
                task.index,
                test_cap_ms,
            );
            if should_log_retry(network_outage_attempts) {
                log_msg(
                    &state,
                    &plain,
                    &format!(
                        "connection dropped on {} ({}), retrying in {}s...",
                        task.filename,
                        e,
                        delay.as_secs()
                    ),
                );
            }
            if sleep_cancellable(delay, &local_cancel).await {
                anyhow::bail!("download cancelled by user");
            }
            continue;
        }

        // Sync completed part off the async worker pool
        tokio::task::spawn_blocking(move || inner_file.sync_data())
            .await
            .map_err(|e| anyhow::anyhow!("sync join error: {}", e))??;

        let disk_len = fs::metadata(&task.part_path)?.len();
        if let Some(exp) = known_total {
            if disk_len < exp {
                if bytes_this_attempt > 0 {
                    network_outage_attempts = 0;
                    server_failures = 0;
                    log_msg(
                        &state,
                        &plain,
                        &format!(
                            "short read on {} ({} / {}), resuming...",
                            task.filename,
                            format_bytes(disk_len),
                            format_bytes(exp)
                        ),
                    );
                    continue;
                }
                network_outage_attempts = network_outage_attempts.saturating_add(1);
                was_offline = true;
                offline_guard.set_waiting(true);
                let delay = retry_delay(
                    network_outage_attempts - 1,
                    None,
                    NETWORK_BACKOFF_CAP_SECS,
                    task.index,
                    test_cap_ms,
                );
                if sleep_cancellable(delay, &local_cancel).await {
                    anyhow::bail!("download cancelled by user");
                }
                continue;
            } else if disk_len > exp {
                let _ = fs::remove_file(&task.part_path);
                if accounted_offset > 0 {
                    state.sub_dl_bytes(accounted_offset);
                    accounted_offset = 0;
                }
                server_failures += 1;
                if server_failures > MAX_SERVER_FAILURES {
                    anyhow::bail!(
                        "downloaded size {} exceeded expected {} for {}",
                        disk_len,
                        exp,
                        task.url
                    );
                }
                let delay = retry_delay(
                    server_failures - 1,
                    None,
                    SERVER_BACKOFF_CAP_SECS,
                    task.index,
                    test_cap_ms,
                );
                if sleep_cancellable(delay, &local_cancel).await {
                    anyhow::bail!("download cancelled by user");
                }
                continue;
            }
        } else if recorded_total.is_none() {
            reconcile_dl_total(&state, &mut recorded_total, disk_len);
        }

        rename_atomic(&task.part_path, &task.final_path)?;
        let done = state.inc_dl_done();
        log_msg(
            &state,
            &plain,
            &format!(
                "[{}/{}] downloaded {} ({})",
                done,
                total_parts,
                task.filename,
                format_bytes(disk_len)
            ),
        );
        return Ok(task.final_path);
    }
}

fn build_tasks(urls: &[String], download_dir: &Path) -> anyhow::Result<Vec<DownloadTask>> {
    let mut used_names = HashSet::new();
    let mut tasks = Vec::with_capacity(urls.len());

    for (index, url) in urls.iter().enumerate() {
        let filename = derive_filename_from_url(url)?;
        let key = filename.to_ascii_lowercase();
        if !used_names.insert(key) {
            anyhow::bail!(
                "duplicate target filename '{}' derived from URLs (must be unique per part)",
                filename
            );
        }
        let final_path = download_dir.join(&filename);
        let part_path = download_dir.join(format!("{}.downloading", filename));
        tasks.push(DownloadTask {
            index,
            url: url.clone(),
            filename,
            final_path,
            part_path,
            expected_len: None,
        });
    }

    Ok(tasks)
}

pub fn download_all(
    urls: &[String],
    download_dir: &Path,
    concurrency: usize,
    state: Arc<ProgressState>,
    no_tui: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    download_all_with_cancel(
        urls,
        download_dir,
        concurrency,
        state,
        no_tui,
        Arc::new(AtomicBool::new(false)),
    )
}

pub fn download_all_with_cancel(
    urls: &[String],
    download_dir: &Path,
    concurrency: usize,
    state: Arc<ProgressState>,
    no_tui: bool,
    local_cancel: Arc<AtomicBool>,
) -> anyhow::Result<Vec<PathBuf>> {
    download_all_inner(urls, download_dir, concurrency, state, no_tui, local_cancel, None)
}

fn download_all_inner(
    urls: &[String],
    download_dir: &Path,
    concurrency: usize,
    state: Arc<ProgressState>,
    no_tui: bool,
    local_cancel: Arc<AtomicBool>,
    test_cap_ms: Option<u64>,
) -> anyhow::Result<Vec<PathBuf>> {
    if urls.is_empty() {
        anyhow::bail!("no URLs to download");
    }

    fs::create_dir_all(download_dir)?;
    let mut tasks = build_tasks(urls, download_dir)?;
    let total_parts = tasks.len();
    let concurrency = concurrency.max(1);
    let plain = Arc::new(PlainOutput::new(no_tui));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to initialize download runtime")?;

    rt.block_on(async {
        let clients = Arc::new(ClientHolder::new()?);
        let (_, probe_client) = clients.current().await;

        state.set_status("Probing URLs...");
        probe_metadata(&probe_client, &mut tasks, concurrency, &local_cancel).await?;

        let total_known: u64 = tasks.iter().filter_map(|t| t.expected_len).sum();
        state.set_dl_total_bytes(total_known);

        // Estimate remaining bytes not yet on disk for accurate space warning
        let already_on_disk: u64 = tasks
            .iter()
            .map(|t| {
                let on_disk = if t.final_path.exists() {
                    fs::metadata(&t.final_path).map(|m| m.len()).unwrap_or(0)
                } else if t.part_path.exists() {
                    fs::metadata(&t.part_path).map(|m| m.len()).unwrap_or(0)
                } else {
                    0
                };
                match t.expected_len {
                    Some(exp) => on_disk.min(exp),
                    None => on_disk,
                }
            })
            .sum();
        let remaining_needed = total_known.saturating_sub(already_on_disk);
        if let Some(warn) = space_warning(download_dir, remaining_needed) {
            log_msg(&state, &plain, &warn);
        }

        let normal_status = format!("Downloading (x{})", concurrency);
        state.reset_timer();
        state.set_status(&normal_status);
        plain.println(&format!(
            "downloading {} part(s) into {} (concurrency: {})",
            total_parts,
            download_dir.display(),
            concurrency
        ));

        let waiting_net = Arc::new(AtomicUsize::new(0));
        let ticker_stop = Arc::new(AtomicBool::new(false));
        let ticker_handle = if no_tui {
            let st = Arc::clone(&state);
            let pl = Arc::clone(&plain);
            let stop = Arc::clone(&ticker_stop);
            let cancel = Arc::clone(&local_cancel);
            let wait_net = Arc::clone(&waiting_net);
            Some(tokio::spawn(async move {
                let mut tick = 0u64;
                while !stop.load(Ordering::Relaxed)
                    && !is_cancelled()
                    && !cancel.load(Ordering::Relaxed)
                {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if stop.load(Ordering::Relaxed)
                        || is_cancelled()
                        || cancel.load(Ordering::Relaxed)
                    {
                        break;
                    }
                    tick += 1;
                    let dl = st.dl_bytes.load(Ordering::Relaxed);
                    let tot = st.dl_total_bytes.load(Ordering::Relaxed);
                    let sess = st.dl_session_bytes.load(Ordering::Relaxed);
                    let done = st.dl_done_parts.load(Ordering::Relaxed);
                    let elapsed = st
                        .start_time
                        .lock()
                        .map(|t| t.elapsed().as_secs_f64())
                        .unwrap_or(0.0);
                    let speed = if elapsed > 0.1 {
                        (sess as f64 / 1_048_576.0) / elapsed
                    } else {
                        0.0
                    };
                    let eta = format_eta(speed, tot.saturating_sub(dl));
                    let pct = if tot > 0 {
                        (dl as f64 / tot as f64) * 100.0
                    } else {
                        0.0
                    };
                    let net_tag = if wait_net.load(Ordering::Relaxed) > 0 {
                        " | waiting for network..."
                    } else {
                        ""
                    };
                    let msg = if tot > 0 {
                        format!(
                            "[dl {}/{}] {:.1}% | {} / {} | {:.1} MB/s | ETA {}{}",
                            done,
                            total_parts,
                            pct,
                            format_bytes(dl),
                            format_bytes(tot),
                            speed,
                            eta,
                            net_tag
                        )
                    } else {
                        format!(
                            "[dl {}/{}] {} | {:.1} MB/s{}",
                            done,
                            total_parts,
                            format_bytes(dl),
                            speed,
                            net_tag
                        )
                    };
                    if pl.is_tty {
                        pl.update_status_line(&msg);
                    } else if tick.is_multiple_of(5) {
                        pl.println(&msg);
                    }
                }
            }))
        } else {
            None
        };

        let sem = Arc::new(Semaphore::new(concurrency));
        let mut join_set = JoinSet::new();

        for task in tasks {
            let clients = Arc::clone(&clients);
            let sem = Arc::clone(&sem);
            let st = Arc::clone(&state);
            let pl = Arc::clone(&plain);
            let cancel = Arc::clone(&local_cancel);
            let wait_net = Arc::clone(&waiting_net);
            let norm = normal_status.clone();

            join_set.spawn(async move {
                let _permit = cancellable(sem.acquire_owned(), &cancel).await?;
                let idx = task.index;
                let path = download_one(
                    clients,
                    task,
                    total_parts,
                    st,
                    pl,
                    cancel,
                    wait_net,
                    norm,
                    test_cap_ms,
                )
                .await?;
                Ok::<(usize, PathBuf), anyhow::Error>((idx, path))
            });
        }

        let mut results = vec![None; total_parts];
        let mut first_err: Option<anyhow::Error> = None;

        while let Some(res) = join_set.join_next().await {
            match res {
                Ok(Ok((idx, path))) => {
                    results[idx] = Some(path);
                }
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                    local_cancel.store(true, Ordering::SeqCst);
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(anyhow::anyhow!("download worker panicked: {}", e));
                    }
                    local_cancel.store(true, Ordering::SeqCst);
                }
            }
        }

        ticker_stop.store(true, Ordering::Relaxed);
        if let Some(th) = ticker_handle {
            let _ = th.await;
        }
        plain.clear_status_line();

        if let Some(e) = first_err {
            return Err(e);
        }

        let ordered: Vec<PathBuf> = results.into_iter().flatten().collect();
        if ordered.len() != total_parts {
            anyhow::bail!(
                "downloaded {} of {} expected parts",
                ordered.len(),
                total_parts
            );
        }

        Ok(ordered)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn test_expand_url_pattern_padded() {
        let urls = expand_url_pattern("https://example.com/Game.part{01..04}.rar").unwrap();
        assert_eq!(
            urls,
            vec![
                "https://example.com/Game.part01.rar",
                "https://example.com/Game.part02.rar",
                "https://example.com/Game.part03.rar",
                "https://example.com/Game.part04.rar",
            ]
        );
    }

    #[test]
    fn test_expand_url_pattern_unpadded() {
        let urls = expand_url_pattern("https://example.com/Game.part{8..10}.rar").unwrap();
        assert_eq!(
            urls,
            vec![
                "https://example.com/Game.part8.rar",
                "https://example.com/Game.part9.rar",
                "https://example.com/Game.part10.rar",
            ]
        );
    }

    #[test]
    fn test_expand_url_pattern_invalid() {
        assert!(expand_url_pattern("https://example.com/Game.part{10..01}.rar").is_err());
        assert!(expand_url_pattern("https://example.com/Game.rar").is_err());
        assert!(expand_url_pattern("ftp://example.com/Game.part{01..02}.rar").is_err());
    }

    #[test]
    fn test_parse_url_file() {
        let dir = std::env::temp_dir().join("strzip_test_url_file");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("urls.txt");
        fs::write(
            &file,
            "# comment line\n\n  https://example.com/a.part01.rar  \n# another\nhttp://example.com/a.part02.rar\n",
        )
        .unwrap();

        let urls = parse_url_file(&file).unwrap();
        assert_eq!(
            urls,
            vec![
                "https://example.com/a.part01.rar",
                "http://example.com/a.part02.rar",
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_derive_filename_sanitization() {
        assert_eq!(
            derive_filename_from_url("https://cdn.example.com/dl/My%20Game.part01.rar?token=xyz")
                .unwrap(),
            "My Game.part01.rar"
        );
        assert_eq!(
            derive_filename_from_url("https://cdn.example.com/dl/foo%2Fbar.rar").unwrap(),
            "foo_bar.rar"
        );
    }

    #[test]
    fn test_parse_content_range() {
        assert_eq!(
            parse_content_range("bytes 50-99/100"),
            Some((50, Some(99), Some(100)))
        );
        assert_eq!(
            parse_content_range("bytes 0-9/*"),
            Some((0, Some(9), None))
        );
        assert_eq!(
            parse_content_range("bytes */1024"),
            Some((0, None, Some(1024)))
        );
        assert_eq!(parse_content_range("bytes 99-50/100"), None);
    }

    #[test]
    fn test_select_first_volume_prefers_part1_and_main_rar() {
        let parts = vec![
            PathBuf::from("/tmp/Game.part02.rar"),
            PathBuf::from("/tmp/Game.part10.rar"),
            PathBuf::from("/tmp/Game.part01.rar"),
        ];
        assert_eq!(
            select_first_volume(&parts),
            Some(PathBuf::from("/tmp/Game.part01.rar"))
        );

        let old_rars = vec![
            PathBuf::from("/tmp/Game.r00"),
            PathBuf::from("/tmp/Game.r01"),
            PathBuf::from("/tmp/Game.rar"),
        ];
        assert_eq!(
            select_first_volume(&old_rars),
            Some(PathBuf::from("/tmp/Game.rar"))
        );
    }

    #[test]
    fn test_download_with_range_resume_and_retry() {
        let dir = std::env::temp_dir().join("strzip_test_dl_resume");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let payload1: Vec<u8> = (0..16384u32).map(|i| (i % 251) as u8).collect();
        let payload2: Vec<u8> = (0..8192u32).map(|i| ((i * 3) % 251) as u8).collect();

        // Pre-seed first 4096 bytes of part01 to exercise HTTP 206 Range resume
        fs::write(dir.join("Arc.part01.rar.downloading"), &payload1[..4096]).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let part2_attempts = Arc::new(AtomicUsize::new(0));
        let part2_attempts_srv = Arc::clone(&part2_attempts);
        let p1 = payload1.clone();
        let p2 = payload2.clone();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_srv_flag = Arc::clone(&stop_srv);

        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_srv_flag.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let p1 = p1.clone();
                let p2 = p2.clone();
                let p2_att = Arc::clone(&part2_attempts_srv);
                std::thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);
                    let mut req_bytes = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                req_bytes.extend_from_slice(&chunk[..n]);
                                if req_bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let req = String::from_utf8_lossy(&req_bytes);
                    let first_line = req.lines().next().unwrap_or("");
                    let mut parts = first_line.split_whitespace();
                    let method = parts.next().unwrap_or("GET");
                    let path = parts.next().unwrap_or("/");

                    let range_start: Option<usize> = req.lines().find_map(|line| {
                        let lower = line.to_ascii_lowercase();
                        if let Some(rest) = lower.strip_prefix("range:") {
                            let val = rest.trim().strip_prefix("bytes=")?;
                            let start_s = val.split('-').next()?;
                            start_s.parse::<usize>().ok()
                        } else {
                            None
                        }
                    });

                    let data = if path.ends_with("part01.rar") {
                        &p1
                    } else if path.ends_with("part02.rar") {
                        if method == "GET" && p2_att.fetch_add(1, Ordering::Relaxed) == 0 {
                            let _ = stream.write_all(
                                b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                            return;
                        }
                        &p2
                    } else {
                        let _ = stream.write_all(
                            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                        return;
                    };

                    if method == "HEAD" {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        return;
                    }

                    if let Some(start) = range_start {
                        if start < data.len() {
                            let slice = &data[start..];
                            let hdr = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                                slice.len(),
                                start,
                                data.len() - 1,
                                data.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                            let _ = stream.write_all(slice);
                        } else {
                            let hdr = format!(
                                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                data.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes());
                        }
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(data);
                    }
                });
            }
        });

        let urls = vec![
            format!("http://{}/Arc.part01.rar", addr),
            format!("http://{}/Arc.part02.rar", addr),
        ];
        let state = Arc::new(ProgressState::new_download(
            "Arc".to_string(),
            urls.len() as u64,
            true,
        ));

        let res = download_all(&urls, &dir, 2, Arc::clone(&state), true);
        stop_srv.store(true, Ordering::Relaxed);
        let _ = server.join();

        let paths = res.expect("download_all should succeed");
        assert_eq!(paths.len(), 2);
        assert_eq!(fs::read(&paths[0]).unwrap(), payload1);
        assert_eq!(fs::read(&paths[1]).unwrap(), payload2);
        assert!(!dir.join("Arc.part01.rar.downloading").exists());
        assert!(!dir.join("Arc.part02.rar.downloading").exists());
        assert!(part2_attempts.load(Ordering::Relaxed) >= 2);
        assert_eq!(
            state.dl_total_bytes.load(Ordering::Relaxed),
            (payload1.len() + payload2.len()) as u64
        );
        assert_eq!(
            state.dl_bytes.load(Ordering::Relaxed),
            (payload1.len() + payload2.len()) as u64
        );
        // Session bytes should exclude the pre-seeded 4096 bytes of part01
        assert_eq!(
            state.dl_session_bytes.load(Ordering::Relaxed),
            (payload1.len() - 4096 + payload2.len()) as u64
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_download_cancellation_preserves_partial_file() {
        let dir = std::env::temp_dir().join("strzip_test_dl_cancel");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_srv_flag = Arc::clone(&stop_srv);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_trigger = Arc::clone(&cancel_flag);

        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_srv_flag.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let cancel_in = Arc::clone(&cancel_trigger);
                std::thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let method = req.split_whitespace().next().unwrap_or("GET");
                    if method == "HEAD" {
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n",
                        );
                        return;
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n",
                    );
                    let _ = stream.write_all(&vec![0x55u8; 2048]);
                    let _ = stream.flush();
                    std::thread::sleep(Duration::from_millis(80));
                    cancel_in.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(400));
                });
            }
        });

        let urls = vec![format!("http://{}/Slow.part01.rar", addr)];
        let state = Arc::new(ProgressState::new_download("Slow".into(), 1, true));
        let res = download_all_with_cancel(&urls, &dir, 1, state, true, cancel_flag);
        stop_srv.store(true, Ordering::Relaxed);
        let _ = server.join();

        assert!(res.is_err());
        assert!(!dir.join("Slow.part01.rar").exists());
        let partial = dir.join("Slow.part01.rar.downloading");
        assert!(partial.exists());
        assert_eq!(fs::metadata(&partial).unwrap().len(), 2048);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_probe_falls_back_to_range_get_when_head_rejected() {
        let dir = std::env::temp_dir().join("strzip_test_dl_head_405");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let payload: Vec<u8> = (0..4096u32).map(|i| (i % 199) as u8).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_srv_flag = Arc::clone(&stop_srv);
        let p = payload.clone();

        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_srv_flag.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let p = p.clone();
                std::thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);
                    let mut req_bytes = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                req_bytes.extend_from_slice(&chunk[..n]);
                                if req_bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let req = String::from_utf8_lossy(&req_bytes);
                    let method = req.split_whitespace().next().unwrap_or("GET");
                    if method == "HEAD" {
                        let _ = stream.write_all(
                            b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                        return;
                    }
                    let range_hdr = req.lines().find_map(|line| {
                        let lower = line.to_ascii_lowercase();
                        lower
                            .strip_prefix("range:")
                            .and_then(|rest| rest.trim().strip_prefix("bytes="))
                            .map(|v| v.to_string())
                    });
                    if let Some(r) = range_hdr {
                        let (s_str, e_str) = r.split_once('-').unwrap_or(("0", ""));
                        let start: usize = s_str.parse().unwrap_or(0);
                        let end: usize = if e_str.is_empty() {
                            p.len() - 1
                        } else {
                            e_str.parse().unwrap_or(p.len() - 1).min(p.len() - 1)
                        };
                        let slice = &p[start..=end];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                            slice.len(),
                            start,
                            end,
                            p.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(slice);
                    } else {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            p.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(&p);
                    }
                });
            }
        });

        let urls = vec![format!("http://{}/Signed.part01.rar", addr)];
        let state = Arc::new(ProgressState::new_download("Signed".into(), 1, true));
        let paths = download_all(&urls, &dir, 1, Arc::clone(&state), true).unwrap();
        stop_srv.store(true, Ordering::Relaxed);
        let _ = server.join();

        assert_eq!(fs::read(&paths[0]).unwrap(), payload);
        assert_eq!(state.dl_total_bytes.load(Ordering::Relaxed), payload.len() as u64);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_download_survives_prolonged_network_drop_and_reconnects() {
        let dir = std::env::temp_dir().join("strzip_test_dl_net_outage");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let payload: Vec<u8> = (0..16384u32).map(|i| ((i * 7) % 251) as u8).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop_srv = Arc::new(AtomicBool::new(false));
        let stop_srv_flag = Arc::clone(&stop_srv);
        let get_attempts = Arc::new(AtomicUsize::new(0));
        let get_attempts_srv = Arc::clone(&get_attempts);
        let p = payload.clone();

        // Simulate:
        // attempt 1: sends 200 OK with first 4096 bytes then abruptly drops socket
        // attempts 2..=7 (6 consecutive drops!): immediately drops TCP socket (simulating outage)
        // attempt 8+: online again -> serves 206 Partial Content for remaining 12288 bytes
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_srv_flag.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let p = p.clone();
                let att = Arc::clone(&get_attempts_srv);
                std::thread::spawn(move || {
                    let _ = stream.set_nonblocking(false);
                    let mut req_bytes = Vec::new();
                    let mut chunk = [0u8; 1024];
                    loop {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                req_bytes.extend_from_slice(&chunk[..n]);
                                if req_bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let req = String::from_utf8_lossy(&req_bytes);
                    let method = req.split_whitespace().next().unwrap_or("GET");
                    if method == "HEAD" {
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            p.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        return;
                    }

                    let n_try = att.fetch_add(1, Ordering::Relaxed) + 1;
                    if n_try == 1 {
                        // Send partial stream then abruptly cut socket mid-transfer
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            p.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(&p[..4096]);
                        let _ = stream.flush();
                        return;
                    } else if n_try <= 7 {
                        // Simulate dead/offline connection for 6 consecutive reconnect checks
                        return;
                    }

                    let range_start = req
                        .lines()
                        .find_map(|line| {
                            let lower = line.to_ascii_lowercase();
                            lower
                                .strip_prefix("range:")
                                .and_then(|rest| rest.trim().strip_prefix("bytes="))
                                .and_then(|v| v.split('-').next())
                                .and_then(|s| s.parse::<usize>().ok())
                        })
                        .unwrap_or(0);

                    let slice = &p[range_start..];
                    let hdr = format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                        slice.len(),
                        range_start,
                        p.len() - 1,
                        p.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(slice);
                });
            }
        });

        let urls = vec![format!("http://{}/NetDrop.part01.rar", addr)];
        let state = Arc::new(ProgressState::new_download("NetDrop".into(), 1, true));
        let paths = download_all_inner(
            &urls,
            &dir,
            1,
            Arc::clone(&state),
            true,
            Arc::new(AtomicBool::new(false)),
            Some(20),
        )
        .expect("download should survive prolonged outage and resume");
        stop_srv.store(true, Ordering::Relaxed);
        let _ = server.join();

        assert!(get_attempts.load(Ordering::Relaxed) >= 8);
        assert_eq!(fs::read(&paths[0]).unwrap(), payload);
        assert_eq!(
            state.dl_bytes.load(Ordering::Relaxed),
            payload.len() as u64
        );
        assert_eq!(
            state.dl_session_bytes.load(Ordering::Relaxed),
            payload.len() as u64
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_extract_urls_from_text_sorts_dedupes_and_cleans_punctuation() {
        let messy = r#"
            Check out [part10](https://cdn.example.com/Game_(Deluxe).part10.rar)
            and duplicate https://cdn.example.com/Game_(Deluxe).part10.rar,
            plus (https://cdn.example.com/Game_(Deluxe).part02.rar),
            "https://cdn.example.com/Game_(Deluxe).part01.rar"
            ignore homepage https://cdn.example.com/
        "#;
        let urls = extract_urls_from_text(messy);
        assert_eq!(
            urls,
            vec![
                "https://cdn.example.com/Game_(Deluxe).part01.rar",
                "https://cdn.example.com/Game_(Deluxe).part02.rar",
                "https://cdn.example.com/Game_(Deluxe).part10.rar",
            ]
        );
    }

    #[test]
    fn test_looks_like_url_list_file() {
        let dir = std::env::temp_dir().join("strzip_test_url_detect");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let txt = dir.join("links.txt");
        fs::write(&txt, "# links\nhttps://example.com/a.rar\n").unwrap();
        assert!(looks_like_url_list_file(&txt));

        let no_ext = dir.join("my_links");
        fs::write(&no_ext, "https://example.com/a.part01.rar\n").unwrap();
        assert!(looks_like_url_list_file(&no_ext));

        let rar_like = dir.join("fake.bin");
        fs::write(&rar_like, b"Rar!\x1A\x07\x00binarydata").unwrap();
        assert!(!looks_like_url_list_file(&rar_like));

        let _ = fs::remove_dir_all(&dir);
    }
}
