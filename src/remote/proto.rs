//! Nachrichten zwischen Server und Client, als JSON in je einer Noise-Nachricht (`wire.rs`).
//!
//! Ablauf einer Verbindung: Beide schicken zuerst `Hello`. Kennt der Server den Client noch nicht,
//! antwortet er `Pending` mit dem Kopplungscode und wartet auf die Bestätigung des Nutzers; danach
//! (und bei bekannten Clients sofort) `Welcome`. Erst dann gehen `Reliable` und `Data` hin und her.
//! `Reliable` wird quittiert (`Ack`) und nach einem Abbruch erneut geschickt, `Data` nicht.
//!
//! Ausnahme vom JSON: Dateistücke (`Data` mit `FileChunk`) gehen binär — ein Kennbyte, `req`,
//! `reply`, dann die rohen Bytes. JSON beginnt nie mit diesem Byte.

use serde::{Deserialize, Serialize};

/// Fassung dieser Nachrichten. Beide Seiten nennen sie in `Hello`; weichen sie ab, endet die
/// Verbindung mit einer Meldung, welche Seite welche Version hat.
pub const PROTOCOL: u32 = 4;

/// Erstes Byte einer binären Nachricht mit einem Dateistück.
const CHUNK_TAG: u8 = 1;
/// Kennbyte, `req` (8 Bytes), `reply` (1 Byte).
const CHUNK_HEADER: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Frame {
    Hello {
        name: String,
        version: String,
        #[serde(default)]
        protocol: u32,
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
        #[serde(default)]
        options: StartOptions,
    },
    /// Server an Client: beendete Session fortsetzen (`--resume`), optional mit einem neuen
    /// Auftrag; die Antwort kommt wie bei `Start` als `Started`.
    Resume {
        req: u64,
        session: String,
        prompt: String,
        #[serde(default)]
        options: StartOptions,
    },
    /// Server an Client: laufende Session unterbrechen (`Esc` wie am Client); Antwort `Stopped`.
    Interrupt { req: u64, session: String },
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
    /// Server an Client: Session beenden; mit `delete` auch ihr Protokoll löschen, sodass auf dem
    /// Client nichts von ihr bleibt. Ist `req` nicht 0, antwortet der Client mit `Stopped`.
    /// `any`: vom Nutzer in der Sessionliste des Servers angestoßen — dann darf er jede Session
    /// des Clients löschen, nicht nur die vom Server gestarteten.
    Stop {
        #[serde(default)]
        req: u64,
        session: String,
        #[serde(default)]
        delete: bool,
        #[serde(default)]
        any: bool,
    },
    /// Client an Server: Ergebnis von `Stop`.
    Stopped { req: u64, error: Option<String> },
    /// Client an Server: laufende Sessions des Clients (vollständige Liste).
    Sessions {
        sessions: Vec<RemoteSession>,
        #[serde(default)]
        info: Option<ClientInfo>,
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
    /// Ordner abgleichen, Ziel hier bei der Gegenseite: sie antwortet mit ihrer Liste
    /// (`DirEntries`), danach kommen nur fehlende und geänderte Dateien.
    DirPut {
        req: u64,
        session: String,
        path: String,
    },
    /// Ordner abgleichen, Quelle bei der Gegenseite: die eigene Liste folgt als `DirEntries`,
    /// danach schickt die Gegenseite, was fehlt oder sich unterscheidet.
    DirGet {
        req: u64,
        session: String,
        path: String,
        exclude: Vec<String>,
        delete: bool,
    },
    /// Ordner nur ansehen: die Gegenseite antwortet mit `DirListed`.
    DirList {
        req: u64,
        session: String,
        path: String,
        exclude: Vec<String>,
    },
    /// Antwort auf `DirList`: Übersicht als Text oder Fehler.
    DirListed {
        req: u64,
        error: Option<String>,
        listing: String,
    },
    /// Dateien des Zielordners (in Teilen; `last` beim letzten).
    DirEntries {
        req: u64,
        reply: bool,
        entries: Vec<DirEntry>,
        last: bool,
    },
    /// Quelle an Ziel nach dem Vergleich: so viele Dateien und Bytes kommen (für den Fortschritt).
    DirPlan {
        req: u64,
        reply: bool,
        files: u64,
        bytes: u64,
    },
    /// Quelle an Ziel: diese Dateien gibt es in der Quelle nicht (mehr) — löschen.
    DirRemove {
        req: u64,
        reply: bool,
        paths: Vec<String>,
    },
    /// Quelle an Ziel: Abgleich fertig (oder abgebrochen mit `error`); `summary` für das Ergebnis.
    DirEnd {
        req: u64,
        reply: bool,
        error: Option<String>,
        summary: String,
    },
    /// Beginn des Inhalts. `reply`: Antwort auf einen eigenen Auftrag (dann ist `req` die eigene
    /// Nummer), sonst Inhalt zu einem Auftrag der Gegenseite (deren Nummer). `path`: Datei
    /// innerhalb eines Ordnerabgleichs, `mtime` (ms seit 1970) übernimmt das Ziel.
    FileOpen {
        req: u64,
        reply: bool,
        path: Option<String>,
        size: u64,
        mtime: Option<u64>,
    },
    /// Teilstück; geht binär (siehe oben).
    FileChunk {
        req: u64,
        reply: bool,
        data: Vec<u8>,
    },
    /// Ende des Inhalts mit seiner Prüfsumme; `error`, wenn die Quelle mittendrin nicht weiterlesen
    /// konnte (das Ziel verwirft die Datei dann).
    FileClose {
        req: u64,
        reply: bool,
        sha256: String,
        error: Option<String>,
    },
    /// Ergebnis einer Dateiübertragung für den, der sie angestoßen hat.
    FileResult {
        req: u64,
        error: Option<String>,
        detail: String,
    },
}

/// Was der Server über einen Client wissen sollte, bevor er dort arbeiten lässt.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientInfo {
    pub version: String,
    /// Betriebssystem (`windows`, `linux`, `macos`).
    pub os: String,
    /// Nur hier darf der Server Sessions starten; leer = überall.
    pub allowed_roots: Vec<String>,
    pub max_sessions: usize,
}

