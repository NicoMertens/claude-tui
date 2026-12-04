//! Dateiübertragung: Pfade der Gegenseite prüfen, Inhalt in Teilstücken mit SHA-256. Geschrieben
//! wird erst in eine Teil-Datei daneben; erst wenn Größe und Prüfsumme stimmen, wird sie umbenannt.
//!
//! Ordnerabgleich: Das Ziel listet seine Dateien (Pfad, Größe, Änderungszeit), die Quelle vergleicht
//! mit ihren und schickt nur, was fehlt oder sich unterscheidet. Das Ziel übernimmt die
//! Änderungszeit der Quelle, so gilt eine übertragene Datei beim nächsten Abgleich als gleich — und
//! ein abgebrochener Abgleich setzt beim nächsten Aufruf dort fort, wo er aufgehört hat.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::Write,
    path::{Component, Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};

use super::proto::DirEntry;

/// Teilstück je Nachricht.
pub const CHUNK: usize = 256 * 1024;
/// Größte übertragbare Datei (beim Ordnerabgleich je Datei).
pub const MAX_FILE: u64 = 1024 * 1024 * 1024;
/// Endung der Teil-Datei, solange eine Datei unterwegs ist.
const PART: &str = ".claude-tui-part";
/// So viele Fehler nennt das Ergebnis eines Ordnerabgleichs einzeln.
const FAILURES_SHOWN: usize = 10;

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

/// Änderungszeit in ms seit 1970 (0, wenn das System keine liefert).
pub fn mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Eingehende Datei: wird in `<Ziel>.claude-tui-part` geschrieben und erst nach der Prüfung
/// umbenannt.
pub struct Incoming {
    target: PathBuf,
    part: PathBuf,
    file: Option<File>,
    hasher: Sha256,
    expected_size: u64,
    mtime: Option<u64>,
    written: u64,
}

