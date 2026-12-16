use flate2::read::GzDecoder;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tar::Archive as TarArchive;
use unrar::Archive;

pub static CANCELLED: AtomicBool = AtomicBool::new(false);
pub static TUI_ACTIVE: AtomicBool = AtomicBool::new(false);
static SUPPRESS_EXIT_PAUSE: AtomicBool = AtomicBool::new(false);

/// Prevents Windows idle system sleep while keeping display sleep unaffected.
pub struct KeepAwakeGuard {
    #[cfg(windows)]
    active: bool,
}

impl KeepAwakeGuard {
    #[cfg(windows)]
    pub fn acquire() -> Self {
        use windows_sys::Win32::System::Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
        };
        let prev = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        Self { active: prev != 0 }
    }

    #[cfg(not(windows))]
    pub fn acquire() -> Self {
        Self {}
    }
}

impl Drop for KeepAwakeGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.active {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
        }
    }
}

pub fn install_signal_handler() {
    let _ = ctrlc::set_handler(move || {
        if !TUI_ACTIVE.load(Ordering::Relaxed) {
            eprintln!("\nreceived signal, cleaning up and exiting safely...");
        }
        CANCELLED.store(true, Ordering::SeqCst);
    });
}

pub fn is_cancelled() -> bool {
    CANCELLED.load(Ordering::SeqCst)
}

pub fn space_warning(dir: &Path, needed: u64) -> Option<String> {
    if needed == 0 {
        return None;
    }
    if let Ok(avail) = fs2::available_space(dir) {
        if avail < needed {
            return Some(format!(
                "warning: free space ({} MB) might be less than required size ({} MB)",
                avail / (1024 * 1024),
                needed / (1024 * 1024)
            ));
        }
    }
    None
}

#[allow(dead_code)]
pub fn check_crc(data: &[u8], exp: u32) -> bool {
    if exp == 0 {
        return true;
    }
    let mut h = crc32fast::Hasher::new();
    h.update(data);
    h.finalize() == exp
}

fn is_unsafe_component_name(s: &str) -> bool {
    if s.is_empty() || s.contains('\0') {
        return true;
    }
    #[cfg(windows)]
    {
        if s.chars().any(|c| {
            matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control()
        }) {
            return true;
        }
        let trimmed = s.trim_end_matches(['.', ' ']);
        if trimmed.is_empty() {
            return true;
        }
        let upper_stem = trimmed
            .split('.')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        if matches!(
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
        ) {
            return true;
        }
    }
    false
}

/// Zip-Slip & path traversal security protection (prevents directory traversal outside out_dir)
pub fn sanitize_entry_path(rel_path: &str) -> Option<PathBuf> {
    if rel_path.contains('\0') {
        return None;
    }
    let path = Path::new(rel_path);
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(c) => {
                let s = c.to_str()?;
                if is_unsafe_component_name(s) {
                    return None;
                }
                clean.push(c);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
            Component::CurDir => {}
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Pre-flight scan for ZIP payload verification
pub fn verify_zip(p: &Path, password: Option<&str>) -> anyhow::Result<()> {
    let f = std::fs::File::open(p)?;
    let reader = BufReader::with_capacity(256 * 1024, f);
    let mut archive = zip::ZipArchive::new(reader)?;
    let mut buf = vec![0u8; 256 * 1024];

    for i in 0..archive.len() {
        if is_cancelled() {
            anyhow::bail!("verify cancelled by user");
        }
        let mut entry = if let Some(pass) = password {
            archive.by_index_decrypt(i, pass.as_bytes())?
        } else {
            archive.by_index(i)?
        };
        let exp_crc = entry.crc32();
        let mut hasher = crc32fast::Hasher::new();

        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }

        if exp_crc != 0 && hasher.finalize() != exp_crc {
            anyhow::bail!("pre-flight verification failed for file: {}", entry.name());
        }
    }
    Ok(())
}

/// Pre-flight payload & CRC verification for RAR archives (supports multi-volume and encrypted archives)
pub fn verify_rar(p: &Path, password: Option<&str>) -> anyhow::Result<()> {
    if let Some(pass) = password {
        if pass.contains('\0') {
            anyhow::bail!("password contains invalid NUL byte");
        }
    }
    let mut open_archive = if let Some(pass) = password {
        Archive::with_password(p, pass).open_for_processing()?
    } else {
        Archive::new(p).open_for_processing()?
    };
    while let Some(header) = open_archive.read_header()? {
        if is_cancelled() {
            anyhow::bail!("verify cancelled by user");
        }
        open_archive = if header.entry().is_directory() {
            header.skip()?
        } else {
            header.test()?
        };
    }
    Ok(())
}

/// Pre-flight stream verification for .tar.gz / .tgz archives
pub fn verify_tar_gz(p: &Path) -> anyhow::Result<()> {
    let f = std::fs::File::open(p)?;
    let reader = BufReader::with_capacity(256 * 1024, f);
    let gz = GzDecoder::new(reader);
    let mut tar = TarArchive::new(gz);
    let mut buf = vec![0u8; 256 * 1024];

    for entry_res in tar.entries()? {
        if is_cancelled() {
            anyhow::bail!("verify cancelled by user");
        }
        let mut entry = entry_res?;
        while entry.read(&mut buf)? > 0 {
            if is_cancelled() {
                anyhow::bail!("verify cancelled by user");
            }
        }
    }
    Ok(())
}

pub fn verify_7z(vols: &[PathBuf], password: Option<&str>) -> anyhow::Result<()> {
    crate::sevenz::verify_7z(vols, password)
}

pub fn suppress_exit_pause() {
    SUPPRESS_EXIT_PAUSE.store(true, Ordering::SeqCst);
}

pub fn is_standalone_console() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::GetConsoleProcessList;
        let mut pids = [0u32; 2];
        let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), 2) };
        count == 1
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Spawns a fresh GUI instance completely detached from any active terminal or Windows Terminal host
/// so the launching TUI console process can exit and close its tab immediately.
pub fn spawn_detached_gui_process() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            CreateProcessW, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, PROCESS_INFORMATION,
            STARTUPINFOW,
        };

        let cmdline = format!("\"{}\" --gui", exe.display());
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
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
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
    {
        std::process::Command::new(exe).arg("--gui").spawn()?;
        Ok(())
    }
}

