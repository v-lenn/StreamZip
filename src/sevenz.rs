use crate::journal::{Journal, JournalFlusher};
use crate::safety::{is_cancelled, sanitize_entry_path};
use crate::ui::ProgressState;
use sevenz_rust2::{ArchiveReader, Password};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const IO_BUF_SIZE: usize = 256 * 1024;

#[derive(Debug, Clone)]
struct VolumeSegment {
    path: PathBuf,
    start: u64,
    len: u64,
}

/// Virtual `Read + Seek` stream over concatenated split `.7z` volumes (`.7z.001`, `.7z.002`, ...),
/// keeping only one OS file handle open at a time.
pub struct MultiVolumeReader {
    segments: Vec<VolumeSegment>,
    total_len: u64,
    pos: u64,
    active_idx: Option<usize>,
    active_file: Option<File>,
}

impl MultiVolumeReader {
    pub fn open(vols: &[PathBuf]) -> io::Result<Self> {
        if vols.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "no 7z volumes specified",
            ));
        }

        let mut segments = Vec::with_capacity(vols.len());
        let mut cursor = 0u64;
        for path in vols {
            let meta = fs::metadata(path)?;
            let len = meta.len();
            segments.push(VolumeSegment {
                path: path.clone(),
                start: cursor,
                len,
            });
            cursor = cursor.checked_add(len).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "combined archive size overflow")
            })?;
        }

        Ok(Self {
            segments,
            total_len: cursor,
            pos: 0,
            active_idx: None,
            active_file: None,
        })
    }

    fn locate_segment(&self, offset: u64) -> Option<usize> {
        if offset >= self.total_len {
            return None;
        }
        let idx = self
            .segments
            .partition_point(|seg| seg.start <= offset)
            .saturating_sub(1);
        let seg = &self.segments[idx];
        if offset >= seg.start && offset < seg.start + seg.len {
            Some(idx)
        } else {
            // Skip any zero-length trailing segment cleanly
            self.segments
                .iter()
                .position(|s| offset >= s.start && offset < s.start + s.len)
        }
    }

    fn ensure_segment_handle(&mut self, idx: usize) -> io::Result<&mut File> {
        if self.active_idx != Some(idx) {
            let file = File::open(&self.segments[idx].path)?;
            self.active_file = Some(file);
            self.active_idx = Some(idx);
        }
        Ok(self.active_file.as_mut().expect("active file initialized"))
    }
}

impl Read for MultiVolumeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.total_len {
            return Ok(0);
        }

        let Some(idx) = self.locate_segment(self.pos) else {
            return Ok(0);
        };

        let seg_start = self.segments[idx].start;
        let seg_len = self.segments[idx].len;
        let inner_offset = self.pos - seg_start;
        let remaining_in_seg = (seg_len - inner_offset) as usize;
        let to_read = buf.len().min(remaining_in_seg);

        let file = self.ensure_segment_handle(idx)?;
        file.seek(SeekFrom::Start(inner_offset))?;
        let n = file.read(&mut buf[..to_read])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for MultiVolumeReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new_pos: i128 = match pos {
            SeekFrom::Start(off) => off as i128,
            SeekFrom::End(off) => self.total_len as i128 + off as i128,
            SeekFrom::Current(off) => self.pos as i128 + off as i128,
        };
        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot seek before start of archive",
            ));
        }
        self.pos = u64::try_from(new_pos).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "seek position overflow")
        })?;
        Ok(self.pos)
    }
}

fn make_7z_password(password: Option<&str>) -> Password {
    match password {
        Some(p) if !p.is_empty() => Password::from(p),
        _ => Password::empty(),
    }
}

pub fn verify_7z(vols: &[PathBuf], password: Option<&str>) -> anyhow::Result<()> {
    let reader = BufReader::with_capacity(IO_BUF_SIZE, MultiVolumeReader::open(vols)?);
    let pass = make_7z_password(password);
    let mut archive = ArchiveReader::new(reader, pass)
        .map_err(|e| anyhow::anyhow!("failed to open 7z archive: {}", e))?;
    let mut buf = vec![0u8; IO_BUF_SIZE];
    let mut cancelled = false;

    archive
        .for_each_entries(|entry, entry_reader| {
            if is_cancelled() {
                cancelled = true;
                return Ok(false);
            }
            if entry.is_directory() {
                return Ok(true);
            }
            loop {
                if is_cancelled() {
                    cancelled = true;
                    return Ok(false);
                }
                let n = entry_reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
            }
            Ok(true)
        })
        .map_err(|e| anyhow::anyhow!("7z verification failed: {}", e))?;

    if cancelled {
        anyhow::bail!("verify cancelled by user");
    }
    Ok(())
}

