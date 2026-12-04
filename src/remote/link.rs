//! Netzwerk-Threads der Verbindung zu anderen Rechnern. Der Server nimmt Verbindungen auf seinem
//! Port an, der Client verbindet sich mit dem Server und nach einem Abbruch mit wachsendem Abstand
//! neu. Je Verbindung liest ein Thread, ein zweiter schreibt (und schickt alle
//! [`PING_INTERVAL`] ein Lebenszeichen). Die App sieht davon nur [`Link`]: Ereignisse abholen,
//! Nachrichten schicken, Kopplungen bestätigen.
//!
//! **Zustellung:** `send_reliable` vergibt eine fortlaufende Nummer und hält die Nachricht in der
//! Warteschlange der Gegenstelle (`remote-outbox.json`), bis sie quittiert ist; nach dem
//! Wiederverbinden geht der Rest in derselben Reihenfolge erneut hinaus. Der Empfänger merkt sich je
//! Gegenstelle die höchste Nummer und verwirft Wiederholungen. `send` ist für Zustände und
//! Dateistücke gedacht, die nach einem Abbruch ohnehin neu angefordert werden.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use super::{
    config::{self, Identity, Peers},
    proto::{self, Body, Frame},
    wire::{self, Reader},
};
use crate::{paths, trace};

const OUTBOX_FILE: &str = "remote-outbox.json";
const PING_INTERVAL: Duration = Duration::from_secs(20);
/// Ohne Lebenszeichen so lange gilt die Verbindung als tot.
const READ_TIMEOUT: Duration = Duration::from_secs(70);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// So lange wartet ein neuer Client auf die Bestätigung am Server.
const PAIRING_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const RETRY_MIN: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(60);

/// Was die App von den Netzwerk-Threads erfährt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Gegenstelle verbunden und gekoppelt (`peer` = ihr Schlüssel als Hex).
    Connected {
        peer: String,
        name: String,
    },
    Disconnected {
        peer: String,
    },
    /// Server: ein unbekannter Client möchte sich koppeln.
    PairRequest {
        peer: String,
        name: String,
        code: String,
    },
    /// Client: Zustand der Verbindung für die Anzeige.
    Client(ClientState),
    Received {
        peer: String,
        body: Body,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientState {
    Connecting,
    /// Wartet auf die Bestätigung am Server; der Code muss dort gleich lauten.
    Pending {
        code: String,
    },
    Connected {
        server: String,
    },
    /// Getrennt; neuer Versuch folgt.
    Offline {
        error: String,
    },
}

/// Warteschlangen der zuverlässigen Nachrichten, auf der Platte gesichert.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Outbox {
    next_id: u64,
    /// Je Gegenstelle die noch nicht quittierten Nachrichten, älteste zuerst.
    queues: BTreeMap<String, Vec<(u64, Body)>>,
    /// Je Gegenstelle die höchste empfangene Nummer.
    seen: BTreeMap<String, u64>,
}

