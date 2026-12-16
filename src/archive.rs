use crate::journal::{Journal, JournalFlusher};
use crate::safety::{is_cancelled, sanitize_entry_path};
use crate::truncate::SparsePuncher;
use crate::ui::ProgressState;
use flate2::read::GzDecoder;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tar::Archive as TarArchive;
use zip::ZipArchive;

const IO_BUF_SIZE: usize = 256 * 1024;

pub fn extract_zip_single(
    p: &Path,
    out_dir: &Path,
    password: Option<&str>,
    _chunk_sz: u64,
    j: &mut Journal,
    state: &ProgressState,
    keep: bool,
) -> anyhow::Result<()> {
    extract_zip_single_scoped(p, out_dir, password, j, state, keep, None)
}

fn extract_zip_single_scoped(
    p: &Path,
    out_dir: &Path,
    password: Option<&str>,
    j: &mut Journal,
    state: &ProgressState,
    keep: bool,
    key_prefix: Option<&str>,
) -> anyhow::Result<()> {
    let f = File::open(p)?;
    let reader = BufReader::with_capacity(IO_BUF_SIZE, f);
    let mut zip = ZipArchive::new(reader)?;
    let total_entries = zip.len();

    let puncher = if !keep {
        SparsePuncher::open(p).ok()
    } else {
        None
    };

    let flusher = JournalFlusher::start();
    let mut last_save = Instant::now();
    let mut buf = vec![0u8; IO_BUF_SIZE];

    for i in 0..total_entries {
        if is_cancelled() {
            flusher.finish();
            j.save()?;
            anyhow::bail!("extraction cancelled by user");
        }

        let mut entry = if let Some(pass) = password {
            zip.by_index_decrypt(i, pass.as_bytes())?
        } else {
            zip.by_index(i)?
        };

        let name = entry.name().to_string();
        if name.ends_with('/') || name.ends_with('\\') {
            match sanitize_entry_path(&name) {
                Some(clean_dir) => fs::create_dir_all(out_dir.join(clean_dir))?,
                None if !state.no_log => {
                    state.add_log(&format!("skipped unsafe zip-slip dir: {}", name));
                }
                None => {}
            }
            continue;
        }

        let journal_key = match key_prefix {
            Some(prefix) => format!("{}::{}", prefix, name),
            None => name.clone(),
        };

        if j.is_done(&journal_key) {
            continue;
        }

        let clean_rel = match sanitize_entry_path(&name) {
            Some(path) => path,
            None => {
                if !state.no_log {
                    state.add_log(&format!("skipped unsafe zip-slip entry: {}", name));
                }
                continue;
            }
        };

        let out_path = out_dir.join(&clean_rel);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let exp_crc = entry.crc32();
        let data_start = entry.data_start();
        let compressed_sz = entry.compressed_size();

        let out_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&out_path)?;
        let mut writer = BufWriter::with_capacity(IO_BUF_SIZE, out_file);
        let mut hasher = crc32fast::Hasher::new();

        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            state.inc_bytes(n as u64);
        }

        writer.flush()?;
        let out_file = writer
            .into_inner()
            .map_err(|e| anyhow::anyhow!("flush failed for {}: {}", name, e.error()))?;
        out_file.sync_data()?;

        if exp_crc != 0 && hasher.finalize() != exp_crc {
            anyhow::bail!("crc check failed for file: {}", name);
        }

        drop(entry);

        j.mark_done(&journal_key);
        state.inc_file_count();
        if !state.no_log {
            state.add_log(&format!("extracted: {}", name));
        }

        // punch sparse hole
        if let Some(ref pnr) = puncher {
            if compressed_sz > 0 {
                if let Ok(true) = pnr.punch(data_start, compressed_sz) {
                    state.add_reclaimed(compressed_sz);
                    j.add_trunc(compressed_sz);
                }
            }
        }

        if last_save.elapsed() >= Duration::from_secs(2) || i + 1 == total_entries {
            flusher.queue(j);
            last_save = Instant::now();
        }
    }

    flusher.queue(j);
    flusher.finish();

    drop(zip);
    drop(puncher);

    if !keep && p.exists() {
        let sz = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        if fs::remove_file(p).is_ok() {
            state.add_reclaimed(sz.saturating_sub(j.truncated));
        }
    }

    Ok(())
}

