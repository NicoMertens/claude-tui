//! Nachrichten zwischen Server und Client, als JSON in je einer Noise-Nachricht (`wire.rs`).
//!
//! Ablauf einer Verbindung: Beide schicken zuerst `Hello`. Kennt der Server den Client noch nicht,
//! antwortet er `Pending` mit dem Kopplungscode und wartet auf die Bestätigung des Nutzers; danach
//! (und bei bekannten Clients sofort) `Welcome`. Erst dann gehen `Reliable` und `Data` hin und her.
//! `Reliable` wird quittiert (`Ack`) und nach einem Abbruch erneut geschickt, `Data` nicht.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Frame {
    Hello {
        name: String,
        version: String,
    },
    /// Server an einen noch nicht gekoppelten Client: wartet auf Bestätigung, Code zum Vergleich.
    Pending {
        code: String,
    },
    /// Server: Client ist gekoppelt, die Verbindung steht.
    Welcome,
    /// Server: Kopplung abgelehnt; die Verbindung endet.
    Rejected {
        reason: String,
    },
    /// Lebenszeichen, damit eine tote Verbindung auffällt.
    Ping,
    Ack {
        id: u64,
    },
    Reliable {
        id: u64,
        body: Body,
    },
    Data {
        body: Body,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Body {
    /// Server an Client: Session starten. `origin` ist die auftraggebende Session auf dem Server
    /// (ihr `CLAUDE_TUI_SESSION`), `req` ordnet die Antwort zu.
    Start {
        req: u64,
        origin: String,
        origin_title: String,
        cwd: String,
        prompt: String,
    },
    /// Client an Server: Ergebnis von `Start` — die Claude-ID der neuen Session oder ein Fehler.
    Started {
        req: u64,
        session: Option<String>,
        error: Option<String>,
    },
    /// Nachricht an eine Session der Gegenseite (`to`: deren Claude-ID bzw. `CLAUDE_TUI_SESSION`).
    Deliver {
        to: String,
        from: String,
        text: String,
    },
    /// Server an Client: Session beenden.
    Stop {
        session: String,
    },
    /// Client an Server: laufende Sessions des Clients (vollständige Liste).
    Sessions {
        sessions: Vec<RemoteSession>,
    },
    /// Datei schreiben: `path` relativ zum Arbeitsordner von `session`; der Inhalt folgt als
    /// `FileOpen`, `FileChunk` …, `FileClose` mit demselben `req`.
    FilePut {
        req: u64,
        session: String,
        path: String,
        overwrite: bool,
    },
    /// Datei lesen: die Antwort kommt als `FileOpen` … `FileClose` oder als `FileResult` mit Fehler.
    FileGet {
        req: u64,
        session: String,
        path: String,
    },
    /// Beginn des Inhalts. `reply`: Antwort auf ein eigenes `FileGet` (dann ist `req` die eigene
    /// Nummer), sonst Inhalt zu einem `FilePut` der Gegenseite (deren Nummer).
    FileOpen {
        req: u64,
        reply: bool,
        size: u64,
        sha256: String,
    },
    /// Teilstück, Base64.
    FileChunk {
        req: u64,
        reply: bool,
        data: String,
    },
    FileClose {
        req: u64,
        reply: bool,
    },
    /// Ergebnis einer Dateiübertragung für den, der sie angestoßen hat.
    FileResult {
        req: u64,
        error: Option<String>,
        detail: String,
    },
}

/// Eine laufende Session auf einem Client, wie der Server sie anzeigt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSession {
    /// Claude-ID auf dem Client.
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// `starting`, `working`, `waiting`, `idle`.
    pub status: String,
    /// Auftraggebende Session auf dem Server, falls der Server sie gestartet hat.
    pub origin: Option<String>,
}

pub fn encode(frame: &Frame) -> Vec<u8> {
    // Alle Felder sind Strings, Zahlen und Listen davon: das Serialisieren kann nicht scheitern.
    serde_json::to_vec(frame).unwrap_or_default()
}

pub fn decode(bytes: &[u8]) -> Option<Frame> {
    serde_json::from_slice(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let frames = [
            Frame::Hello {
                name: "vm".into(),
                version: "1.0".into(),
            },
            Frame::Welcome,
            Frame::Reliable {
                id: 7,
                body: Body::Deliver {
                    to: "a".into(),
                    from: "b".into(),
                    text: "hi\n\"quoted\"".into(),
                },
            },
            Frame::Data {
                body: Body::Sessions {
                    sessions: vec![RemoteSession {
                        id: "x".into(),
                        title: "t".into(),
                        cwd: "C:\\work".into(),
                        status: "idle".into(),
                        origin: None,
                    }],
                },
            },
        ];
        for frame in frames {
            assert_eq!(decode(&encode(&frame)), Some(frame));
        }
        assert_eq!(decode(b"{\"t\":\"unknown\"}"), None);
    }
}
