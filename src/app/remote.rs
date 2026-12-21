//! Verbindung zu anderen Rechnern in der App: Rolle starten, Ereignisse der Netzwerk-Threads
//! verarbeiten, Werkzeugaufrufe des MCP-Servers beantworten, Nachrichten zustellen, Sessions im
//! Auftrag des Servers starten und Dateien übertragen. Netzwerk und Protokoll stehen in
//! `crate::remote`.
//!
//! **Adressen:** Eine Session meldet sich bei der lokalen Schnittstelle mit `CLAUDE_TUI_SESSION`
//! (Claude-ID beim Start). Auf dem Server heißt eine Session eines Clients `<Rechner>/<Claude-ID>`;
//! eine vom Server gestartete Session kennt ihre auftraggebende Session als `origin`.
//!
//! **Zustellung:** Eingehende Nachrichten warten je Session in `inbox`. Wartet die Session gerade per
//! `wait_message`, bekommt sie die Nachricht dort; sonst gibt claude-tui sie als Prompt ein, sobald
//! die Session laut Hook bereit ist und der Nutzer eine Weile nichts getippt hat — erst den Text
//! (als Einfügen), einen Moment später Enter.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{App, Launch};
use crate::{
    dispatch::{self, broker::NodeView},
    list::{self, Group},
    menu::Menu,
    paths,
    remote::{
        api::{self, Call},
        config::{self, Identity, Peers},
        files::{self, DirTarget, Incoming},
        link::{ClientState, Event, Link},
        progress::Meter,
        proto::{Body, ClientInfo, DirEntry, RemoteSession, StartOptions},
        Mode, Settings,
    },
    remotepick::{Choice, RemotePicker},
    session::Status,
    windows::{SessionId, MAX_WINDOWS},
};

const STATE_FILE: &str = "remote-state.json";
/// So oft bekommt der Dispatcher die Rechner auch ohne Änderung.
const DISPATCH_NODES_INTERVAL: Duration = Duration::from_secs(5);
/// So lange nach der letzten Eingabe des Nutzers gibt claude-tui nichts in eine Session ein.
const QUIET: Duration = Duration::from_secs(3);
/// Abstand zwischen eingefügtem Text und Enter.
const ENTER_DELAY: Duration = Duration::from_millis(400);
/// So viele Bildschirmzeilen bekommt die auftraggebende Session, wenn ihre Session hängt.
const STUCK_SCREEN_LINES: usize = 15;
/// Der Client meldet seine Sessions bei Änderungen, spätestens so oft.
const SESSIONS_INTERVAL: Duration = Duration::from_secs(30);
/// Höchstens so lange wartet ein Aufruf von `wait_message` in claude-tui.
const WAIT_MAX: u64 = 25;
/// Unbeantwortete Aufträge (Start, Datei) verfallen danach.
const PENDING_MAX: Duration = Duration::from_secs(2 * 60 * 60);
/// Herausgegebene Nachrichten ohne Empfangsbestätigung kommen danach zurück ins Postfach.
const HANDED_MAX: Duration = Duration::from_secs(30);
/// So oft räumt claude-tui auf: alte Sessions des Servers (Client), lange offline gebliebene
/// Clients (Server).
const CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// So oft zeichnet die Statusleiste den Fortschritt laufender Übertragungen neu.
const METER_REDRAW: Duration = Duration::from_millis(500);

/// So viele Dateien nennt `dir_list` höchstens einzeln.
const LIST_MAX: usize = 500;

/// So viele Einträge gehen je Nachricht einer Ordnerliste bzw. Löschliste.
const ENTRIES_PER_MESSAGE: usize = 1000;

/// Ergebnis eines Datei-Threads: Auftragsnummer und Antwort.
type Finished = (u64, Value);

/// Ordnerabgleich: Gegenstelle, Auftragsnummer und ob es die eigene ist (dieser Rechner hat ihn
/// angestoßen). Eingehende Nachrichten mit `reply` gehören zu eigenen Nummern.
type DirKey = (String, u64, bool);

/// Quelle eines Ordnerabgleichs: sammelt die Liste des Ziels, dann schickt ein Thread den Rest.
struct DirSource {
    root: PathBuf,
    exclude: Vec<String>,
    delete: bool,
    entries: Vec<DirEntry>,
}

/// Ein Rechner, wie der Server ihn kennt.
#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub online: bool,
    pub sessions: Vec<RemoteSession>,
    /// Wie der Client sich zuletzt beschrieben hat.
    pub info: Option<ClientInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Message {
    from: String,
    text: String,
}

/// Auftraggebende Session einer vom Server gestarteten Session (auf dem Client).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Origin {
    peer: String,
    /// `CLAUDE_TUI_SESSION` der Session auf dem Server.
    session: String,
    title: String,
}

/// Was über einen Neustart hinweg erhalten bleibt.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    inbox: BTreeMap<String, VecDeque<Message>>,
    origins: BTreeMap<String, Origin>,
    /// Server: wann ein Client zuletzt verbunden war (ms seit 1970), je Schlüssel.
    #[serde(default)]
    seen: BTreeMap<String, u64>,
}

/// Offener Auftrag dieses Rechners, auf dessen Ergebnis eine Session wartet (`poll`).
enum Op {
    Start {
        peer: String,
    },
    Put {
        peer: String,
    },
    Get {
        peer: String,
    },
    /// Beenden bzw. Löschen; `notice`: aus der Sessionliste angestoßen, das Ergebnis kommt als
    /// Hinweis statt per `poll`.
    Stop {
        peer: String,
        notice: Option<String>,
    },
}

impl Op {
    fn peer(&self) -> &str {
        match self {
            Op::Start { peer } | Op::Put { peer } | Op::Get { peer } | Op::Stop { peer, .. } => {
                peer
            }
        }
    }
}

/// Eingehende Datei: Ziel, und sobald `FileOpen` kam, die offene Teil-Datei.
struct Transfer {
    target: PathBuf,
    overwrite: bool,
    file: Option<Incoming>,
}

/// Per `wait_message` oder `inbox` herausgegebene Nachrichten, bis ihr Empfang bestätigt ist.
struct Handed {
    /// Postfach, in das sie ohne Bestätigung zurückkommen.
    key: String,
    messages: Vec<Message>,
    since: Instant,
}

struct Waiter {
    session: String,
    /// Nur Nachrichten, deren Absender dies enthält (ohne Groß-/Kleinschreibung).
    from: Option<String>,
    reply: Sender<Value>,
    until: Instant,
}

pub struct RemoteState {
    pub settings: Settings,
    link: Option<Arc<Link>>,
    calls: Receiver<Call>,
    /// Client: Zustand der Verbindung zum Server.
    pub client_state: Option<ClientState>,
    /// Server: bekannte Clients je Schlüssel.
    pub nodes: BTreeMap<String, Node>,
    /// Server: Clients, die auf die Bestätigung der Kopplung warten (Schlüssel, Name, Code).
    pairing: VecDeque<(String, String, String)>,
    inbox: BTreeMap<String, VecDeque<Message>>,
    origins: BTreeMap<String, Origin>,
    waiters: Vec<Waiter>,
    handed: HashMap<u64, Handed>,
    next_req: u64,
    pending: HashMap<u64, (Op, Instant)>,
    /// Ergebnisse offener Aufträge, bis `poll` sie abholt.
    results: HashMap<u64, Value>,
    /// Ergebnisse der Datei-Threads (Lesefehler beim Senden).
    finished: (Sender<Finished>, Receiver<Finished>),
    /// Dateien, die die Gegenseite hierher schreibt: (Gegenstelle, ihre Nummer).
    put_targets: HashMap<(String, u64), Transfer>,
    /// Dateien, die dieser Rechner angefordert hat: eigene Nummer.
    get_transfers: HashMap<u64, Transfer>,
    /// Ordnerabgleiche, deren Quelle dieser Rechner ist, bis die Liste des Ziels vollständig ist.
    dir_sources: HashMap<DirKey, DirSource>,
    /// Ordnerabgleiche, deren Ziel dieser Rechner ist.
    dir_targets: HashMap<DirKey, DirTarget>,
    /// Fortschritt laufender Übertragungen, Schlüssel wie bei Ordnerabgleichen.
    meters: HashMap<DirKey, Arc<Meter>>,
    /// Letztes Neuzeichnen wegen laufender Übertragungen.
    meters_drawn: Option<Instant>,
    /// Sessions, denen nach dem eingefügten Text noch das Enter fehlt.
    enter_due: Vec<(SessionId, Instant)>,
    last_sessions: Option<(Vec<RemoteSession>, Instant)>,
    /// Client: zuletzt gemeldeter Bildschirm je Session, die vor ihrem Auftrag auf eine
    /// Entscheidung wartet — dieselbe Rückfrage wird nur einmal gemeldet.
    stuck_reported: HashMap<SessionId, String>,
    /// Server: wann ein Client zuletzt verbunden war (ms seit 1970).
    seen: BTreeMap<String, u64>,
    /// Letztes Aufräumen (siehe [`CLEANUP_INTERVAL`]).
    last_cleanup: Option<Instant>,
    /// Fehler beim Starten der Rolle (Port belegt …).
    pub error: Option<String>,
    /// Zuletzt dem Dispatcher gemeldete Rechner und wann.
    dispatch_nodes: Option<(Vec<NodeView>, Instant)>,
}

impl RemoteState {
    pub fn new() -> Self {
        let saved: Saved = paths::config_dir()
            .and_then(|d| fs::read_to_string(d.join(STATE_FILE)).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            settings: Settings::load(),
            link: None,
            calls: api::register(),
            client_state: None,
            nodes: BTreeMap::new(),
            pairing: VecDeque::new(),
            inbox: saved.inbox,
            origins: saved.origins,
            waiters: Vec::new(),
            handed: HashMap::new(),
            next_req: 0,
            pending: HashMap::new(),
            results: HashMap::new(),
            finished: mpsc::channel(),
            put_targets: HashMap::new(),
            get_transfers: HashMap::new(),
            dir_sources: HashMap::new(),
            dir_targets: HashMap::new(),
            meters: HashMap::new(),
            meters_drawn: None,
            enter_due: Vec::new(),
            stuck_reported: HashMap::new(),
            seen: saved.seen,
            last_cleanup: None,
            last_sessions: None,
            error: None,
            dispatch_nodes: None,
        }
    }

    fn save(&self) {
        let Some(dir) = paths::config_dir() else {
            return;
        };
        // Noch nicht bestätigte Nachrichten gelten nach einem Neustart als ungelesen.
        let mut inbox = self.inbox.clone();
        for handed in self.handed.values() {
            let queue = inbox.entry(handed.key.clone()).or_default();
            for message in handed.messages.iter().rev() {
                queue.push_front(message.clone());
            }
        }
        let saved = Saved {
            inbox,
            origins: self.origins.clone(),
            seen: self.seen.clone(),
        };
        if let Ok(text) = serde_json::to_string(&saved) {
            let _ = paths::write_atomic(&dir.join(STATE_FILE), text);
        }
    }

    /// Ungelesene Nachrichten einer Session (`keys`: Start-ID und aktuelle Claude-ID).
    pub fn unread(&self, keys: [&str; 2]) -> usize {
        keys.iter()
            .filter_map(|k| self.inbox.get(*k))
            .map(VecDeque::len)
            .sum()
    }

    /// Hat der Server diese Session gestartet (nur auf dem Client)?
    pub fn is_remote_started(&self, keys: [&str; 2]) -> bool {
        keys.iter().any(|k| self.origins.contains_key(*k))
    }

    fn origin_of(&self, keys: [&str; 2]) -> Option<&Origin> {
        keys.iter().find_map(|k| self.origins.get(*k))
    }

    fn next_req(&mut self) -> u64 {
        self.next_req += 1;
        self.next_req
    }

    /// Schlüssel des Servers (nur auf dem Client, solange verbunden).
    fn server_peer(&self) -> Option<String> {
        self.link
            .as_ref()?
            .connected()
            .into_iter()
            .next()
            .map(|(k, _)| k)
    }

    fn node_by_name(&self, name: &str) -> Option<(String, &Node)> {
        self.nodes
            .iter()
            .find(|(key, node)| node.name.eq_ignore_ascii_case(name) || *key == name)
            .map(|(k, n)| (k.clone(), n))
    }

    /// Zeile für die Anzeige unten in der Sessionliste.
    pub fn summary(&self) -> Option<String> {
        match self.settings.mode {
            Mode::Off => None,
            Mode::Server => Some(match &self.error {
                Some(error) => format!("server: {error}"),
                None => format!("server on port {}", self.settings.port),
            }),
            Mode::Client => Some(match (&self.error, &self.client_state) {
                (Some(error), _) => format!("client: {error}"),
                (None, Some(ClientState::Connected { server })) => format!("connected to {server}"),
                (None, Some(ClientState::Pending { code })) => {
                    format!("confirm code {code} on {}", self.settings.host)
                }
                (None, Some(ClientState::Offline { error })) => {
                    format!("{} offline – {error}", self.settings.host)
                }
                (None, Some(ClientState::Connecting) | None) => {
                    format!("connecting to {} …", self.settings.host)
                }
            }),
        }
    }
}

