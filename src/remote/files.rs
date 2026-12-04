//! Dateiübertragung: Pfade der Gegenseite prüfen, Inhalt in Teilstücken (Base64) und mit SHA-256.
//! Geschrieben wird erst in eine Teil-Datei daneben; erst wenn Größe und Prüfsumme stimmen, wird
//! sie umbenannt.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

/// Teilstück je Nachricht (vor Base64).
pub const CHUNK: usize = 256 * 1024;
/// Größte übertragbare Datei.
pub const MAX_FILE: u64 = 1024 * 1024 * 1024;

/// Pfad der Gegenseite unterhalb von `base`: nur relative Pfade ohne `..`, Laufwerk oder Wurzel —
/// eine Session darf so nur in ihrem eigenen Arbeitsordner lesen und schreiben.
pub fn confined(base: &Path, relative: &str) -> Result<PathBuf> {
    let path = Path::new(relative.trim());
    if relative.trim().is_empty() {
        bail!("empty path");
    }
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("path must stay inside the session's directory: {relative}")
            }
        }
    }
    Ok(base.join(path))
}

/// Eigener Pfad des Aufrufers: absolut oder relativ zu seinem Arbeitsordner.
pub fn local(base: &Path, path: &str) -> PathBuf {
    let path = Path::new(path.trim());
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

/// Eingehende Datei: wird in `<Ziel>.claude-tui-part` geschrieben und erst nach der Prüfung
/// umbenannt.
pub struct Incoming {
    target: PathBuf,
    part: PathBuf,
    file: Option<File>,
    hasher: Sha256,
    expected_size: u64,
    expected_sha: String,
    written: u64,
}

impl Incoming {
    pub fn create(target: PathBuf, overwrite: bool, size: u64, sha256: String) -> Result<Self> {
        if size > MAX_FILE {
            bail!("file too large ({size} bytes, at most {MAX_FILE})");
        }
        if target.exists() && !overwrite {
            bail!("{} exists (pass overwrite to replace it)", target.display());
        }
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let mut name = target.file_name().unwrap_or_default().to_os_string();
        name.push(".claude-tui-part");
        let part = target.with_file_name(name);
        let file =
            File::create(&part).with_context(|| format!("cannot write {}", part.display()))?;
        Ok(Self {
            target,
            part,
            file: Some(file),
            hasher: Sha256::new(),
            expected_size: size,
            expected_sha: sha256,
            written: 0,
        })
    }

    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.written += data.len() as u64;
        if self.written > self.expected_size {
            bail!("more data than announced");
        }
        self.hasher.update(data);
        let file = self.file.as_mut().context("file already closed")?;
        file.write_all(data)
            .with_context(|| format!("cannot write {}", self.part.display()))
    }

    /// Prüft Größe und Prüfsumme und legt die Datei an ihren Platz; liefert den Zielpfad.
    pub fn finish(mut self) -> Result<PathBuf> {
        drop(self.file.take());
        let sha = super::config::hex(&std::mem::take(&mut self.hasher).finalize());
        if self.written != self.expected_size || sha != self.expected_sha {
            bail!("transfer damaged (size or checksum differs)");
        }
        // `rename` ersetzt unter Windows keine vorhandene Datei zuverlässig.
        if self.target.exists() {
            fs::remove_file(&self.target)
                .with_context(|| format!("cannot replace {}", self.target.display()))?;
        }
        fs::rename(&self.part, &self.target)
            .with_context(|| format!("cannot write {}", self.target.display()))?;
        Ok(self.target.clone())
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        // Nicht abgeschlossen (Fehler, Abbruch): die Teil-Datei soll nicht liegen bleiben.
        if self.file.is_some() || self.part.exists() {
            drop(self.file.take());
            let _ = fs::remove_file(&self.part);
        }
    }
}

/// Größe und SHA-256 einer Datei (liest sie einmal ganz).
pub fn measure(path: &Path) -> Result<(u64, String)> {
    let mut file = File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    let size = file.metadata()?.len();
    if size > MAX_FILE {
        bail!("file too large ({size} bytes, at most {MAX_FILE})");
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok((size, super::config::hex(&hasher.finalize())))
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        let value = ALPHABET.iter().position(|&a| a == c)? as u32;
        acc = (acc << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip() {
        for len in 0..10 {
            let data: Vec<u8> = (0..len).map(|i| (i * 37 + 5) as u8).collect();
            assert_eq!(from_base64(&base64(&data)), Some(data));
        }
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(from_base64("TQ=="), Some(b"M".to_vec()));
        assert_eq!(from_base64("T!=="), None);
    }

    #[test]
    fn paths_stay_inside_the_base() {
        let base = Path::new("work");
        assert_eq!(
            confined(base, "out/log.txt").expect("erlaubt"),
            base.join("out/log.txt")
        );
        assert!(confined(base, "../secret").is_err());
        assert!(confined(base, "a/../../b").is_err());
        assert!(confined(base, "").is_err());
        let absolute = if cfg!(windows) { "C:\\x" } else { "/etc/x" };
        assert!(confined(base, absolute).is_err());
        assert!(confined(base, "\\x").is_err() || cfg!(not(windows)));
    }

    #[test]
    fn incoming_file_is_checked_before_it_appears() {
        let dir = std::env::temp_dir().join(format!("claude-tui-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let source = dir.join("src.bin");
        fs::create_dir_all(&dir).expect("Ordner");
        fs::write(&source, b"hello world").expect("Quelle");
        let (size, sha) = measure(&source).expect("messen");
        let target = dir.join("sub").join("dst.bin");

        let mut incoming = Incoming::create(target.clone(), false, size, sha.clone()).expect("an");
        incoming.write(b"hello ").expect("schreiben");
        assert!(!target.exists(), "erst nach der Prüfung");
        incoming.write(b"world").expect("schreiben");
        assert_eq!(incoming.finish().expect("fertig"), target);
        assert_eq!(fs::read(&target).expect("lesen"), b"hello world");

        // Vorhandene Datei nur mit overwrite; falsche Prüfsumme hinterlässt nichts.
        assert!(Incoming::create(target.clone(), false, size, sha.clone()).is_err());
        let mut bad = Incoming::create(target.clone(), true, size, "00".into()).expect("an");
        bad.write(b"hello world").expect("schreiben");
        assert!(bad.finish().is_err());
        assert_eq!(fs::read(&target).expect("lesen"), b"hello world");
        let names: Vec<_> = fs::read_dir(dir.join("sub"))
            .expect("Ordner")
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["dst.bin"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
