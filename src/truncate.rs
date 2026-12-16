use std::fs::{File, OpenOptions};
use std::path::Path;

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;

pub struct SparsePuncher {
    #[cfg(windows)]
    file: File,
}

impl SparsePuncher {
    #[cfg(windows)]
    pub fn open(p: &Path) -> std::io::Result<Self> {
        let file = OpenOptions::new().write(true).open(p)?;
        let handle = file.as_raw_handle() as _;
        let mut ret_bytes = 0u32;

        // Mark file as sparse; fail if filesystem (e.g. FAT32/exFAT) does not support sparse files.
        let res = unsafe {
            windows_sys::Win32::System::IO::DeviceIoControl(
                handle,
                windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                &mut ret_bytes,
                std::ptr::null_mut(),
            )
        };
        if res == 0 {
            return Err(std::io::Error::last_os_error());
        }

        Ok(Self { file })
    }

    #[cfg(not(windows))]
    pub fn open(_p: &Path) -> std::io::Result<Self> {
        Ok(Self {})
    }

    // Zero out sectors to reclaim sparse clusters on NTFS
    #[cfg(windows)]
    pub fn punch(&self, off: u64, len: u64) -> std::io::Result<bool> {
        if len == 0 {
            return Ok(false);
        }

        let end = off.checked_add(len).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "sparse punch range overflow")
        })?;
        let file_offset = i64::try_from(off).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "sparse offset exceeds i64")
        })?;
        let beyond_final_zero = i64::try_from(end).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "sparse end exceeds i64")
        })?;

        let handle = self.file.as_raw_handle() as _;
        let mut ret_bytes = 0u32;

        let info = windows_sys::Win32::System::Ioctl::FILE_ZERO_DATA_INFORMATION {
            FileOffset: file_offset,
            BeyondFinalZero: beyond_final_zero,
        };

        let res = unsafe {
            windows_sys::Win32::System::IO::DeviceIoControl(
                handle,
                windows_sys::Win32::System::Ioctl::FSCTL_SET_ZERO_DATA,
                &info as *const _ as *const _,
                std::mem::size_of::<windows_sys::Win32::System::Ioctl::FILE_ZERO_DATA_INFORMATION>()
                    as u32,
                std::ptr::null_mut(),
                0,
                &mut ret_bytes,
                std::ptr::null_mut(),
            )
        };

        if res == 0 {
            return Err(std::io::Error::last_os_error());
        }

        Ok(true)
    }

    #[cfg(not(windows))]
    pub fn punch(&self, _off: u64, _len: u64) -> std::io::Result<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_sparse_puncher() {
        let temp_dir = std::env::temp_dir();
        let test_file = temp_dir.join("strzip_sparse_test.bin");

        {
            let mut f = File::create(&test_file).unwrap();
            let data = vec![0xAAu8; 1024 * 1024];
            f.write_all(&data).unwrap();
        }

        let puncher = SparsePuncher::open(&test_file).unwrap();
        let res = puncher.punch(0, 512 * 1024);
        assert!(res.is_ok());
        assert!(puncher.punch(u64::MAX - 10, 100).is_err());

        drop(puncher);
        let _ = std::fs::remove_file(&test_file);
    }
}