/// When launched directly from Windows Explorer (double-click or drag-and-drop),
/// pauses before the standalone console window closes so results/errors remain readable.
pub fn pause_if_standalone_console() {
    if SUPPRESS_EXIT_PAUSE.load(Ordering::SeqCst) {
        return;
    }
    #[cfg(windows)]
    {
        use std::io::{IsTerminal, Write};
        use windows_sys::Win32::System::Console::GetConsoleProcessList;

        if !std::io::stdin().is_terminal() {
            return;
        }
        let mut pids = [0u32; 2];
        let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), 2) };
        if count == 1 {
            print!("\nPress Enter to exit...");
            let _ = std::io::stdout().flush();
            let mut dummy = String::new();
            let _ = std::io::stdin().read_line(&mut dummy);
        }
    }
}

/// Detaches the temporary console window when a user double-clicks the .exe to open the Desktop GUI,
/// while keeping existing PowerShell/cmd/Windows Terminal sessions untouched.
pub fn detach_standalone_console_for_gui() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{
            FreeConsole, GetConsoleProcessList, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
            STD_OUTPUT_HANDLE,
        };

        let mut pids = [0u32; 2];
        let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), 2) };
        if count == 1 {
            unsafe {
                FreeConsole();
                // Clear stale console pseudo-handles left behind by FreeConsole() so any child
                // process spawned later does not inherit closed handles and render a blank terminal.
                SetStdHandle(STD_INPUT_HANDLE, 0);
                SetStdHandle(STD_OUTPUT_HANDLE, 0);
                SetStdHandle(STD_ERROR_HANDLE, 0);
            }
        }
    }
}

/// Ensures standard input/output/error handles are bound to a live Windows console when launching
/// the interactive terminal mode (e.g., after switching from a detached GUI process).
pub fn ensure_interactive_console_attached(title: &str) {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, GetFileType, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_CHAR,
            FILE_TYPE_UNKNOWN, OPEN_EXISTING,
        };
        use windows_sys::Win32::System::Console::{
            AllocConsole, GetConsoleMode, GetConsoleWindow, GetStdHandle, SetConsoleTitleW,
            SetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        };

        unsafe {
            if GetConsoleWindow() == 0 {
                let _ = AllocConsole();
            }

            let needs_repair = |std_id: STD_HANDLE| -> bool {
                let h = GetStdHandle(std_id);
                if h == 0 || h == INVALID_HANDLE_VALUE {
                    return true;
                }
                let ftype = GetFileType(h);
                if ftype == FILE_TYPE_UNKNOWN {
                    return true;
                }
                if ftype == FILE_TYPE_CHAR {
                    let mut mode = 0u32;
                    return GetConsoleMode(h, &mut mode) == 0;
                }
                false
            };

            if needs_repair(STD_INPUT_HANDLE) {
                let conin: Vec<u16> = OsStr::new("CONIN$\0").encode_wide().collect();
                let h_in = CreateFileW(
                    conin.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    0,
                );
                if h_in != 0 && h_in != INVALID_HANDLE_VALUE {
                    SetStdHandle(STD_INPUT_HANDLE, h_in);
                }
            }

            if needs_repair(STD_OUTPUT_HANDLE) || needs_repair(STD_ERROR_HANDLE) {
                let conout: Vec<u16> = OsStr::new("CONOUT$\0").encode_wide().collect();
                let h_out = CreateFileW(
                    conout.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    0,
                );
                if h_out != 0 && h_out != INVALID_HANDLE_VALUE {
                    if needs_repair(STD_OUTPUT_HANDLE) {
                        SetStdHandle(STD_OUTPUT_HANDLE, h_out);
                    }
                    if needs_repair(STD_ERROR_HANDLE) {
                        SetStdHandle(STD_ERROR_HANDLE, h_out);
                    }
                }
            }

            let title_w: Vec<u16> = OsStr::new(title).encode_wide().chain(Some(0)).collect();
            let _ = SetConsoleTitleW(title_w.as_ptr());
        }
    }
    #[cfg(not(windows))]
    let _ = title;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_entry_path_blocks_traversal_and_unsafe() {
        assert_eq!(
            sanitize_entry_path("dir/sub/file.bin"),
            Some(PathBuf::from("dir").join("sub").join("file.bin"))
        );
        assert_eq!(sanitize_entry_path("../evil.txt"), None);
        assert_eq!(sanitize_entry_path("a/../../evil.txt"), None);
        assert_eq!(sanitize_entry_path("/etc/passwd"), None);
        assert_eq!(sanitize_entry_path("file\0name.txt"), None);
        #[cfg(windows)]
        {
            assert_eq!(sanitize_entry_path(r"C:\Windows\win.ini"), None);
            assert_eq!(sanitize_entry_path("foo:ads"), None);
            assert_eq!(sanitize_entry_path("dir/CON.txt"), None);
        }
    }
}
