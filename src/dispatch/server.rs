//! Der Dispatcher in der laufenden claude-tui: HTTP auf `127.0.0.1:<port aus dispatch.json>`.
//! Den festen Port kann nur eine claude-tui des Rechners belegen; die anderen versuchen es alle
//! [`BIND_RETRY`] wieder und übernehmen, wenn die erste endet (Zusagen gehen dabei verloren, die
//! Lastmessung zählt laufende Läufe weiter).
//!
//! Wege: `POST /dispatch/request`, `/dispatch/heartbeat`, `/dispatch/release`, `/dispatch/status`,
//! JSON im Body und `Content-Type: application/json` (siehe [`hook_server::Request::json`]).

use std::{
    net::{TcpListener, TcpStream},
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde_json::{json, Value};

use super::{
    broker::{Ask, Broker, NodeView, RemoteWish},
    config, load,
};
use crate::{
    hook_server::{self, Reject, Request},
    trace,
};

const BIND_RETRY: Duration = Duration::from_secs(30);
pub const ROUTES: [&str; 4] = ["request", "heartbeat", "release", "status"];

struct Hosted {
    broker: Broker,
    modified: Option<SystemTime>,
}

static HOSTED: OnceLock<Mutex<Hosted>> = OnceLock::new();

fn hosted() -> Option<MutexGuard<'static, Hosted>> {
    HOSTED
        .get()
        .map(|m| m.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Startet den Dispatcher, wenn `dispatch.json` existiert. `Err` mit Meldung, wenn die Datei
/// fehlerhaft ist.
pub fn start() -> Result<(), String> {
    let (config, modified) = match config::load() {
        Ok(Some(loaded)) => loaded,
        Ok(None) => return Ok(()),
        Err(e) => return Err(format!("dispatcher off: {e:#}")),
    };
    let port = config.port;
    let _ = thread::Builder::new()
        .name("dispatch-bind".into())
        .spawn(move || loop {
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
                let _ = HOSTED.set(Mutex::new(Hosted {
                    broker: Broker::new(config),
                    modified,
                }));
                let routes = ROUTES.iter().map(|r| format!("/dispatch/{r}")).collect();
                if hook_server::serve(listener, "dispatch", routes, handle).is_ok() {
                    trace::mark(format_args!("dispatcher on port {port}"));
                    load::start(|load| {
                        if let Some(mut hosted) = hosted() {
                            hosted.broker.set_load(load);
                        }
                    });
                }
                return;
            }
            thread::sleep(BIND_RETRY);
        });
    Ok(())
}

/// Die App meldet, welche Rechner sie gerade kennt.
pub fn set_nodes(nodes: Vec<NodeView>) {
    if let Some(mut hosted) = hosted() {
        hosted.broker.set_nodes(nodes);
    }
}

pub fn is_hosted() -> bool {
    HOSTED.get().is_some()
}

fn handle(request: Result<Request, Reject>, writer: &mut TcpStream) {
    let (status, answer) = match request {
        Ok(request) if !request.json => (
            "415 Unsupported Media Type",
            json!({ "error": "send Content-Type: application/json" }),
        ),
        Ok(request) => {
            let body = if request.body.is_empty() {
                Ok(json!({}))
            } else {
                serde_json::from_slice::<Value>(&request.body)
            };
            match body {
                Ok(body) => (
                    "200 OK",
                    answer(ROUTES[request.route], &body, request.session),
                ),
                Err(_) => ("400 Bad Request", json!({ "error": "invalid JSON" })),
            }
        }
        Err(Reject::NotFound) => ("404 Not Found", json!({ "error": "unknown path" })),
        Err(Reject::BadRequest) => ("400 Bad Request", json!({ "error": "invalid request" })),
    };
    hook_server::respond_json(writer, status, &answer);
}

fn answer(route: &str, body: &Value, header_session: Option<String>) -> Value {
    let Some(mut hosted) = hosted() else {
        return json!({ "error": "dispatcher is not ready" });
    };
    reload(&mut hosted);
    let now = Instant::now();
    let text = |name: &str| {
        body.get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    match route {
        "request" => match ask_from(body, header_session) {
            Ok(ask) => hosted.broker.request(&ask, now),
            Err(e) => json!({ "error": e }),
        },
        "heartbeat" | "release" => {
            let Some(ticket) = text("ticket") else {
                return json!({ "error": "ticket is missing" });
            };
            if route == "heartbeat" {
                hosted.broker.heartbeat(&ticket, now)
            } else {
                hosted.broker.release(&ticket, now)
            }
        }
        _ => hosted.broker.status(now),
    }
}

/// Liest `dispatch.json` neu, wenn sie sich geändert hat (der Port gilt erst nach einem Neustart).
fn reload(hosted: &mut Hosted) {
    let modified = config::modified();
    if modified == hosted.modified {
        return;
    }
    hosted.modified = modified;
    let config = match config::load() {
        Ok(Some((config, _))) => Ok(config),
        Ok(None) => Err("dispatch.json is gone; keeping the last settings".to_string()),
        Err(e) => Err(format!("{e:#}; keeping the last settings")),
    };
    hosted.broker.set_config(config);
}

pub fn ask_from(body: &Value, header_session: Option<String>) -> Result<Ask, String> {
    let text = |name: &str| {
        body.get(name)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let number = |name: &str| {
        body.get(name).and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
    };
    let kind = text("kind").ok_or("kind is missing")?;
    let remote = text("remote").unwrap_or_default();
    let remote = RemoteWish::parse(&remote).ok_or("remote must be auto, prefer or never")?;
    Ok(Ask {
        ticket: text("ticket"),
        kind,
        size: number("size").unwrap_or(0),
        session: text("session").or(header_session).unwrap_or_default(),
        pid: number("pid").and_then(|p| u32::try_from(p).ok()),
        node: text("node"),
        remote,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_are_read_from_json() {
        let ask = ask_from(
            &json!({"kind": "unit", "size": "5", "pid": 12, "remote": "prefer"}),
            Some("s".to_string()),
        )
        .expect("ask");
        assert_eq!(ask.size, 5);
        assert_eq!(ask.pid, Some(12));
        assert_eq!(ask.session, "s");
        assert_eq!(ask.remote, RemoteWish::Prefer);
        assert!(ask_from(&json!({}), None).is_err());
        assert!(ask_from(&json!({"kind": "x", "remote": "maybe"}), None).is_err());
    }
}

/// Ende-zu-Ende über HTTP mit echter Lastmessung. Setzt `APPDATA`/`XDG_CONFIG_HOME` um, deshalb
/// einzeln: `cargo test dispatcher_end_to_end -- --ignored`.
#[cfg(test)]
mod end_to_end {
    use super::*;
    use crate::dispatch::client;

    #[test]
    #[ignore]
    fn dispatcher_end_to_end() {
        let dir = std::env::temp_dir().join(format!("claude-tui-dispatch-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("claude-tui")).expect("dir");
        std::fs::write(
            dir.join("claude-tui").join(config::FILE),
            r#"{"port": 47699, "pools": {"test": 1}, "kinds": {"unit": {"pool": "test"}}}"#,
        )
        .expect("config");
        std::env::set_var("APPDATA", &dir);
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        start().expect("start");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !is_hosted() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        let first = client::run(
            "request",
            json!({"kind": "unit", "session": "a"}),
            0,
            |_| true,
        );
        assert_eq!(first["answer"], json!("local"), "{first}");
        let second = client::run(
            "request",
            json!({"kind": "unit", "session": "b"}),
            0,
            |_| true,
        );
        assert_eq!(second["answer"], json!("wait:1"), "{second}");
        let ticket = first["ticket"].as_str().expect("ticket");
        let released = client::run("release", json!({ "ticket": ticket }), 0, |_| true);
        assert_eq!(released["released"], json!(true));
        let mut again = json!({"kind": "unit", "session": "b"});
        again["ticket"] = second["ticket"].clone();
        assert_eq!(
            client::run("request", again, 5, |_| true)["answer"],
            json!("local")
        );
        // Lastmessung: zwei Messungen abwarten.
        let deadline = Instant::now() + Duration::from_secs(40);
        let status = loop {
            let status = client::run("status", json!({}), 0, |_| true);
            if !status["load"]["cpu_percent"].is_null() || Instant::now() > deadline {
                break status;
            }
            thread::sleep(Duration::from_secs(1));
        };
        println!("{status:#}");
        assert!(!status["load"]["cpu_percent"].is_null(), "{status}");
        // Ohne Content-Type abgelehnt.
        let mut stream = TcpStream::connect(("127.0.0.1", 47699)).expect("connect");
        use std::io::{Read, Write};
        stream
            .write_all(b"POST /dispatch/status HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}")
            .expect("write");
        let mut text = String::new();
        stream.read_to_string(&mut text).expect("read");
        assert!(text.starts_with("HTTP/1.1 415"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
