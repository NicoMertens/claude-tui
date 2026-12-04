//! Einstellungen für die Verbindung zu anderen Rechnern (`remote.json`), das eigene Noise-
//! Schlüsselpaar (`remote-key.json`) und die gekoppelten Gegenstellen (`remote-peers.json`), alle im
//! Konfigurationsordner. Der private Schlüssel liegt dort wie das Token des Hook-Servers: unter Unix
//! nur für den eigenen Benutzer lesbar, unter Windows durch die Rechte von `%APPDATA%`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::paths;

const SETTINGS_FILE: &str = "remote.json";
const KEY_FILE: &str = "remote-key.json";
const PEERS_FILE: &str = "remote-peers.json";

pub const DEFAULT_PORT: u16 = 7420;
/// So viele vom Server gestartete Sessions dürfen auf einem Client gleichzeitig laufen.
const DEFAULT_MAX_SESSIONS: usize = 4;
/// Beendete Sessions des Servers löscht der Client nach so vielen Tagen ohne Änderung.
const DEFAULT_KEEP_DAYS: u64 = 14;
/// Clients, die so viele Tage nicht verbunden waren, vergisst der Server.
const DEFAULT_FORGET_AFTER_DAYS: u64 = 30;

/// Rolle dieses claude-tui.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    /// Öffnet `port`; Clients verbinden sich hierher, nur der Server beauftragt.
    Server,
    /// Verbindet sich mit `host:port` und führt Aufträge des Servers aus.
    Client,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub port: u16,
    /// Server, mit dem sich der Client verbindet (Name oder Adresse).
    pub host: String,
    /// Name dieses Rechners für die Gegenseite; leer = Rechnername.
    pub name: String,
    /// Client: Nur unterhalb dieser Ordner darf der Server Sessions starten; leer = überall.
    pub allowed_roots: Vec<PathBuf>,
    /// Client: höchstens so viele vom Server gestartete Sessions gleichzeitig.
    pub max_sessions: usize,
    /// Client: beendete Sessions des Servers nach so vielen Tagen löschen; 0 = nie.
    pub keep_days: u64,
    /// Server: Clients nach so vielen Tagen ohne Verbindung vergessen (Kopplung aufheben); 0 = nie.
    pub forget_after_days: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Off,
            port: DEFAULT_PORT,
            host: String::new(),
            name: String::new(),
            allowed_roots: Vec::new(),
            max_sessions: DEFAULT_MAX_SESSIONS,
            keep_days: DEFAULT_KEEP_DAYS,
            forget_after_days: DEFAULT_FORGET_AFTER_DAYS,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        paths::config_dir()
            .map(|dir| Self::load_from(&dir))
            .unwrap_or_default()
    }

    fn load_from(dir: &Path) -> Self {
        fs::read_to_string(dir.join(SETTINGS_FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let dir = paths::config_dir().context("no config directory (APPDATA/HOME) found")?;
        self.save_to(&dir)
    }

    fn save_to(&self, dir: &Path) -> Result<()> {
        let file = dir.join(SETTINGS_FILE);
        paths::write_atomic(&file, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("cannot write {}", file.display()))
    }

    /// Name, unter dem die Gegenseite diesen Rechner zeigt.
    pub fn display_name(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
        host_name()
    }

    /// Darf der Server in `dir` eine Session starten?
    pub fn allows(&self, dir: &Path) -> bool {
        self.allowed_roots.is_empty() || self.allowed_roots.iter().any(|root| dir.starts_with(root))
    }
}

/// Rechnername aus der Umgebung (`COMPUTERNAME` bzw. `HOSTNAME`), sonst `hostname`.
pub fn host_name() -> String {
    let from_env = std::env::var(if cfg!(windows) {
        "COMPUTERNAME"
    } else {
        "HOSTNAME"
    })
    .ok()
    .filter(|n| !n.trim().is_empty());
    if let Some(name) = from_env {
        return name.trim().to_lowercase();
    }
    std::process::Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Eigenes statisches Schlüsselpaar (X25519).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub private: Vec<u8>,
    pub public: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct KeyFile {
    private: String,
    public: String,
}

impl Identity {
    /// Lädt das Schlüsselpaar oder legt beim ersten Mal eines an.
    pub fn load_or_create_in(dir: &Path) -> Result<Self> {
        let file = dir.join(KEY_FILE);
        if let Ok(text) = fs::read_to_string(&file) {
            let key: KeyFile = serde_json::from_str(&text)
                .with_context(|| format!("{} is damaged", file.display()))?;
            let identity = Self {
                private: from_hex(&key.private).context("damaged private key")?,
                public: from_hex(&key.public).context("damaged public key")?,
            };
            if identity.private.len() != 32 || identity.public.len() != 32 {
                bail!("{} holds no valid key", file.display());
            }
            return Ok(identity);
        }
        let pair = snow::Builder::new(super::wire::params())
            .generate_keypair()
            .context("cannot create a key")?;
        let identity = Self {
            private: pair.private,
            public: pair.public,
        };
        let text = serde_json::to_string_pretty(&KeyFile {
            private: hex(&identity.private),
            public: hex(&identity.public),
        })?;
        paths::write_atomic(&file, text)
            .with_context(|| format!("cannot write {}", file.display()))?;
        Ok(identity)
    }
}

/// Gekoppelte Gegenstelle: Name (wie sie sich gemeldet hat) und öffentlicher Schlüssel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub name: String,
    /// Öffentlicher Schlüssel als Hex — zugleich die feste Kennung der Gegenstelle.
    pub key: String,
}

/// Gekoppelte Gegenstellen: beim Server die Clients, beim Client der eine Server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peers {
    pub peers: Vec<Peer>,
}

