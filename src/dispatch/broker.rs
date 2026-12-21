//! Entscheidung je Anfrage: lokal, auf einem anderen Rechner oder warten. Zusagen (`Lease`) laufen
//! ab: an eine `pid` gebunden, solange der Prozess lebt, sonst [`Config::heartbeat_seconds`] nach
//! dem letzten Herzschlag. Lokal zählt neben den Zusagen die gemessene Last — Läufe, die nicht
//! anfragen (Build in der IDE, Tests von Hand), belegen so trotzdem ihren Platz.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::{Duration, Instant},
};

use serde_json::{json, Value};

use super::config::{Config, NodeRule};

/// Ab diesem Anteil eines Kerns gilt ein Prozess als tätig (liegengebliebene Build-Knoten nicht).
pub const ACTIVE_SHARE: f64 = 0.05;
/// Ältere Messungen zählen nicht mehr.
const LOAD_MAX_AGE: Duration = Duration::from_secs(60);
/// Längste verfolgte Elternkette.
const MAX_CHAIN: usize = 64;
/// So oft soll eine wartende Anfrage wiederholt werden.
pub const RETRY_SECONDS: u64 = 10;

/// Ein Prozess aus der Lastmessung; `share`: Anteil eines Kerns seit der vorigen Messung.
#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: u32,
    /// Elternprozess; 0, wenn unbekannt.
    pub ppid: u32,
    pub name: String,
    pub cmd: String,
    pub share: f64,
}

/// Ein gemessener Lauf: Wurzelprozess, Art und Summe seiner Prozesse.
#[derive(Clone, Debug)]
struct Run {
    root: u32,
    kind: String,
    name: String,
    procs: usize,
    share: f64,
}

#[derive(Clone, Debug)]
pub struct Load {
    pub at: Instant,
    /// Gesamtauslastung aller Kerne; `None` bei der ersten Messung.
    pub cpu_percent: Option<f64>,
    pub procs: Vec<Proc>,
}

/// Ein anderer Rechner, wie claude-tui ihn gerade kennt.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeView {
    pub name: String,
    pub online: bool,
    /// Laufende Sessions dort.
    pub running: usize,
    /// Höchstzahl, die der Rechner selbst meldet.
    pub max_sessions: Option<usize>,
    /// Auftraggebende Sessions (`CLAUDE_TUI_SESSION`) der dort laufenden Sessions.
    pub origins: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteWish {
    Auto,
    Prefer,
    Never,
}

impl RemoteWish {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "" | "auto" => Some(Self::Auto),
            "prefer" => Some(Self::Prefer),
            "never" => Some(Self::Never),
            _ => None,
        }
    }
}

/// Eine Anfrage vor einem Lauf.
#[derive(Clone, Debug)]
pub struct Ask {
    /// Wiederholte Anfrage einer wartenden (oder schon zugesagten) Anfrage.
    pub ticket: Option<String>,
    pub kind: String,
    /// Grobe Größe, z. B. Zahl der Projekte oder Tests.
    pub size: u64,
    pub session: String,
    pub pid: Option<u32>,
    /// Nur dieser Rechner (auch einer mit `on_request`).
    pub node: Option<String>,
    pub remote: RemoteWish,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Local,
    Remote(String),
}

#[derive(Debug)]
struct Lease {
    ticket: String,
    kind: String,
    pool: String,
    target: Target,
    session: String,
    pid: Option<u32>,
    granted: Instant,
    beat: Instant,
}

#[derive(Debug)]
struct Waiting {
    ticket: String,
    kind: String,
    pool: String,
    session: String,
    since: Instant,
    beat: Instant,
}

pub struct Broker {
    config: Config,
    leases: Vec<Lease>,
    queue: Vec<Waiting>,
    /// Unterscheidet Tickets verschiedener Läufe von claude-tui.
    prefix: String,
    counter: u64,
    load: Option<Load>,
    nodes: Vec<NodeView>,
    /// Letzter Fehler beim Neueinlesen der Konfiguration.
    config_error: Option<String>,
}

impl Broker {
    pub fn new(config: Config) -> Self {
        let id = uuid::Uuid::new_v4().simple().to_string();
        Self {
            config,
            leases: Vec::new(),
            queue: Vec::new(),
            prefix: id[..6].to_string(),
            counter: 0,
            load: None,
            nodes: Vec::new(),
            config_error: None,
        }
    }

