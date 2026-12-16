use regex::Regex;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn basename_patterns() -> &'static [Regex] {
    static PATS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATS.get_or_init(|| {
        [
            r"(?i)^(.*)\.part\d+\.rar$",
            r"(?i)^(.*)\.rar\.part\d+$",
            r"(?i)^(.*)\.zip\.\d+$",
            r"(?i)^(.*)\.rar\.\d+$",
            r"(?i)^(.*)\.7z\.\d+$",
            r"(?i)^(.*)\.zip\.z\d+$",
            r"(?i)^(.*)\.tar\.gz$",
            r"(?i)^(.*)\.tar\.bz2$",
            r"(?i)^(.*)\.tar\.xz$",
            r"(?i)^(.*)\.tgz$",
            r"(?i)^(.*)\.tbz2$",
            r"(?i)^(.*)\.txz$",
            r"(?i)^(.*)\.tar$",
            r"(?i)^(.*)\.gz$",
            r"(?i)^(.*)\.rar$",
            r"(?i)^(.*)\.zip$",
            r"(?i)^(.*)\.7z$",
            r"(?i)^(.*)\.z\d+$",
            r"(?i)^(.*)\.r\d+$",
            r"(?i)^(.*)\.s\d+$",
            r"(?i)^(.*)\.\d+$",
        ]
        .iter()
        .filter_map(|p| Regex::new(p).ok())
        .collect()
    })
}

/// Strip a single archive or multi-volume extension cleanly without eating version/year numbers.
pub fn robust_basename_split(name: &str) -> String {
    for re in basename_patterns() {
        if let Some(caps) = re.captures(name) {
            if let Some(mat) = caps.get(1) {
                let s = mat.as_str();
                if !s.is_empty() {
                    return s.to_string();
                }
            }
        }
    }
    name.to_string()
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Str(String),
    Num(u64),
}

fn digits_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\d+)").expect("valid digits regex"))
}

// Natural sort helper
pub fn natural_sort_key(p: &Path) -> Vec<Part> {
    let fname = p
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_lowercase();
    let re = digits_regex();
    let mut res = Vec::new();
    let mut last = 0;

    for m in re.find_iter(&fname) {
        if m.start() > last {
            res.push(Part::Str(fname[last..m.start()].to_string()));
        }
        if let Ok(n) = m.as_str().parse::<u64>() {
            res.push(Part::Num(n));
        } else {
            res.push(Part::Str(m.as_str().to_string()));
        }
        last = m.end();
    }

    if last < fname.len() {
        res.push(Part::Str(fname[last..].to_string()));
    }

    res
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VolumeFamily {
    RarPart,
    RarOld,
    RarSplitNum,
    ZipSplitZ,
    ZipSplitNum,
    SevenZipSplit,
    Single,
}

fn detect_volume_family(fname: &str) -> VolumeFamily {
    static RE_RAR_PART: OnceLock<Regex> = OnceLock::new();
    static RE_RAR_SPLIT: OnceLock<Regex> = OnceLock::new();
    static RE_RAR_OLD_EXT: OnceLock<Regex> = OnceLock::new();
    static RE_ZIP_SPLIT_Z: OnceLock<Regex> = OnceLock::new();
    static RE_ZIP_SPLIT_NUM: OnceLock<Regex> = OnceLock::new();
    static RE_7Z_SPLIT: OnceLock<Regex> = OnceLock::new();

    let lower = fname.to_ascii_lowercase();
    if lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".tar.bz2")
        || lower.ends_with(".tbz2")
        || lower.ends_with(".tar.xz")
        || lower.ends_with(".txz")
        || lower.ends_with(".tar")
    {
        return VolumeFamily::Single;
    }

    let re_rar_part =
        RE_RAR_PART.get_or_init(|| Regex::new(r"(?i)\.part\d+\.rar$").expect("valid regex"));
    if re_rar_part.is_match(fname) {
        return VolumeFamily::RarPart;
    }

    let re_rar_split =
        RE_RAR_SPLIT.get_or_init(|| Regex::new(r"(?i)\.rar\.\d+$").expect("valid regex"));
    if re_rar_split.is_match(fname) {
        return VolumeFamily::RarSplitNum;
    }

    let re_rar_old =
        RE_RAR_OLD_EXT.get_or_init(|| Regex::new(r"(?i)\.(r\d+|s\d+)$").expect("valid regex"));
    if lower.ends_with(".rar") || re_rar_old.is_match(fname) {
        return VolumeFamily::RarOld;
    }

    let re_zip_num =
        RE_ZIP_SPLIT_NUM.get_or_init(|| Regex::new(r"(?i)\.zip\.\d+$").expect("valid regex"));
    if re_zip_num.is_match(fname) {
        return VolumeFamily::ZipSplitNum;
    }

    let re_zip_z =
        RE_ZIP_SPLIT_Z.get_or_init(|| Regex::new(r"(?i)\.z\d+$").expect("valid regex"));
    if lower.ends_with(".zip") || re_zip_z.is_match(fname) {
        return VolumeFamily::ZipSplitZ;
    }

    let re_7z = RE_7Z_SPLIT.get_or_init(|| Regex::new(r"(?i)\.7z\.\d+$").expect("valid regex"));
    if re_7z.is_match(fname) {
        return VolumeFamily::SevenZipSplit;
    }

    VolumeFamily::Single
}