impl Peers {
    pub fn load_from(dir: &Path) -> Self {
        fs::read_to_string(dir.join(PEERS_FILE))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, dir: &Path) -> Result<()> {
        let file = dir.join(PEERS_FILE);
        paths::write_atomic(&file, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("cannot write {}", file.display()))
    }

    pub fn get(&self, key: &str) -> Option<&Peer> {
        self.peers.iter().find(|p| p.key == key)
    }

    /// Nimmt die Gegenstelle auf bzw. aktualisiert ihren Namen.
    pub fn add(&mut self, name: &str, key: &str) {
        match self.peers.iter_mut().find(|p| p.key == key) {
            Some(peer) => peer.name = name.to_string(),
            None => self.peers.push(Peer {
                name: name.to_string(),
                key: key.to_string(),
            }),
        }
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let before = self.peers.len();
        self.peers.retain(|p| p.key != key);
        self.peers.len() != before
    }
}

/// Kopplungscode: sechs Ziffern aus beiden öffentlichen Schlüsseln, auf beiden Seiten gleich. Wer
/// sich dazwischen schaltet, hat andere Schlüssel und damit (fast sicher) einen anderen Code.
pub fn pairing_code(a: &[u8], b: &[u8]) -> String {
    let (first, second) = if a <= b { (a, b) } else { (b, a) };
    let digest = Sha256::new()
        .chain_update(b"claude-tui pairing")
        .chain_update(first)
        .chain_update(second)
        .finalize();
    let number = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]) % 1_000_000;
    format!("{number:06}")
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("claude-tui-remote-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn settings_round_trip_and_defaults() {
        let dir = temp_dir("settings");
        assert_eq!(Settings::load_from(&dir), Settings::default());
        let settings = Settings {
            mode: Mode::Client,
            host: "nb".into(),
            ..Settings::default()
        };
        settings.save_to(&dir).expect("speichern");
        assert_eq!(Settings::load_from(&dir), settings);
        // Fehlende Felder bekommen ihre Vorgabe.
        fs::write(dir.join(SETTINGS_FILE), r#"{"mode":"server"}"#).expect("schreiben");
        let partial = Settings::load_from(&dir);
        assert_eq!(partial.mode, Mode::Server);
        assert_eq!(partial.port, DEFAULT_PORT);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn identity_is_created_once_and_reloaded() {
        let dir = temp_dir("key");
        let first = Identity::load_or_create_in(&dir).expect("anlegen");
        assert_eq!(first.public.len(), 32);
        let again = Identity::load_or_create_in(&dir).expect("laden");
        assert_eq!(first, again);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pairing_code_is_symmetric_and_six_digits() {
        let code = pairing_code(b"alpha", b"beta");
        assert_eq!(code, pairing_code(b"beta", b"alpha"));
        assert_eq!(code.len(), 6);
        assert_ne!(code, pairing_code(b"alpha", b"gamma"));
    }

    #[test]
    fn hex_round_trip_rejects_garbage() {
        assert_eq!(
            from_hex(&hex(&[0, 1, 254, 255])),
            Some(vec![0, 1, 254, 255])
        );
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
    }

    #[test]
    fn allowed_roots_limit_directories() {
        let mut settings = Settings::default();
        assert!(settings.allows(Path::new("/anything")));
        settings.allowed_roots = vec![PathBuf::from("/work")];
        assert!(settings.allows(Path::new("/work/project")));
        assert!(!settings.allows(Path::new("/other")));
    }

    #[test]
    fn peers_add_update_and_remove() {
        let mut peers = Peers::default();
        peers.add("vm", "aa");
        peers.add("vm-neu", "aa");
        assert_eq!(peers.peers.len(), 1);
        assert_eq!(peers.get("aa").map(|p| p.name.as_str()), Some("vm-neu"));
        assert!(peers.remove("aa"));
        assert!(!peers.remove("aa"));
    }
}