pub fn extract_7z(
    vols: &[PathBuf],
    out_dir: &Path,
    password: Option<&str>,
    j: &mut Journal,
    state: &ProgressState,
    keep: bool,
) -> anyhow::Result<()> {
    let reader = BufReader::with_capacity(IO_BUF_SIZE, MultiVolumeReader::open(vols)?);
    let pass = make_7z_password(password);
    let mut archive = ArchiveReader::new(reader, pass)
        .map_err(|e| anyhow::anyhow!("failed to open 7z archive: {}", e))?;

    let flusher = JournalFlusher::start();
    let mut last_save = Instant::now();
    let mut buf = vec![0u8; IO_BUF_SIZE];
    let mut cancelled = false;

    archive
        .for_each_entries(|entry, entry_reader| {
            if is_cancelled() {
                cancelled = true;
                return Ok(false);
            }

            let name = entry.name().to_string();
            let clean_rel = match sanitize_entry_path(&name) {
                Some(path) => path,
                None => {
                    if !state.no_log {
                        state.add_log(&format!("skipped unsafe 7z entry: {}", name));
                    }
                    // Drain entry stream so solid block decoder advances cleanly
                    let _ = io::copy(entry_reader, &mut io::sink());
                    return Ok(true);
                }
            };

            if entry.is_directory() {
                fs::create_dir_all(out_dir.join(&clean_rel))?;
                return Ok(true);
            }

            if j.is_done(&name) {
                // Drain entry stream so solid block decoder stays aligned
                let _ = io::copy(entry_reader, &mut io::sink());
                return Ok(true);
            }

            let out_path = out_dir.join(&clean_rel);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }

            let out_file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&out_path)?;
            let mut writer = BufWriter::with_capacity(IO_BUF_SIZE, out_file);

            loop {
                if is_cancelled() {
                    let _ = writer.flush();
                    cancelled = true;
                    return Ok(false);
                }
                let n = entry_reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                writer.write_all(&buf[..n])?;
                state.inc_bytes(n as u64);
            }

            writer.flush()?;
            let inner = writer.into_inner().map_err(|e| e.into_error())?;
            inner.sync_data()?;

            j.mark_done(&name);
            state.inc_file_count();
            if !state.no_log {
                state.add_log(&format!("extracted: {}", name));
            }

            if last_save.elapsed() >= Duration::from_secs(2) {
                flusher.queue(j);
                last_save = Instant::now();
            }

            Ok(true)
        })
        .map_err(|e| anyhow::anyhow!("7z extraction failed: {}", e))?;

    if cancelled || is_cancelled() {
        flusher.finish();
        j.save()?;
        anyhow::bail!("extraction cancelled");
    }

    flusher.queue(j);
    flusher.finish();
    drop(archive);

    if !keep {
        for vol in vols {
            if vol.exists() {
                let sz = fs::metadata(vol).map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(vol).is_ok() {
                    state.add_reclaimed(sz);
                }
            }
        }
    }

    j.save()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sevenz_rust2::ArchiveWriter;

    #[test]
    fn test_multi_volume_reader_seek_and_read() {
        let dir = std::env::temp_dir().join("strzip_test_mv_reader");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let p1 = dir.join("arc.7z.001");
        let p2 = dir.join("arc.7z.002");
        let p3 = dir.join("arc.7z.003");
        fs::write(&p1, b"ABCDEF").unwrap();
        fs::write(&p2, b"GHIJ").unwrap();
        fs::write(&p3, b"KLMNOP").unwrap();

        let mut mv = MultiVolumeReader::open(&[p1, p2, p3]).unwrap();
        let mut out = Vec::new();
        mv.read_to_end(&mut out).unwrap();
        assert_eq!(&out, b"ABCDEFGHIJKLMNOP");

        mv.seek(SeekFrom::Start(4)).unwrap();
        let mut slice = [0u8; 7];
        mv.read_exact(&mut slice).unwrap();
        assert_eq!(&slice, b"EFGHIJK");

        mv.seek(SeekFrom::End(-4)).unwrap();
        let mut tail = [0u8; 4];
        mv.read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"MNOP");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_extract_and_verify_split_7z_volumes() {
        let dir = std::env::temp_dir().join("strzip_test_split_7z");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let src_dir = dir.join("src");
        let out_dir = dir.join("out");
        fs::create_dir_all(src_dir.join("sub")).unwrap();
        fs::create_dir_all(&out_dir).unwrap();

        let payload1 = "Hello StreamZip 7z payload! ".repeat(1500);
        let payload2 = "Second file inside split 7z archive! ".repeat(800);
        fs::write(src_dir.join("a.txt"), &payload1).unwrap();
        fs::write(src_dir.join("sub").join("b.txt"), &payload2).unwrap();

        let full_7z = dir.join("full.7z");
        {
            let mut writer = ArchiveWriter::create(&full_7z).unwrap();
            writer.push_source_path(&src_dir, |_| true).unwrap();
            writer.finish().unwrap();
        }

        // Split into .7z.001 and .7z.002 across the raw byte stream
        let all_bytes = fs::read(&full_7z).unwrap();
        assert!(all_bytes.len() > 64);
        let split_at = all_bytes.len() / 2;
        let v1 = dir.join("Game.7z.001");
        let v2 = dir.join("Game.7z.002");
        fs::write(&v1, &all_bytes[..split_at]).unwrap();
        fs::write(&v2, &all_bytes[split_at..]).unwrap();

        let vols = crate::volume::discover_volumes(&v1).unwrap();
        assert_eq!(vols, vec![v1.clone(), v2.clone()]);

        verify_7z(&vols, None).unwrap();

        let state = ProgressState::new("Game.7z.001".into(), "7Z".into(), all_bytes.len() as u64, true);
        let mut journal = Journal::new(&v1).unwrap();
        extract_7z(&vols, &out_dir, None, &mut journal, &state, false).unwrap();

        assert_eq!(fs::read_to_string(out_dir.join("a.txt")).unwrap(), payload1);
        assert_eq!(
            fs::read_to_string(out_dir.join("sub").join("b.txt")).unwrap(),
            payload2
        );
        assert!(!v1.exists() && !v2.exists());
        assert!(state.reclaimed_bytes.load(std::sync::atomic::Ordering::Relaxed) > 0);

        let _ = journal.cleanup();
        let _ = fs::remove_dir_all(&dir);
    }
}
