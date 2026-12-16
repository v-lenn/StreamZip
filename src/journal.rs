use crate::safety::TUI_ACTIVE;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Sender};
use std::thread::{self, JoinHandle};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Journal {
    pub archive_path: PathBuf,
    pub journal_file: PathBuf,
    pub orig_size: u64,
    pub hash: String,
    pub extracted: HashSet<String>,
    pub truncated: u64,
    pub deleted_vols: Vec<String>,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

impl Journal {
    pub fn get_jpath(p: &Path) -> PathBuf {
        let parent = p
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("archive");
        parent.join(format!(".streamzip_journal_{}.json", name))
    }

    pub fn get_hash(p: &Path) -> std::io::Result<String> {
        if !p.exists() {
            return Ok("none".to_string());
        }
        let meta = std::fs::metadata(p)?;
        let sz = meta.len();
        let mut buf = vec![0u8; 4096];
        let mut f = File::open(p)?;
        let tail_pos = sz.saturating_sub(4096);
        f.seek(SeekFrom::Start(tail_pos))?;
        let n = f.read(&mut buf)?;

        let mut crc = crc32fast::Hasher::new();
        crc.update(&sz.to_le_bytes());
        crc.update(&buf[..n]);
        Ok(format!("{:x}", crc.finalize()))
    }

    pub fn new(p: &Path) -> anyhow::Result<Self> {
        let jfile = Self::get_jpath(p);
        let orig_size = if p.exists() {
            std::fs::metadata(p)?.len()
        } else {
            0
        };
        let hash = Self::get_hash(p).unwrap_or_default();

        let j = Self {
            archive_path: p.to_path_buf(),
            journal_file: jfile,
            orig_size,
            hash,
            extracted: HashSet::new(),
            truncated: 0,
            deleted_vols: Vec::new(),
            timestamp: chrono::Utc::now(),
        };

        j.save()?;
        Ok(j)
    }

    pub fn load_or_create(p: &Path) -> anyhow::Result<Self> {
        let jpath = Self::get_jpath(p);
        if jpath.exists() {
            if let Ok(raw) = std::fs::read_to_string(&jpath) {
                if let Ok(mut j) = serde_json::from_str::<Journal>(&raw) {
                    j.journal_file = jpath.clone();
                    if p.exists() {
                        if j.truncated > 0 {
                            // Sparse hole punching alters tail bytes on NTFS; validate total size instead.
                            let cur_size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                            if j.orig_size > 0 && cur_size != j.orig_size {
                                if !TUI_ACTIVE.load(Ordering::Relaxed) {
                                    eprintln!(
                                        "warning: source archive size changed since last session! resetting journal."
                                    );
                                }
                                return Self::new(p);
                            }
                        } else {
                            let current_hash = Self::get_hash(p).unwrap_or_default();
                            if !j.hash.is_empty() && j.hash != current_hash && j.hash != "none" {
                                if !TUI_ACTIVE.load(Ordering::Relaxed) {
                                    eprintln!(
                                        "warning: source archive changed since last session! resetting journal."
                                    );
                                }
                                return Self::new(p);
                            }
                        }
                    }
                    return Ok(j);
                }
            }
        }
        Self::new(p)
    }

    pub fn is_done(&self, rel: &str) -> bool {
        self.extracted.contains(rel)
    }

    pub fn mark_done(&mut self, rel: &str) {
        self.extracted.insert(rel.to_string());
    }

    pub fn add_trunc(&mut self, bytes: u64) {
        self.truncated += bytes;
    }

    pub fn add_deleted_vol(&mut self, vol: &Path) {
        if let Some(s) = vol.file_name().and_then(|x| x.to_str()) {
            let s = s.to_string();
            if !self.deleted_vols.contains(&s) {
                self.deleted_vols.push(s);
            }
        }
    }

    pub fn is_vol_deleted(&self, vol: &Path) -> bool {
        vol.file_name()
            .and_then(|x| x.to_str())
            .is_some_and(|s| self.deleted_vols.iter().any(|d| d == s))
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let tmp_path = PathBuf::from(format!("{}.tmp", self.journal_file.display()));
        {
            let f = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp_path)?;
            let mut writer = BufWriter::new(f);
            serde_json::to_writer_pretty(&mut writer, self)?;
            writer.flush()?;
            let file = writer
                .into_inner()
                .map_err(|e| anyhow::anyhow!("journal flush failed: {}", e.error()))?;
            file.sync_all()?;
        }
        match std::fs::rename(&tmp_path, &self.journal_file) {
            Ok(()) => Ok(()),
            Err(e) => {
                if self.journal_file.exists() {
                    let _ = std::fs::remove_file(&self.journal_file);
                    std::fs::rename(&tmp_path, &self.journal_file)?;
                    Ok(())
                } else {
                    Err(e.into())
                }
            }
        }
    }

    pub fn cleanup(&self) -> std::io::Result<()> {
        if self.journal_file.exists() {
            std::fs::remove_file(&self.journal_file)?;
        }
        let tmp_path = PathBuf::from(format!("{}.tmp", self.journal_file.display()));
        if tmp_path.exists() {
            let _ = std::fs::remove_file(&tmp_path);
        }
        Ok(())
    }
}

pub struct JournalFlusher {
    tx: Option<Sender<Journal>>,
    handle: Option<JoinHandle<()>>,
}

impl JournalFlusher {
    pub fn start() -> Self {
        let (tx, rx) = channel::<Journal>();
        let handle = thread::spawn(move || {
            while let Ok(j) = rx.recv() {
                let _ = j.save();
            }
        });

        Self {
            tx: Some(tx),
            handle: Some(handle),
        }
    }

    pub fn queue(&self, j: &Journal) {
        if let Some(ref tx) = self.tx {
            let _ = tx.send(j.clone());
        }
    }

    pub fn finish(mut self) {
        drop(self.tx.take());
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for JournalFlusher {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_journal_preserves_progress_after_sparse_truncation() {
        let dir = std::env::temp_dir().join("strzip_test_journal_sparse");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let archive = dir.join("sample.zip");
        fs::write(&archive, vec![0xABu8; 8192]).unwrap();

        let mut j = Journal::new(&archive).unwrap();
        j.mark_done("entry1.bin");
        j.add_trunc(4096);
        j.save().unwrap();

        // Simulate sparse punching changing tail bytes while keeping file size constant
        let mut data = fs::read(&archive).unwrap();
        for b in &mut data[4096..] {
            *b = 0;
        }
        fs::write(&archive, &data).unwrap();

        let loaded = Journal::load_or_create(&archive).unwrap();
        assert!(loaded.is_done("entry1.bin"));
        assert_eq!(loaded.truncated, 4096);

        let _ = fs::remove_dir_all(&dir);
    }
}
