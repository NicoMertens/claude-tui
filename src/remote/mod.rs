//! Verbindung zu anderen Rechnern: Ein claude-tui ist Server (öffnet einen Port), andere verbinden
//! sich als Clients dorthin. Der Server startet Sessions auf den Clients, beide Seiten tauschen
//! Nachrichten und Dateien aus. Transport ist reines TCP mit dem Noise-Protokoll
//! (`Noise_XX_25519_ChaChaPoly_SHA256`) darüber; Server und Client kennen sich über ihre statischen
//! Schlüssel, ein neuer Client wird einmal gekoppelt.
//!
//! - `config`: Einstellungen (`remote.json`), eigenes Schlüsselpaar, gekoppelte Gegenstellen.
//! - `wire`: Noise-Handshake, Rahmung und Verschlüsselung über einem `TcpStream`.
//! - `proto`: Nachrichten zwischen den Rechnern.
//! - `link`: Netzwerk-Threads von Server und Client, zuverlässige Zustellung mit Quittung.
//! - `files`: Pfadprüfung, Ordnerlisten und Abgleich für die Dateiübertragung.
//! - `progress`: Fortschritt laufender Übertragungen.
//! - `api`: Anfragen des MCP-Servers (`claude-tui mcp`) an die laufende App.

pub mod api;
pub mod config;
pub mod files;
pub mod link;
pub mod progress;
pub mod proto;
pub mod wire;

pub use config::{Mode, Settings};