fn status_name(status: Status) -> &'static str {
    match status {
        Status::Starting => "starting",
        Status::Working => "working",
        Status::Waiting => "waiting",
        Status::Idle => "idle",
        Status::Exited => "exited",
    }
}

/// Zustand, wie der Client ihn meldet (`status_name`), zurück in einen [`Status`].
fn remote_status(name: &str) -> Status {
    match name {
        "starting" => Status::Starting,
        "working" => Status::Working,
        "waiting" => Status::Waiting,
        "exited" => Status::Exited,
        _ => Status::Idle,
    }
}

fn arg<'a>(args: &'a Value, name: &str) -> &'a str {
    args.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
        },
    })
}

const DIR_LIST: &str = "List the files in a directory on the other machine (remote_path, relative \
     to the target session's directory; default the directory itself), recursively with size, \
     without copying anything: to check what is there before or after dir_put / dir_get. exclude \
     as for dir_put.";

/// Gemeinsamer Teil der Beschreibung von `dir_put` und `dir_get`.
const DIR_SYNC: &str = "Only files that are missing or differ in size or modification time are \
     copied, so calling it again after an interruption or a failure continues where it stopped. \
     exclude: name patterns to skip, e.g. [\"bin\", \"obj\", \"*.pdb\"] (* and ?; a pattern with / \
     matches the path from the directory). delete: also remove files in the receiving directory \
     that the sending one does not have (excluded ones stay). Files up to 1 GiB each.";

fn dir_properties(with_target: bool) -> Value {
    let text = json!({ "type": "string" });
    let mut properties = json!({
        "local_path": text,
        "remote_path": text,
        "exclude": { "type": "array", "items": { "type": "string" } },
        "delete": { "type": "boolean" },
    });
    if with_target {
        properties["target"] = text;
    }
    properties
}

/// Werkzeuge der Session: auf dem Server alle, auf dem Client nur für vom Server gestartete
/// Sessions die Rückrichtung zur auftraggebenden Session.
fn tools(mode: Mode, has_origin: bool) -> Value {
    let text = json!({ "type": "string" });
    let wait = tool(
        "wait_message",
        "Block until a message for this session arrives and return it (default 600 s, at most \
         3600 s). from: only messages whose sender (as shown in [from …]) contains this text, \
         e.g. a machine, session id or title; the others stay queued. Without waiting, messages \
         are typed into this session as a prompt once it is idle.",
        json!({ "timeout_seconds": { "type": "integer" }, "from": text }),
        &[],
    );
    let inbox = tool(
        "inbox",
        "Return and clear the messages for this session that have not been delivered yet.",
        json!({}),
        &[],
    );
    match mode {
        Mode::Off => json!([]),
        Mode::Server => json!([
            tool(
                "nodes",
                "List the client machines connected to this claude-tui and the sessions running there.",
                json!({}),
                &[],
            ),
            tool(
                "session_start",
                "Start a new Claude Code session on a client machine in directory cwd (a path on \
                 that machine). The prompt is all the session gets: include what to do, where, and \
                 what to report. title names the session in claude-tui on both machines: derive \
                 it from this session's title (nodes shows it) plus the task, e.g. \"<own title> · \
                 server tests\", so the two are easy to match. Optional: model (Claude Code \
                 --model, e.g. sonnet) and permission_mode (default, acceptEdits, plan or auto) — \
                 nobody may be at that machine to answer permission prompts, so pick a mode that \
                 lets the task run. Returns the target id <node>/<session-id>.",
                json!({
                    "node": text,
                    "cwd": text,
                    "prompt": text,
                    "title": text,
                    "model": text,
                    "permission_mode": { "type": "string", "enum": PERMISSION_MODES },
                }),
                &["node", "cwd", "prompt"],
            ),
            tool(
                "send",
                "Send a message to a session on a client machine (target <node>/<session-id> as \
                 session_start returns it or nodes lists it; the same for all tools with a target). \
                 <node>/@<name> works too, but Claude Code gives the session a new name whenever it \
                 restarts: use it right away, never keep it for later. It is queued while the \
                 machine is offline.",
                json!({ "target": text, "text": text }),
                &["target", "text"],
            ),
            inbox,
            wait,
            tool(
                "session_status",
                "Show the state of a session on a client machine.",
                json!({ "target": text }),
                &["target"],
            ),
            tool(
                "session_stop",
                "End a session on a client machine. Without delete it stays saved there and can \
                 be resumed; with delete: true its transcript is removed too, so nothing of it is \
                 left on that machine.",
                json!({ "target": text, "delete": { "type": "boolean" } }),
                &["target"],
            ),
            tool(
                "session_resume",
                "Continue an ended session on a client machine (nodes lists it as exited) with its \
                 conversation. prompt, if given, is typed in as the next task once it is ready; \
                 model and permission_mode as for session_start.",
                json!({
                    "target": text,
                    "prompt": text,
                    "model": text,
                    "permission_mode": { "type": "string", "enum": PERMISSION_MODES },
                }),
                &["target"],
            ),
            tool(
                "session_interrupt",
                "Interrupt what a session on a client machine is doing right now, like pressing \
                 Esc there; it stays open and waits for the next message.",
                json!({ "target": text }),
                &["target"],
            ),
            tool(
                "file_put",
                "Copy a file from this machine (local_path, absolute or relative to this session's \
                 directory) to the target session's machine (remote_path, relative to its \
                 directory).",
                json!({
                    "target": text, "local_path": text, "remote_path": text,
                    "overwrite": { "type": "boolean" },
                }),
                &["target", "local_path", "remote_path"],
            ),
            tool(
                "file_get",
                "Copy a file from the target session's machine (remote_path, relative to its \
                 directory) to this machine (local_path, absolute or relative to this session's \
                 directory).",
                json!({
                    "target": text, "remote_path": text, "local_path": text,
                    "overwrite": { "type": "boolean" },
                }),
                &["target", "remote_path", "local_path"],
            ),
            tool(
                "dir_list",
                DIR_LIST,
                json!({
                    "target": text, "remote_path": text,
                    "exclude": { "type": "array", "items": { "type": "string" } },
                }),
                &["target"],
            ),
            tool(
                "dir_put",
                &format!(
                    "Bring a directory on the target session's machine (remote_path, relative to \
                     its directory; created if missing) up to date with a directory on this \
                     machine (local_path, absolute or relative to this session's directory). {}",
                    DIR_SYNC
                ),
                dir_properties(true),
                &["target", "local_path", "remote_path"],
            ),
            tool(
                "dir_get",
                &format!(
                    "Bring a directory on this machine (local_path, absolute or relative to this \
                     session's directory; created if missing) up to date with a directory on the \
                     target session's machine (remote_path, relative to its directory). {}",
                    DIR_SYNC
                ),
                dir_properties(true),
                &["target", "remote_path", "local_path"],
            ),
        ]),
        Mode::Client if has_origin => json!([
            tool(
                "dir_list",
                DIR_LIST,
                json!({
                    "remote_path": text,
                    "exclude": { "type": "array", "items": { "type": "string" } },
                }),
                &[],
            ),
            tool(
                "send",
                "Send a message to the session that started this one (target \"origin\", the \
                 default). Use it for progress and results.",
                json!({ "text": text, "target": text }),
                &["text"],
            ),
            inbox,
            wait,
            tool(
                "file_put",
                "Copy a file from this machine (local_path, absolute or relative to this session's \
                 directory) to the origin session's machine (remote_path, relative to its directory).",
                json!({
                    "local_path": text, "remote_path": text, "overwrite": { "type": "boolean" },
                }),
                &["local_path", "remote_path"],
            ),
            tool(
                "file_get",
                "Copy a file from the origin session's machine (remote_path, relative to its \
                 directory) to this machine (local_path, absolute or relative to this session's \
                 directory).",
                json!({
                    "remote_path": text, "local_path": text, "overwrite": { "type": "boolean" },
                }),
                &["remote_path", "local_path"],
            ),
            tool(
                "dir_put",
                &format!(
                    "Bring a directory on the origin session's machine (remote_path, relative to \
                     its directory; created if missing) up to date with a directory on this \
                     machine (local_path, absolute or relative to this session's directory). {}",
                    DIR_SYNC
                ),
                dir_properties(false),
                &["local_path", "remote_path"],
            ),
            tool(
                "dir_get",
                &format!(
                    "Bring a directory on this machine (local_path, absolute or relative to this \
                     session's directory; created if missing) up to date with a directory on the \
                     origin session's machine (remote_path, relative to its directory). {}",
                    DIR_SYNC
                ),
                dir_properties(false),
                &["remote_path", "local_path"],
            ),
        ]),
        Mode::Client => json!([]),
    }
}

impl App {
    /// Startet die gespeicherte Rolle (beim Programmstart und nach dem Dialog).
    pub(super) fn start_remote(&mut self) {
        let remote = &mut self.remote;
        remote.link = None;
        remote.error = None;
        remote.client_state = None;
        remote.nodes.clear();
        let settings = remote.settings.clone();
        if settings.mode == Mode::Off {
            return;
        }
        let Some(dir) = paths::config_dir() else {
            remote.error = Some("no config directory".to_string());
            return;
        };
        let identity = match Identity::load_or_create_in(&dir) {
            Ok(identity) => identity,
            Err(e) => {
                remote.error = Some(format!("{e:#}"));
                return;
            }
        };
        let name = settings.display_name();
        let link = match settings.mode {
            Mode::Server => Link::server(settings.port, identity, name, Some(dir)),
            Mode::Client => Link::client(
                settings.host.clone(),
                settings.port,
                identity,
                name,
                Some(dir),
            ),
            Mode::Off => return,
        };
        match link {
            Ok(link) => {
                if settings.mode == Mode::Server {
                    for peer in link.peers().peers {
                        remote.nodes.insert(
                            peer.key,
                            Node {
                                name: peer.name,
                                online: false,
                                sessions: Vec::new(),
                                info: None,
                            },
                        );
                    }
                }
                remote.link = Some(Arc::new(link));
            }
            Err(e) => remote.error = Some(format!("{e:#}")),
        }
    }

    /// `--mcp-config` für eine neue Session, solange eine Rolle aktiv ist.
    pub(super) fn remote_args(&self) -> Vec<String> {
        if self.remote.settings.mode == Mode::Off {
            return Vec::new();
        }
        match crate::hooks::write_mcp_config() {
            Ok(file) => vec![
                "--mcp-config".to_string(),
                file.to_string_lossy().into_owned(),
            ],
            Err(_) => Vec::new(),
        }
    }

    /// Hintergrundarbeit je Durchlauf; `true`, wenn sich Sichtbares geändert hat.
    pub(super) fn remote_tick(&mut self) -> bool {
        let mut changed = false;
        let events = self
            .remote
            .link
            .as_ref()
            .map(|l| l.poll())
            .unwrap_or_default();
        for event in events {
            changed = true;
            // Rechner und ihre Sessions stehen in der Sessionliste.
            self.list_dirty = true;
            self.on_link_event(event);
        }
        while let Ok((req, result)) = self.remote.finished.1.try_recv() {
            self.finish_op(req, result);
        }
        let calls: Vec<Call> = self.remote.calls.try_iter().collect();
        for call in calls {
            self.on_call(call);
        }
        let now = Instant::now();
        let expired: Vec<Waiter> = {
            let (gone, keep) = std::mem::take(&mut self.remote.waiters)
                .into_iter()
                .partition(|w| w.until <= now);
            self.remote.waiters = keep;
            gone
        };
        for waiter in expired {
            let _ = waiter.reply.send(json!({ "empty": true }));
        }
        self.remote
            .pending
            .retain(|_, (_, since)| since.elapsed() < PENDING_MAX);
        changed |= self.requeue_unconfirmed();
        changed |= self.tick_meters();
        changed |= self.deliver_inbox();
        self.report_sessions();
        self.report_dispatch_nodes();
        self.cleanup_remote();
        if self.menu.is_none() && self.remote_picker.is_none() {
            if let Some((peer, name, code)) = self.remote.pairing.pop_front() {
                self.menu = Some(Menu::confirm_pair(&name, &code, peer));
                changed = true;
            }
        }
        changed
    }

    fn on_link_event(&mut self, event: Event) {
        match event {
            Event::Connected { peer, name } => {
                if self.remote.settings.mode == Mode::Server {
                    let node = self.remote.nodes.entry(peer.clone()).or_insert(Node {
                        name: name.clone(),
                        online: true,
                        sessions: Vec::new(),
                        info: None,
                    });
                    node.name = name.clone();
                    node.online = true;
                    self.remote.seen.insert(peer, now_ms());
                    self.remote.save();
                    self.flash_notice(format!("{name} connected"));
                } else {
                    // Neue Verbindung: dem Server gleich den Stand melden.
                    self.remote.last_sessions = None;
                }
            }
            Event::Disconnected { peer } => {
                if let Some(node) = self.remote.nodes.get_mut(&peer) {
                    node.online = false;
                    let name = node.name.clone();
                    self.flash_notice(format!("{name} disconnected"));
                    self.remote.seen.insert(peer.clone(), now_ms());
                    self.remote.save();
                }
                self.fail_transfers(&peer);
            }
            Event::PairRequest { peer, name, code } => {
                self.remote.pairing.push_back((peer, name, code));
            }
            Event::Client(state) => {
                if let ClientState::Connected { server } = &state {
                    self.flash_notice(format!("connected to {server}"));
                }
                self.remote.client_state = Some(state);
            }
            Event::Received { peer, body } => self.on_body(peer, body),
        }
    }

