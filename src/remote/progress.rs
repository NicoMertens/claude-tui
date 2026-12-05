//! Fortschritt einer Übertragung. Der Sende-Thread bzw. der Empfänger schreibt die Zähler fort,
//! Statusleiste und `poll` lesen daraus einen Text wie
//! `↑ vm 340/1200 files · 1.2 GB/3.4 GB · 45.0 MB/s · 0:52 left`.

use std::{
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};

use super::files::human;

pub struct Meter {
    /// Dieser Rechner schickt (sonst empfängt er).
    sending: bool,
    /// Gegenstelle für die Anzeige.
    peer: String,
    started: Instant,
    /// Gesamtzahlen bekannt (nach dem Vergleich bzw. mit `FileOpen` einer Einzeldatei).
    planned: AtomicBool,
    files_total: AtomicU64,
    bytes_total: AtomicU64,
    files_done: AtomicU64,
    bytes_done: AtomicU64,
    done: AtomicBool,
}

impl Meter {
    pub fn new(sending: bool, peer: String) -> Self {
        Self {
            sending,
            peer,
            started: Instant::now(),
            planned: AtomicBool::new(false),
            files_total: AtomicU64::new(0),
            bytes_total: AtomicU64::new(0),
            files_done: AtomicU64::new(0),
            bytes_done: AtomicU64::new(0),
            done: AtomicBool::new(false),
        }
    }

    pub fn plan(&self, files: u64, bytes: u64) {
        self.files_total.store(files, Ordering::Relaxed);
        self.bytes_total.store(bytes, Ordering::Relaxed);
        self.planned.store(true, Ordering::Relaxed);
    }

    pub fn add_bytes(&self, bytes: u64) {
        self.bytes_done.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn file_done(&self) {
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }

    pub fn finish(&self) {
        self.done.store(true, Ordering::Relaxed);
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    pub fn text(&self) -> String {
        let load = |n: &AtomicU64| n.load(Ordering::Relaxed);
        let state = State {
            sending: self.sending,
            peer: &self.peer,
            planned: self.planned.load(Ordering::Relaxed),
            files: (load(&self.files_done), load(&self.files_total)),
            bytes: (load(&self.bytes_done), load(&self.bytes_total)),
            elapsed: self.started.elapsed(),
        };
        state.text()
    }
}

/// Momentaufnahme eines [`Meter`]; `files` und `bytes` jeweils (fertig, gesamt).
struct State<'a> {
    sending: bool,
    peer: &'a str,
    planned: bool,
    files: (u64, u64),
    bytes: (u64, u64),
    elapsed: Duration,
}

impl State<'_> {
    fn text(&self) -> String {
        let arrow = if self.sending { "↑" } else { "↓" };
        let mut parts = vec![format!("{arrow} {}", self.peer)];
        let (files_done, files_total) = self.files;
        let (bytes_done, bytes_total) = self.bytes;
        if !self.planned {
            parts.push("comparing…".to_string());
            return parts.join(" ");
        }
        if files_total > 1 {
            parts.push(format!("{files_done}/{files_total} files"));
        }
        parts.push(format!("{}/{}", human(bytes_done), human(bytes_total)));
        let secs = self.elapsed.as_secs_f64();
        if secs >= 1.0 && bytes_done > 0 {
            let rate = bytes_done as f64 / secs;
            parts.push(format!("{}/s", human(rate as u64)));
            let left = bytes_total.saturating_sub(bytes_done) as f64 / rate;
            let left = left.round() as u64;
            parts.push(format!("{}:{:02} left", left / 60, left % 60));
        }
        let mut text = parts.remove(0);
        text.push(' ');
        text.push_str(&parts.join(" · "));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(planned: bool, files: (u64, u64), bytes: (u64, u64), secs: u64) -> String {
        State {
            sending: true,
            peer: "vm",
            planned,
            files,
            bytes,
            elapsed: Duration::from_secs(secs),
        }
        .text()
    }

    #[test]
    fn text_shows_counts_rate_and_time_left() {
        assert_eq!(state(false, (0, 0), (0, 0), 3), "↑ vm comparing…");
        let mb = 1024 * 1024;
        assert_eq!(
            state(true, (3, 10), (40 * mb, 100 * mb), 4),
            format!(
                "↑ vm 3/10 files · {}/{} · {}/s · 0:06 left",
                human(40 * mb),
                human(100 * mb),
                human(10 * mb)
            )
        );
        // Eine Datei: ohne Dateizahl; in der ersten Sekunde noch ohne Tempo.
        assert_eq!(
            state(true, (0, 1), (mb, 4 * mb), 0),
            format!("↑ vm {}/{}", human(mb), human(4 * mb))
        );
    }

    #[test]
    fn meter_counts_and_finishes() {
        let meter = Meter::new(false, "nb".into());
        assert!(meter.text().starts_with("↓ nb comparing"));
        meter.plan(2, 10);
        meter.add_bytes(4);
        meter.file_done();
        assert!(meter.text().contains("1/2 files"));
        assert!(!meter.is_done());
        meter.finish();
        assert!(meter.is_done());
    }
}
