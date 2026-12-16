use crate::journal::{Journal, JournalFlusher};
use crate::safety::{is_cancelled, sanitize_entry_path};
use crate::ui::ProgressState;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::c_int;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

struct VolumeTracker {
    vols: Vec<PathBuf>,
    names_lower: Vec<String>,
    deleted: Vec<bool>,
    active_idx: usize,
    first_undeleted_idx: usize,
    pending_journal_vols: Vec<PathBuf>,
}

impl VolumeTracker {
    fn with_start(vols: &[PathBuf], first_idx: usize) -> Self {
        let names_lower = vols
            .iter()
            .map(|p| {
                p.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase()
            })
            .collect();
        let active_idx = first_idx;
        let mut deleted = vec![false; vols.len()];
        for (i, v) in vols.iter().enumerate() {
            if i < first_idx || !v.exists() {
                deleted[i] = true;
            }
        }
        Self {
            vols: vols.to_vec(),
            names_lower,
            deleted,
            active_idx,
            first_undeleted_idx: first_idx,
            pending_journal_vols: Vec::new(),
        }
    }

    fn new(vols: &[PathBuf]) -> Self {
        Self::with_start(vols, 0)
    }

    fn advance_to_path_str(&mut self, raw_path: &str) {
        let fname_lower = raw_path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if fname_lower.is_empty() {
            return;
        }
        if let Some(idx) = self.names_lower.iter().position(|n| n == &fname_lower) {
            if idx > self.active_idx {
                self.active_idx = idx;
            }
        }
    }

    fn has_pending_prior(&self, keep: bool) -> bool {
        !keep && self.first_undeleted_idx < self.active_idx.min(self.vols.len())
    }

    fn reclaim_prior_volumes(&mut self, state: &ProgressState, keep: bool) -> bool {
        if keep {
            return false;
        }
        let mut any_deleted = false;
        let limit = self.active_idx.min(self.vols.len());
        let mut next_undeleted = limit;

        for idx in self.first_undeleted_idx..limit {
            if self.deleted[idx] {
                continue;
            }
            let vol = &self.vols[idx];
            if vol.exists() {
                let sz = fs::metadata(vol).map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(vol).is_ok() {
                    self.deleted[idx] = true;
                    state.add_reclaimed(sz);
                    self.pending_journal_vols.push(vol.clone());
                    any_deleted = true;
                    if !state.no_log {
                        let name = vol
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("volume");
                        state.add_log(&format!(
                            "reclaimed volume: {} ({:.2} MB)",
                            name,
                            sz as f64 / 1_048_576.0
                        ));
                    }
                } else if idx < next_undeleted {
                    next_undeleted = idx;
                }
            } else {
                self.deleted[idx] = true;
            }
        }

        self.first_undeleted_idx = next_undeleted;
        any_deleted
    }

    fn flush_journal_vols(&mut self, j: &mut Journal) -> bool {
        if self.pending_journal_vols.is_empty() {
            return false;
        }
        for vol in self.pending_journal_vols.drain(..) {
            j.add_deleted_vol(&vol);
        }
        true
    }

    fn reclaim_before_active(
        &mut self,
        j: &mut Journal,
        state: &ProgressState,
        keep: bool,
    ) -> bool {
        let deleted_now = self.reclaim_prior_volumes(state, keep);
        let flushed = self.flush_journal_vols(j);
        deleted_now || flushed
    }

    fn reclaim_all_remaining(&mut self, j: &mut Journal, state: &ProgressState, keep: bool) {
        if keep {
            return;
        }
        for idx in 0..self.vols.len() {
            if self.deleted[idx] {
                continue;
            }
            let vol = &self.vols[idx];
            if vol.exists() {
                let sz = fs::metadata(vol).map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(vol).is_ok() {
                    self.deleted[idx] = true;
                    state.add_reclaimed(sz);
                    j.add_deleted_vol(vol);
                }
            } else {
                self.deleted[idx] = true;
            }
        }
    }
}