    /// Server: Kopplung bestätigen bzw. ablehnen (aus der Rückfrage).
    pub(super) fn decide_pairing(&mut self, peer: &str, accept: bool) {
        if let Some(link) = &self.remote.link {
            link.decide(peer, accept);
        }
    }

    pub(super) fn open_remote_picker(&mut self) {
        let settings = &self.remote.settings;
        let peers = match &self.remote.link {
            Some(link) => link.peers(),
            None => paths::config_dir()
                .map(|d| Peers::load_from(&d))
                .unwrap_or_default(),
        };
        self.remote_picker = Some(RemotePicker::new(
            settings.mode,
            settings.port,
            &settings.host,
            peers.peers,
            settings.display_name(),
        ));
    }

    /// Hebt die Kopplung mit einem Rechner auf (Schlüssel); eine offene Verbindung endet.
    pub(super) fn forget_peer(&mut self, key: &str) {
        match &self.remote.link {
            Some(link) => link.forget(key),
            None => {
                if let Some(dir) = paths::config_dir() {
                    let mut peers = Peers::load_from(&dir);
                    if peers.remove(key) {
                        let _ = peers.save_to(&dir);
                    }
                }
            }
        }
        self.remote.nodes.remove(key);
        if self.remote.seen.remove(key).is_some() {
            self.remote.save();
        }
        self.list_dirty = true;
    }

    /// Räumt höchstens alle [`CLEANUP_INTERVAL`] auf, sobald die Protokolle eingelesen sind.
    fn cleanup_remote(&mut self) {
        if self.loading()
            || self
                .remote
                .last_cleanup
                .is_some_and(|t| t.elapsed() < CLEANUP_INTERVAL)
        {
            return;
        }
        self.remote.last_cleanup = Some(Instant::now());
        match self.remote.settings.mode {
            Mode::Client => self.delete_old_remote_started(),
            Mode::Server => self.forget_absent_clients(now_ms()),
            Mode::Off => {}
        }
    }

    /// Client: beendete Sessions des Servers löschen, die `keep_days` nicht mehr geändert wurden;
    /// Verweise auf Sessions, von denen nichts mehr gespeichert ist, fallen weg.
    fn delete_old_remote_started(&mut self) {
        let days = self.remote.settings.keep_days;
        if days == 0 {
            return;
        }
        let keep = Duration::from_secs(days * 24 * 60 * 60);
        let old: Vec<String> = self
            .remote
            .origins
            .keys()
            .filter(|key| self.session_by_key(key).is_none())
            .filter(|key| {
                self.store
                    .get(key)
                    .is_none_or(|s| s.modified.elapsed().is_ok_and(|age| age >= keep))
            })
            .cloned()
            .collect();
        for key in old {
            let _ = self.delete_for_server(&key, None);
        }
    }

    /// Server: Clients vergessen, die `forget_after_days` nicht verbunden waren. Wer noch keinen
    /// Zeitpunkt hat (gekoppelt vor dieser Version), bekommt jetzt einen.
    fn forget_absent_clients(&mut self, now: u64) {
        for (key, node) in &self.remote.nodes {
            if node.online {
                self.remote.seen.insert(key.clone(), now);
            } else {
                self.remote.seen.entry(key.clone()).or_insert(now);
            }
        }
        let nodes = &self.remote.nodes;
        self.remote.seen.retain(|key, _| nodes.contains_key(key));
        self.remote.save();
        let days = self.remote.settings.forget_after_days;
        let gone = absent(&self.remote.nodes, &self.remote.seen, now, days);
        for (key, name) in gone {
            self.forget_peer(&key);
            self.flash_notice(format!("forgot {name}: not connected for {days} days"));
        }
    }

    /// Beendet Server bzw. Client; Port und Server bleiben fürs nächste Einrichten gespeichert.
    pub(super) fn stop_remote(&mut self) {
        let settings = &self.remote.settings;
        let choice = Choice {
            mode: Mode::Off,
            port: settings.port,
            host: settings.host.clone(),
        };
        self.apply_remote(choice);
        self.flash_notice("remote off".to_string());
    }

    pub(super) fn apply_remote(&mut self, choice: Choice) {
        let settings = &mut self.remote.settings;
        let restart = settings.mode != choice.mode
            || (choice.mode != Mode::Off && settings.port != choice.port)
            || (choice.mode == Mode::Client && settings.host != choice.host);
        settings.mode = choice.mode;
        if choice.port > 0 {
            settings.port = choice.port;
        }
        if choice.mode == Mode::Client {
            settings.host = choice.host;
        }
        if let Err(e) = settings.save() {
            self.notice = Some(format!("{e:#}"));
        }
        if restart {
            self.start_remote();
            self.list_dirty = true;
            if let Some(error) = &self.remote.error {
                self.notice = Some(error.clone());
            } else if self.remote.settings.mode != Mode::Off {
                // Laufende Sessions bekommen die Werkzeuge erst mit einem Neustart.
                self.flash_notice(
                    "remote on – sessions started from now on get the tools".to_string(),
                );
            }
        }
    }

    /// Laufende Session zu einer Adresse (Start-ID oder aktuelle Claude-ID).
    fn session_by_key(&self, key: &str) -> Option<SessionId> {
        self.sessions
            .iter()
            .find(|s| s.hook_id() == key || s.claude_id == key)
            .map(|s| s.id)
    }

    /// Client: Hat `peer` die Session gestartet? Der Auftraggeber steht unter der Claude-ID beim
    /// Start; hat sie sich seither geändert (`/clear`), meldet der Client die neue — deshalb über
    /// beide Schlüssel der laufenden Session.
    fn started_by_peer(&self, peer: &str, session: &str) -> bool {
        let origin = match self.session_by_key(session).and_then(|id| self.keys_of(id)) {
            Some([start, current]) => self.remote.origin_of([&start, &current]).cloned(),
            None => self.remote.origins.get(session).cloned(),
        };
        origin.is_some_and(|o| o.peer == peer)
    }

    fn keys_of(&self, id: SessionId) -> Option<[String; 2]> {
        self.session(id)
            .map(|s| [s.hook_id().to_string(), s.claude_id.clone()])
    }

    /// Arbeitsordner einer Session (laufend oder gespeichert).
    fn dir_of(&self, key: &str) -> Option<PathBuf> {
        match self.session_by_key(key).and_then(|id| self.session(id)) {
            Some(session) => Some(session.cwd.clone()),
            None => self.store.get(key).map(|s| s.cwd),
        }
    }

    fn send_reliable(&self, peer: &str, body: Body) {
        if let Some(link) = &self.remote.link {
            link.send_reliable(peer, body);
        }
    }

    fn send_data(&self, peer: &str, body: Body) -> bool {
        self.remote
            .link
            .as_ref()
            .is_some_and(|link| link.send(peer, body))
    }

    // ── Eingehende Nachrichten der Gegenseite ─────────────────────────────────────────────────

    fn on_body(&mut self, peer: String, body: Body) {
        match body {
            Body::Deliver { to, from, text } => {
                let message = Message { from, text };
                self.remote
                    .inbox
                    .entry(to.clone())
                    .or_default()
                    .push_back(message);
                self.remote.save();
                self.answer_waiters();
            }
            Body::Start {
                req,
                origin,
                origin_title,
                cwd,
                prompt,
                options,
            } => {
                let (session, error) =
                    match self.start_for(&peer, origin, origin_title, &cwd, prompt, options) {
                        Ok(id) => (Some(id), None),
                        Err(e) => (None, Some(format!("{e:#}"))),
                    };
                self.send_reliable(
                    &peer,
                    Body::Started {
                        req,
                        session,
                        error,
                    },
                );
            }
            Body::Resume {
                req,
                session,
                prompt,
                options,
            } => {
                let (session, error) = match self.resume_for(&peer, &session, prompt, options) {
                    Ok(id) => (Some(id), None),
                    Err(e) => (None, Some(format!("{e:#}"))),
                };
                self.send_reliable(
                    &peer,
                    Body::Started {
                        req,
                        session,
                        error,
                    },
                );
            }
            Body::Interrupt { req, session } => {
                let error = self.interrupt_for(&peer, &session).err();
                self.send_reliable(&peer, Body::Stopped { req, error });
            }
            Body::Started {
                req,
                session,
                error,
            } => {
                let name = self
                    .remote
                    .nodes
                    .get(&peer)
                    .map_or_else(|| "?".to_string(), |n| n.name.clone());
                let result = match (session, error) {
                    (Some(id), _) => api::ok(format!(
                        "started {name}/{id}; it reports back with messages to this session"
                    )),
                    (None, error) => {
                        api::error(&error.unwrap_or_else(|| "start failed".to_string()))
                    }
                };
                self.finish_op(req, result);
            }
            Body::Stop {
                req,
                session,
                delete,
                any,
            } => {
                let result = self.stop_for(&peer, &session, delete, any);
                if req != 0 {
                    let error = result.err();
                    self.send_reliable(&peer, Body::Stopped { req, error });
                }
            }
            Body::Stopped { req, error } => match self.remote.pending.remove(&req) {
                Some((Op::Stop { notice, .. }, _)) => match notice {
                    Some(target) => self.flash_notice(match error {
                        None => format!("{target} deleted"),
                        Some(e) => format!("{target}: {e}"),
                    }),
                    None => {
                        let result = match error {
                            None => api::ok("done"),
                            Some(e) => api::error(&e),
                        };
                        self.remote.results.insert(req, result);
                    }
                },
                Some(other) => {
                    self.remote.pending.insert(req, other);
                }
                None => {}
            },
            Body::Sessions { sessions, info } => {
                if let Some(node) = self.remote.nodes.get_mut(&peer) {
                    node.sessions = sessions;
                    if info.is_some() {
                        node.info = info;
                    }
                }
            }
            Body::FilePut {
                req,
                session,
                path,
                overwrite,
            } => match self.file_target(&peer, &session, &path) {
                Ok(target) => {
                    self.remote.put_targets.insert(
                        (peer, req),
                        Transfer {
                            target,
                            overwrite,
                            file: None,
                        },
                    );
                }
                Err(e) => self.file_result(&peer, req, Err(format!("{e:#}"))),
            },
            Body::FileGet { req, session, path } => {
                match self.file_target(&peer, &session, &path) {
                    Ok(source) => self.stream_file(peer, req, true, source),
                    Err(e) => self.file_result(&peer, req, Err(format!("{e:#}"))),
                }
            }
            Body::DirList {
                req,
                session,
                path,
                exclude,
            } => self.list_dir(peer, req, &session, &path, exclude),
            Body::DirListed {
                req,
                error,
                listing,
            } => {
                let result = match error {
                    None => api::ok(listing),
                    Some(e) => api::error(&e),
                };
                self.finish_op(req, result);
            }
            Body::DirPut { req, session, path } => {
                let target = self
                    .file_target(&peer, &session, &path)
                    .and_then(DirTarget::new);
                match target {
                    Ok(target) => {
                        let root = target.root().to_path_buf();
                        self.remote
                            .dir_targets
                            .insert((peer.clone(), req, false), target);
                        self.send_listing(peer, req, true, root);
                    }
                    Err(e) => self.file_result(&peer, req, Err(format!("{e:#}"))),
                }
            }
            Body::DirGet {
                req,
                session,
                path,
                exclude,
                delete,
            } => match self.file_target(&peer, &session, &path) {
                Ok(root) if root.is_dir() => {
                    self.remote.dir_sources.insert(
                        (peer, req, false),
                        DirSource {
                            root,
                            exclude,
                            delete,
                            entries: Vec::new(),
                        },
                    );
                }
                Ok(root) => {
                    let error = format!("{} is not a directory", root.display());
                    self.file_result(&peer, req, Err(error));
                }
                Err(e) => self.file_result(&peer, req, Err(format!("{e:#}"))),
            },
            Body::DirEntries {
                req,
                reply,
                entries,
                last,
            } => {
                let key = (peer.clone(), req, reply);
                let Some(source) = self.remote.dir_sources.get_mut(&key) else {
                    return;
                };
                source.entries.extend(entries);
                if last {
                    if let Some(source) = self.remote.dir_sources.remove(&key) {
                        self.sync_dir(peer, req, !reply, source);
                    }
                }
            }
            Body::DirRemove { req, reply, paths } => {
                if let Some(target) = self.remote.dir_targets.get_mut(&(peer, req, reply)) {
                    target.remove(&paths);
                }
            }
            Body::DirPlan {
                req,
                reply,
                files,
                bytes,
            } => {
                if self
                    .remote
                    .dir_targets
                    .contains_key(&(peer.clone(), req, reply))
                {
                    self.meter(&peer, req, reply, false).plan(files, bytes);
                }
            }
            Body::DirEnd {
                req,
                reply,
                error,
                summary,
            } => {
                self.finish_meter(&peer, req, reply);
                let Some(target) = self.remote.dir_targets.remove(&(peer.clone(), req, reply))
                else {
                    return;
                };
                let result = target.finish(error, &summary);
                if reply {
                    self.finish_op(req, result.map_or_else(|e| api::error(&e), api::ok));
                } else {
                    self.file_result(&peer, req, result);
                }
            }
            Body::FileOpen {
                req,
                reply,
                path,
                size,
                mtime,
            } => {
                if let Some(path) = path {
                    if let Some(target) = self.remote.dir_targets.get_mut(&(peer, req, reply)) {
                        target.open(&path, size, mtime);
                    }
                    return;
                }
                let transfer = if reply {
                    self.remote.get_transfers.get_mut(&req)
                } else {
                    self.remote.put_targets.get_mut(&(peer.clone(), req))
                };
                let Some(transfer) = transfer else {
                    return;
                };
                match Incoming::create(transfer.target.clone(), transfer.overwrite, size, None) {
                    Ok(file) => {
                        transfer.file = Some(file);
                        self.meter(&peer, req, reply, false).plan(1, size);
                    }
                    Err(e) => self.transfer_failed(&peer, req, reply, format!("{e:#}")),
                }
            }
            Body::FileChunk { req, reply, data } => {
                let key = (peer, req, reply);
                if let Some(meter) = self.remote.meters.get(&key) {
                    meter.add_bytes(data.len() as u64);
                }
                if let Some(target) = self.remote.dir_targets.get_mut(&key) {
                    target.write(&data);
                    return;
                }
                let (peer, req, reply) = key;
                let transfer = if reply {
                    self.remote.get_transfers.get_mut(&req)
                } else {
                    self.remote.put_targets.get_mut(&(peer.clone(), req))
                };
                let Some(file) = transfer.and_then(|t| t.file.as_mut()) else {
                    return;
                };
                if let Err(e) = file.write(&data) {
                    self.transfer_failed(&peer, req, reply, format!("{e:#}"));
                }
            }
            Body::FileClose {
                req,
                reply,
                sha256,
                error,
            } => {
                let key = (peer, req, reply);
                if let Some(meter) = self.remote.meters.get(&key) {
                    meter.file_done();
                }
                if let Some(target) = self.remote.dir_targets.get_mut(&key) {
                    target.close(&sha256, error);
                    return;
                }
                let (peer, req, reply) = key;
                self.finish_meter(&peer, req, reply);
                let transfer = if reply {
                    self.remote.get_transfers.remove(&req)
                } else {
                    self.remote.put_targets.remove(&(peer.clone(), req))
                };
                let Some(file) = transfer.and_then(|t| t.file) else {
                    return;
                };
                let result = match error {
                    Some(error) => Err(error),
                    None => file
                        .finish(&sha256)
                        .map(|path| format!("written to {}", path.display()))
                        .map_err(|e| format!("{e:#}")),
                };
                if reply {
                    self.finish_op(req, result.map_or_else(|e| api::error(&e), api::ok));
                } else {
                    self.file_result(&peer, req, result);
                }
            }
            Body::FileResult { req, error, detail } => {
                let result = match error {
                    Some(error) => api::error(&error),
                    None => api::ok(detail),
                };
                self.remote.get_transfers.remove(&req);
                let key = (peer, req, true);
                self.remote.dir_sources.remove(&key);
                self.remote.dir_targets.remove(&key);
                self.finish_op(req, result);
            }
        }
    }

