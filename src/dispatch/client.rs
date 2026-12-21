//! Aufrufer-Seite: `claude-tui dispatch …` und die MCP-Werkzeuge `dispatch_*`. Ist der Dispatcher
//! nicht erreichbar, blockiert nichts: `request` antwortet dann mit dem Rückfall „lokal, niedrige
//! Priorität, höchstens ein Lauf“ und `"fallback": true`.

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    thread,
    time::{Duration, Instant},
};

use serde_json::{json, Value};

use super::{broker::RETRY_SECONDS, config};
use crate::hooks::SESSION_ENV;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Obergrenze für `wait`.
pub const WAIT_MAX: u64 = 3600;

const CLI_HELP: &str = "\
Usage:
  claude-tui dispatch request --kind KIND [--size N] [--session ID] [--pid PID]
                              [--node NAME] [--remote auto|prefer|never] [--ticket T] [--wait SECS]
  claude-tui dispatch heartbeat --ticket T
  claude-tui dispatch release --ticket T
  claude-tui dispatch status

Asks the dispatcher of the running claude-tui whether a run (build, tests, ...) goes local,
to another machine or has to wait. Prints one line of JSON. --session defaults to
CLAUDE_TUI_SESSION. --wait asks again until the answer is not \"wait\" or SECS have passed.
If the dispatcher cannot be reached, request answers local with \"fallback\": true.";

fn port() -> u16 {
    config::load()
        .ok()
        .flatten()
        .map_or(config::DEFAULT_PORT, |(c, _)| c.port)
}

/// Ein Aufruf an den Dispatcher; `Err`, wenn er nicht erreichbar ist oder Unsinn antwortet.
pub fn call(route: &str, body: &Value) -> Result<Value, String> {
    let port = port();
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|e| format!("dispatcher on port {port} not reachable: {e}"))?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let body = body.to_string();
    let request = format!(
        "POST /dispatch/{route} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("dispatcher did not answer: {e}"))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|e| format!("dispatcher did not answer: {e}"))?;
    let text = String::from_utf8_lossy(&response);
    let (_, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| "dispatcher sent an invalid answer".to_string())?;
    serde_json::from_str(body).map_err(|_| "dispatcher sent an invalid answer".to_string())
}

fn fallback(route: &str, error: &str) -> Value {
    if route == "request" {
        json!({
            "answer": "local",
            "decision": "local",
            "fallback": true,
            "priority": "below_normal",
            "max_local_runs": 1,
            "reason": format!("{error}; run locally with below-normal priority, at most one run at a time"),
        })
    } else {
        json!({ "ok": false, "fallback": true, "error": error })
    }
}

/// Ein Aufruf mit Rückfall; bei `request` mit `wait_seconds` wird wiederholt gefragt, solange die
/// Antwort „warten“ lautet. `progress` bekommt jede Zwischenantwort; `false` beendet das Warten.
pub fn run(
    route: &str,
    mut body: Value,
    wait_seconds: u64,
    mut progress: impl FnMut(&Value) -> bool,
) -> Value {
    if body.get("session").is_none() {
        if let Ok(session) = std::env::var(SESSION_ENV) {
            body["session"] = json!(session);
        }
    }
    let started = Instant::now();
    let limit = Duration::from_secs(wait_seconds.min(WAIT_MAX));
    loop {
        let answer = match call(route, &body) {
            Ok(answer) => answer,
            Err(e) => return fallback(route, &e),
        };
        let waiting = route == "request" && answer["decision"] == "wait";
        if !waiting || started.elapsed() >= limit {
            return answer;
        }
        if !progress(&answer) {
            return answer;
        }
        body["ticket"] = answer["ticket"].clone();
        let retry = answer["retry_seconds"]
            .as_u64()
            .unwrap_or(RETRY_SECONDS)
            .max(1);
        let left = limit.saturating_sub(started.elapsed());
        thread::sleep(Duration::from_secs(retry).min(left.max(Duration::from_millis(200))));
    }
}