const RECLAIM_RETRY_CHUNK_INTERVAL: u16 = 512;

struct RarCallbackState {
    tracker: VolumeTracker,
    password: Option<String>,
    state: *const ProgressState,
    keep: bool,
    reclaim_retry_countdown: u16,
    tracking_extract: bool,
    current_entry_streamed: u64,
}

unsafe impl Send for RarCallbackState {}

struct RarHandle(NonNull<unrar_sys::Handle>);

impl Drop for RarHandle {
    fn drop(&mut self) {
        unsafe {
            unrar_sys::RARCloseArchive(self.0.as_ptr() as *const _);
        }
    }
}

struct RarSession {
    // Handle must be dropped before cb_state so RARCloseArchive never sees a dangling UserData pointer.
    handle: RarHandle,
    cb_state: Pin<Box<RarCallbackState>>,
    is_solid: bool,
}

#[cfg(windows)]
fn to_wide_nul(p: &Path) -> anyhow::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut v: Vec<u16> = p.as_os_str().encode_wide().collect();
    if v.contains(&0) {
        anyhow::bail!("path contains invalid NUL character");
    }
    v.push(0);
    Ok(v)
}

#[cfg(windows)]
#[allow(clippy::unnecessary_cast)]
fn from_wide_slice(buf: &[unrar_sys::WCHAR]) -> PathBuf {
    use std::os::windows::ffi::OsStringExt;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let u16_buf: Vec<u16> = buf[..len].iter().map(|&c| c as u16).collect();
    PathBuf::from(std::ffi::OsString::from_wide(&u16_buf))
}

#[cfg(not(windows))]
fn from_wide_slice(buf: &[unrar_sys::WCHAR]) -> PathBuf {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s: String = buf[..len]
        .iter()
        .filter_map(|&c| char::from_u32(c as u32))
        .collect();
    PathBuf::from(s)
}

#[allow(clippy::unnecessary_cast)]
unsafe fn str_from_wide_ptr(ptr: *const unrar_sys::WCHAR, max_len: usize) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let slice = std::slice::from_raw_parts(ptr, max_len);
    let len = slice.iter().position(|&c| c == 0).unwrap_or(max_len);
    let u16s: Vec<u16> = slice[..len].iter().map(|&c| c as u16).collect();
    String::from_utf16_lossy(&u16s)
}