    pub fn set_config(&mut self, config: Result<Config, String>) {
        match config {
            Ok(config) => {
                self.config = config;
                self.config_error = None;
            }
            Err(e) => self.config_error = Some(e),
        }
    }

    pub fn set_load(&mut self, load: Load) {
        self.load = Some(load);
    }

    pub fn set_nodes(&mut self, nodes: Vec<NodeView>) {
        self.nodes = nodes;
    }

    fn heartbeat_window(&self) -> Duration {
        Duration::from_secs(self.config.heartbeat_seconds.max(1))
    }

    fn fresh_load(&self, now: Instant) -> Option<&Load> {
        self.load
            .as_ref()
            .filter(|l| now.saturating_duration_since(l.at) <= LOAD_MAX_AGE)
    }

    /// Gibt abgelaufene Zusagen und nicht mehr nachgefragte Wartende frei.
    pub fn expire(&mut self, now: Instant) {
        let window = self.heartbeat_window();
        let max_age = Duration::from_secs(self.config.max_lease_hours.max(1) * 3600);
        let load = self.fresh_load(now).cloned();
        self.leases.retain(|lease| {
            if now.saturating_duration_since(lease.granted) >= max_age {
                return false;
            }
            // Die PID zählt erst, wenn eine Messung nach der Zusage vorliegt.
            let measured = lease
                .pid
                .zip(load.as_ref().filter(|l| l.at > lease.granted));
            match measured {
                Some((pid, load)) => load.procs.iter().any(|p| p.pid == pid),
                None => now.saturating_duration_since(lease.beat) < window,
            }
        });
        self.queue
            .retain(|w| now.saturating_duration_since(w.beat) < window);
    }

    fn new_ticket(&mut self) -> String {
        self.counter += 1;
        format!("{}-{}", self.prefix, self.counter)
    }

    pub fn request(&mut self, ask: &Ask, now: Instant) -> Value {
        self.expire(now);
        if ask.kind.trim().is_empty() {
            return json!({ "error": "kind is missing" });
        }
        if let Some(lease) = ask
            .ticket
            .as_ref()
            .and_then(|t| self.leases.iter_mut().find(|l| &l.ticket == t))
        {
            lease.beat = now;
            return self.granted(ask.ticket.as_deref().unwrap_or_default(), "already granted");
        }
        let kind = self.config.kind(&ask.kind);
        let pool = self.config.pool_of(&ask.kind);
        let queued = ask
            .ticket
            .as_ref()
            .and_then(|t| self.queue.iter().position(|w| &w.ticket == t));
        let since = queued.map_or(now, |i| self.queue[i].since);
        let ticket = match &ask.ticket {
            Some(t) => t.clone(),
            None => self.new_ticket(),
        };
        // Die Warteschlange ist nach Ankunft geordnet; eine neue Anfrage stellt sich hinten an.
        let ahead = self.queue[..queued.unwrap_or(self.queue.len())]
            .iter()
            .filter(|w| w.pool == pool)
            .count();
        let want_remote = ask.node.is_some()
            || ask.remote == RemoteWish::Prefer
            || (ask.remote == RemoteWish::Auto
                && kind.remote_from_size.is_some_and(|n| ask.size >= n));
        if want_remote {
            if let Some(node) = self.pick_node(ask) {
                let reason = format!("size {} runs on {node}", ask.size);
                return self.grant(ask, ticket, pool, Target::Remote(node), now, &reason);
            }
        }
        let local = self.local_check(&pool, ahead, now);
        match local {
            Ok(reason) => self.grant(ask, ticket, pool, Target::Local, now, &reason),
            Err(busy) => {
                if !want_remote && ask.remote == RemoteWish::Auto && kind.overflow_remote {
                    if let Some(node) = self.pick_node(ask) {
                        let reason = format!("{busy}; runs on {node} instead");
                        return self.grant(ask, ticket, pool, Target::Remote(node), now, &reason);
                    }
                }
                let reason = if want_remote {
                    format!("no machine free; {busy}")
                } else {
                    busy
                };
                match queued {
                    Some(i) => self.queue[i].beat = now,
                    None => self.queue.push(Waiting {
                        ticket: ticket.clone(),
                        kind: ask.kind.clone(),
                        pool: pool.clone(),
                        session: ask.session.clone(),
                        since,
                        beat: now,
                    }),
                }
                let position = ahead + 1;
                json!({
                    "ticket": ticket,
                    "answer": format!("wait:{position}"),
                    "decision": "wait",
                    "position": position,
                    "retry_seconds": RETRY_SECONDS,
                    "kind": ask.kind,
                    "pool": pool,
                    "reason": reason,
                })
            }
        }
    }