pub fn extract_zip_multi(
    vols: &[PathBuf],
    out_dir: &Path,
    password: Option<&str>,
    j: &mut Journal,
    state: &ProgressState,
    keep: bool,
) -> anyhow::Result<()> {
    for (idx, vol) in vols.iter().enumerate() {
        if is_cancelled() {
            j.save()?;
            anyhow::bail!("extraction cancelled");
        }

        if j.is_vol_deleted(vol) || !vol.exists() {
            continue;
        }

        let vol_name = vol
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("vol")
            .to_string();

        let res = extract_zip_single_scoped(
            vol,
            out_dir,
            password,
            j,
            state,
            true,
            Some(&vol_name),
        );
        if let Err(e) = res {
            let lower = vol_name.to_ascii_lowercase();
            let err_msg = if lower.contains(".z0") || lower.contains(".zip.0") {
                format!(
                    "error extracting volume {} ({}). Note: multi-disk split ZIPs (.z01/.zip.001) are not supported by the ZIP backend; re-pack as .partXX.rar or standalone ZIPs",
                    vol_name, e
                )
            } else {
                format!("error extracting volume {}: {}", vol_name, e)
            };
            state.add_log(&err_msg);
            anyhow::bail!("{}", err_msg);
        }

        if !keep && idx < vols.len() - 1 {
            let sz = fs::metadata(vol).map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(vol).is_ok() {
                state.add_reclaimed(sz);
                j.add_deleted_vol(vol);
                j.save()?;
            }
        }
    }

    if !keep {
        if let Some(last) = vols.last() {
            if last.exists() {
                let sz = fs::metadata(last).map(|m| m.len()).unwrap_or(0);
                if fs::remove_file(last).is_ok() {
                    state.add_reclaimed(sz);
                    j.add_deleted_vol(last);
                }
            }
        }
    }

    j.save()?;
    Ok(())
}

pub fn extract_tar_gz(
    p: &Path,
    out_dir: &Path,
    j: &mut Journal,
    state: &ProgressState,
    keep: bool,
) -> anyhow::Result<()> {
    let f = File::open(p)?;
    let reader = BufReader::with_capacity(IO_BUF_SIZE, f);
    let gz = GzDecoder::new(reader);
    let mut tar = TarArchive::new(gz);

    for entry in tar.entries()? {
        if is_cancelled() {
            j.save()?;
            anyhow::bail!("extraction cancelled");
        }

        let mut entry = entry?;
        let path = entry.path()?.to_path_buf();
        let name = path.to_string_lossy().to_string();

        if sanitize_entry_path(&name).is_none() {
            if !state.no_log {
                state.add_log(&format!("skipped unsafe tar entry: {}", name));
            }
            continue;
        }

        if j.is_done(&name) {
            continue;
        }

        let sz = entry.size();
        let unpacked = entry.unpack_in(out_dir)?;
        if !unpacked {
            if !state.no_log {
                state.add_log(&format!("skipped tar entry outside destination: {}", name));
            }
            continue;
        }

        j.mark_done(&name);
        state.inc_bytes(sz);
        state.inc_file_count();
        if !state.no_log {
            state.add_log(&format!("extracted: {}", name));
        }
    }

    j.save()?;
    if !keep && p.exists() {
        let sz = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        if fs::remove_file(p).is_ok() {
            state.add_reclaimed(sz.saturating_sub(j.truncated));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    #[test]
    fn test_extract_zip_single_sparse() {
        let temp_dir = std::env::temp_dir().join("strzip_test_sparse_zip");
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let zip_path = temp_dir.join("test_archive.zip");
        let out_dir = temp_dir.join("out");
        fs::create_dir_all(&out_dir).unwrap();

        {
            let file = File::create(&zip_path).unwrap();
            let mut writer = ZipWriter::new(file);
            let options = SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);

            for i in 1..=3 {
                writer.start_file(format!("file_{}.txt", i), options).unwrap();
                let payload = format!("Hello from file {}! ", i).repeat(10000);
                writer.write_all(payload.as_bytes()).unwrap();
            }
            writer.finish().unwrap();
        }

        let total_sz = fs::metadata(&zip_path).unwrap().len();
        let state = ProgressState::new("test_archive.zip".into(), "ZIP".into(), total_sz, true);
        let mut journal = Journal::new(&zip_path).unwrap();

        let res = extract_zip_single(
            &zip_path,
            &out_dir,
            None,
            0,
            &mut journal,
            &state,
            false,
        );
        assert!(res.is_ok(), "Extraction failed: {:?}", res.err());

        for i in 1..=3 {
            let extracted_file = out_dir.join(format!("file_{}.txt", i));
            assert!(extracted_file.exists(), "Extracted file does not exist");
            let content = fs::read_to_string(&extracted_file).unwrap();
            let expected = format!("Hello from file {}! ", i).repeat(10000);
            assert_eq!(content, expected);
        }

        let reclaimed = state.reclaimed_bytes.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            reclaimed > 0 && reclaimed <= total_sz,
            "Reclaimed bytes ({}) should be > 0 and <= archive size ({})",
            reclaimed,
            total_sz
        );

        assert!(!zip_path.exists(), "Archive file was not deleted");

        // cleanup
        let _ = journal.cleanup();
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