unsafe fn str_from_ansi_ptr(ptr: *const std::os::raw::c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

fn handle_volume_change(
    cb: &mut RarCallbackState,
    next_path: &str,
    p2: unrar_sys::LPARAM,
) -> c_int {
    if p2 == unrar_sys::RAR_VOL_ASK {
        return -1;
    }
    cb.tracker.advance_to_path_str(next_path);
    cb.reclaim_retry_countdown = 0;
    if cb.tracker.has_pending_prior(cb.keep) && !cb.state.is_null() {
        let state = unsafe { &*cb.state };
        cb.tracker.reclaim_prior_volumes(state, cb.keep);
    }
    1
}

extern "C" fn rar_callback(
    msg: unrar_sys::UINT,
    user_data: unrar_sys::LPARAM,
    p1: unrar_sys::LPARAM,
    p2: unrar_sys::LPARAM,
) -> c_int {
    if user_data == 0 {
        return 0;
    }
    let cb = unsafe { &mut *(user_data as *mut RarCallbackState) };

    match msg {
        unrar_sys::UCM_CHANGEVOLUMEW => {
            let next_path = unsafe { str_from_wide_ptr(p1 as *const unrar_sys::WCHAR, 2048) };
            handle_volume_change(cb, &next_path, p2)
        }
        unrar_sys::UCM_CHANGEVOLUME => {
            let next_path = unsafe { str_from_ansi_ptr(p1 as *const std::os::raw::c_char) };
            handle_volume_change(cb, &next_path, p2)
        }
        unrar_sys::UCM_PROCESSDATA => {
            if is_cancelled() {
                return -1;
            }
            if cb.tracker.has_pending_prior(cb.keep) && !cb.state.is_null() {
                if cb.reclaim_retry_countdown == 0 {
                    let state = unsafe { &*cb.state };
                    cb.tracker.reclaim_prior_volumes(state, cb.keep);
                    if cb.tracker.has_pending_prior(cb.keep) {
                        cb.reclaim_retry_countdown = RECLAIM_RETRY_CHUNK_INTERVAL;
                    }
                } else {
                    cb.reclaim_retry_countdown -= 1;
                }
            }
            if cb.tracking_extract && p2 > 0 {
                let bytes = p2 as u64;
                cb.current_entry_streamed += bytes;
                unsafe {
                    (*cb.state).inc_bytes(bytes);
                }
            }
            0
        }
        unrar_sys::UCM_NEEDPASSWORDW => {
            let Some(ref pass) = cb.password else {
                return -1;
            };
            let max_chars = p2 as usize;
            if p1 == 0 || max_chars == 0 {
                return -1;
            }
            let dst = unsafe { std::slice::from_raw_parts_mut(p1 as *mut unrar_sys::WCHAR, max_chars) };
            let mut written = 0usize;
            for unit in pass.encode_utf16() {
                if written + 1 >= max_chars {
                    break;
                }
                dst[written] = unit as unrar_sys::WCHAR;
                written += 1;
            }
            dst[written] = 0;
            1
        }
        unrar_sys::UCM_NEEDPASSWORD => {
            let Some(ref pass) = cb.password else {
                return -1;
            };
            let max_bytes = p2 as usize;
            if p1 == 0 || max_bytes == 0 {
                return -1;
            }
            let dst = unsafe {
                std::slice::from_raw_parts_mut(p1 as *mut std::os::raw::c_char, max_bytes)
            };
            let bytes = pass.as_bytes();
            let copy_len = bytes.len().min(max_bytes - 1);
            for (i, &b) in bytes[..copy_len].iter().enumerate() {
                dst[i] = b as std::os::raw::c_char;
            }
            dst[copy_len] = 0;
            1
        }
        _ => 0,
    }
}

fn rar_code_message(code: c_int) -> &'static str {
    match code {
        unrar_sys::ERAR_END_ARCHIVE => "end of archive",
        unrar_sys::ERAR_NO_MEMORY => "not enough memory",
        unrar_sys::ERAR_BAD_DATA => "corrupt RAR data or CRC mismatch",
        unrar_sys::ERAR_BAD_ARCHIVE => "not a valid RAR archive",
        unrar_sys::ERAR_UNKNOWN_FORMAT => "unknown RAR archive format",
        unrar_sys::ERAR_EOPEN => "cannot open RAR archive or missing volume",
        unrar_sys::ERAR_ECREATE => "cannot create output file",
        unrar_sys::ERAR_ECLOSE => "cannot close RAR archive",
        unrar_sys::ERAR_EREAD => "RAR read error",
        unrar_sys::ERAR_EWRITE => "RAR write error",
        unrar_sys::ERAR_SMALL_BUF => "buffer too small",
        unrar_sys::ERAR_MISSING_PASSWORD => "archive requires a password",
        unrar_sys::ERAR_EREFERENCE => "missing reference record",
        unrar_sys::ERAR_BAD_PASSWORD => "incorrect archive password",
        _ => "unrar error",
    }
}