    fn transfer_failed(&mut self, peer: &str, req: u64, reply: bool, error: String) {
        self.finish_meter(peer, req, reply);
        if reply {
            self.remote.get_transfers.remove(&req);
            self.finish_op(req, api::error(&error));
        } else {
            self.remote.put_targets.remove(&(peer.to_string(), req));
            self.file_result(peer, req, Err(error));
        }
    }

    fn file_result(&self, peer: &str, req: u64, result: Result<String, String>) {
        let (error, detail) = match result {
            Ok(detail) => (None, detail),
            Err(error) => (Some(error), String::new()),
        };
        self.send_data(peer, Body::FileResult { req, error, detail });
    }

    /// Verbindung weg: halbe Dateien verwerfen, offene Datei-Aufträge an diese Gegenstelle
    /// scheitern lassen. Ein Start bleibt offen — seine Nachrichten werden nachgeliefert.
    fn fail_transfers(&mut self, peer: &str) {
        self.remote.meters.retain(|(p, _, _), _| p != peer);
        self.remote.put_targets.retain(|(p, _), _| p != peer);
        self.remote.dir_sources.retain(|(p, _, _), _| p != peer);
        self.remote.dir_targets.retain(|(p, _, _), _| p != peer);
        let failed: Vec<u64> = self
            .remote
            .pending
            .iter()
            // Start und Stop gehen als `Reliable` nach dem Wiederverbinden erneut hinaus.
            .filter(|(_, (op, _))| {
                op.peer() == peer && !matches!(op, Op::Start { .. } | Op::Stop { .. })
            })
            .map(|(req, _)| *req)
            .collect();
        for req in failed {
            self.remote.get_transfers.remove(&req);
            self.finish_op(req, api::error("connection lost during the transfer"));
        }
    }

    /// Pfad einer Datei in einer Session dieses Rechners, die die Gegenseite lesen oder schreiben
    /// will. Der Client lässt das nur für Sessions zu, die dieser Server gestartet hat.
    fn file_target(&self, peer: &str, session: &str, path: &str) -> anyhow::Result<PathBuf> {
        if self.remote.settings.mode == Mode::Client {
            let started_by_peer = self.started_by_peer(peer, session);
            anyhow::ensure!(
                started_by_peer,
                "the session was not started by this server"
            );
        }
        let dir = self
            .dir_of(session)
            .ok_or_else(|| anyhow::anyhow!("unknown session {session}"))?;
        files::confined(&dir, path)
    }

    /// Liest `source` in einem eigenen Thread und schickt es als `FileOpen` … `FileClose`.
    fn stream_file(&mut self, peer: String, req: u64, reply: bool, source: PathBuf) {
        let Some(link) = self.remote.link.clone() else {
            return;
        };
        let done = self.remote.finished.0.clone();
        let meter = self.meter(&peer, req, !reply, true);
        std::thread::spawn(move || {
            let result = send_one(&link, &peer, req, reply, &source, None, &meter);
            meter.finish();
            let error = match result {
                Ok(_) => return,
                Err(SendError::Lost) => "connection lost during the transfer".to_string(),
                Err(SendError::File(error)) => error,
            };
            report_failure(&link, &peer, req, reply, &done, error);
        });
    }

    /// Ziel eines Ordnerabgleichs: schickt der Quelle in einem eigenen Thread die Liste von `root`.
    fn send_listing(&self, peer: String, req: u64, reply: bool, root: PathBuf) {
        let Some(link) = self.remote.link.clone() else {
            return;
        };
        let done = self.remote.finished.0.clone();
        std::thread::spawn(move || {
            if let Err(SendError::File(error)) = send_entries(&link, &peer, req, reply, &root) {
                report_failure(&link, &peer, req, reply, &done, error);
            }
        });
    }

    /// Quelle eines Ordnerabgleichs: vergleicht in einem eigenen Thread mit der Liste des Ziels und
    /// schickt, was fehlt oder sich unterscheidet, dann die Löschliste und `DirEnd`.
    fn sync_dir(&mut self, peer: String, req: u64, reply: bool, source: DirSource) {
        let Some(link) = self.remote.link.clone() else {
            return;
        };
        let meter = self.meter(&peer, req, !reply, true);
        std::thread::spawn(move || {
            let result = send_dir(&link, &peer, req, reply, &source, &meter);
            meter.finish();
            let (error, summary) = match result {
                Ok(summary) => (None, summary),
                Err(SendError::File(error)) => (Some(error), String::new()),
                // Die Verbindung ist weg: Beide Seiten räumen beim Trennen auf.
                Err(SendError::Lost) => return,
            };
            let body = Body::DirEnd {
                req,
                reply,
                error,
                summary,
            };
            link.send_paced(&peer, body);
        });
    }

    /// Zähler einer Übertragung (`own`: Auftrag dieses Rechners), angelegt beim ersten Bedarf.
    fn meter(&mut self, peer: &str, req: u64, own: bool, sending: bool) -> Arc<Meter> {
        let name = self.peer_label(peer);
        self.remote
            .meters
            .entry((peer.to_string(), req, own))
            .or_insert_with(|| Arc::new(Meter::new(sending, name)))
            .clone()
    }

    fn finish_meter(&mut self, peer: &str, req: u64, own: bool) {
        if let Some(meter) = self.remote.meters.get(&(peer.to_string(), req, own)) {
            meter.finish();
        }
    }

    /// Name einer Gegenstelle für Anzeigen.
    fn peer_label(&self, peer: &str) -> String {
        if let Some(node) = self.remote.nodes.get(peer) {
            return node.name.clone();
        }
        match &self.remote.client_state {
            Some(ClientState::Connected { server }) => server.clone(),
            _ => "?".to_string(),
        }
    }

    /// Fertige Zähler entfernen; solange etwas läuft, zweimal je Sekunde neu zeichnen.
    fn tick_meters(&mut self) -> bool {
        let before = self.remote.meters.len();
        self.remote.meters.retain(|_, m| !m.is_done());
        if self.remote.meters.len() != before {
            return true;
        }
        if self.remote.meters.is_empty() {
            return false;
        }
        let due = self
            .remote
            .meters_drawn
            .is_none_or(|t| t.elapsed() >= METER_REDRAW);
        if due {
            self.remote.meters_drawn = Some(Instant::now());
        }
        due
    }

    /// Fortschritt für die Statusleiste: die zuletzt begonnene Übertragung, `+N` für weitere.
    pub fn transfer_text(&self) -> Option<String> {
        let latest = self.remote.meters.values().max_by_key(|m| m.started())?;
        let more = self.remote.meters.len() - 1;
        let mut text = latest.text();
        if more > 0 {
            text.push_str(&format!(" (+{more})"));
        }
        Some(text)
    }

    /// Ergebnis eines eigenen Auftrags: zum Abholen per `poll` bereitlegen.
    fn finish_op(&mut self, req: u64, result: Value) {
        self.remote
            .meters
            .retain(|(_, r, own), _| !(*own && *r == req));
        if self.remote.pending.remove(&req).is_some() {
            self.remote.results.insert(req, result);
        }
    }

    /// Client: Session im Auftrag des Servers starten.
    fn start_for(
        &mut self,
        peer: &str,
        origin: String,
        origin_title: String,
        cwd: &str,
        prompt: String,
        options: StartOptions,
    ) -> anyhow::Result<String> {
        let dir = PathBuf::from(cwd.trim());
        self.may_start_in(&dir)?;
        let args = launch_args(&options).map_err(anyhow::Error::msg)?;
        let id = self.spawn(&dir, Launch::New(args))?;
        let claude_id = self
            .session(id)
            .map(|s| s.claude_id.clone())
            .unwrap_or_default();
        self.place_in_free_window(id);
        let server = self
            .remote
            .client_state
            .as_ref()
            .and_then(|s| match s {
                ClientState::Connected { server } => Some(server.clone()),
                _ => None,
            })
            .unwrap_or_else(|| "the server".to_string());
        let text = format!(
            "[claude-tui: this session was started from {server} by the session \"{origin_title}\". \
             Report progress and results with the claude-tui tool send (target \"origin\"); copy \
             files with file_put / file_get, whole directories with dir_put / dir_get. Messages from the origin session are typed in here.]\
             \n\n{prompt}"
        );
        // Eigener Titel wie mit Ctrl+A r; Claude Code und der `@name` bleiben unberührt.
        if let Some(title) = options
            .title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
        {
            self.titles.insert(claude_id.clone(), title);
            self.save_state();
            self.list_dirty = true;
        }
        self.remote.origins.insert(
            claude_id.clone(),
            Origin {
                peer: peer.to_string(),
                session: origin,
                title: origin_title,
            },
        );
        // Der Auftrag kommt wie eine Nachricht, sobald die Session bereit ist.
        self.remote
            .inbox
            .entry(claude_id.clone())
            .or_default()
            .push_front(Message {
                from: String::new(),
                text,
            });
        self.remote.save();
        self.flash_notice(format!("{server} started a session in {cwd}"));
        Ok(claude_id)
    }