    fn grant(
        &mut self,
        ask: &Ask,
        ticket: String,
        pool: String,
        target: Target,
        now: Instant,
        reason: &str,
    ) -> Value {
        self.queue.retain(|w| w.ticket != ticket);
        self.leases.push(Lease {
            ticket: ticket.clone(),
            kind: ask.kind.clone(),
            pool,
            target,
            session: ask.session.clone(),
            pid: ask.pid,
            granted: now,
            beat: now,
        });
        self.granted(&ticket, reason)
    }

    fn granted(&self, ticket: &str, reason: &str) -> Value {
        let Some(lease) = self.leases.iter().find(|l| l.ticket == ticket) else {
            return json!({ "error": "unknown ticket" });
        };
        let mut answer = json!({
            "ticket": ticket,
            "kind": lease.kind,
            "pool": lease.pool,
            "heartbeat_seconds": self.config.heartbeat_seconds,
            "reason": reason,
        });
        match &lease.target {
            Target::Local => {
                answer["answer"] = json!("local");
                answer["decision"] = json!("local");
            }
            Target::Remote(node) => {
                answer["answer"] = json!(format!("remote:{node}"));
                answer["decision"] = json!("remote");
                answer["node"] = json!(node);
            }
        }
        answer
    }

    /// Art eines Prozesses nach den `watch`-Mustern; passen mehrere Arten, gewinnt das längste
    /// Muster.
    fn own_kind(&self, proc: &Proc) -> Option<&str> {
        let name = proc.name.to_lowercase();
        let cmd = proc.cmd.to_lowercase();
        self.config
            .kinds
            .iter()
            .filter_map(|(kind, k)| {
                k.watch
                    .iter()
                    .map(|w| w.to_lowercase())
                    .filter(|w| !w.is_empty() && (name.contains(w) || cmd.contains(w)))
                    .map(|w| w.len())
                    .max()
                    .map(|len| (len, kind.as_str()))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(a.1)))
            .map(|(_, kind)| kind)
    }

    /// Laufende Läufe laut Messung. Ein Lauf ist der oberste Prozess der Elternkette, auf den ein
    /// `watch`-Muster passt, samt allen Prozessen darunter; seine Art gilt für alle (Build-Knoten
    /// unter einem Testlauf zählen zum Testlauf). Er läuft, wenn einer seiner Prozesse arbeitet.
    fn runs(&self, now: Instant) -> Vec<Run> {
        let Some(load) = self.fresh_load(now) else {
            return Vec::new();
        };
        let by_pid: HashMap<u32, &Proc> = load.procs.iter().map(|p| (p.pid, p)).collect();
        let mut runs: BTreeMap<u32, Run> = BTreeMap::new();
        for proc in &load.procs {
            let mut root = None;
            let mut current = Some(proc);
            let mut steps = 0;
            while let Some(p) = current {
                if let Some(kind) = self.own_kind(p) {
                    root = Some((p, kind));
                }
                steps += 1;
                // Eigene PID als Eltern (Leerlaufprozess) oder zu lange Kette: abbrechen.
                current = by_pid
                    .get(&p.ppid)
                    .copied()
                    .filter(|parent| parent.pid != p.pid && steps < MAX_CHAIN);
            }
            let Some((root, kind)) = root else {
                continue;
            };
            let run = runs.entry(root.pid).or_insert_with(|| Run {
                root: root.pid,
                kind: kind.to_string(),
                name: root.name.clone(),
                procs: 0,
                share: 0.0,
            });
            run.procs += 1;
            run.share += proc.share;
        }
        runs.into_values()
            .filter(|r| r.share >= ACTIVE_SHARE)
            .collect()
    }