impl RarSession {
    fn open(
        first: &Path,
        vols: &[PathBuf],
        first_idx: usize,
        password: Option<&str>,
        state: &ProgressState,
        keep: bool,
    ) -> anyhow::Result<Self> {
        if let Some(pass) = password {
            if pass.contains('\0') {
                anyhow::bail!("password contains invalid NUL byte");
            }
        }

        let mut cb_state = Box::pin(RarCallbackState {
            tracker: VolumeTracker::with_start(vols, first_idx),
            password: password.map(|s| s.to_string()),
            state: state as *const ProgressState,
            keep,
            reclaim_retry_countdown: 0,
            tracking_extract: false,
            current_entry_streamed: 0,
        });

        let user_data_ptr = (&mut *cb_state as *mut RarCallbackState) as unrar_sys::LPARAM;

        #[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
        let (handle_ptr, open_res, flags) = {
            #[cfg(windows)]
            let wide_path = to_wide_nul(first)?;
            #[cfg(not(windows))]
            let wide_path: Vec<unrar_sys::WCHAR> = {
                let s = first.to_string_lossy();
                let mut v: Vec<unrar_sys::WCHAR> = s.chars().map(|c| c as unrar_sys::WCHAR).collect();
                v.push(0);
                v
            };

            let mut data = unrar_sys::OpenArchiveDataEx::new(
                wide_path.as_ptr() as *const _,
                unrar_sys::RAR_OM_EXTRACT,
            );
            data.callback = Some(rar_callback);
            data.user_data = user_data_ptr;
            let h = unsafe { unrar_sys::RAROpenArchiveEx(&mut data as *mut _) };
            (h, data.open_result as c_int, data.flags)
        };

        #[cfg(any(target_os = "linux", target_os = "netbsd"))]
        let (handle_ptr, open_res, flags) = {
            let c_path = CString::new(first.as_os_str().as_encoded_bytes())
                .map_err(|_| anyhow::anyhow!("archive path contains invalid NUL byte"))?;
            let mut data =
                unrar_sys::OpenArchiveDataEx::new(c_path.as_ptr(), unrar_sys::RAR_OM_EXTRACT);
            data.callback = Some(rar_callback);
            data.user_data = user_data_ptr;
            let h = unsafe { unrar_sys::RAROpenArchiveEx(&mut data as *mut _) };
            (h, data.open_result as c_int, data.flags)
        };

        let Some(non_null) = NonNull::new(handle_ptr as *mut unrar_sys::Handle) else {
            anyhow::bail!("failed to open RAR archive ({})", rar_code_message(open_res));
        };
        let handle = RarHandle(non_null);

        if open_res != unrar_sys::ERAR_SUCCESS {
            anyhow::bail!("failed to open RAR archive ({})", rar_code_message(open_res));
        }

        if let Some(pass) = password {
            let cpw = CString::new(pass)
                .map_err(|_| anyhow::anyhow!("password contains invalid NUL byte"))?;
            unsafe {
                unrar_sys::RARSetPassword(handle.0.as_ptr(), cpw.as_ptr());
            }
        }

        Ok(Self {
            handle,
            cb_state,
            is_solid: (flags & unrar_sys::ROADF_SOLID) != 0,
        })
    }

    fn read_header(&mut self) -> anyhow::Result<Option<unrar_sys::HeaderDataEx>> {
        let mut header = unrar_sys::HeaderDataEx::default();
        let rc = unsafe {
            unrar_sys::RARReadHeaderEx(self.handle.0.as_ptr(), &mut header as *mut _)
        };
        match rc {
            unrar_sys::ERAR_SUCCESS => {
                let arc_path = header_archive_path(&header);
                self.cb_state
                    .tracker
                    .advance_to_path_str(&arc_path.to_string_lossy());
                Ok(Some(header))
            }
            unrar_sys::ERAR_END_ARCHIVE => Ok(None),
            code => {
                if is_cancelled() {
                    anyhow::bail!("extraction cancelled");
                }
                anyhow::bail!("failed reading RAR header ({})", rar_code_message(code));
            }
        }
    }