impl Incoming {
    pub fn create(target: PathBuf, overwrite: bool, size: u64, mtime: Option<u64>) -> Result<Self> {
        if size > MAX_FILE {
            bail!("file too large ({size} bytes, at most {MAX_FILE})");
        }
        if target.is_dir() {
            bail!("{} is a directory", target.display());
        }
        if target.exists() && !overwrite {
            bail!("{} exists (pass overwrite to replace it)", target.display());
        }
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let mut name = target.file_name().unwrap_or_default().to_os_string();
        name.push(PART);
        let part = target.with_file_name(name);
        let file =
            File::create(&part).with_context(|| format!("cannot write {}", part.display()))?;
        Ok(Self {
            target,
            part,
            file: Some(file),
            hasher: Sha256::new(),
            expected_size: size,
            mtime,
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
    pub fn finish(mut self, sha256: &str) -> Result<PathBuf> {
        let sha = super::config::hex(&std::mem::take(&mut self.hasher).finalize());
        if self.written != self.expected_size || sha != sha256 {
            bail!("transfer damaged (size or checksum differs)");
        }
        if let (Some(file), Some(ms)) = (&self.file, self.mtime) {
            file.set_modified(UNIX_EPOCH + Duration::from_millis(ms))
                .with_context(|| format!("cannot set the time of {}", self.part.display()))?;
        }
        drop(self.file.take());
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

// ── Ordnerabgleich ────────────────────────────────────────────────────────────────────────────

/// Passt `text` auf das Muster (`*` beliebig viele Zeichen, `?` eines; Groß-/Kleinschreibung egal)?
fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// Fällt der relative Pfad unter einen Ausschluss? Ein Muster ohne `/` gilt für jeden Namen im Pfad
/// (`bin` schließt jeden Ordner `bin` aus, `*.pdb` jede solche Datei), eines mit `/` für den ganzen
/// Pfad.
pub fn excluded(path: &str, exclude: &[String]) -> bool {
    exclude.iter().any(|pattern| {
        let pattern = pattern.trim().trim_matches('/');
        if pattern.is_empty() {
            false
        } else if pattern.contains('/') {
            glob(pattern, path)
        } else {
            path.split('/').any(|name| glob(pattern, name))
        }
    })
}

/// Alle Dateien unter `root` (ohne Ausgeschlossenes, Verknüpfungen und Teil-Dateien), sortiert.
/// Fehlt der Ordner, ist die Liste leer.
pub fn scan(root: &Path, exclude: &[String]) -> Result<Vec<DirEntry>> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    if !root.is_dir() {
        bail!("{} is not a directory", root.display());
    }
    let mut entries = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = dirs.pop() {
        let list = fs::read_dir(&dir).with_context(|| format!("cannot read {}", dir.display()))?;
        for item in list.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let path = format!("{prefix}{name}");
            if name.ends_with(PART) || excluded(&path, exclude) {
                continue;
            }
            let Ok(kind) = item.file_type() else {
                continue;
            };
            if kind.is_dir() {
                dirs.push((item.path(), format!("{path}/")));
            } else if kind.is_file() {
                if let Ok(meta) = item.metadata() {
                    entries.push(DirEntry {
                        path,
                        size: meta.len(),
                        mtime: mtime_ms(&meta),
                    });
                }
            }
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

/// Was ein Abgleich tun muss.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub send: Vec<DirEntry>,
    pub unchanged: usize,
    pub remove: Vec<String>,
}

/// Vergleicht Quelle und Ziel: gleich ist eine Datei mit derselben Größe und Änderungszeit.
/// Pfade zählen ohne Groß-/Kleinschreibung (Windows); mit `delete` gehen Dateien, die es nur im Ziel
/// gibt, auf die Löschliste — außer Ausgeschlossenen.
pub fn plan(source: &[DirEntry], target: &[DirEntry], delete: bool, exclude: &[String]) -> Plan {
    let existing: HashMap<String, (u64, u64)> = target
        .iter()
        .map(|e| (e.path.to_lowercase(), (e.size, e.mtime)))
        .collect();
    let mut plan = Plan::default();
    for entry in source {
        if existing.get(&entry.path.to_lowercase()) == Some(&(entry.size, entry.mtime)) {
            plan.unchanged += 1;
        } else {
            plan.send.push(entry.clone());
        }
    }
    if delete {
        let wanted: HashSet<String> = source.iter().map(|e| e.path.to_lowercase()).collect();
        plan.remove = target
            .iter()
            .filter(|e| !wanted.contains(&e.path.to_lowercase()) && !excluded(&e.path, exclude))
            .map(|e| e.path.clone())
            .collect();
    }
    plan
}

/// Übersicht eines Ordners für `dir_list`: Anzahl und Gesamtgröße, dann je Datei Größe und Pfad,
/// höchstens `max` Zeilen.
pub fn listing(entries: &[DirEntry], max: usize) -> String {
    let mut sorted: Vec<&DirEntry> = entries.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let mut out = format!("{} files, {}", entries.len(), human(total));
    for entry in sorted.iter().take(max) {
        out.push_str(&format!("\n{:>10}  {}", human(entry.size), entry.path));
    }
    if sorted.len() > max {
        out.push_str(&format!(
            "\n… {} more (narrow it with path or exclude)",
            sorted.len() - max
        ));
    }
    out
}

/// Größe für Menschen: `512 B`, `3.4 MB`.
pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Ziel eines Ordnerabgleichs: nimmt die Dateien der Quelle nacheinander entgegen.
pub struct DirTarget {
    root: PathBuf,
    current: Option<(String, Incoming)>,
    copied: usize,
    removed: usize,
    failed: Vec<String>,
}

impl DirTarget {
    /// Legt den Ordner an, falls er fehlt.
    pub fn new(root: PathBuf) -> Result<Self> {
        if root.exists() && !root.is_dir() {
            bail!("{} is not a directory", root.display());
        }
        fs::create_dir_all(&root).with_context(|| format!("cannot create {}", root.display()))?;
        Ok(Self {
            root,
            current: None,
            copied: 0,
            removed: 0,
            failed: Vec::new(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn fail(&mut self, path: &str, error: impl std::fmt::Display) {
        self.failed.push(format!("{path}: {error}"));
    }

    pub fn open(&mut self, path: &str, size: u64, mtime: Option<u64>) {
        if let Some((open, _)) = self.current.take() {
            self.fail(&open, "incomplete");
        }
        let file = confined(&self.root, path)
            .and_then(|target| Incoming::create(target, true, size, mtime));
        match file {
            Ok(file) => self.current = Some((path.to_string(), file)),
            Err(e) => self.fail(path, format!("{e:#}")),
        }
    }

    /// Teilstück der offenen Datei; nach einem Fehler bei ihr werden die übrigen übergangen.
    pub fn write(&mut self, data: &[u8]) {
        if let Some((path, file)) = &mut self.current {
            if let Err(e) = file.write(data) {
                let path = path.clone();
                self.current = None;
                self.fail(&path, format!("{e:#}"));
            }
        }
    }

    pub fn close(&mut self, sha256: &str, error: Option<String>) {
        let Some((path, file)) = self.current.take() else {
            return;
        };
        match error {
            Some(error) => self.fail(&path, error),
            None => match file.finish(sha256) {
                Ok(_) => self.copied += 1,
                Err(e) => self.fail(&path, format!("{e:#}")),
            },
        }
    }

    pub fn remove(&mut self, paths: &[String]) {
        for path in paths {
            let removed = confined(&self.root, path).and_then(|file| {
                fs::remove_file(&file).with_context(|| format!("cannot remove {}", file.display()))
            });
            match removed {
                Ok(()) => self.removed += 1,
                Err(e) => self.fail(path, format!("{e:#}")),
            }
        }
    }

    /// Ergebnis für den Auftraggeber: `summary` ergänzt die Quelle (Unverändertes, Menge, ihre
    /// eigenen Fehler).
    pub fn finish(mut self, error: Option<String>, summary: &str) -> Result<String, String> {
        if let Some((open, _)) = self.current.take() {
            self.fail(&open, "incomplete");
        }
        let mut text = format!("{}: {} copied", self.root.display(), self.copied);
        if !summary.is_empty() {
            text.push_str(&format!(", {summary}"));
        }
        if self.removed > 0 {
            text.push_str(&format!(", {} removed", self.removed));
        }
        if !self.failed.is_empty() {
            text.push_str(&format!(
                "\n{} failed (calling it again retries only what is missing):",
                self.failed.len()
            ));
            for failure in self.failed.iter().take(FAILURES_SHOWN) {
                text.push_str(&format!("\n  {failure}"));
            }
            if self.failed.len() > FAILURES_SHOWN {
                text.push_str(&format!(
                    "\n  … {} more",
                    self.failed.len() - FAILURES_SHOWN
                ));
            }
        }
        match error {
            Some(error) => Err(format!("{error}\n{text}")),
            None => Ok(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;

    fn at(ms: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(ms)
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("claude-tui-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("Ordner");
        dir
    }

    fn sha(data: &[u8]) -> String {
        super::super::config::hex(&Sha256::digest(data))
    }

    fn entry(path: &str, size: u64, mtime: u64) -> DirEntry {
        DirEntry {
            path: path.into(),
            size,
            mtime,
        }
    }

    #[test]
    fn listing_sums_up_and_cuts_off_sorted() {
        let entries = [
            entry("b.txt", 2048, 0),
            entry("a.txt", 10, 0),
            entry("c", 0, 0),
        ];
        let text = listing(&entries, 2);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], format!("3 files, {}", human(2058)));
        assert!(lines[1].ends_with("  a.txt"));
        assert!(lines[2].ends_with("  b.txt"));
        assert!(lines[3].starts_with("… 1 more"));
        assert_eq!(lines.len(), 4);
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
        let dir = temp("files");
        let target = dir.join("sub").join("dst.bin");
        let data = b"hello world";

        let mut incoming =
            Incoming::create(target.clone(), false, data.len() as u64, Some(1_000_000))
                .expect("an");
        incoming.write(b"hello ").expect("schreiben");
        assert!(!target.exists(), "erst nach der Prüfung");
        incoming.write(b"world").expect("schreiben");
        assert_eq!(incoming.finish(&sha(data)).expect("fertig"), target);
        assert_eq!(fs::read(&target).expect("lesen"), data);
        let meta = fs::metadata(&target).expect("Daten");
        assert_eq!(
            meta.modified().expect("Zeit"),
            at(1_000_000),
            "Zeit der Quelle"
        );

        // Vorhandene Datei nur mit overwrite; falsche Prüfsumme hinterlässt nichts.
        assert!(Incoming::create(target.clone(), false, 11, None).is_err());
        let mut bad = Incoming::create(target.clone(), true, 11, None).expect("an");
        bad.write(data).expect("schreiben");
        assert!(bad.finish("00").is_err());
        assert_eq!(fs::read(&target).expect("lesen"), data);
        let names: Vec<_> = fs::read_dir(dir.join("sub"))
            .expect("Ordner")
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["dst.bin"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn exclude_patterns_match_names_or_whole_paths() {
        let exclude = [
            "bin".to_string(),
            "*.PDB".to_string(),
            "docs/tmp*".to_string(),
        ];
        assert!(excluded("src/bin/app.dll", &exclude));
        assert!(excluded("bin", &exclude));
        assert!(
            excluded("out/app.pdb", &exclude),
            "ohne Groß-/Kleinschreibung"
        );
        assert!(excluded("docs/tmp1/x.txt", &exclude) || excluded("docs/tmp1", &exclude));
        assert!(!excluded("binary/app.dll", &exclude));
        assert!(!excluded("src/app.cs", &exclude));
        assert!(
            !excluded("other/docs/tmp1", &exclude),
            "Muster mit / gilt ab der Wurzel"
        );
        assert!(glob("a*b?c", "aXXbYc"));
        assert!(!glob("a*b?c", "aXXbc"));
        assert!(glob("*", ""));
    }

    #[test]
    fn scan_lists_files_without_excluded_and_parts() {
        let dir = temp("scan");
        fs::create_dir_all(dir.join("a/bin")).expect("Ordner");
        fs::write(dir.join("a/x.txt"), b"12345").expect("Datei");
        fs::write(dir.join("a/bin/y.dll"), b"1").expect("Datei");
        fs::write(dir.join("top.txt"), b"").expect("Datei");
        fs::write(dir.join("top.txt.claude-tui-part"), b"halb").expect("Datei");
        let entries = scan(&dir, &["bin".to_string()]).expect("lesen");
        let paths: Vec<(&str, u64)> = entries.iter().map(|e| (e.path.as_str(), e.size)).collect();
        assert_eq!(paths, [("a/x.txt", 5), ("top.txt", 0)]);
        assert!(scan(&dir.join("missing"), &[]).expect("leer").is_empty());
        assert!(scan(&dir.join("top.txt"), &[]).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_sends_only_missing_or_changed_files() {
        let source = [
            entry("same.txt", 3, 100),
            entry("newer.txt", 3, 200),
            entry("bigger.txt", 9, 100),
            entry("new.txt", 1, 100),
            entry("Case.txt", 2, 100),
        ];
        let target = [
            entry("same.txt", 3, 100),
            entry("newer.txt", 3, 100),
            entry("bigger.txt", 5, 100),
            entry("case.txt", 2, 100),
            entry("stale.txt", 1, 1),
            entry("bin/keep.dll", 1, 1),
        ];
        let exclude = ["bin".to_string()];
        let plan = plan(&source, &target, true, &exclude);
        let send: Vec<&str> = plan.send.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(send, ["newer.txt", "bigger.txt", "new.txt"]);
        assert_eq!(plan.unchanged, 2);
        assert_eq!(plan.remove, ["stale.txt"], "Ausgeschlossenes bleibt");
        assert!(super::plan(&source, &target, false, &[]).remove.is_empty());
    }

    #[test]
    fn dir_target_writes_removes_and_reports() {
        let dir = temp("dirtarget");
        let root = dir.join("dst");
        fs::create_dir_all(&root).expect("Ordner");
        fs::write(root.join("stale.txt"), b"alt").expect("Datei");
        let mut target = DirTarget::new(root.clone()).expect("Ziel");

        target.open("sub/a.txt", 2, Some(5_000));
        target.write(b"ok");
        target.close(&sha(b"ok"), None);
        target.open("b.txt", 2, None);
        target.write(b"xx");
        target.close("falsch", None);
        target.open("../escape.txt", 1, None);
        target.write(b"x");
        target.close(&sha(b"x"), None);
        target.open("c.txt", 1, None);
        target.close("", Some("cannot read c.txt".into()));
        target.remove(&["stale.txt".to_string()]);

        let text = target.finish(None, "1 unchanged").expect("Ergebnis");
        assert!(text.contains("1 copied, 1 unchanged, 1 removed"), "{text}");
        assert!(text.contains("3 failed"), "{text}");
        assert_eq!(fs::read(root.join("sub/a.txt")).expect("lesen"), b"ok");
        assert!(!root.join("b.txt").exists());
        assert!(!root.join("c.txt").exists());
        assert!(!root.join("stale.txt").exists());
        assert!(!dir.join("escape.txt").exists());
        assert!(DirTarget::new(root.join("sub/a.txt")).is_err());
        assert_eq!(human(500), "500 B");
        assert_eq!(human(1536), "1.5 KB");
        assert_eq!(human(3 * 1024 * 1024 * 1024), "3.0 GB");
        let _ = fs::remove_dir_all(&dir);
    }
}