/// Wie eine Session für den Server startet; alles optional.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartOptions {
    /// Eigener Titel der neuen Session in claude-tui (wie `Ctrl+A r`); ohne bleibt Claudes.
    pub title: Option<String>,
    /// Modell für Claude Code (`--model`).
    pub model: Option<String>,
    /// Berechtigungsmodus für Claude Code (`--permission-mode`).
    pub permission_mode: Option<String>,
}

/// Datei in einem Ordner, wie ein Abgleich sie vergleicht.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirEntry {
    /// Relativ zum Ordner, mit `/` getrennt.
    pub path: String,
    pub size: u64,
    /// Änderungszeit in ms seit 1970.
    pub mtime: u64,
}

/// Eine laufende Session auf einem Client, wie der Server sie anzeigt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSession {
    /// Claude-ID auf dem Client.
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// `starting`, `working`, `waiting`, `idle`; `exited` für eine vom Server gestartete Session,
    /// die beendet, aber noch gespeichert ist.
    pub status: String,
    /// Auftraggebende Session auf dem Server, falls der Server sie gestartet hat.
    pub origin: Option<String>,
    /// Name, unter dem Claude Code die Session führt (`@name` in der Fensterleiste), ohne `@`;
    /// fehlt, solange Claude Code ihn nicht gemeldet hat.
    #[serde(default)]
    pub name: Option<String>,
}

pub fn encode(frame: &Frame) -> Vec<u8> {
    if let Frame::Data {
        body: Body::FileChunk { req, reply, data },
    } = frame
    {
        let mut bytes = Vec::with_capacity(CHUNK_HEADER + data.len());
        bytes.push(CHUNK_TAG);
        bytes.extend_from_slice(&req.to_be_bytes());
        bytes.push(u8::from(*reply));
        bytes.extend_from_slice(data);
        return bytes;
    }
    // Alle Felder sind Strings, Zahlen und Listen davon: das Serialisieren kann nicht scheitern.
    serde_json::to_vec(frame).unwrap_or_default()
}

pub fn decode(bytes: &[u8]) -> Option<Frame> {
    if bytes.first() == Some(&CHUNK_TAG) {
        if bytes.len() < CHUNK_HEADER {
            return None;
        }
        let req = u64::from_be_bytes(bytes[1..9].try_into().ok()?);
        return Some(Frame::Data {
            body: Body::FileChunk {
                req,
                reply: bytes[9] != 0,
                data: bytes[CHUNK_HEADER..].to_vec(),
            },
        });
    }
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
                protocol: PROTOCOL,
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
                    info: Some(ClientInfo::default()),
                    sessions: vec![RemoteSession {
                        id: "x".into(),
                        title: "t".into(),
                        cwd: "C:\\work".into(),
                        status: "idle".into(),
                        origin: None,
                        name: Some("source-6b".into()),
                    }],
                },
            },
            Frame::Reliable {
                id: 8,
                body: Body::Stopped {
                    req: 3,
                    error: Some("not running".into()),
                },
            },
            Frame::Reliable {
                id: 9,
                body: Body::Resume {
                    req: 4,
                    session: "x".into(),
                    prompt: "go on".into(),
                    options: StartOptions {
                        permission_mode: Some("acceptEdits".into()),
                        ..StartOptions::default()
                    },
                },
            },
            Frame::Reliable {
                id: 10,
                body: Body::Interrupt {
                    req: 5,
                    session: "x".into(),
                },
            },
        ];
        for frame in frames {
            assert_eq!(decode(&encode(&frame)), Some(frame));
        }
        assert_eq!(decode(b"{\"t\":\"unknown\"}"), None);
        // Ältere Server schicken `Stop` ohne `delete`: nur beenden.
        assert_eq!(
            decode(b"{\"t\":\"data\",\"body\":{\"kind\":\"stop\",\"session\":\"x\"}}"),
            Some(Frame::Data {
                body: Body::Stop {
                    req: 0,
                    session: "x".into(),
                    delete: false,
                    any: false
                }
            })
        );
    }

    #[test]
    fn file_chunks_go_binary() {
        let data: Vec<u8> = (0..=255u8).collect();
        let frame = Frame::Data {
            body: Body::FileChunk {
                req: 0x0102_0304_0506_0708,
                reply: true,
                data: data.clone(),
            },
        };
        let bytes = encode(&frame);
        assert_eq!(bytes.len(), CHUNK_HEADER + data.len(), "ohne Aufschlag");
        assert_eq!(decode(&bytes), Some(frame));
        assert_eq!(decode(&[CHUNK_TAG, 0, 0]), None);
    }
}