    /// Client: Meldet der auftraggebenden Session mit den letzten Zeilen des Bildschirms, wenn eine
    /// für den Server gestartete Session ihren Auftrag nicht annehmen kann — sie wartet vorher auf
    /// eine Entscheidung (etwa ob dem Ordner vertraut wird) oder endet — und wenn sie später endet,
    /// ohne dass der Server sie beendet hat (Absturz, am Client geschlossen). Beendet der Server sie,
    /// verschwindet der Prozess ohne den Zustand „exited“ und es gibt keine Meldung.
    pub fn report_stuck_starts(&mut self, changes: &[(SessionId, Status, Status)]) {
        for &(id, before, after) in changes {
            if before == after || !matches!(after, Status::Waiting | Status::Exited) {
                continue;
            }
            if after == Status::Exited {
                self.remote.stuck_reported.remove(&id);
            }
            let Some(keys) = self.keys_of(id) else {
                continue;
            };
            let Some(origin) = self
                .remote
                .origin_of([keys[0].as_str(), keys[1].as_str()])
                .cloned()
            else {
                continue;
            };
            // Der Auftrag liegt bis zur Eingabe als Nachricht ohne Absender vorn im Postfach.
            let unstarted = keys
                .iter()
                .find(|k| {
                    self.remote
                        .inbox
                        .get(*k)
                        .and_then(VecDeque::front)
                        .is_some_and(|m| m.from.is_empty())
                })
                .cloned();
            let screen = self
                .session(id)
                .map(|s| s.screen_tail(STUCK_SCREEN_LINES))
                .unwrap_or_default();
            let name = self.remote.settings.display_name();
            let text = match (after, unstarted) {
                (Status::Waiting, Some(_)) => {
                    if self.remote.stuck_reported.get(&id) == Some(&screen) {
                        continue;
                    }
                    self.remote.stuck_reported.insert(id, screen.clone());
                    format!(
                        "The session started on {name} is waiting for a decision before it can \
                         take the task; someone at {name} has to answer it there. It gets the task \
                         as soon as it is ready. Its screen:\n{screen}"
                    )
                }
                (Status::Waiting, None) => continue,
                (_, Some(key)) => {
                    if let Some(queue) = self.remote.inbox.get_mut(&key) {
                        queue.pop_front();
                    }
                    self.remote.inbox.retain(|_, queue| !queue.is_empty());
                    self.remote.save();
                    format!(
                        "The session started on {name} exited before it could take the task. Its \
                         last screen:\n{screen}"
                    )
                }
                (_, None) => format!(
                    "The session on {name} has ended (it exited or was closed there) without being \
                     stopped from here; session_resume continues it. Its last screen:\n{screen}"
                ),
            };
            let from = format!("{name}/{} ({})", keys[1], self.title_of(id));
            self.send_reliable(
                &origin.peer,
                Body::Deliver {
                    to: origin.session,
                    from,
                    text,
                },
            );
        }
    }

    /// Server: Session auf einem Client dort löschen lassen (`Entf` in der Sessionliste) — jede,
    /// auch eine am Client selbst gestartete.
    pub(super) fn delete_remote(&mut self, target: &str) {
        match self.resolve_target(target) {
            Ok((peer, id)) => {
                let note = self.sent_note(&peer);
                self.send_stop(peer, id, true, Some(target.to_string()));
                self.flash_notice(format!("delete {target}: {note}"));
            }
            Err(e) => self.flash_notice(e),
        }
    }

    /// Server: `Stop` an einen Client; die Antwort `Stopped` beendet den Auftrag `req`. Mit
    /// `notice` kommt der Auftrag aus der Sessionliste — dann darf er jede Session löschen.
    fn send_stop(
        &mut self,
        peer: String,
        session: String,
        delete: bool,
        notice: Option<String>,
    ) -> u64 {
        let req = self.remote.next_req();
        self.send_reliable(
            &peer,
            Body::Stop {
                req,
                session,
                delete,
                any: notice.is_some(),
            },
        );
        self.remote
            .pending
            .insert(req, (Op::Stop { peer, notice }, Instant::now()));
        req
    }

    /// Client: `Stop` des Servers ausführen. Nur Sessions, die dieser Server gestartet hat — außer
    /// beim Löschen aus der Sessionliste des Servers (`any`): das gilt für jede Session hier.
    fn stop_for(
        &mut self,
        peer: &str,
        session: &str,
        delete: bool,
        any: bool,
    ) -> Result<(), String> {
        let running = self.session_by_key(session);
        let allowed = (delete && any) || self.started_by_peer(peer, session);
        if !allowed {
            return Err(format!("{session} was not started by this server"));
        }
        if delete {
            let title = match running {
                Some(id) => self.title_of(id),
                None => self
                    .titles
                    .get(session)
                    .cloned()
                    .or_else(|| self.store.get(session).map(|s| s.title))
                    .unwrap_or_else(|| session.to_string()),
            };
            let result = self.delete_for_server(session, running);
            if result.is_ok() {
                let server = self.peer_label(peer);
                self.flash_notice(format!("{server} deleted \"{title}\""));
            }
            return result;
        }
        if let Some(id) = running {
            self.remove_process(id);
            Ok(())
        } else {
            Err(format!("{session} is not running"))
        }
    }

    /// Client: Session im Auftrag des Servers endgültig löschen — Prozess, Protokoll, Einträge in
    /// claude-tui sowie Auftraggeber und Postfach.
    fn delete_for_server(&mut self, key: &str, running: Option<SessionId>) -> Result<(), String> {
        let [start_id, claude_id] = running
            .and_then(|id| self.keys_of(id))
            .unwrap_or_else(|| [key.to_string(), key.to_string()]);
        let result = self
            .delete_session(&claude_id)
            .map_err(|e| format!("{e:#}"));
        if let Err(e) = &result {
            self.flash_notice(format!("deleting a session for the server failed: {e}"));
        }
        for k in [key, start_id.as_str(), claude_id.as_str()] {
            self.remote.origins.remove(k);
            self.remote.inbox.remove(k);
        }
        self.remote.save();
        result
    }

    /// Client: Beschreibung für den Server.
    fn client_info(&self) -> ClientInfo {
        let settings = &self.remote.settings;
        ClientInfo {
            version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            allowed_roots: settings
                .allowed_roots
                .iter()
                .map(|r| r.display().to_string())
                .collect(),
            max_sessions: settings.max_sessions,
        }
    }

