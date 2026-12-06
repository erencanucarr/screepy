use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

pub const SOURCE: &str = "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0";

pub const DET: &str = "ch_PP-OCRv5_det_mobile.onnx";

pub struct Asset {
    pub name: &'static str,
    pub path: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

pub const ASSETS: [Asset; 5] = [
    Asset {
        name: DET,
        path: "onnx/PP-OCRv5/det/ch_PP-OCRv5_det_mobile.onnx",
        sha256: "4d97c44a20d30a81aad087d6a396b08f786c4635742afc391f6621f5c6ae78ae",
        size: 4_819_576,
    },
    Asset {
        name: "ch_PP-OCRv5_rec_mobile.onnx",
        path: "onnx/PP-OCRv5/rec/ch_PP-OCRv5_rec_mobile.onnx",
        sha256: "5825fc7ebf84ae7a412be049820b4d86d77620f204a041697b0494669b1742c5",
        size: 16_631_306,
    },
    Asset {
        name: "ppocrv5_dict.txt",
        path: "paddle/PP-OCRv5/rec/ch_PP-OCRv5_rec_mobile/ppocrv5_dict.txt",
        sha256: "d1979e9f794c464c0d2e0b70a7fe14dd978e9dc644c0e71f14158cdf8342af1b",
        size: 74_012,
    },
    Asset {
        name: "korean_PP-OCRv5_rec_mobile.onnx",
        path: "onnx/PP-OCRv5/rec/korean_PP-OCRv5_rec_mobile.onnx",
        sha256: "cd6e2ea50f6943ca7271eb8c56a877a5a90720b7047fe9c41a2e541a25773c9b",
        size: 13_488_748,
    },
    Asset {
        name: "ppocrv5_korean_dict.txt",
        path: "paddle/PP-OCRv5/rec/korean_PP-OCRv5_rec_mobile/ppocrv5_korean_dict.txt",
        sha256: "a88071c68c01707489baa79ebe0405b7beb5cca229f4fc94cc3ef992328802d7",
        size: 47_451,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    Chinese,
    Korean,
}

impl Script {
    pub fn name(self) -> &'static str {
        match self {
            Script::Chinese => "chinese",
            Script::Korean => "korean",
        }
    }

    pub fn parse(s: &str) -> Option<Script> {
        match s {
            "chinese" => Some(Script::Chinese),
            "korean" => Some(Script::Korean),
            _ => None,
        }
    }

    pub fn rec(self) -> &'static str {
        match self {
            Script::Chinese => "ch_PP-OCRv5_rec_mobile.onnx",
            Script::Korean => "korean_PP-OCRv5_rec_mobile.onnx",
        }
    }

    pub fn dict(self) -> &'static str {
        match self {
            Script::Chinese => "ppocrv5_dict.txt",
            Script::Korean => "ppocrv5_korean_dict.txt",
        }
    }

    pub fn files(self) -> [&'static str; 3] {
        [DET, self.rec(), self.dict()]
    }

    pub fn of_language(code: &str) -> Option<Script> {
        let base = code.strip_suffix("_vert").unwrap_or(code);
        match base {
            "jpn" | "chi_sim" | "chi_tra" => Some(Script::Chinese),
            "kor" => Some(Script::Korean),
            _ => None,
        }
    }

    pub fn for_languages(langs: &[String]) -> Option<Script> {
        let scripts: Vec<Script> = langs.iter().filter_map(|l| Self::of_language(l)).collect();
        if scripts.contains(&Script::Chinese) {
            Some(Script::Chinese)
        } else {
            scripts.first().copied()
        }
    }
}

// ---- locations

pub fn user_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from(".local/share"))
        .join("screepy/models")
}

pub fn search_dirs(custom: Option<&str>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = custom {
        out.push(PathBuf::from(dir));
    }
    out.push(user_dir());
    if let Ok(exe) = std::env::current_exe()
        && let Some(prefix) = exe.parent().and_then(Path::parent)
    {
        out.push(prefix.join("share/screepy/models"));
    }
    let data = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    out.extend(
        data.split(':')
            .filter(|d| d.starts_with('/'))
            .map(|d| Path::new(d).join("screepy/models")),
    );
    out.dedup();
    out
}

