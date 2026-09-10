use crate::journal::{Journal, JournalFlusher};
use crate::safety::{is_cancelled, sanitize_entry_path};
use crate::truncate::SparsePuncher;
use crate::ui::ProgressState;
use flate2::read::GzDecoder;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tar::Archive as TarArchive;
use zip::ZipArchive;

pub fn extract_zip_single(
    p: &Path,
    out_dir: &Path,
    password: Option<&str>,
    _chunk_sz: u64,
    j: &mut Journal,
    state: &ProgressState,
    keep: bool,
) -> anyhow::Result<()> {
    let f = File::open(p)?;
    let mut zip = ZipArchive::new(f)?;
    let total_entries = zip.len();

    let puncher = if !keep {
        SparsePuncher::open(p).ok()
    } else {
        None
    };

    let flusher = JournalFlusher::start();
    let mut last_save = Instant::now();

    for i in 0..total_entries {
        if is_cancelled() {
            flusher.queue(j);
            anyhow::bail!("extraction cancelled by user");
        }

        let mut entry = if let Some(pass) = password {
            zip.by_index_decrypt(i, pass.as_bytes())?
        } else {
            zip.by_index(i)?
        };

        let name = entry.name().to_string();
        if name.ends_with('/') || name.ends_with('\\') {
            if let Some(clean_dir) = sanitize_entry_path(&name) {
                fs::create_dir_all(out_dir.join(clean_dir))?;
            }
            continue;
        }

        if j.is_done(&name) {
            continue;
        }

        let clean_rel = match sanitize_entry_path(&name) {
            Some(path) => path,
            None => {
                state.add_log(&format!("skipped unsafe zip-slip entry: {}", name));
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

        let mut out_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&out_path)?;

        let mut buf = vec![0u8; 64 * 1024];
        let mut hasher = crc32fast::Hasher::new();

        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out_file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            state.inc_bytes(n as u64);
        }

        let _ = out_file.sync_data();

        if exp_crc != 0 && hasher.finalize() != exp_crc {
            anyhow::bail!("crc check failed for file: {}", name);
        }

        drop(entry);

        j.mark_done(&name);
        state.inc_file_count();
        state.add_log(&format!("extracted: {}", name));

        // punch sparse hole
        if let Some(ref pnr) = puncher {
            if compressed_sz > 0 {
                if let Ok(true) = pnr.punch(data_start, compressed_sz) {
                    state.add_reclaimed(compressed_sz);
                    j.add_trunc(compressed_sz);
                }
            }
        }

        if last_save.elapsed() >= Duration::from_secs(2) || i == total_entries - 1 {
            flusher.queue(j);
            last_save = Instant::now();
        }
    }

    flusher.queue(j);
    flusher.finish();

    drop(zip);
    drop(puncher);

    if !keep && p.exists() {
        if let Ok(meta) = fs::metadata(p) {
            state.add_reclaimed(meta.len());
        }
        let _ = fs::remove_file(p);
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

        if !vol.exists() {
            continue;
        }

        let res = extract_zip_single(vol, out_dir, password, 0, j, state, true);
        if let Err(e) = res {
            state.add_log(&format!("error extracting volume {:?}: {}", vol.file_name().unwrap_or_default(), e));
            return Err(e);
        }

        if !keep && idx < vols.len() - 1 {
            if let Ok(meta) = fs::metadata(vol) {
                state.add_reclaimed(meta.len());
            }
            if fs::remove_file(vol).is_ok() {
                j.add_deleted_vol(vol);
                j.save()?;
            }
        }
    }

    if !keep {
        if let Some(last) = vols.last() {
            if last.exists() {
                if let Ok(meta) = fs::metadata(last) {
                    state.add_reclaimed(meta.len());
                }
                let _ = fs::remove_file(last);
            }
        }
    }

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
    let gz = GzDecoder::new(f);
    let mut tar = TarArchive::new(gz);

    for entry in tar.entries()? {
        if is_cancelled() {
            j.save()?;
            anyhow::bail!("extraction cancelled");
        }

        let mut entry = entry?;
        let path = entry.path()?.to_path_buf();
        let name = path.to_string_lossy().to_string();

        if j.is_done(&name) {
            continue;
        }

        let sz = entry.size();
        entry.unpack_in(out_dir)?;
        j.mark_done(&name);

        state.inc_bytes(sz);
        state.inc_file_count();
        state.add_log(&format!("extracted: {}", name));
    }

    j.save()?;
    if !keep && p.exists() {
        if let Ok(meta) = fs::metadata(p) {
            state.add_reclaimed(meta.len());
        }
        let _ = fs::remove_file(p);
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
        assert!(reclaimed > 0, "No space was reclaimed during extraction");

        assert!(!zip_path.exists(), "Archive file was not deleted");

        // cleanup
        let _ = journal.cleanup();
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
