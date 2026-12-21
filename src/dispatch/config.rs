//! `dispatch.json` im Konfigurationsordner: Port, Grenzen, Arten von Läufen, Rechner. Fehlt die
//! Datei, bleibt der Dispatcher aus. Fehlende Angaben haben Vorgaben; unbekannte Schlüssel werden
//! ignoriert.

use std::{collections::BTreeMap, path::PathBuf, time::SystemTime};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::paths;

pub const FILE: &str = "dispatch.json";
pub const DEFAULT_PORT: u16 = 47611;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Fester Port auf `127.0.0.1`, damit Hooks und Skripte den Dispatcher ohne Umweg finden.
    pub port: u16,
    /// Ohne Herzschlag (bzw. ohne lebende `pid`) gilt eine Zusage nach so vielen Sekunden als frei.
    pub heartbeat_seconds: u64,
    /// Obergrenze für jede Zusage, auch mit lebender `pid`.
    pub max_lease_hours: u64,
    /// Ab dieser Gesamtauslastung (Prozent) startet nichts Neues lokal; 0 schaltet die Prüfung ab.
    pub cpu_busy_percent: u8,
    /// Gleichzeitige lokale Läufe je Pool; ein Pool ohne Eintrag erlaubt einen.
    pub pools: BTreeMap<String, usize>,
    pub kinds: BTreeMap<String, Kind>,
    /// Rechner für Läufe anderswo, in der Reihenfolge der Bevorzugung.
    pub nodes: Vec<NodeRule>,
    /// Vorgabe: gleichzeitige Läufe je Rechner.
    pub node_max_runs: usize,
    /// Vorgabe: Sessions je Rechner (zusätzlich gilt die Höchstzahl, die der Rechner selbst meldet).
    pub node_max_sessions: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: DEFAULT_PORT,
            heartbeat_seconds: 120,
            max_lease_hours: 12,
            cpu_busy_percent: 85,
            pools: BTreeMap::new(),
            kinds: BTreeMap::new(),
            nodes: Vec::new(),
            node_max_runs: 2,
            node_max_sessions: 4,
        }
    }
}

/// Eine Art von Lauf (z. B. Build, Tests).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Kind {
    /// Pool, dessen Grenze der Lauf mitzählt; Vorgabe: der Name der Art.
    pub pool: Option<String>,
    /// Textstücke, an denen die Lastmessung Prozesse dieser Art erkennt (Prozessname oder
    /// Kommandozeile, ohne Groß-/Kleinschreibung) — so zählen auch Läufe, die nicht anfragen.
    pub watch: Vec<String>,
    /// Ab dieser Größe lieber auf einem anderen Rechner.
    pub remote_from_size: Option<u64>,
    /// Ist lokal kein Platz, auf einen anderen Rechner ausweichen statt zu warten.
    pub overflow_remote: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct NodeRule {
    pub name: String,
    /// Nur, wenn die Anfrage den Rechner ausdrücklich nennt.
    #[serde(default)]
    pub on_request: bool,
    #[serde(default)]
    pub max_runs: Option<usize>,
    #[serde(default)]
    pub max_sessions: Option<usize>,
}

impl Config {
    pub fn kind(&self, name: &str) -> Kind {
        self.kinds.get(name).cloned().unwrap_or_default()
    }

    pub fn pool_of(&self, kind: &str) -> String {
        self.kinds
            .get(kind)
            .and_then(|k| k.pool.clone())
            .unwrap_or_else(|| kind.to_string())
    }

    pub fn pool_limit(&self, pool: &str) -> usize {
        self.pools.get(pool).copied().unwrap_or(1)
    }
}

pub fn path() -> Option<PathBuf> {
    paths::config_dir().map(|d| d.join(FILE))
}

/// Liest die Datei; `Ok(None)`, wenn es sie nicht gibt.
pub fn load() -> Result<Option<(Config, Option<SystemTime>)>> {
    let Some(path) = path() else {
        return Ok(None);
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let config = parse(&text).with_context(|| format!("invalid {}", path.display()))?;
    Ok(Some((config, modified())))
}

pub fn modified() -> Option<SystemTime> {
    path()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
}

pub fn parse(text: &str) -> Result<Config> {
    Ok(serde_json::from_str(text)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_fill_missing_fields() {
        let config = parse(
            r#"{"pools":{"test":1},"kinds":{"unit":{"pool":"test","remote_from_size":4}},
                "nodes":[{"name":"a"},{"name":"b","on_request":true}]}"#,
        )
        .expect("config");
        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.pool_of("unit"), "test");
        assert_eq!(config.pool_of("other"), "other");
        assert_eq!(config.pool_limit("test"), 1);
        assert_eq!(config.pool_limit("unknown"), 1);
        assert_eq!(config.kind("unit").remote_from_size, Some(4));
        assert!(config.nodes[1].on_request);
        assert!(parse("{\"port\":\"x\"}").is_err());
    }
}