impl Outbox {
    fn load(dir: Option<&PathBuf>) -> Self {
        dir.and_then(|d| fs::read_to_string(d.join(OUTBOX_FILE)).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, dir: Option<&PathBuf>) {
        if let Some(dir) = dir {
            if let Ok(text) = serde_json::to_string(self) {
                // Geht das Sichern schief, bleibt die Nachricht im Speicher und geht trotzdem raus.
                let _ = paths::write_atomic(&dir.join(OUTBOX_FILE), text);
            }
        }
    }
}

/// Höchstens so viele Nachrichten dürfen beim Schreib-Thread anstehen, bevor `send_paced` wartet —
/// sonst läge eine große Datei ganz im Speicher.
const PACED_BACKLOG: usize = 16;

/// Offene Verbindung zu einer Gegenstelle.
struct Conn {
    tx: Sender<Frame>,
    /// Nachrichten, die der Schreib-Thread noch nicht geschrieben hat.
    backlog: Arc<AtomicUsize>,
    /// Zum Trennen (eigener Abbau, ersetzte Verbindung).
    stream: TcpStream,
    generation: u64,
    name: String,
}

struct Shared {
    identity: Identity,
    name: String,
    /// Ordner für Kopplungen und Warteschlangen; `None` = nichts sichern (Tests).
    dir: Option<PathBuf>,
    stop: AtomicBool,
    generation: AtomicU64,
    peers: Mutex<Peers>,
    conns: Mutex<HashMap<String, Conn>>,
    outbox: Mutex<Outbox>,
    /// Server: Entscheidung über die Kopplung je wartendem Client.
    decisions: Mutex<HashMap<String, Sender<bool>>>,
    events: Sender<Event>,
}

impl Conn {
    fn push(&self, frame: Frame) -> bool {
        self.backlog.fetch_add(1, Ordering::SeqCst);
        let sent = self.tx.send(frame).is_ok();
        if !sent {
            self.backlog.fetch_sub(1, Ordering::SeqCst);
        }
        sent
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Griff der App auf die laufende Verbindung; beim Fallenlassen enden alle Threads.
pub struct Link {
    shared: Arc<Shared>,
    /// Hinter einer Sperre, damit der Griff auch in Datei-Threads mitgenommen werden kann.
    events: Mutex<Receiver<Event>>,
    /// Server: eigene Adresse zum Aufwecken des wartenden `accept` beim Beenden.
    wake: Option<SocketAddr>,
}

impl Link {
    /// Öffnet `port` auf allen Schnittstellen und nimmt Clients an.
    pub fn server(
        port: u16,
        identity: Identity,
        name: String,
        dir: Option<PathBuf>,
    ) -> Result<Self> {
        let listener = TcpListener::bind(("0.0.0.0", port))
            .with_context(|| format!("cannot open port {port}"))?;
        let local = listener.local_addr()?;
        let (mut link, shared) = Self::new(identity, name, dir);
        link.wake = Some(SocketAddr::from(([127, 0, 0, 1], local.port())));
        thread::Builder::new()
            .name("remote-accept".into())
            .spawn(move || accept_loop(listener, shared))?;
        Ok(link)
    }

    /// Verbindet sich mit `host:port` und hält die Verbindung.
    pub fn client(
        host: String,
        port: u16,
        identity: Identity,
        name: String,
        dir: Option<PathBuf>,
    ) -> Result<Self> {
        let (link, shared) = Self::new(identity, name, dir);
        thread::Builder::new()
            .name("remote-client".into())
            .spawn(move || client_loop(&host, port, shared))?;
        Ok(link)
    }

    fn new(identity: Identity, name: String, dir: Option<PathBuf>) -> (Self, Arc<Shared>) {
        let (tx, rx) = mpsc::channel();
        let peers = dir
            .as_ref()
            .map(|d| Peers::load_from(d))
            .unwrap_or_default();
        let outbox = Outbox::load(dir.as_ref());
        let shared = Arc::new(Shared {
            identity,
            name,
            dir,
            stop: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            peers: Mutex::new(peers),
            conns: Mutex::new(HashMap::new()),
            outbox: Mutex::new(outbox),
            decisions: Mutex::new(HashMap::new()),
            events: tx,
        });
        let link = Self {
            shared: Arc::clone(&shared),
            events: Mutex::new(rx),
            wake: None,
        };
        (link, shared)
    }

    /// Port, auf dem der Server lauscht.
    #[cfg(test)]
    pub fn port(&self) -> Option<u16> {
        self.wake.map(|a| a.port())
    }

    pub fn poll(&self) -> Vec<Event> {
        lock(&self.events).try_iter().collect()
    }

    /// Schickt `body`, falls die Gegenstelle verbunden ist; sonst geht es verloren.
    pub fn send(&self, peer: &str, body: Body) -> bool {
        lock(&self.shared.conns)
            .get(peer)
            .is_some_and(|conn| conn.push(Frame::Data { body }))
    }

    /// Wie [`Self::send`], wartet aber, solange beim Schreib-Thread viel ansteht (Dateistücke aus
    /// einem eigenen Thread). `false`, wenn die Verbindung weg ist.
    pub fn send_paced(&self, peer: &str, body: Body) -> bool {
        loop {
            let backlog = match lock(&self.shared.conns).get(peer) {
                Some(conn) => Arc::clone(&conn.backlog),
                None => return false,
            };
            if backlog.load(Ordering::SeqCst) < PACED_BACKLOG {
                return self.send(peer, body);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Schickt `body` zuverlässig: auch nach einem Abbruch oder Neustart, bis die Gegenstelle es
    /// quittiert.
    pub fn send_reliable(&self, peer: &str, body: Body) {
        let shared = &self.shared;
        let mut outbox = lock(&shared.outbox);
        outbox.next_id += 1;
        let id = outbox.next_id;
        outbox
            .queues
            .entry(peer.to_string())
            .or_default()
            .push((id, body.clone()));
        outbox.save(shared.dir.as_ref());
        // Unter der Sperre der Warteschlange, damit die Reihenfolge beim Nachsenden stimmt.
        if let Some(conn) = lock(&shared.conns).get(peer) {
            conn.push(Frame::Reliable { id, body });
        }
    }

    /// Server: Kopplung eines wartenden Clients annehmen oder ablehnen.
    pub fn decide(&self, peer: &str, accept: bool) {
        if let Some(tx) = lock(&self.shared.decisions).remove(peer) {
            let _ = tx.send(accept);
        }
    }

    /// Verbundene Gegenstellen: Schlüssel und Name.
    pub fn connected(&self) -> Vec<(String, String)> {
        let mut list: Vec<(String, String)> = lock(&self.shared.conns)
            .iter()
            .map(|(key, conn)| (key.clone(), conn.name.clone()))
            .collect();
        list.sort_by(|a, b| a.1.cmp(&b.1));
        list
    }

    /// Gekoppelte Gegenstellen.
    pub fn peers(&self) -> Peers {
        lock(&self.shared.peers).clone()
    }

    /// Hebt eine Kopplung auf und trennt die Verbindung; liegengebliebene Nachrichten verfallen.
    pub fn forget(&self, peer: &str) {
        let mut peers = lock(&self.shared.peers);
        if peers.remove(peer) {
            if let Some(dir) = &self.shared.dir {
                let _ = peers.save_to(dir);
            }
        }
        drop(peers);
        let mut outbox = lock(&self.shared.outbox);
        outbox.queues.remove(peer);
        outbox.seen.remove(peer);
        outbox.save(self.shared.dir.as_ref());
        drop(outbox);
        if let Some(conn) = lock(&self.shared.conns).remove(peer) {
            let _ = conn.stream.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Noch nicht quittierte Nachrichten an `peer`.
    #[cfg(test)]
    fn queued(&self, peer: &str) -> usize {
        lock(&self.shared.outbox)
            .queues
            .get(peer)
            .map_or(0, Vec::len)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        for (_, conn) in lock(&self.shared.conns).drain() {
            let _ = conn.stream.shutdown(std::net::Shutdown::Both);
        }
        for (_, tx) in lock(&self.shared.decisions).drain() {
            let _ = tx.send(false);
        }
        // `accept` wartet blockierend: eine Verbindung an sich selbst weckt es auf.
        if let Some(addr) = self.wake {
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(500));
        }
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else {
            continue;
        };
        let shared = Arc::clone(&shared);
        let _ = thread::Builder::new()
            .name("remote-conn".into())
            .spawn(move || {
                let addr = stream.peer_addr().ok();
                if let Err(e) = serve_client(stream, &shared) {
                    trace::mark(format_args!("remote: client {addr:?}: {e:#}"));
                }
            });
    }
}

/// Server-Seite einer Verbindung: Handshake, Hello, ggf. Kopplung, dann Nachrichten.
fn serve_client(stream: TcpStream, shared: &Arc<Shared>) -> Result<()> {
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_nodelay(true)?;
    let raw = stream.try_clone()?;
    let mut conn = wire::accept(stream, &shared.identity)?;
    let peer = config::hex(&conn.remote_key);
    let Some(Frame::Hello {
        name,
        version,
        protocol,
    }) = proto::decode(&conn.reader.recv()?)
    else {
        bail!("no hello");
    };
    let name = clean_name(&name);
    conn.writer.send(&proto::encode(&hello(shared)))?;
    if protocol != proto::PROTOCOL {
        let reason = mismatch("client", &version, protocol);
        let _ = conn.writer.send(&proto::encode(&Frame::Rejected {
            reason: reason.clone(),
        }));
        bail!("{name}: {reason}");
    }
    let known = lock(&shared.peers).get(&peer).is_some();
    if !known {
        let code = config::pairing_code(&shared.identity.public, &conn.remote_key);
        conn.writer
            .send(&proto::encode(&Frame::Pending { code: code.clone() }))?;
        let (tx, rx) = mpsc::channel();
        lock(&shared.decisions).insert(peer.clone(), tx);
        let _ = shared.events.send(Event::PairRequest {
            peer: peer.clone(),
            name: name.clone(),
            code,
        });
        let accepted = rx.recv_timeout(PAIRING_TIMEOUT).unwrap_or(false);
        lock(&shared.decisions).remove(&peer);
        if !accepted || shared.stop.load(Ordering::SeqCst) {
            let reason = "pairing declined".to_string();
            let _ = conn
                .writer
                .send(&proto::encode(&Frame::Rejected { reason }));
            return Ok(());
        }
        let mut peers = lock(&shared.peers);
        peers.add(&name, &peer);
        if let Some(dir) = &shared.dir {
            peers.save_to(dir)?;
        }
    } else {
        // Der Name darf sich ändern (Rechner umbenannt); der Schlüssel bleibt die Kennung.
        let mut peers = lock(&shared.peers);
        if peers.get(&peer).is_some_and(|p| p.name != name) {
            peers.add(&name, &peer);
            if let Some(dir) = &shared.dir {
                peers.save_to(dir)?;
            }
        }
    }
    conn.writer.send(&proto::encode(&Frame::Welcome))?;
    run_connection(conn.reader, conn.writer, raw, &peer, &name, shared);
    Ok(())
}

fn hello(shared: &Shared) -> Frame {
    Frame::Hello {
        name: shared.name.clone(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocol: proto::PROTOCOL,
    }
}

/// Meldung, wenn die Gegenseite (`other`: „client“ bzw. „server“) eine andere Protokollfassung hat.
fn mismatch(other: &str, version: &str, protocol: u32) -> String {
    format!(
        "the {other} runs claude-tui {version} (protocol {protocol}), this machine {} (protocol \
         {}) – update both to the same version",
        env!("CARGO_PKG_VERSION"),
        proto::PROTOCOL
    )
}

/// Name der Gegenstelle für die Anzeige: ohne Steuerzeichen, gekürzt.
fn clean_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    if cleaned.trim().is_empty() {
        "unnamed".to_string()
    } else {
        cleaned.trim().to_string()
    }
}

fn client_loop(host: &str, port: u16, shared: Arc<Shared>) {
    let mut retry = RETRY_MIN;
    while !shared.stop.load(Ordering::SeqCst) {
        let _ = shared.events.send(Event::Client(ClientState::Connecting));
        let started = Instant::now();
        let error = match connect_once(host, port, &shared) {
            Ok(()) => "connection closed".to_string(),
            Err(e) => format!("{e:#}"),
        };
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        trace::mark(format_args!("remote: {host}:{port}: {error}"));
        let _ = shared
            .events
            .send(Event::Client(ClientState::Offline { error }));
        // Lief die Verbindung eine Weile, gleich wieder versuchen; sonst wachsender Abstand.
        if started.elapsed() > RETRY_MAX {
            retry = RETRY_MIN;
        }
        let until = Instant::now() + retry;
        while Instant::now() < until && !shared.stop.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(100));
        }
        retry = (retry * 2).min(RETRY_MAX);
    }
}

fn connect_once(host: &str, port: u16, shared: &Arc<Shared>) -> Result<()> {
    // Alle Adressen probieren: `localhost` liefert unter Windows zuerst `::1`, der Server lauscht
    // aber nur auf IPv4.
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("unknown host {host}"))?
        .collect();
    anyhow::ensure!(!addrs.is_empty(), "unknown host {host}");
    let stream = addrs
        .iter()
        .find_map(|addr| TcpStream::connect_timeout(addr, CONNECT_TIMEOUT).ok())
        .with_context(|| format!("cannot reach {host}:{port}"))?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT))?;
    stream.set_nodelay(true)?;
    let raw = stream.try_clone()?;
    // Für den Abbau beim Beenden, solange die Verbindung noch nicht in `conns` steht.
    let guard = raw.try_clone()?;
    let mut conn = wire::connect(stream, &shared.identity)?;
    let server = config::hex(&conn.remote_key);
    {
        let peers = lock(&shared.peers);
        if !peers.peers.is_empty() && peers.get(&server).is_none() {
            bail!("the server's key has changed – remove the pairing (Ctrl+A l) to trust it");
        }
    }
    conn.writer.send(&proto::encode(&hello(shared)))?;
    let Some(Frame::Hello {
        name,
        version,
        protocol,
    }) = proto::decode(&conn.reader.recv()?)
    else {
        bail!("no hello from the server");
    };
    if protocol != proto::PROTOCOL {
        bail!("{}", mismatch("server", &version, protocol));
    }
    let name = clean_name(&name);
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            let _ = guard.shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
        match proto::decode(&conn.reader.recv()?) {
            Some(Frame::Pending { code }) => {
                let _ = shared
                    .events
                    .send(Event::Client(ClientState::Pending { code }));
                conn.reader.set_timeout(PAIRING_TIMEOUT);
            }
            Some(Frame::Welcome) => break,
            Some(Frame::Rejected { reason }) => bail!("server declined: {reason}"),
            _ => bail!("unexpected answer from the server"),
        }
    }
    {
        let mut peers = lock(&shared.peers);
        if peers.get(&server).is_none() || peers.get(&server).is_some_and(|p| p.name != name) {
            peers.add(&name, &server);
            if let Some(dir) = &shared.dir {
                peers.save_to(dir)?;
            }
        }
    }
    let _ = shared.events.send(Event::Client(ClientState::Connected {
        server: name.clone(),
    }));
    run_connection(conn.reader, conn.writer, raw, &server, &name, shared);
    Ok(())
}

/// Gekoppelte Verbindung: Schreib-Thread starten, Liegengebliebenes nachsenden, dann lesen bis
/// zum Ende.
fn run_connection(
    mut reader: Reader,
    mut writer: wire::Writer,
    stream: TcpStream,
    peer: &str,
    name: &str,
    shared: &Arc<Shared>,
) {
    reader.set_timeout(READ_TIMEOUT);
    writer.set_timeout(READ_TIMEOUT);
    let generation = shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let (tx, rx) = mpsc::channel::<Frame>();
    let backlog = Arc::new(AtomicUsize::new(0));
    {
        // Erst nachsenden, dann eintragen — beides unter der Sperre der Warteschlange, damit eine
        // gleichzeitig verschickte neue Nachricht nicht vor den alten ankommt.
        let outbox = lock(&shared.outbox);
        for (id, body) in outbox.queues.get(peer).into_iter().flatten() {
            backlog.fetch_add(1, Ordering::SeqCst);
            let _ = tx.send(Frame::Reliable {
                id: *id,
                body: body.clone(),
            });
        }
        let Ok(handle) = stream.try_clone() else {
            return;
        };
        let old = lock(&shared.conns).insert(
            peer.to_string(),
            Conn {
                tx,
                backlog: Arc::clone(&backlog),
                stream: handle,
                generation,
                name: name.to_string(),
            },
        );
        // Eine neue Verbindung derselben Gegenstelle ersetzt die alte.
        if let Some(old) = old {
            let _ = old.stream.shutdown(std::net::Shutdown::Both);
        }
    }
    let _ = shared.events.send(Event::Connected {
        peer: peer.to_string(),
        name: name.to_string(),
    });
    let writer_thread = thread::Builder::new()
        .name("remote-write".into())
        .spawn(move || loop {
            let frame = match rx.recv_timeout(PING_INTERVAL) {
                Ok(frame) => {
                    backlog.fetch_sub(1, Ordering::SeqCst);
                    frame
                }
                Err(RecvTimeoutError::Timeout) => Frame::Ping,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if writer.send(&proto::encode(&frame)).is_err() {
                writer.shutdown();
                break;
            }
        });
    loop {
        let bytes = match reader.recv() {
            Ok(bytes) => bytes,
            Err(e) => {
                trace::mark(format_args!("remote: {name}: {e:#}"));
                break;
            }
        };
        let Some(frame) = proto::decode(&bytes) else {
            continue;
        };
        match frame {
            Frame::Ping => {}
            Frame::Ack { id } => {
                let mut outbox = lock(&shared.outbox);
                if let Some(queue) = outbox.queues.get_mut(peer) {
                    queue.retain(|(queued, _)| *queued != id);
                    if queue.is_empty() {
                        outbox.queues.remove(peer);
                    }
                }
                outbox.save(shared.dir.as_ref());
            }
            Frame::Reliable { id, body } => {
                if let Some(conn) = lock(&shared.conns).get(peer) {
                    conn.push(Frame::Ack { id });
                }
                let mut outbox = lock(&shared.outbox);
                let seen = outbox.seen.entry(peer.to_string()).or_default();
                if id > *seen {
                    *seen = id;
                    outbox.save(shared.dir.as_ref());
                    drop(outbox);
                    let _ = shared.events.send(Event::Received {
                        peer: peer.to_string(),
                        body,
                    });
                }
            }
            Frame::Data { body } => {
                let _ = shared.events.send(Event::Received {
                    peer: peer.to_string(),
                    body,
                });
            }
            Frame::Hello { .. }
            | Frame::Pending { .. }
            | Frame::Welcome
            | Frame::Rejected { .. } => {}
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let removed = {
        let mut conns = lock(&shared.conns);
        if conns.get(peer).is_some_and(|c| c.generation == generation) {
            conns.remove(peer);
            true
        } else {
            false
        }
    };
    if let Ok(handle) = writer_thread {
        let _ = handle.join();
    }
    if removed {
        let _ = shared.events.send(Event::Disconnected {
            peer: peer.to_string(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> Identity {
        let pair = snow::Builder::new(wire::params())
            .generate_keypair()
            .expect("Schlüssel");
        Identity {
            private: pair.private,
            public: pair.public,
        }
    }

    /// Wartet, bis `link` ein Ereignis liefert, auf das `want` passt.
    fn wait_for(link: &Link, mut want: impl FnMut(&Event) -> bool) -> Event {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            for event in link.poll() {
                if want(&event) {
                    return event;
                }
            }
            assert!(Instant::now() < until, "Ereignis kam nicht");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn deliver(text: &str) -> Body {
        Body::Deliver {
            to: "s".into(),
            from: "t".into(),
            text: text.into(),
        }
    }

    #[test]
    fn client_pairs_then_messages_flow_both_ways_and_queue_while_offline() {
        let server = Link::server(0, identity(), "nb".into(), None).expect("Server");
        let port = server.port().expect("Port");
        let client_id = identity();
        let client = Link::client(
            "127.0.0.1".into(),
            port,
            client_id.clone(),
            "vm".into(),
            None,
        )
        .expect("Client");

        // Unbekannter Client: beide Seiten sehen denselben Code, der Server bestätigt.
        let Event::PairRequest { peer, name, code } =
            wait_for(&server, |e| matches!(e, Event::PairRequest { .. }))
        else {
            unreachable!()
        };
        assert_eq!(name, "vm");
        let Event::Client(ClientState::Pending { code: client_code }) = wait_for(&client, |e| {
            matches!(e, Event::Client(ClientState::Pending { .. }))
        }) else {
            unreachable!()
        };
        assert_eq!(code, client_code);
        server.decide(&peer, true);
        wait_for(&client, |e| {
            matches!(e, Event::Client(ClientState::Connected { .. }))
        });
        wait_for(&server, |e| matches!(e, Event::Connected { .. }));
        assert!(server.peers().get(&peer).is_some());

        // Zuverlässig in beide Richtungen.
        server.send_reliable(&peer, deliver("an den Client"));
        let got = wait_for(&client, |e| matches!(e, Event::Received { .. }));
        assert!(matches!(got, Event::Received { body, .. } if body == deliver("an den Client")));
        let server_key = client.connected()[0].0.clone();
        client.send_reliable(&server_key, deliver("an den Server"));
        let got = wait_for(&server, |e| matches!(e, Event::Received { .. }));
        assert!(matches!(got, Event::Received { body, .. } if body == deliver("an den Server")));

        // Client weg: die Nachricht wartet und kommt beim nächsten Verbinden an, genau einmal.
        drop(client);
        wait_for(&server, |e| matches!(e, Event::Disconnected { .. }));
        server.send_reliable(&peer, deliver("später"));
        assert_eq!(server.queued(&peer), 1);
        let client =
            Link::client("127.0.0.1".into(), port, client_id, "vm".into(), None).expect("Client");
        let got = wait_for(&client, |e| matches!(e, Event::Received { .. }));
        assert!(matches!(got, Event::Received { body, .. } if body == deliver("später")));
        let until = Instant::now() + Duration::from_secs(5);
        while server.queued(&peer) > 0 {
            assert!(Instant::now() < until, "Quittung kam nicht");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn declined_client_is_not_paired() {
        let server = Link::server(0, identity(), "nb".into(), None).expect("Server");
        let port = server.port().expect("Port");
        let client =
            Link::client("127.0.0.1".into(), port, identity(), "vm".into(), None).expect("Client");
        let Event::PairRequest { peer, .. } =
            wait_for(&server, |e| matches!(e, Event::PairRequest { .. }))
        else {
            unreachable!()
        };
        server.decide(&peer, false);
        let state = wait_for(&client, |e| {
            matches!(e, Event::Client(ClientState::Offline { .. }))
        });
        assert!(
            matches!(state, Event::Client(ClientState::Offline { error }) if error.contains("declined"))
        );
        assert!(server.peers().peers.is_empty());
    }
}