    /// Client: Darf der Server hier (noch) eine Session in `dir` laufen lassen?
    fn may_start_in(&self, dir: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.remote.settings.mode == Mode::Client,
            "this machine is not a client"
        );
        let shown = dir.display();
        anyhow::ensure!(dir.is_dir(), "no directory {shown} on this machine");
        anyhow::ensure!(
            self.remote.settings.allows(dir),
            "this machine does not allow sessions in {shown}"
        );
        let running = self
            .sessions
            .iter()
            .filter(|s| self.remote.is_remote_started([s.hook_id(), &s.claude_id]))
            .count();
        anyhow::ensure!(
            running < self.remote.settings.max_sessions,
            "this machine already runs {running} sessions for the server"
        );
        Ok(())
    }

    fn place_in_free_window(&mut self, id: SessionId) {
        let free = self.windows.occupied().iter().position(|used| !used);
        if let Some(slot) = free.filter(|&s| s < MAX_WINDOWS) {
            self.place(id, slot);
        }
    }

    /// Client: beendete Session des Servers fortsetzen; `prompt` (falls nicht leer) bekommt sie wie
    /// einen Auftrag, sobald sie bereit ist.
    fn resume_for(
        &mut self,
        peer: &str,
        session: &str,
        prompt: String,
        options: StartOptions,
    ) -> anyhow::Result<String> {
        let started_by_peer = self.started_by_peer(peer, session);
        anyhow::ensure!(started_by_peer, "{session} was not started by this server");
        anyhow::ensure!(
            self.session_by_key(session).is_none(),
            "{session} is still running"
        );
        let stored = self
            .store
            .get(session)
            .ok_or_else(|| anyhow::anyhow!("{session} is no longer saved on this machine"))?;
        self.may_start_in(&stored.cwd)?;
        let args = launch_args(&options).map_err(anyhow::Error::msg)?;
        let id = self.spawn(&stored.cwd, Launch::Resume(session.to_string(), args))?;
        self.place_in_free_window(id);
        if !prompt.trim().is_empty() {
            self.remote
                .inbox
                .entry(session.to_string())
                .or_default()
                .push_front(Message {
                    from: String::new(),
                    text: format!("[claude-tui: resumed by the origin session]\n\n{prompt}"),
                });
            self.remote.save();
        }
        self.flash_notice(format!(
            "the server resumed a session in {}",
            stored.cwd.display()
        ));
        Ok(session.to_string())
    }

    /// Client: laufende Session des Servers unterbrechen, wie `Esc` am Client.
    fn interrupt_for(&mut self, peer: &str, session: &str) -> Result<(), String> {
        let started_by_peer = self.started_by_peer(peer, session);
        if !started_by_peer {
            return Err(format!("{session} was not started by this server"));
        }
        let id = self
            .session_by_key(session)
            .ok_or_else(|| format!("{session} is not running"))?;
        let session = self
            .session_mut(id)
            .ok_or_else(|| "the session is gone".to_string())?;
        session.write(b"\x1b").map_err(|e| format!("{e:#}"))
    }

    /// Client: eigene Sessions an den Server melden, bei Änderungen bzw. alle
    /// [`SESSIONS_INTERVAL`].
    fn report_sessions(&mut self) {
        if self.remote.settings.mode != Mode::Client {
            return;
        }
        let Some(server) = self.remote.server_peer() else {
            return;
        };
        let mut sessions: Vec<RemoteSession> = self
            .sessions
            .iter()
            .filter(|s| s.status != Status::Exited)
            .map(|s| RemoteSession {
                id: s.claude_id.clone(),
                title: self.title_of(s.id),
                cwd: s.cwd.display().to_string(),
                status: status_name(s.status).to_string(),
                origin: self
                    .remote
                    .origin_of([s.hook_id(), &s.claude_id])
                    .map(|o| o.session.clone()),
                name: self.peer_name_of(&s.claude_id).map(str::to_string),
            })
            .collect();
        // Beendete, noch gespeicherte Sessions des Servers, damit er sie löschen kann.
        let ended: Vec<RemoteSession> = self
            .remote
            .origins
            .iter()
            .filter(|(key, origin)| origin.peer == server && self.session_by_key(key).is_none())
            .filter_map(|(key, origin)| {
                let stored = self.store.get(key)?;
                Some(RemoteSession {
                    id: key.clone(),
                    title: self.titles.get(key).cloned().unwrap_or(stored.title),
                    cwd: stored.cwd.display().to_string(),
                    status: status_name(Status::Exited).to_string(),
                    origin: Some(origin.session.clone()),
                    name: None,
                })
            })
            .collect();
        sessions.extend(ended);
        let due = match &self.remote.last_sessions {
            Some((last, at)) => *last != sessions || at.elapsed() >= SESSIONS_INTERVAL,
            None => true,
        };
        if due
            && self.send_data(
                &server,
                Body::Sessions {
                    sessions: sessions.clone(),
                    info: Some(self.client_info()),
                },
            )
        {
            self.remote.last_sessions = Some((sessions, Instant::now()));
        }
    }

    /// Gibt Nachrichten in bereite Sessions ein; `true`, wenn etwas zugestellt wurde.
    fn deliver_inbox(&mut self) -> bool {
        let now = Instant::now();
        let due: Vec<SessionId> = self
            .remote
            .enter_due
            .iter()
            .filter(|(_, at)| *at <= now)
            .map(|(id, _)| *id)
            .collect();
        self.remote.enter_due.retain(|(_, at)| *at > now);
        for id in due {
            if let Some(session) = self.session_mut(id) {
                let _ = session.write(b"\r");
            }
        }
        if self.remote.inbox.is_empty() {
            return false;
        }
        let mut delivered = false;
        let ids: Vec<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        for id in ids {
            let Some(keys) = self.keys_of(id) else {
                continue;
            };
            let waiting = self
                .remote
                .waiters
                .iter()
                .any(|w| keys.contains(&w.session));
            let busy = self.remote.enter_due.iter().any(|(s, _)| *s == id);
            let ready = self.session(id).is_some_and(|s| s.ready_for_input(QUIET));
            if waiting || busy || !ready {
                continue;
            }
            let Some(message) = keys.iter().find_map(|k| {
                let queue = self.remote.inbox.get_mut(k)?;
                queue.pop_front()
            }) else {
                continue;
            };
            self.remote.inbox.retain(|_, queue| !queue.is_empty());
            let text = if message.from.is_empty() {
                message.text
            } else {
                format!(
                    "[claude-tui message from {}]\n{}",
                    message.from, message.text
                )
            };
            if let Some(session) = self.session_mut(id) {
                if session.paste(&text).is_ok() {
                    self.remote.enter_due.push((id, now + ENTER_DELAY));
                    delivered = true;
                }
            }
            self.remote.save();
        }
        delivered
    }

    /// Wartende `wait_message`-Aufrufe mit neuen Nachrichten beantworten.
    fn answer_waiters(&mut self) {
        let waiters = std::mem::take(&mut self.remote.waiters);
        for waiter in waiters {
            let keys = self
                .session_by_key(&waiter.session)
                .and_then(|id| self.keys_of(id))
                .unwrap_or_else(|| [waiter.session.clone(), waiter.session.clone()]);
            match self.take_messages(&keys, waiter.from.as_deref()) {
                Some(answer) => {
                    let _ = waiter.reply.send(answer);
                }
                None => self.remote.waiters.push(waiter),
            }
        }
    }

    /// Alle wartenden Nachrichten einer Session als Antwort; `None`, wenn keine da sind. Sie
    /// bleiben vorgemerkt, bis der MCP-Server den Empfang mit `ack` bestätigt — kommt die Antwort
    /// nicht an (Verbindung weg, Aufruf abgebrochen), stellt `remote_tick` sie erneut zu.
    fn take_messages(&mut self, keys: &[String; 2], from: Option<&str>) -> Option<Value> {
        let from = from.map(str::to_lowercase);
        let wanted = |m: &Message| {
            from.as_ref()
                .is_none_or(|f| m.from.to_lowercase().contains(f))
        };
        let mut messages = Vec::new();
        for key in keys {
            if let Some(queue) = self.remote.inbox.remove(key) {
                let (take, keep): (VecDeque<Message>, VecDeque<Message>) =
                    queue.into_iter().partition(|m| wanted(m));
                messages.extend(take);
                if !keep.is_empty() {
                    self.remote.inbox.insert(key.clone(), keep);
                }
            }
        }
        if messages.is_empty() {
            return None;
        }
        let text = messages
            .iter()
            .map(|m| {
                if m.from.is_empty() {
                    m.text.clone()
                } else {
                    format!("[from {}]\n{}", m.from, m.text)
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let delivery = self.remote.next_req();
        self.remote.handed.insert(
            delivery,
            Handed {
                key: keys[0].clone(),
                messages,
                since: Instant::now(),
            },
        );
        self.remote.save();
        let mut answer = api::ok(text);
        answer["delivery"] = json!(delivery);
        Some(answer)
    }

    /// Herausgegebene Nachrichten ohne Empfangsbestätigung wieder vorn ins Postfach.
    fn requeue_unconfirmed(&mut self) -> bool {
        let expired: Vec<u64> = self
            .remote
            .handed
            .iter()
            .filter(|(_, h)| h.since.elapsed() >= HANDED_MAX)
            .map(|(id, _)| *id)
            .collect();
        for id in &expired {
            if let Some(handed) = self.remote.handed.remove(id) {
                let queue = self.remote.inbox.entry(handed.key).or_default();
                for message in handed.messages.into_iter().rev() {
                    queue.push_front(message);
                }
            }
        }
        if expired.is_empty() {
            return false;
        }
        self.remote.save();
        self.answer_waiters();
        true
    }

    // ── Werkzeugaufrufe der Sessions dieses Rechners ──────────────────────────────────────────

    fn on_call(&mut self, call: Call) {
        let Call {
            session,
            tool,
            args,
            reply,
        } = call;
        let caller = self.session_by_key(&session);
        let keys = caller
            .and_then(|id| self.keys_of(id))
            .unwrap_or_else(|| [session.clone(), session.clone()]);
        let has_origin = self
            .remote
            .origin_of([keys[0].as_str(), keys[1].as_str()])
            .is_some();
        let mode = self.remote.settings.mode;
        if tool == "tools" {
            let _ = reply.send(json!({ "tools": tools(mode, has_origin) }));
            return;
        }
        if tool == "ack" {
            let delivery = args.get("delivery").and_then(Value::as_u64);
            if delivery
                .and_then(|d| self.remote.handed.remove(&d))
                .is_some()
            {
                self.remote.save();
            }
            let _ = reply.send(api::ok("ok"));
            return;
        }
        if tool == "wait_message" {
            let from = Some(arg(&args, "from").trim().to_string()).filter(|f| !f.is_empty());
            if let Some(answer) = self.take_messages(&keys, from.as_deref()) {
                let _ = reply.send(answer);
                return;
            }
            let secs = args
                .get("timeout_seconds")
                .and_then(Value::as_u64)
                .unwrap_or(WAIT_MAX)
                .clamp(1, WAIT_MAX);
            self.remote.waiters.push(Waiter {
                session,
                from,
                reply,
                until: Instant::now() + Duration::from_secs(secs),
            });
            return;
        }
        let result = self.run_tool(&tool, &args, &keys, caller, mode, has_origin);
        let _ = reply.send(result.unwrap_or_else(|e| api::error(&e)));
    }

    fn run_tool(
        &mut self,
        tool: &str,
        args: &Value,
        keys: &[String; 2],
        caller: Option<SessionId>,
        mode: Mode,
        has_origin: bool,
    ) -> Result<Value, String> {
        if self.remote.link.is_none() {
            return Err("remote is off in claude-tui (Ctrl+A l)".to_string());
        }
        match tool {
            "poll" => {
                let id = args.get("id").and_then(Value::as_u64).unwrap_or_default();
                if let Some(result) = self.remote.results.remove(&id) {
                    return Ok(result);
                }
                if let Some((op, _)) = self.remote.pending.get(&id) {
                    let mut answer = api::pending(id);
                    if let Some(meter) = self.remote.meters.get(&(op.peer().to_string(), id, true))
                    {
                        answer["progress"] = json!(meter.text());
                    }
                    return Ok(answer);
                }
                Err("unknown or expired operation".to_string())
            }
            "inbox" => Ok(self
                .take_messages(keys, None)
                .unwrap_or_else(|| api::ok("No messages."))),
            _ if mode == Mode::Server => self.server_tool(tool, args, keys, caller),
            _ if mode == Mode::Client && has_origin => self.client_tool(tool, args, keys, caller),
            _ => Err("this session was not started from a claude-tui server".to_string()),
        }
    }

    /// Titel der aufrufenden Session als Absender.
    fn caller_title(&self, caller: Option<SessionId>) -> String {
        caller.map_or_else(|| "a session".to_string(), |id| self.title_of(id))
    }

    fn caller_dir(&self, caller: Option<SessionId>) -> PathBuf {
        caller
            .and_then(|id| self.session(id))
            .map_or_else(|| self.start_dir.clone(), |s| s.cwd.clone())
    }

    /// `<Rechner>/<Claude-ID>` oder `<Rechner>/@name` → (Schlüssel des Rechners, Claude-ID).
    fn resolve_target(&self, target: &str) -> Result<(String, String), String> {
        let (node, id) = target.trim().split_once('/').ok_or_else(|| {
            format!("target must be <node>/@<name> or <node>/<session-id>, not {target:?}")
        })?;
        let (peer, found) = self
            .remote
            .node_by_name(node)
            .ok_or_else(|| format!("unknown machine {node:?} (see nodes)"))?;
        let name = id.strip_prefix('@').unwrap_or(id);
        let by_name = found.sessions.iter().find(|s| {
            s.name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        match by_name {
            Some(session) => Ok((peer, session.id.clone())),
            None if id.starts_with('@') => Err(format!(
                "no session {id} on {node}; names change when a session restarts, use \
                 {node}/<session-id> (see nodes)"
            )),
            None => Ok((peer, id.to_string())),
        }
    }

    fn server_tool(
        &mut self,
        tool: &str,
        args: &Value,
        keys: &[String; 2],
        caller: Option<SessionId>,
    ) -> Result<Value, String> {
        let own = self.remote.settings.display_name();
        match tool {
            "nodes" => {
                if self.remote.nodes.is_empty() {
                    return Ok(api::ok(
                        "No client machines are paired yet. On the other machine choose Client in \
                         claude-tui (Ctrl+A l) with this machine as server.",
                    ));
                }
                let mut out = format!("This session: \"{}\" on {own}\n", self.caller_title(caller));
                for node in self.remote.nodes.values() {
                    let state = if node.online { "online" } else { "offline" };
                    out.push_str(&format!("{} ({state})\n", node.name));
                    if let Some(info) = &node.info {
                        let roots = if info.allowed_roots.is_empty() {
                            "anywhere".to_string()
                        } else {
                            info.allowed_roots.join(", ")
                        };
                        out.push_str(&format!(
                            "  claude-tui {} on {}; sessions allowed in: {roots}; at most {} at a \
                             time\n",
                            info.version, info.os, info.max_sessions
                        ));
                    }
                    for s in &node.sessions {
                        let mine = if s
                            .origin
                            .as_deref()
                            .is_some_and(|o| keys.iter().any(|k| k == o))
                        {
                            "  [started by you]"
                        } else {
                            ""
                        };
                        // Die ID bleibt; der `@name` gilt nur, solange der Prozess läuft.
                        let address = match &s.name {
                            Some(name) => format!("{}/{} (now @{name})", node.name, s.id),
                            None => format!("{}/{}", node.name, s.id),
                        };
                        // Offline ist der gemeldete Zustand veraltet.
                        let status = if node.online {
                            s.status.as_str()
                        } else {
                            "unknown"
                        };
                        out.push_str(&format!(
                            "  {address}  {status}  \"{}\"  {}{mine}\n",
                            s.title, s.cwd
                        ));
                    }
                    if node.sessions.is_empty() {
                        out.push_str("  no sessions\n");
                    }
                }
                Ok(api::ok(out.trim_end().to_string()))
            }
            "session_start" => {
                let (node, cwd, prompt) =
                    (arg(args, "node"), arg(args, "cwd"), arg(args, "prompt"));
                if cwd.trim().is_empty() || prompt.trim().is_empty() {
                    return Err("cwd and prompt are required".to_string());
                }
                let (peer, found) = self
                    .remote
                    .node_by_name(node)
                    .ok_or_else(|| format!("unknown machine {node:?} (see nodes)"))?;
                if !found.online {
                    return Err(format!("{} is offline", found.name));
                }
                let req = self.remote.next_req();
                let given =
                    |name| Some(arg(args, name).trim().to_string()).filter(|t| !t.is_empty());
                let options = StartOptions {
                    title: given("title"),
                    model: given("model"),
                    permission_mode: given("permission_mode"),
                };
                // Prüft der Client auch; so kommt ein Fehler gleich zurück.
                launch_args(&options)?;
                let body = Body::Start {
                    req,
                    origin: keys[0].clone(),
                    origin_title: self.caller_title(caller),
                    cwd: cwd.to_string(),
                    prompt: prompt.to_string(),
                    options,
                };
                self.send_reliable(&peer, body);
                self.remote
                    .pending
                    .insert(req, (Op::Start { peer }, Instant::now()));
                Ok(api::pending(req))
            }
            "send" => {
                let (peer, id) = self.resolve_target(arg(args, "target"))?;
                let text = arg(args, "text");
                if text.trim().is_empty() {
                    return Err("text is empty".to_string());
                }
                let from = format!("{own}/{}", self.caller_title(caller));
                self.send_reliable(
                    &peer,
                    Body::Deliver {
                        to: id,
                        from,
                        text: text.to_string(),
                    },
                );
                Ok(api::ok(self.sent_note(&peer)))
            }
            "session_status" => {
                let (peer, id) = self.resolve_target(arg(args, "target"))?;
                let node = &self.remote.nodes[&peer];
                let session = node
                    .sessions
                    .iter()
                    .find(|s| s.id == id)
                    .ok_or_else(|| format!("no running session {id} on {}", node.name))?;
                let state = if node.online {
                    ""
                } else {
                    " (machine offline, last known)"
                };
                Ok(api::ok(format!(
                    "{}/{}: {}{state}, \"{}\" in {}",
                    node.name, session.id, session.status, session.title, session.cwd
                )))
            }
            "session_stop" => {
                let (peer, id) = self.resolve_target(arg(args, "target"))?;
                let delete = args.get("delete").and_then(Value::as_bool).unwrap_or(false);
                let req = self.send_stop(peer, id, delete, None);
                Ok(api::pending(req))
            }
            "session_resume" => {
                let (peer, id) = self.resolve_target(arg(args, "target"))?;
                if !self.is_online(&peer) {
                    return Err("the machine is offline".to_string());
                }
                let given =
                    |name| Some(arg(args, name).trim().to_string()).filter(|t| !t.is_empty());
                let options = StartOptions {
                    title: None,
                    model: given("model"),
                    permission_mode: given("permission_mode"),
                };
                launch_args(&options)?;
                let req = self.remote.next_req();
                let body = Body::Resume {
                    req,
                    session: id,
                    prompt: arg(args, "prompt").to_string(),
                    options,
                };
                self.send_reliable(&peer, body);
                self.remote
                    .pending
                    .insert(req, (Op::Start { peer }, Instant::now()));
                Ok(api::pending(req))
            }
            "session_interrupt" => {
                let (peer, id) = self.resolve_target(arg(args, "target"))?;
                let req = self.remote.next_req();
                self.send_reliable(&peer, Body::Interrupt { req, session: id });
                self.remote
                    .pending
                    .insert(req, (Op::Stop { peer, notice: None }, Instant::now()));
                Ok(api::pending(req))
            }
            "file_put" | "file_get" => {
                let (peer, id) = self.resolve_target(arg(args, "target"))?;
                self.start_file_op(tool, args, caller, peer, id)
            }
            "dir_put" | "dir_get" => {
                let (peer, id) = self.resolve_target(arg(args, "target"))?;
                self.start_dir_op(tool, args, caller, peer, id)
            }
            "dir_list" => {
                let (peer, id) = self.resolve_target(arg(args, "target"))?;
                self.start_dir_list(args, peer, id)
            }
            _ => Err(format!("unknown tool {tool}")),
        }
    }

    fn client_tool(
        &mut self,
        tool: &str,
        args: &Value,
        keys: &[String; 2],
        caller: Option<SessionId>,
    ) -> Result<Value, String> {
        let origin = self
            .remote
            .origin_of([keys[0].as_str(), keys[1].as_str()])
            .cloned()
            .ok_or_else(|| "this session has no origin".to_string())?;
        let target = arg(args, "target");
        if !target.is_empty() && target != "origin" {
            return Err(
                "from here only the origin session can be reached (target \"origin\")".to_string(),
            );
        }
        match tool {
            "send" => {
                let text = arg(args, "text");
                if text.trim().is_empty() {
                    return Err("text is empty".to_string());
                }
                let from = format!(
                    "{}/{} ({})",
                    self.remote.settings.display_name(),
                    keys[1],
                    self.caller_title(caller)
                );
                self.send_reliable(
                    &origin.peer,
                    Body::Deliver {
                        to: origin.session.clone(),
                        from,
                        text: text.to_string(),
                    },
                );
                Ok(api::ok(self.sent_note(&origin.peer)))
            }
            "file_put" | "file_get" => {
                self.start_file_op(tool, args, caller, origin.peer, origin.session)
            }
            "dir_put" | "dir_get" => {
                self.start_dir_op(tool, args, caller, origin.peer, origin.session)
            }
            "dir_list" => self.start_dir_list(args, origin.peer, origin.session),
            _ => Err(format!("unknown tool {tool}")),
        }
    }

    fn sent_note(&self, peer: &str) -> String {
        let online = self
            .remote
            .link
            .as_ref()
            .is_some_and(|l| l.connected().iter().any(|(k, _)| k == peer));
        if online {
            "sent".to_string()
        } else {
            "queued – the machine is offline; it gets the message when it reconnects".to_string()
        }
    }

    fn is_online(&self, peer: &str) -> bool {
        self.remote
            .link
            .as_ref()
            .is_some_and(|l| l.connected().iter().any(|(k, _)| k == peer))
    }

    /// `dir_list`: Ordner auf der Gegenseite ansehen; die Antwort holt `poll` ab.
    fn start_dir_list(
        &mut self,
        args: &Value,
        peer: String,
        session: String,
    ) -> Result<Value, String> {
        if !self.is_online(&peer) {
            return Err("the machine is offline".to_string());
        }
        let path = match arg(args, "remote_path").trim() {
            "" => ".".to_string(),
            path => path.to_string(),
        };
        let exclude: Vec<String> = args
            .get("exclude")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        let req = self.remote.next_req();
        self.send_data(
            &peer,
            Body::DirList {
                req,
                session,
                path,
                exclude,
            },
        );
        self.remote
            .pending
            .insert(req, (Op::Get { peer }, Instant::now()));
        Ok(api::pending(req))
    }

    /// Antwort auf `DirList`; das Durchsuchen läuft in einem eigenen Thread.
    fn list_dir(
        &mut self,
        peer: String,
        req: u64,
        session: &str,
        path: &str,
        exclude: Vec<String>,
    ) {
        let root = match self.file_target(&peer, session, path) {
            Ok(root) if root.is_dir() => root,
            Ok(root) => {
                let error = Some(format!("no directory {}", root.display()));
                let listing = String::new();
                self.send_data(
                    &peer,
                    Body::DirListed {
                        req,
                        error,
                        listing,
                    },
                );
                return;
            }
            Err(e) => {
                let error = Some(format!("{e:#}"));
                let listing = String::new();
                self.send_data(
                    &peer,
                    Body::DirListed {
                        req,
                        error,
                        listing,
                    },
                );
                return;
            }
        };
        let Some(link) = self.remote.link.clone() else {
            return;
        };
        std::thread::spawn(move || {
            let (error, listing) = match files::scan(&root, &exclude) {
                Ok(entries) => (None, files::listing(&entries, LIST_MAX)),
                Err(e) => (Some(format!("{e:#}")), String::new()),
            };
            link.send_paced(
                &peer,
                Body::DirListed {
                    req,
                    error,
                    listing,
                },
            );
        });
    }

    fn start_dir_op(
        &mut self,
        tool: &str,
        args: &Value,
        caller: Option<SessionId>,
        peer: String,
        session: String,
    ) -> Result<Value, String> {
        if !self.is_online(&peer) {
            return Err("the machine is offline".to_string());
        }
        let local_arg = arg(args, "local_path");
        let path = arg(args, "remote_path").to_string();
        if local_arg.trim().is_empty() || path.trim().is_empty() {
            return Err("local_path and remote_path are required".to_string());
        }
        let local = files::local(&self.caller_dir(caller), local_arg);
        let exclude: Vec<String> = args
            .get("exclude")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        let delete = args.get("delete").and_then(Value::as_bool).unwrap_or(false);
        let req = self.remote.next_req();
        let key = (peer.clone(), req, true);
        if tool == "dir_put" {
            if !local.is_dir() {
                return Err(format!("no directory {}", local.display()));
            }
            self.remote.dir_sources.insert(
                key,
                DirSource {
                    root: local,
                    exclude,
                    delete,
                    entries: Vec::new(),
                },
            );
            self.send_data(&peer, Body::DirPut { req, session, path });
            self.remote
                .pending
                .insert(req, (Op::Put { peer }, Instant::now()));
        } else {
            let target = DirTarget::new(local.clone()).map_err(|e| format!("{e:#}"))?;
            self.remote.dir_targets.insert(key, target);
            // Erst der Auftrag, dann die Liste: beide gehen über dieselbe Warteschlange.
            self.send_data(
                &peer,
                Body::DirGet {
                    req,
                    session,
                    path,
                    exclude,
                    delete,
                },
            );
            self.send_listing(peer.clone(), req, false, local);
            self.remote
                .pending
                .insert(req, (Op::Get { peer }, Instant::now()));
        }
        Ok(api::pending(req))
    }

    fn start_file_op(
        &mut self,
        tool: &str,
        args: &Value,
        caller: Option<SessionId>,
        peer: String,
        session: String,
    ) -> Result<Value, String> {
        if !self.is_online(&peer) {
            return Err("the machine is offline".to_string());
        }
        let local = files::local(&self.caller_dir(caller), arg(args, "local_path"));
        let remote_path = arg(args, "remote_path").to_string();
        let overwrite = args
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if arg(args, "local_path").trim().is_empty() || remote_path.trim().is_empty() {
            return Err("local_path and remote_path are required".to_string());
        }
        let req = self.remote.next_req();
        if tool == "file_put" {
            if !local.is_file() {
                return Err(format!("no file {}", local.display()));
            }
            self.send_data(
                &peer,
                Body::FilePut {
                    req,
                    session,
                    path: remote_path,
                    overwrite,
                },
            );
            self.stream_file(peer.clone(), req, false, local);
            self.remote
                .pending
                .insert(req, (Op::Put { peer }, Instant::now()));
        } else {
            if local.exists() && !overwrite {
                return Err(format!(
                    "{} exists (pass overwrite to replace it)",
                    local.display()
                ));
            }
            self.remote.get_transfers.insert(
                req,
                Transfer {
                    target: local,
                    overwrite,
                    file: None,
                },
            );
            self.send_data(
                &peer,
                Body::FileGet {
                    req,
                    session,
                    path: remote_path,
                },
            );
            self.remote
                .pending
                .insert(req, (Op::Get { peer }, Instant::now()));
        }
        Ok(api::pending(req))
    }

    /// Zeile je Rechner bzw. Zustand für die Sessionliste.
    /// Meldet dem Dispatcher (falls er in dieser claude-tui läuft) die Rechner, bei Änderung und
    /// sonst alle paar Sekunden.
    fn report_dispatch_nodes(&mut self) {
        if !dispatch::server::is_hosted() {
            return;
        }
        let nodes: Vec<NodeView> = self
            .remote
            .nodes
            .values()
            .map(|n| {
                let running: Vec<&RemoteSession> =
                    n.sessions.iter().filter(|s| s.status != "exited").collect();
                NodeView {
                    name: n.name.clone(),
                    online: n.online,
                    running: running.len(),
                    max_sessions: n.info.as_ref().map(|i| i.max_sessions),
                    origins: running.iter().filter_map(|s| s.origin.clone()).collect(),
                }
            })
            .collect();
        let due = self
            .remote
            .dispatch_nodes
            .as_ref()
            .is_none_or(|(last, at)| *last != nodes || at.elapsed() >= DISPATCH_NODES_INTERVAL);
        if due {
            dispatch::server::set_nodes(nodes.clone());
            self.remote.dispatch_nodes = Some((nodes, Instant::now()));
        }
    }

    pub fn remote_nodes(&self) -> Vec<(String, bool, usize)> {
        self.remote
            .nodes
            .values()
            .map(|n| {
                let running = n.sessions.iter().filter(|s| s.status != "exited").count();
                (n.name.clone(), n.online, running)
            })
            .collect()
    }

    /// Ungelesene Nachrichten der laufenden Session `id`.
    pub fn unread_of(&self, id: SessionId) -> usize {
        self.session(id)
            .map_or(0, |s| self.remote.unread([s.hook_id(), &s.claude_id]))
    }

    /// Server: je gekoppeltem Client ein Abschnitt mit seinen Sessions, verbunden oder nicht.
    pub(super) fn node_groups(&self) -> Vec<Group> {
        if self.remote.settings.mode != Mode::Server {
            return Vec::new();
        }
        let mut groups: Vec<Group> = self
            .remote
            .nodes
            .values()
            .map(|node| {
                // Offline ist der gemeldete Stand veraltet (eine Session stünde etwa weiter auf
                // „working“): dann nur die Überschrift.
                let sessions = node.sessions.iter().filter(|_| node.online);
                list::node_group(
                    &node.name,
                    node.online,
                    sessions.map(|s| (s.id.clone(), s.title.clone(), remote_status(&s.status))),
                )
            })
            .collect();
        groups.sort_by_key(|g| g.heading.key().to_lowercase());
        groups
    }

    /// Hinweis zu einer Session auf einem Client (`<Rechner>/<Claude-ID>`), z. B. bei Enter.
    pub(super) fn remote_entry_info(&self, target: &str) -> String {
        let found = target.split_once('/').and_then(|(node, id)| {
            let (_, node) = self.remote.node_by_name(node)?;
            let session = node.sessions.iter().find(|s| s.id == id)?;
            Some((node, session))
        });
        match found {
            Some((node, s)) => {
                let state = if node.online { "" } else { ", machine offline" };
                // Adresse für die Werkzeuge mit der ID; der `@name` nur als Merkhilfe, er gilt
                // nur, solange der Prozess läuft.
                let address = match &s.name {
                    Some(name) => format!("{target} (now @{name})"),
                    None => target.to_string(),
                };
                format!(
                    "\"{}\" · {address} · {} ({}{state})",
                    s.title, s.cwd, s.status
                )
            }
            None => format!("{target} runs on another machine"),
        }
    }

    /// Wer eine Session angestoßen hat, für Kennzeichen und Statusleiste: auf dem Client der Server
    /// und die auftraggebende Session dort (`vm · "Titel"`), auf dem Server für Einträge
    /// `<Rechner>/<Claude-ID>` die eigene Session, die sie gestartet hat (`"Titel"`). `None` für
    /// Sessions, die niemand über das Netz gestartet hat.
    pub fn started_by(&self, claude_id: &str) -> Option<String> {
        if let Some(origin) = self.remote.origin_of([claude_id, claude_id]) {
            return Some(format!(
                "{} · \"{}\"",
                self.peer_label(&origin.peer),
                origin.title
            ));
        }
        let (node, id) = claude_id.split_once('/')?;
        let (_, node) = self.remote.node_by_name(node)?;
        let origin = node
            .sessions
            .iter()
            .find(|s| s.id == id)?
            .origin
            .as_deref()?;
        let title = match self.session_by_key(origin) {
            Some(running) => self.title_of(running),
            None => list::flatten(&self.groups)
                .find(|e| e.claude_id == origin)
                .map_or_else(|| "an ended session".to_string(), |e| e.title.clone()),
        };
        Some(format!("\"{title}\""))
    }
}

/// Berechtigungsmodi, die ein Server für eine Session auf dem Client wählen darf. Ohne Rückfragen
/// (`bypassPermissions`, `dontAsk`) entscheidet nur der Mensch am Client selbst.
const PERMISSION_MODES: [&str; 4] = ["default", "acceptEdits", "plan", "auto"];

/// Argumente für Claude Code aus den Startoptionen. Sie gehen durch die Shell: nur bekannte Modi,
/// Modellnamen nur aus Buchstaben, Ziffern, `.`, `-` und `_`.
fn launch_args(options: &StartOptions) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    if let Some(model) = &options.model {
        let valid = model.len() <= 64
            && model
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !valid {
            return Err(format!("invalid model {model:?}"));
        }
        args.extend(["--model".to_string(), model.clone()]);
    }
    if let Some(mode) = &options.permission_mode {
        if !PERMISSION_MODES.contains(&mode.as_str()) {
            return Err(format!(
                "permission_mode must be one of {}",
                PERMISSION_MODES.join(", ")
            ));
        }
        args.extend(["--permission-mode".to_string(), mode.clone()]);
    }
    Ok(args)
}

/// Jetzt in ms seit 1970.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Clients (Schlüssel, Name), die offline sind und seit mindestens `days` Tagen nicht verbunden
/// waren; `days` 0 = nie.
fn absent(
    nodes: &BTreeMap<String, Node>,
    seen: &BTreeMap<String, u64>,
    now: u64,
    days: u64,
) -> Vec<(String, String)> {
    if days == 0 {
        return Vec::new();
    }
    nodes
        .iter()
        .filter(|(key, node)| {
            !node.online
                && seen
                    .get(*key)
                    .is_some_and(|&at| now.saturating_sub(at) >= days * DAY_MS)
        })
        .map(|(key, node)| (key.clone(), node.name.clone()))
        .collect()
}

/// Warum eine Datei oder ein Abgleich nicht (ganz) gesendet wurde.
enum SendError {
    /// Verbindung weg.
    Lost,
    /// Quelle nicht lesbar (das Ziel weiß davon noch nichts).
    File(String),
}

fn send(link: &Link, peer: &str, body: Body) -> Result<(), SendError> {
    if link.send_paced(peer, body) {
        Ok(())
    } else {
        Err(SendError::Lost)
    }
}

/// Fehler eines Datei-Threads melden: bei einer Antwort an die Gegenseite, bei einem eigenen
/// Auftrag an die wartende Session.
fn report_failure(
    link: &Link,
    peer: &str,
    req: u64,
    reply: bool,
    done: &Sender<Finished>,
    error: String,
) {
    if reply {
        let body = Body::FileResult {
            req,
            error: Some(error),
            detail: String::new(),
        };
        link.send(peer, body);
    } else {
        let _ = done.send((req, api::error(&error)));
    }
}

/// Inhalt einer Datei als `FileOpen`, Teilstücke, `FileClose` mit der Prüfsumme — die Datei wird
/// dabei nur einmal gelesen. `path`: Pfad im Ordnerabgleich (dann geht auch die Änderungszeit mit).
/// `Ok(Some(Größe))`, wenn alles ging; `Ok(None)`, wenn das Lesen mittendrin scheiterte — das
/// Ziel hat es dann mit `FileClose` erfahren und meldet es selbst.
fn send_one(
    link: &Link,
    peer: &str,
    req: u64,
    reply: bool,
    source: &Path,
    path: Option<String>,
    meter: &Meter,
) -> Result<Option<u64>, SendError> {
    let unreadable = |e: std::io::Error| SendError::File(format!("cannot read: {e}"));
    let mut file = fs::File::open(source).map_err(unreadable)?;
    let meta = file.metadata().map_err(unreadable)?;
    let size = meta.len();
    if size > files::MAX_FILE {
        return Err(SendError::File(format!(
            "too large ({}, at most {})",
            files::human(size),
            files::human(files::MAX_FILE)
        )));
    }
    let mtime = path.as_ref().map(|_| files::mtime_ms(&meta));
    if path.is_none() {
        meter.plan(1, size);
    }
    send(
        link,
        peer,
        Body::FileOpen {
            req,
            reply,
            path,
            size,
            mtime,
        },
    )?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; files::CHUNK];
    loop {
        let n = match std::io::Read::read(&mut file, &mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                let body = Body::FileClose {
                    req,
                    reply,
                    sha256: String::new(),
                    error: Some(format!("cannot read {}: {e}", source.display())),
                };
                send(link, peer, body)?;
                return Ok(None);
            }
        };
        hasher.update(&buf[..n]);
        let data = buf[..n].to_vec();
        send(link, peer, Body::FileChunk { req, reply, data })?;
        meter.add_bytes(n as u64);
    }
    let sha256 = config::hex(&hasher.finalize());
    let body = Body::FileClose {
        req,
        reply,
        sha256,
        error: None,
    };
    send(link, peer, body)?;
    meter.file_done();
    Ok(Some(size))
}

/// Ziel eines Ordnerabgleichs: die Liste von `root` in Teilen als `DirEntries`.
fn send_entries(
    link: &Link,
    peer: &str,
    req: u64,
    reply: bool,
    root: &Path,
) -> Result<(), SendError> {
    let entries = files::scan(root, &[]).map_err(|e| SendError::File(format!("{e:#}")))?;
    let mut parts = entries.chunks(ENTRIES_PER_MESSAGE).peekable();
    if parts.peek().is_none() {
        let body = Body::DirEntries {
            req,
            reply,
            entries: Vec::new(),
            last: true,
        };
        return send(link, peer, body);
    }
    while let Some(part) = parts.next() {
        let body = Body::DirEntries {
            req,
            reply,
            entries: part.to_vec(),
            last: parts.peek().is_none(),
        };
        send(link, peer, body)?;
    }
    Ok(())
}

/// Quelle eines Ordnerabgleichs: eigene Liste, Vergleich, fehlende und geänderte Dateien, dann die
/// Löschliste. Liefert die Zusammenfassung der Quelle für das Ergebnis.
fn send_dir(
    link: &Link,
    peer: &str,
    req: u64,
    reply: bool,
    source: &DirSource,
    meter: &Meter,
) -> Result<String, SendError> {
    let entries = files::scan(&source.root, &source.exclude)
        .map_err(|e| SendError::File(format!("{e:#}")))?;
    let plan = files::plan(&entries, &source.entries, source.delete, &source.exclude);
    let files = plan.send.len() as u64;
    let bytes = plan.send.iter().map(|e| e.size).sum();
    meter.plan(files, bytes);
    send(
        link,
        peer,
        Body::DirPlan {
            req,
            reply,
            files,
            bytes,
        },
    )?;
    let mut bytes = 0;
    let mut unreadable = Vec::new();
    for entry in &plan.send {
        let file = source.root.join(&entry.path);
        match send_one(
            link,
            peer,
            req,
            reply,
            &file,
            Some(entry.path.clone()),
            meter,
        ) {
            Ok(sent) => bytes += sent.unwrap_or_default(),
            Err(SendError::File(error)) => unreadable.push(format!("{}: {error}", entry.path)),
            Err(SendError::Lost) => return Err(SendError::Lost),
        }
    }
    for paths in plan.remove.chunks(ENTRIES_PER_MESSAGE) {
        let body = Body::DirRemove {
            req,
            reply,
            paths: paths.to_vec(),
        };
        send(link, peer, body)?;
    }
    let mut summary = format!("{} unchanged, {} sent", plan.unchanged, files::human(bytes));
    if !unreadable.is_empty() {
        let shown: Vec<&str> = unreadable.iter().take(10).map(String::as_str).collect();
        let more = unreadable.len().saturating_sub(shown.len());
        summary.push_str(&format!(
            ", {} not sent: {}{}",
            unreadable.len(),
            shown.join("; "),
            if more > 0 {
                format!("; … {more} more")
            } else {
                String::new()
            }
        ));
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::wire;

    fn identity() -> Identity {
        let pair = snow::Builder::new(wire::params())
            .generate_keypair()
            .expect("Schlüssel");
        Identity {
            private: pair.private,
            public: pair.public,
        }
    }

    /// Nächste eingegangene Nachricht von `link`; `queue` hält, was ein `poll` mehr lieferte.
    fn next_body(link: &Link, queue: &mut VecDeque<Body>) -> Body {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            queue.extend(link.poll().into_iter().filter_map(|event| match event {
                Event::Received { body, .. } => Some(body),
                _ => None,
            }));
            if let Some(body) = queue.pop_front() {
                return body;
            }
            assert!(Instant::now() < until, "keine Nachricht");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Ein Abgleich vom Server (Quelle) zum Client (Ziel) über echte Verbindungen; das Ziel
    /// verarbeitet die Nachrichten wie `on_body`. Liefert das Ergebnis.
    fn sync(server: &Link, client: &Link, req: u64, src: &Path, dst: &Path) -> String {
        let client_peer = server.connected()[0].0.clone();
        let server_peer = client.connected()[0].0.clone();
        let mut target = DirTarget::new(dst.to_path_buf()).expect("Ziel");
        assert!(send_entries(client, &server_peer, req, true, dst).is_ok());
        let mut source = DirSource {
            root: src.to_path_buf(),
            exclude: vec!["bin".into()],
            delete: true,
            entries: Vec::new(),
        };
        let mut queue = VecDeque::new();
        loop {
            match next_body(server, &mut queue) {
                Body::DirEntries { entries, last, .. } => {
                    source.entries.extend(entries);
                    if last {
                        break;
                    }
                }
                other => panic!("unerwartet: {other:?}"),
            }
        }
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let meter = Meter::new(true, "client".into());
                let summary = send_dir(server, &client_peer, req, false, &source, &meter)
                    .unwrap_or_else(|_| panic!("Quelle"));
                let body = Body::DirEnd {
                    req,
                    reply: false,
                    error: None,
                    summary,
                };
                assert!(server.send_paced(&client_peer, body));
            });
            loop {
                match next_body(client, &mut queue) {
                    Body::FileOpen {
                        path, size, mtime, ..
                    } => target.open(&path.expect("Pfad"), size, mtime),
                    Body::FileChunk { data, .. } => target.write(&data),
                    Body::FileClose { sha256, error, .. } => target.close(&sha256, error),
                    Body::DirRemove { paths, .. } => target.remove(&paths),
                    Body::DirPlan { .. } => {}
                    Body::DirEnd { error, summary, .. } => {
                        return target.finish(error, &summary).expect("Ergebnis");
                    }
                    other => panic!("unerwartet: {other:?}"),
                }
            }
        })
    }

    #[test]
    fn directory_sync_sends_only_what_changed_and_continues() {
        let dir = std::env::temp_dir().join(format!("claude-tui-sync-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (src, dst) = (dir.join("src"), dir.join("dst"));
        fs::create_dir_all(src.join("sub")).expect("Ordner");
        fs::create_dir_all(src.join("bin")).expect("Ordner");
        fs::create_dir_all(&dst).expect("Ordner");
        let big: Vec<u8> = (0..(3 * files::CHUNK + 17))
            .map(|i| (i % 251) as u8)
            .collect();
        fs::write(src.join("sub/big.bin"), &big).expect("Datei");
        fs::write(src.join("a.txt"), b"alpha").expect("Datei");
        fs::write(src.join("bin/skip.dll"), b"x").expect("Datei");
        fs::write(dst.join("stale.txt"), b"alt").expect("Datei");

        let server = Link::server(0, identity(), "nb".into(), None).expect("Server");
        let port = server.port().expect("Port");
        let client =
            Link::client("127.0.0.1".into(), port, identity(), "vm".into(), None).expect("Client");
        let until = Instant::now() + Duration::from_secs(10);
        while server.connected().is_empty() || client.connected().is_empty() {
            for event in server.poll() {
                if let Event::PairRequest { peer, .. } = event {
                    server.decide(&peer, true);
                }
            }
            client.poll();
            assert!(Instant::now() < until, "keine Verbindung");
            std::thread::sleep(Duration::from_millis(10));
        }

        let first = sync(&server, &client, 1, &src, &dst);
        assert!(first.contains("2 copied, 0 unchanged"), "{first}");
        assert!(first.contains("1 removed"), "{first}");
        assert_eq!(fs::read(dst.join("sub/big.bin")).expect("lesen"), big);
        assert_eq!(fs::read(dst.join("a.txt")).expect("lesen"), b"alpha");
        assert!(!dst.join("bin").exists(), "ausgeschlossen");
        assert!(!dst.join("stale.txt").exists(), "gelöscht");

        // Zweiter Lauf: alles gleich; nach einer Änderung geht nur diese Datei.
        let second = sync(&server, &client, 2, &src, &dst);
        assert!(
            second.contains("0 copied, 2 unchanged, 0 B sent"),
            "{second}"
        );
        fs::write(src.join("a.txt"), b"alpha, longer").expect("Datei");
        let third = sync(&server, &client, 3, &src, &dst);
        assert!(third.contains("1 copied, 1 unchanged"), "{third}");
        assert_eq!(
            fs::read(dst.join("a.txt")).expect("lesen"),
            b"alpha, longer"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tools_depend_on_role_and_origin() {
        let names = |v: Value| -> Vec<String> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .collect()
        };
        assert!(names(tools(Mode::Off, true)).is_empty());
        assert!(names(tools(Mode::Client, false)).is_empty());
        let server = names(tools(Mode::Server, false));
        assert!(server.contains(&"session_start".to_string()));
        let client = names(tools(Mode::Client, true));
        assert!(client.contains(&"send".to_string()));
        assert!(!client.contains(&"session_start".to_string()));
    }

    #[test]
    fn launch_args_accept_only_safe_values() {
        let options = |model: Option<&str>, mode: Option<&str>| StartOptions {
            title: None,
            model: model.map(str::to_string),
            permission_mode: mode.map(str::to_string),
        };
        assert_eq!(launch_args(&options(None, None)), Ok(Vec::new()));
        assert_eq!(
            launch_args(&options(Some("claude-sonnet-5-5"), Some("acceptEdits"))),
            Ok(vec![
                "--model".to_string(),
                "claude-sonnet-5-5".to_string(),
                "--permission-mode".to_string(),
                "acceptEdits".to_string(),
            ])
        );
        assert!(launch_args(&options(Some("opus; rm -rf ~"), None)).is_err());
        assert!(launch_args(&options(None, Some("bypassPermissions"))).is_err());
        assert!(launch_args(&options(None, Some("dontAsk"))).is_err());
    }

    #[test]
    fn only_clients_offline_long_enough_are_forgotten() {
        let node = |name: &str, online| Node {
            name: name.into(),
            online,
            sessions: Vec::new(),
            info: None,
        };
        let nodes = BTreeMap::from([
            ("a".to_string(), node("old", false)),
            ("b".to_string(), node("recent", false)),
            ("c".to_string(), node("online", true)),
            ("d".to_string(), node("unknown", false)),
        ]);
        let now = 100 * DAY_MS;
        let seen = BTreeMap::from([
            ("a".to_string(), now - 30 * DAY_MS),
            ("b".to_string(), now - 29 * DAY_MS),
            ("c".to_string(), 0),
        ]);
        assert_eq!(
            absent(&nodes, &seen, now, 30),
            vec![("a".to_string(), "old".to_string())]
        );
        assert!(absent(&nodes, &seen, now, 0).is_empty());
    }
}