    fn skip_entry(&mut self) -> anyhow::Result<()> {
        self.cb_state.tracking_extract = false;
        self.cb_state.current_entry_streamed = 0;
        let rc = unsafe {
            unrar_sys::RARProcessFile(
                self.handle.0.as_ptr(),
                unrar_sys::RAR_SKIP,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if rc != unrar_sys::ERAR_SUCCESS {
            if is_cancelled() {
                anyhow::bail!("extraction cancelled");
            }
            anyhow::bail!("failed skipping RAR entry ({})", rar_code_message(rc));
        }
        Ok(())
    }

    fn extract_entry_to(&mut self, dest: &Path) -> anyhow::Result<u64> {
        self.cb_state.tracking_extract = true;
        self.cb_state.current_entry_streamed = 0;

        #[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
        let rc = {
            #[cfg(windows)]
            let wide_dest = to_wide_nul(dest)?;
            #[cfg(not(windows))]
            let wide_dest: Vec<unrar_sys::WCHAR> = {
                let s = dest.to_string_lossy();
                let mut v: Vec<unrar_sys::WCHAR> =
                    s.chars().map(|c| c as unrar_sys::WCHAR).collect();
                v.push(0);
                v
            };
            unsafe {
                unrar_sys::RARProcessFileW(
                    self.handle.0.as_ptr(),
                    unrar_sys::RAR_EXTRACT,
                    std::ptr::null(),
                    wide_dest.as_ptr() as *const _,
                )
            }
        };

        #[cfg(any(target_os = "linux", target_os = "netbsd"))]
        let rc = {
            let c_dest = CString::new(dest.as_os_str().as_encoded_bytes())
                .map_err(|_| anyhow::anyhow!("destination path contains invalid NUL byte"))?;
            unsafe {
                unrar_sys::RARProcessFile(
                    self.handle.0.as_ptr(),
                    unrar_sys::RAR_EXTRACT,
                    std::ptr::null(),
                    c_dest.as_ptr(),
                )
            }
        };

        self.cb_state.tracking_extract = false;
        let streamed = self.cb_state.current_entry_streamed;

        if rc != unrar_sys::ERAR_SUCCESS {
            if is_cancelled() {
                anyhow::bail!("extraction cancelled");
            }
            anyhow::bail!("failed extracting RAR entry ({})", rar_code_message(rc));
        }
        Ok(streamed)
    }
}

fn header_entry_filename(h: &unrar_sys::HeaderDataEx) -> PathBuf {
    #[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
    {
        from_wide_slice(&h.filename_w)
    }
    #[cfg(any(target_os = "linux", target_os = "netbsd"))]
    {
        let s = unsafe { str_from_ansi_ptr(h.filename.as_ptr()) };
        PathBuf::from(s)
    }
}

fn header_archive_path(h: &unrar_sys::HeaderDataEx) -> PathBuf {
    #[cfg(not(any(target_os = "linux", target_os = "netbsd")))]
    {
        from_wide_slice(&h.archive_name_w)
    }
    #[cfg(any(target_os = "linux", target_os = "netbsd"))]
    {
        let s = unsafe { str_from_ansi_ptr(h.archive_name.as_ptr()) };
        PathBuf::from(s)
    }
}

fn header_unpacked_size(h: &unrar_sys::HeaderDataEx) -> u64 {
    ((h.unp_size_high as u64) << 32) | (h.unp_size as u64)
}

pub fn extract_rar(
    vols: &[PathBuf],
    out_dir: &Path,
    password: Option<&str>,
    j: &mut Journal,
    state: &ProgressState,
    keep: bool,
) -> anyhow::Result<()> {
    if vols.is_empty() {
        anyhow::bail!("no rar volume specified");
    }

    let first_idx = match vols
        .iter()
        .position(|v| !j.is_vol_deleted(v) && v.exists())
    {
        Some(idx) => idx,
        None => {
            if !j.extracted.is_empty() {
                return Ok(());
            }
            anyhow::bail!("no rar volume files found on disk");
        }
    };

    let mut session = RarSession::open(&vols[first_idx], vols, first_idx, password, state, keep)?;
    if first_idx > 0 && session.is_solid {
        anyhow::bail!(
            "cannot resume solid RAR after earlier volumes were reclaimed; restart from the complete archive"
        );
    }
    if session.is_solid && vols.len() > 1 && !keep && !state.no_log {
        state.add_log("solid multi-part RAR: reclaiming consumed volumes on-the-fly");
    }

    let flusher = JournalFlusher::start();
    let mut last_save = Instant::now();

    while let Some(header) = session.read_header()? {
        if is_cancelled() {
            flusher.finish();
            j.save()?;
            anyhow::bail!("extraction cancelled");
        }

        // Reclaim any prior volumes if RARReadHeaderEx itself crossed a volume boundary
        if session.cb_state.tracker.reclaim_before_active(j, state, keep) {
            flusher.queue(j);
            last_save = Instant::now();
        }

        let is_dir = (header.flags & unrar_sys::RHDF_DIRECTORY) != 0;
        let name = header_entry_filename(&header).to_string_lossy().to_string();
        let sz = header_unpacked_size(&header);

        let clean_rel = match sanitize_entry_path(&name) {
            Some(path) => path,
            None => {
                if !state.no_log {
                    state.add_log(&format!("skipped unsafe rar entry: {}", name));
                }
                session.skip_entry()?;
                continue;
            }
        };

        if is_dir {
            fs::create_dir_all(out_dir.join(&clean_rel))?;
            session.skip_entry()?;
            continue;
        }

        if j.is_done(&name) {
            session.skip_entry()?;
            if session.cb_state.tracker.reclaim_before_active(j, state, keep) {
                flusher.queue(j);
                last_save = Instant::now();
            }
            continue;
        }

        if first_idx > 0 && (header.flags & unrar_sys::RHDF_SPLITBEFORE) != 0 {
            anyhow::bail!(
                "cannot resume '{}' cleanly because it began in an earlier reclaimed volume; restart from the complete archive",
                name
            );
        }

        let dest = out_dir.join(&clean_rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }

        let streamed = match session.extract_entry_to(&dest) {
            Ok(s) => s,
            Err(e) => {
                session.cb_state.tracker.flush_journal_vols(j);
                flusher.finish();
                let _ = j.save();
                return Err(e);
            }
        };
        if streamed == 0 && sz > 0 {
            state.inc_bytes(sz);
        }
        j.mark_done(&name);

        // Delete any volumes that unrar closed & advanced past while extracting this entry
        let reclaimed_now = session.cb_state.tracker.reclaim_before_active(j, state, keep);

        state.inc_file_count();
        if !state.no_log {
            state.add_log(&format!("extracted: {}", name));
        }

        if reclaimed_now || last_save.elapsed() >= Duration::from_secs(2) {
            flusher.queue(j);
            last_save = Instant::now();
        }
    }

    flusher.queue(j);
    flusher.finish();

    // Extract tracker before dropping session so handle closes before deleting the final volume
    let mut tracker = std::mem::replace(&mut session.cb_state.tracker, VolumeTracker::new(&[]));
    drop(session);

    tracker.reclaim_all_remaining(j, state, keep);
    j.save()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn test_volume_tracker_reclaims_only_prior_volumes_safely() {
        let dir = std::env::temp_dir().join("strzip_test_rar_vol_reclaim");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let v1 = dir.join("Game.part01.rar");
        let v2 = dir.join("Game.part02.rar");
        let v3 = dir.join("Game.part03.rar");
        fs::write(&v1, vec![1u8; 1024]).unwrap();
        fs::write(&v2, vec![2u8; 2048]).unwrap();
        fs::write(&v3, vec![3u8; 512]).unwrap();

        let vols = vec![v1.clone(), v2.clone(), v3.clone()];
        let state = ProgressState::new("Game.part01.rar".into(), "RAR".into(), 3584, true);
        let mut journal = Journal::new(&v1).unwrap();
        let mut tracker = VolumeTracker::new(&vols);

        // Still on volume 0: nothing deleted
        assert!(!tracker.reclaim_before_active(&mut journal, &state, false));
        assert!(v1.exists() && v2.exists() && v3.exists());

        // Transitioned across v1 -> v2 -> v3 while extracting a split file
        tracker.advance_to_path_str(r"\\?\C:\Temp\Game.part02.rar");
        tracker.advance_to_path_str("Game.part03.rar");
        assert!(tracker.reclaim_before_active(&mut journal, &state, false));

        // v1 and v2 deleted, v3 (still active) preserved
        assert!(!v1.exists());
        assert!(!v2.exists());
        assert!(v3.exists());
        assert_eq!(state.reclaimed_bytes.load(Ordering::Relaxed), 3072);
        assert!(journal.is_vol_deleted(&v1));
        assert!(journal.is_vol_deleted(&v2));
        assert!(!journal.is_vol_deleted(&v3));

        // Final cleanup deletes v3
        tracker.reclaim_all_remaining(&mut journal, &state, false);
        assert!(!v3.exists());
        assert_eq!(state.reclaimed_bytes.load(Ordering::Relaxed), 3584);

        let _ = journal.cleanup();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_volume_tracker_respects_keep_flag() {
        let dir = std::env::temp_dir().join("strzip_test_rar_vol_keep");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let v1 = dir.join("Game.part01.rar");
        let v2 = dir.join("Game.part02.rar");
        fs::write(&v1, b"111").unwrap();
        fs::write(&v2, b"222").unwrap();

        let vols = vec![v1.clone(), v2.clone()];
        let state = ProgressState::new("Game.part01.rar".into(), "RAR".into(), 6, true);
        let mut journal = Journal::new(&v1).unwrap();
        let mut tracker = VolumeTracker::new(&vols);

        tracker.advance_to_path_str("Game.part02.rar");
        assert!(!tracker.reclaim_before_active(&mut journal, &state, true));
        tracker.reclaim_all_remaining(&mut journal, &state, true);
        assert!(v1.exists() && v2.exists());
        assert_eq!(state.reclaimed_bytes.load(Ordering::Relaxed), 0);

        let _ = journal.cleanup();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_volume_tracker_callback_reclaims_mid_file_and_flushes_journal() {
        let dir = std::env::temp_dir().join("strzip_test_rar_mid_file_reclaim");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let v1 = dir.join("Pack.part01.rar");
        let v2 = dir.join("Pack.part02.rar");
        let v3 = dir.join("Pack.part03.rar");
        fs::write(&v1, vec![1u8; 512]).unwrap();
        fs::write(&v2, vec![2u8; 1024]).unwrap();
        fs::write(&v3, vec![3u8; 256]).unwrap();

        let vols = vec![v1.clone(), v2.clone(), v3.clone()];
        let state = ProgressState::new("Pack.part01.rar".into(), "RAR".into(), 1792, true);
        let mut journal = Journal::new(&v1).unwrap();
        let mut tracker = VolumeTracker::new(&vols);

        // Simulate UCM_CHANGEVOLUMEW firing mid-file when moving from v1 -> v2
        assert!(!tracker.has_pending_prior(false));
        tracker.advance_to_path_str("Pack.part02.rar");
        assert!(tracker.has_pending_prior(false));
        assert!(tracker.reclaim_prior_volumes(&state, false));
        assert!(!tracker.has_pending_prior(false));
        assert!(!v1.exists());
        assert!(v2.exists());
        assert_eq!(state.reclaimed_bytes.load(Ordering::Relaxed), 512);

        // Simulate UCM_CHANGEVOLUMEW moving v2 -> v3, then flushing pending journal entries
        tracker.advance_to_path_str("Pack.part03.rar");
        assert!(tracker.reclaim_prior_volumes(&state, false));
        assert!(!v2.exists());
        assert!(v3.exists());
        assert_eq!(state.reclaimed_bytes.load(Ordering::Relaxed), 1536);

        assert!(tracker.flush_journal_vols(&mut journal));
        assert!(journal.is_vol_deleted(&v1));
        assert!(journal.is_vol_deleted(&v2));
        assert!(!journal.is_vol_deleted(&v3));

        let _ = journal.cleanup();
        let _ = fs::remove_dir_all(&dir);
    }
}