    /// Belegte lokale Plätze im Pool: je Art die Zusagen oder, falls mehr, die gemessenen Läufe —
    /// so zählen auch Läufe ohne (oder mit abgelaufener) Zusage, aber keiner doppelt.
    fn local_used(&self, pool: &str, now: Instant) -> usize {
        let runs = self.runs(now);
        let mut kinds: BTreeSet<&str> = self
            .config
            .kinds
            .keys()
            .filter(|k| self.config.pool_of(k) == pool)
            .map(String::as_str)
            .collect();
        kinds.extend(
            self.leases
                .iter()
                .filter(|l| l.pool == pool)
                .map(|l| l.kind.as_str()),
        );
        kinds
            .into_iter()
            .map(|kind| {
                let leased = self
                    .leases
                    .iter()
                    .filter(|l| l.kind == kind && l.target == Target::Local)
                    .count();
                let seen = runs.iter().filter(|r| r.kind == kind).count();
                leased.max(seen)
            })
            .sum()
    }

    fn local_check(&self, pool: &str, ahead: usize, now: Instant) -> Result<String, String> {
        let limit = self.config.pool_limit(pool);
        let used = self.local_used(pool, now);
        let free = limit.saturating_sub(used);
        if free <= ahead {
            let mut busy = format!("{used} of {limit} local runs of pool {pool} busy");
            if ahead > 0 {
                busy.push_str(&format!(", {ahead} waiting ahead"));
            }
            return Err(busy);
        }
        let threshold = f64::from(self.config.cpu_busy_percent);
        if let Some(cpu) = self.fresh_load(now).and_then(|l| l.cpu_percent) {
            if threshold > 0.0 && cpu >= threshold {
                return Err(format!("CPU {cpu:.0} % busy"));
            }
        }
        Ok(format!("{used} of {limit} local runs of pool {pool} busy"))
    }

    fn remote_runs(&self, node: &str) -> usize {
        self.leases
            .iter()
            .filter(|l| l.target == Target::Remote(node.to_string()))
            .count()
    }

    /// Erster passender Rechner: online, unter seiner Grenze für Läufe und mit Platz für eine
    /// Session — außer die anfragende Session hat dort schon eine.
    fn pick_node(&self, ask: &Ask) -> Option<String> {
        let mut rules = self.config.nodes.clone();
        if let Some(wanted) = &ask.node {
            rules.retain(|r| &r.name == wanted);
            if rules.is_empty() {
                rules.push(NodeRule {
                    name: wanted.clone(),
                    on_request: true,
                    max_runs: None,
                    max_sessions: None,
                });
            }
        } else {
            rules.retain(|r| !r.on_request);
        }
        rules.into_iter().find_map(|rule| {
            let view = self.nodes.iter().find(|n| n.name == rule.name)?;
            if !view.online {
                return None;
            }
            let max_runs = rule.max_runs.unwrap_or(self.config.node_max_runs);
            if self.remote_runs(&rule.name) >= max_runs {
                return None;
            }
            if !view.origins.contains(&ask.session) {
                let max_sessions = rule
                    .max_sessions
                    .unwrap_or(self.config.node_max_sessions)
                    .min(view.max_sessions.unwrap_or(usize::MAX));
                // Zugesagt, aber die Session dort läuft noch nicht.
                let coming: BTreeSet<&str> = self
                    .leases
                    .iter()
                    .filter(|l| l.target == Target::Remote(rule.name.clone()))
                    .map(|l| l.session.as_str())
                    .filter(|s| *s != ask.session && !view.origins.iter().any(|o| o == s))
                    .collect();
                if view.running + coming.len() >= max_sessions {
                    return None;
                }
            }
            Some(rule.name)
        })
    }

    pub fn heartbeat(&mut self, ticket: &str, now: Instant) -> Value {
        self.expire(now);
        if let Some(lease) = self.leases.iter_mut().find(|l| l.ticket == ticket) {
            lease.beat = now;
            return json!({ "ok": true, "ticket": ticket });
        }
        if let Some(waiting) = self.queue.iter_mut().find(|w| w.ticket == ticket) {
            waiting.beat = now;
            return json!({ "ok": true, "ticket": ticket, "decision": "wait" });
        }
        json!({ "ok": false, "error": "unknown or expired ticket; request again" })
    }

    pub fn release(&mut self, ticket: &str, now: Instant) -> Value {
        self.expire(now);
        let before = self.leases.len() + self.queue.len();
        self.leases.retain(|l| l.ticket != ticket);
        self.queue.retain(|w| w.ticket != ticket);
        let released = before != self.leases.len() + self.queue.len();
        json!({ "ok": true, "released": released })
    }