fn old_rar_sort_key(p: &Path) -> (u8, Vec<Part>) {
    let lower = p
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let rank = if lower.ends_with(".rar") {
        0
    } else if lower
        .rsplit('.')
        .next()
        .is_some_and(|ext| ext.starts_with('r') && ext[1..].chars().all(|c| c.is_ascii_digit()))
    {
        1
    } else {
        2
    };
    (rank, natural_sort_key(p))
}

/// Discover sibling volume files belonging strictly to the same archive format family.
pub fn discover_volumes(p: &Path) -> std::io::Result<Vec<PathBuf>> {
    let dir = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let fname = p.file_name().and_then(OsStr::to_str).unwrap_or("");
    let family = detect_volume_family(fname);

    if family == VolumeFamily::Single {
        return Ok(vec![p.to_path_buf()]);
    }

    let base = robust_basename_split(fname);
    let esc = regex::escape(&base);

    let pats: Vec<String> = match family {
        VolumeFamily::RarPart => vec![format!(r"(?i)^{}\.part\d+\.rar$", esc)],
        VolumeFamily::RarOld => vec![
            format!(r"(?i)^{}\.rar$", esc),
            format!(r"(?i)^{}\.r\d+$", esc),
            format!(r"(?i)^{}\.s\d+$", esc),
        ],
        VolumeFamily::RarSplitNum => vec![format!(r"(?i)^{}\.rar\.\d+$", esc)],
        VolumeFamily::ZipSplitZ => vec![
            format!(r"(?i)^{}\.z\d+$", esc),
            format!(r"(?i)^{}\.zip$", esc),
        ],
        VolumeFamily::ZipSplitNum => vec![format!(r"(?i)^{}\.zip\.\d+$", esc)],
        VolumeFamily::SevenZipSplit => vec![format!(r"(?i)^{}\.7z\.\d+$", esc)],
        VolumeFamily::Single => unreachable!(),
    };

    let regexes: Vec<Regex> = pats.iter().filter_map(|x| Regex::new(x).ok()).collect();
    let mut vols = Vec::new();

    if dir.is_dir() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                if let Some(f) = path.file_name().and_then(OsStr::to_str) {
                    if regexes.iter().any(|re| re.is_match(f)) {
                        vols.push(path);
                    }
                }
            }
        }
    }

    if family == VolumeFamily::RarOld {
        vols.sort_by_cached_key(|a| old_rar_sort_key(a));
    } else {
        vols.sort_by_cached_key(|a| natural_sort_key(a));
    }

    if vols.is_empty() {
        vols.push(p.to_path_buf());
    }

    Ok(vols)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_robust_basename_split_preserves_versions_and_years() {
        assert_eq!(
            robust_basename_split("Game.2024.part01.rar"),
            "Game.2024"
        );
        assert_eq!(robust_basename_split("Game.v1.0.zip"), "Game.v1.0");
        assert_eq!(robust_basename_split("Game.zip.001"), "Game");
        assert_eq!(robust_basename_split("archive.tgz"), "archive");
        assert_eq!(robust_basename_split("archive.tar.gz"), "archive");
        assert_eq!(robust_basename_split("Game.7z.001"), "Game");
    }

    #[test]
    fn test_discover_volumes_isolates_formats_and_orders_old_rar() {
        let dir = std::env::temp_dir().join("strzip_test_vol_discovery");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(dir.join("Game.rar"), b"r").unwrap();
        fs::write(dir.join("Game.r00"), b"0").unwrap();
        fs::write(dir.join("Game.r01"), b"1").unwrap();
        fs::write(dir.join("Game.zip"), b"z").unwrap();
        fs::write(dir.join("Game.part01.rar"), b"p1").unwrap();
        fs::write(dir.join("Game.part02.rar"), b"p2").unwrap();

        let old_vols = discover_volumes(&dir.join("Game.rar")).unwrap();
        let old_names: Vec<_> = old_vols
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(old_names, vec!["Game.rar", "Game.r00", "Game.r01"]);

        let part_vols = discover_volumes(&dir.join("Game.part01.rar")).unwrap();
        let part_names: Vec<_> = part_vols
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(part_names, vec!["Game.part01.rar", "Game.part02.rar"]);

        let zip_vols = discover_volumes(&dir.join("Game.zip")).unwrap();
        let zip_names: Vec<_> = zip_vols
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(zip_names, vec!["Game.zip"]);

        let _ = fs::remove_dir_all(&dir);
    }
}