/// `claude-tui dispatch <route> [--flag value]…`
pub fn run_cli(args: &[String]) -> i32 {
    let Some(route) = args
        .first()
        .filter(|r| super::server::ROUTES.contains(&r.as_str()))
    else {
        println!("{CLI_HELP}");
        return i32::from(!args.iter().any(|a| a == "-h" || a == "--help"));
    };
    let mut body = json!({});
    let mut wait = 0;
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next() {
        let Some(name) = flag.strip_prefix("--") else {
            eprintln!("unexpected argument {flag}\n\n{CLI_HELP}");
            return 2;
        };
        let Some(value) = rest.next() else {
            eprintln!("{flag} needs a value");
            return 2;
        };
        match name {
            "wait" => match value.parse() {
                Ok(secs) => wait = secs,
                Err(_) => {
                    eprintln!("--wait needs seconds");
                    return 2;
                }
            },
            "kind" | "size" | "session" | "pid" | "node" | "remote" | "ticket" => {
                body[name] = json!(value);
            }
            _ => {
                eprintln!("unknown option {flag}\n\n{CLI_HELP}");
                return 2;
            }
        }
    }
    println!("{}", run(route, body, wait, |_| true));
    0
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required },
    })
}

/// Werkzeuge für den MCP-Server; nur, wenn `dispatch.json` existiert.
pub fn tools() -> Vec<Value> {
    if !config::path().is_some_and(|p| p.is_file()) {
        return Vec::new();
    }
    let ticket = json!({ "type": "string", "description": "Ticket from dispatch_request." });
    vec![
        tool(
            "dispatch_request",
            "Ask before starting a build or test run whether it should run on this machine, on \
             another machine (answer remote:<node>; start or reuse a session there) or wait. \
             Answer: JSON with answer (local | remote:<node> | wait:<position>), ticket, reason. \
             Keep the ticket: send dispatch_heartbeat at least every heartbeat_seconds while the \
             run lasts (not needed with pid) and dispatch_release when it ends. While waiting, \
             ask again with the ticket to keep the place in line. If the dispatcher is not \
             reachable the answer is local with fallback true: then run locally with below-normal \
             priority and at most one run at a time.",
            json!({
                "kind": { "type": "string", "description": "Kind of run as configured in dispatch.json, e.g. build or unit." },
                "size": { "type": "integer", "description": "Rough size: number of projects or tests." },
                "pid": { "type": "integer", "description": "Process that lives exactly as long as the run; the grant ends with it." },
                "node": { "type": "string", "description": "Only this machine (also one that is used on request only)." },
                "remote": { "type": "string", "enum": ["auto", "prefer", "never"], "description": "Default auto." },
                "ticket": { "type": "string", "description": "Ticket of an earlier answer wait, to keep the place in line." },
                "wait_seconds": { "type": "integer", "description": "Keep asking while the answer is wait, up to this many seconds (max 3600). Default 0." },
            }),
            &["kind"],
        ),
        tool(
            "dispatch_heartbeat",
            "Keep a grant (or a place in line) of dispatch_request alive.",
            json!({ "ticket": ticket }),
            &["ticket"],
        ),
        tool(
            "dispatch_release",
            "Free the grant of dispatch_request when the run has ended (also when it failed).",
            json!({ "ticket": ticket }),
            &["ticket"],
        ),
        tool(
            "dispatch_status",
            "Show the dispatcher's grants, waiting requests, pool usage, measured load and machines.",
            json!({}),
            &[],
        ),
    ]
}

/// Führt ein MCP-Werkzeug `dispatch_*` aus; `None` für andere Namen.
pub fn mcp_call(name: &str, args: &Value, progress: impl FnMut(&Value) -> bool) -> Option<Value> {
    let route = name.strip_prefix("dispatch_")?;
    if !super::server::ROUTES.contains(&route) {
        return None;
    }
    let mut body = args.clone();
    let wait = body
        .as_object_mut()
        .and_then(|o| o.remove("wait_seconds"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let answer = run(route, body, wait, progress);
    Some(match answer.get("error").and_then(Value::as_str) {
        Some(_) if answer.get("fallback").is_none() => answer,
        _ => json!({ "text": answer.to_string() }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_is_local_and_marked() {
        let answer = fallback("request", "down");
        assert_eq!(answer["answer"], json!("local"));
        assert_eq!(answer["fallback"], json!(true));
        assert_eq!(fallback("release", "down")["ok"], json!(false));
    }
}