    pub fn status(&mut self, now: Instant) -> Value {
        self.expire(now);
        let secs = |t: Instant| now.saturating_duration_since(t).as_secs();
        let leases: Vec<Value> = self
            .leases
            .iter()
            .map(|l| {
                let target = match &l.target {
                    Target::Local => "local".to_string(),
                    Target::Remote(node) => format!("remote:{node}"),
                };
                json!({
                    "ticket": l.ticket, "kind": l.kind, "pool": l.pool, "answer": target,
                    "session": l.session, "pid": l.pid, "age_seconds": secs(l.granted),
                    "beat_seconds": secs(l.beat),
                })
            })
            .collect();
        let queue: Vec<Value> = self
            .queue
            .iter()
            .map(|w| {
                json!({
                    "ticket": w.ticket, "kind": w.kind, "pool": w.pool, "session": w.session,
                    "waiting_seconds": secs(w.since),
                })
            })
            .collect();
        let mut pools: BTreeSet<String> = self.config.pools.keys().cloned().collect();
        pools.extend(self.config.kinds.keys().map(|k| self.config.pool_of(k)));
        pools.extend(self.leases.iter().map(|l| l.pool.clone()));
        let pools: Vec<Value> = pools
            .iter()
            .map(|p| {
                json!({
                    "pool": p, "limit": self.config.pool_limit(p), "used": self.local_used(p, now),
                })
            })
            .collect();
        let runs = self.runs(now);
        let active: serde_json::Map<String, Value> = self
            .config
            .kinds
            .keys()
            .map(|k| {
                let runs: Vec<String> = runs
                    .iter()
                    .filter(|r| &r.kind == k)
                    .map(|r| {
                        format!(
                            "{} ({}, {} processes, {:.0} %)",
                            r.name,
                            r.root,
                            r.procs,
                            r.share * 100.0
                        )
                    })
                    .collect();
                (k.clone(), json!(runs))
            })
            .collect();
        let load = self.load.as_ref().map(|l| {
            json!({
                "age_seconds": secs(l.at),
                "cpu_percent": l.cpu_percent.map(|c| c.round()),
                "active": active,
            })
        });
        let nodes: Vec<Value> = self
            .nodes
            .iter()
            .map(|n| {
                json!({
                    "node": n.name, "online": n.online, "sessions": n.running,
                    "runs": self.remote_runs(&n.name),
                })
            })
            .collect();
        json!({
            "leases": leases,
            "queue": queue,
            "pools": pools,
            "load": load,
            "nodes": nodes,
            "config_error": self.config_error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::config::parse;

    fn config() -> Config {
        parse(
            r#"{
              "pools": {"test": 1, "build": 2},
              "kinds": {
                "build": {"watch": ["msbuild", "dotnet build"]},
                "unit": {"pool": "test", "watch": ["testhost", "dotnet test"], "remote_from_size": 4,
                         "overflow_remote": true},
                "eros": {"pool": "test"}
              },
              "nodes": [{"name": "pc"}, {"name": "home", "on_request": true}]
            }"#,
        )
        .expect("config")
    }

    fn ask(kind: &str, size: u64, session: &str) -> Ask {
        Ask {
            ticket: None,
            kind: kind.to_string(),
            size,
            session: session.to_string(),
            pid: None,
            node: None,
            remote: RemoteWish::Auto,
        }
    }

    fn proc(pid: u32, ppid: u32, name: &str, cmd: &str, share: f64) -> Proc {
        Proc {
            pid,
            ppid,
            name: name.into(),
            cmd: cmd.into(),
            share,
        }
    }

    fn used(broker: &mut Broker, pool: &str, now: Instant) -> Value {
        let status = broker.status(now);
        let pools = status["pools"].as_array().cloned().unwrap_or_default();
        pools
            .into_iter()
            .find(|p| p["pool"] == json!(pool))
            .map(|p| p["used"].clone())
            .unwrap_or(Value::Null)
    }

    #[test]
    fn runs_are_counted_per_root_and_take_the_kind_of_their_root() {
        let mut broker = Broker::new(config());
        let now = Instant::now();
        broker.set_load(Load {
            at: now,
            cpu_percent: Some(40.0),
            procs: vec![
                proc(10, 1, "claude", "claude --resume x", 0.0),
                // Testlauf A in der Build-Phase: nur ein Build-Knoten arbeitet.
                proc(20, 10, "dotnet", "dotnet test a.sln", 0.0),
                proc(21, 20, "dotnet", "dotnet.exe MSBuild.dll /nodemode:1", 0.8),
                // Testlauf B mit zwei Testhosts: ein Lauf.
                proc(30, 10, "dotnet", "dotnet test b.sln", 0.0),
                proc(31, 30, "testhost", "", 0.5),
                proc(32, 30, "testhost", "", 0.3),
                // Build-Knoten ohne lebenden Elternprozess: tätig zählt er als Build, untätig nicht.
                proc(40, 999, "MSBuild", "", 0.6),
                proc(41, 998, "MSBuild", "", 0.0),
                // Ein Build mit Knoten.
                proc(50, 10, "dotnet", "dotnet build c.sln", 0.0),
                proc(51, 50, "dotnet", "dotnet.exe MSBuild.dll /nodemode:1", 0.9),
            ],
        });
        assert_eq!(used(&mut broker, "test", now), json!(2));
        assert_eq!(used(&mut broker, "build", now), json!(2));
        let status = broker.status(now);
        assert_eq!(
            status["load"]["active"]["unit"].as_array().map(Vec::len),
            Some(2)
        );
        // Eine Zusage für einen dieser Läufe zählt nicht doppelt.
        assert_eq!(
            answer(&broker.request(&ask("build", 1, "a"), now)),
            "wait:1"
        );
    }

    fn node(name: &str, online: bool, running: usize) -> NodeView {
        NodeView {
            name: name.to_string(),
            online,
            running,
            max_sessions: Some(4),
            origins: Vec::new(),
        }
    }

    fn answer(v: &Value) -> &str {
        v["answer"].as_str().unwrap_or_default()
    }

    #[test]
    fn local_limit_per_pool_then_wait_in_order() {
        let mut broker = Broker::new(config());
        let now = Instant::now();
        let first = broker.request(&ask("eros", 1, "a"), now);
        assert_eq!(answer(&first), "local");
        // `eros` und `unit` teilen sich den Pool `test`.
        let second = broker.request(&ask("unit", 1, "b"), now);
        assert_eq!(answer(&second), "wait:1");
        let third = broker.request(&ask("eros", 1, "c"), now);
        assert_eq!(answer(&third), "wait:2");
        // Builds haben ihren eigenen Pool.
        assert_eq!(answer(&broker.request(&ask("build", 3, "d"), now)), "local");
        assert_eq!(answer(&broker.request(&ask("build", 3, "e"), now)), "local");
        assert_eq!(
            answer(&broker.request(&ask("build", 3, "f"), now)),
            "wait:1"
        );

        broker.release(first["ticket"].as_str().expect("ticket"), now);
        // Der Zweite in der Reihe bekommt den Platz nicht vor dem Ersten.
        let mut again = ask("eros", 1, "c");
        again.ticket = third["ticket"].as_str().map(str::to_string);
        assert_eq!(answer(&broker.request(&again, now)), "wait:2");
        let mut again = ask("unit", 1, "b");
        again.ticket = second["ticket"].as_str().map(str::to_string);
        let granted = broker.request(&again, now);
        assert_eq!(answer(&granted), "local");
        assert_eq!(granted["ticket"], second["ticket"]);
    }

    #[test]
    fn large_runs_go_to_the_preferred_online_node() {
        let mut broker = Broker::new(config());
        broker.set_nodes(vec![node("pc", true, 0), node("home", true, 0)]);
        let now = Instant::now();
        assert_eq!(
            answer(&broker.request(&ask("unit", 5, "a"), now)),
            "remote:pc"
        );
        // `home` nur auf ausdrücklichen Wunsch.
        let mut wanted = ask("unit", 5, "b");
        wanted.node = Some("home".to_string());
        assert_eq!(answer(&broker.request(&wanted, now)), "remote:home");
        // Klein: lokal.
        assert_eq!(answer(&broker.request(&ask("unit", 1, "c"), now)), "local");
        // Lokal voll: `unit` weicht aus.
        assert_eq!(
            answer(&broker.request(&ask("unit", 1, "d"), now)),
            "remote:pc"
        );
        // `pc` hat jetzt 2 Läufe (Vorgabe `node_max_runs`): `eros` wartet, `unit` auch.
        assert_eq!(answer(&broker.request(&ask("eros", 1, "e"), now)), "wait:1");
        assert_eq!(answer(&broker.request(&ask("unit", 9, "f"), now)), "wait:2");
    }

    #[test]
    fn offline_or_full_nodes_are_skipped() {
        let mut broker = Broker::new(config());
        broker.set_nodes(vec![node("pc", false, 0)]);
        let now = Instant::now();
        assert_eq!(answer(&broker.request(&ask("unit", 9, "a"), now)), "local");
        broker.set_nodes(vec![node("pc", true, 4)]);
        assert_eq!(answer(&broker.request(&ask("unit", 9, "b"), now)), "wait:1");
        // Hat die Session dort schon eine Session, zählt die Höchstzahl nicht.
        let mut full = node("pc", true, 4);
        full.origins = vec!["c".to_string()];
        broker.set_nodes(vec![full]);
        assert_eq!(
            answer(&broker.request(&ask("unit", 9, "c"), now)),
            "remote:pc"
        );
        let mut never = ask("unit", 9, "c");
        never.remote = RemoteWish::Never;
        assert_eq!(answer(&broker.request(&never, now)), "wait:2");
    }

    #[test]
    fn leases_expire_without_heartbeat_or_with_dead_pid() {
        let mut broker = Broker::new(config());
        let now = Instant::now();
        let first = broker.request(&ask("eros", 1, "a"), now);
        let ticket = first["ticket"].as_str().expect("ticket").to_string();
        let later = now + Duration::from_secs(100);
        assert_eq!(broker.heartbeat(&ticket, later)["ok"], json!(true));
        let much_later = later + Duration::from_secs(100);
        assert_eq!(
            answer(&broker.request(&ask("eros", 1, "b"), much_later)),
            "wait:1"
        );
        let expired = much_later + Duration::from_secs(121);
        assert_eq!(broker.heartbeat(&ticket, expired)["ok"], json!(false));

        // Mit PID: lebt, solange die Messung den Prozess sieht.
        let mut broker = Broker::new(config());
        let mut with_pid = ask("eros", 1, "a");
        with_pid.pid = Some(42);
        let granted = broker.request(&with_pid, now);
        let ticket = granted["ticket"].as_str().expect("ticket").to_string();
        let proc_42 = Proc {
            pid: 42,
            ppid: 0,
            name: "runner".into(),
            cmd: String::new(),
            share: 0.0,
        };
        let t1 = now + Duration::from_secs(200);
        broker.set_load(Load {
            at: t1,
            cpu_percent: Some(10.0),
            procs: vec![proc_42],
        });
        assert_eq!(broker.heartbeat(&ticket, t1)["ok"], json!(true));
        let t2 = t1 + Duration::from_secs(10);
        broker.set_load(Load {
            at: t2,
            cpu_percent: Some(10.0),
            procs: Vec::new(),
        });
        assert_eq!(broker.heartbeat(&ticket, t2)["ok"], json!(false));
    }

    #[test]
    fn measured_load_occupies_slots_and_cpu_blocks() {
        let mut broker = Broker::new(config());
        let now = Instant::now();
        // Liegengebliebener Build-Knoten ohne Last zählt nicht, ein tätiger Testhost schon.
        broker.set_load(Load {
            at: now,
            cpu_percent: Some(30.0),
            procs: vec![
                proc(1, 0, "MSBuild", "", 0.0),
                proc(2, 0, "testhost", "", 0.5),
            ],
        });
        assert_eq!(answer(&broker.request(&ask("eros", 1, "a"), now)), "wait:1");
        assert_eq!(answer(&broker.request(&ask("build", 1, "b"), now)), "local");
        broker.set_load(Load {
            at: now,
            cpu_percent: Some(95.0),
            procs: Vec::new(),
        });
        let blocked = broker.request(&ask("build", 1, "c"), now);
        assert_eq!(answer(&blocked), "wait:1");
        assert!(blocked["reason"]
            .as_str()
            .is_some_and(|r| r.contains("CPU")));
    }

    #[test]
    fn waiting_entries_expire_when_not_asked_again() {
        let mut broker = Broker::new(config());
        let now = Instant::now();
        broker.request(&ask("eros", 1, "a"), now);
        let waiting = broker.request(&ask("eros", 1, "b"), now);
        assert_eq!(answer(&waiting), "wait:1");
        let later = now + Duration::from_secs(130);
        // Die Zusage von `a` und die Wartende `b` sind beide abgelaufen.
        assert_eq!(
            answer(&broker.request(&ask("eros", 1, "c"), later)),
            "local"
        );
        assert_eq!(broker.status(later)["queue"], json!([]));
    }
}