pub fn has(dir: &Path, script: Script) -> bool {
    script.files().iter().all(|f| dir.join(f).is_file())
}

pub fn find(custom: Option<&str>, script: Script) -> Option<PathBuf> {
    search_dirs(custom).into_iter().find(|d| has(d, script))
}

// ---- status

pub fn status(custom: Option<&str>) -> String {
    let mut out = String::new();
    let mut missing = false;
    for script in [Script::Chinese, Script::Korean] {
        let langs = match script {
            Script::Chinese => "Japanese, Chinese",
            Script::Korean => "Korean",
        };
        match find(custom, script) {
            Some(dir) => out.push_str(&format!("{langs}: {}\n", dir.display())),
            None => {
                missing = true;
                out.push_str(&format!("{langs}: not installed\n"));
            }
        }
    }
    if missing {
        out.push_str(&format!(
            "\nInstall with `screepy models --install` (about 35 MB, into {}).\n",
            user_dir().display()
        ));
    }
    out
}

// ---- install

fn digest(path: &Path) -> Result<String> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

pub fn valid(path: &Path, asset: &Asset) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == asset.size)
        && digest(path).is_ok_and(|d| d == asset.sha256)
}

fn fetch(asset: &Asset, dest: &Path) -> Result<()> {
    let part = dest.with_extension("part");
    let url = format!("{SOURCE}/{}", asset.path);
    let status = Command::new("curl")
        .args(["--fail", "--location", "--retry", "2", "--progress-bar"])
        .arg("--output")
        .arg(&part)
        .arg(&url)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| crate::tools::spawn_error("curl", e))?;
    if !status.success() {
        let _ = std::fs::remove_file(&part);
        bail!("download failed: {url}");
    }
    if !valid(&part, asset) {
        let _ = std::fs::remove_file(&part);
        bail!("checksum mismatch for {}", asset.name);
    }
    std::fs::rename(&part, dest).with_context(|| format!("cannot write {}", dest.display()))
}

pub fn install() -> Result<PathBuf> {
    let dir = user_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    for asset in &ASSETS {
        let dest = dir.join(asset.name);
        if valid(&dest, asset) {
            eprintln!("{}: up to date", asset.name);
            continue;
        }
        eprintln!("{}: downloading", asset.name);
        fetch(asset, &dest)?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn langs(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn languages_pick_a_script() {
        assert_eq!(Script::for_languages(&langs(&["eng", "tur"])), None);
        assert_eq!(
            Script::for_languages(&langs(&["eng", "jpn_vert"])),
            Some(Script::Chinese)
        );
        assert_eq!(
            Script::for_languages(&langs(&["kor", "eng"])),
            Some(Script::Korean)
        );
        assert_eq!(
            Script::for_languages(&langs(&["kor", "chi_tra"])),
            Some(Script::Chinese)
        );
    }

    #[test]
    fn scripts_round_trip_and_list_their_files() {
        for s in [Script::Chinese, Script::Korean] {
            assert_eq!(Script::parse(s.name()), Some(s));
            for f in s.files() {
                assert!(ASSETS.iter().any(|a| a.name == f), "{f}");
            }
        }
        assert_eq!(Script::parse("latin"), None);
    }

    #[test]
    fn custom_dir_is_searched_first() {
        let dirs = search_dirs(Some("/opt/models"));
        assert_eq!(dirs[0], PathBuf::from("/opt/models"));
        assert_eq!(dirs[1], user_dir());
    }

    #[test]
    fn complete_dirs_are_found() {
        let dir = std::env::temp_dir().join(format!("screepy-models-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let custom = dir.to_str().unwrap();
        for f in Script::Korean.files() {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert!(has(&dir, Script::Korean));
        assert!(!has(&dir, Script::Chinese));
        assert_eq!(find(Some(custom), Script::Korean), Some(dir.clone()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checksums_are_checked() {
        let dir = std::env::temp_dir().join(format!("screepy-sum-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a");
        std::fs::write(&path, b"abc").unwrap();
        let asset = Asset {
            name: "a",
            path: "a",
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            size: 3,
        };
        assert!(valid(&path, &asset));
        std::fs::write(&path, b"abd").unwrap();
        assert!(!valid(&path, &asset));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
