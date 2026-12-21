//! `claude-tui mcp`: MCP-Server über stdin/stdout (JSON-RPC, eine Nachricht je Zeile), den Claude
//! Code für jede von claude-tui gestartete Session startet (`--mcp-config`). Er kennt selbst keine
//! Werkzeuge: Liste und Aufrufe gehen per HTTP an die laufende claude-tui (`remote::api`), deren
//! Adresse in `CLAUDE_TUI_API` steht; die Session weist sich mit `CLAUDE_TUI_SESSION` aus.
//!
//! Lange Aufrufe zerlegt er: `wait_message` fragt in Abschnitten von [`WAIT_SLICE`] nach, Aufrufe,
//! die mit `pending` antworten, fragt er über `poll` nach. Dazwischen meldet er Fortschritt, falls
//! Claude Code ein `progressToken` mitgibt — sonst bräche Claude Code einen stillen Aufruf ab.

use std::{
    collections::HashMap,
    io::{BufRead, Read, Write},
    net::TcpStream,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{json, Value};

use crate::{dispatch, hook_server::SESSION_HEADER, hooks::SESSION_ENV};

pub const API_ENV: &str = "CLAUDE_TUI_API";
/// So lange wartet eine Anfrage `wait_message` bei claude-tui höchstens.
const WAIT_SLICE: u64 = 20;
/// Vorgabe und Obergrenze für `wait_message` in Sekunden.
const WAIT_DEFAULT: u64 = 600;
const WAIT_MAX: u64 = 3600;
/// Obergrenze für Aufrufe, die `pending` melden (Session-Start, Dateien).
const PENDING_MAX: Duration = Duration::from_secs(3600);
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const HTTP_TIMEOUT: Duration = Duration::from_secs(90);
/// So oft wiederholt [`call_retrying`] einen Aufruf, dessen lokale Verbindung abbrach.
const TRANSPORT_RETRIES: u32 = 5;

const INSTRUCTIONS: &str = "Tools to work with Claude Code sessions on other machines through \
claude-tui. On the server machine: list client machines (nodes), start a session there with \
everything it needs in the prompt (session_start), message it (send), copy files (file_put, \
file_get), look into directories there (dir_list) or bring whole directories up to date, \
sending only what changed (dir_put, dir_get). \
Replies arrive on their own: when this session is idle, claude-tui types them in as a \
prompt starting with [claude-tui message …], so you can end your turn instead of waiting; \
wait_message blocks for a reply instead. In a session started by the server: report progress and \
results with send (target \"origin\") and exchange files with the origin session.";

type Out = Arc<Mutex<std::io::Stdout>>;

pub fn run() {
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    let cancelled: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>> = Arc::default();
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = message.get("id").cloned();
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (method, id) {
            ("initialize", Some(id)) => {
                let version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2025-06-18");
                respond(
                    &out,
                    &id,
                    json!({
                        "protocolVersion": version,
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": { "name": "claude-tui", "version": env!("CARGO_PKG_VERSION") },
                        "instructions": INSTRUCTIONS,
                    }),
                );
            }
            ("ping", Some(id)) => {
                respond(&out, &id, json!({}));
            }
            ("tools/list", Some(id)) => {
                let mut tools: Vec<Value> = call("tools", &json!({}))
                    .get("tools")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                tools.extend(dispatch::client::tools());
                respond(&out, &id, json!({ "tools": tools }));
            }
            ("tools/call", Some(id)) => {
                let flag = Arc::new(AtomicBool::new(false));
                lock(&cancelled).insert(id.to_string(), Arc::clone(&flag));
                let out = Arc::clone(&out);
                let cancelled = Arc::clone(&cancelled);
                thread::spawn(move || {
                    let (result, delivery) = call_tool(&params, &out, &flag);
                    lock(&cancelled).remove(&id.to_string());
                    // Nachrichten erst bestätigen, wenn die Antwort bei Claude Code ist; ein
                    // abgebrochener Aufruf liest sie nicht mehr — dann kommen sie wieder.
                    let answered = respond(&out, &id, result);
                    if let Some(delivery) =
                        delivery.filter(|_| answered && !flag.load(Ordering::SeqCst))
                    {
                        call("ack", &json!({ "delivery": delivery }));
                    }
                });
            }
            ("notifications/cancelled", None) => {
                if let Some(request) = params.get("requestId") {
                    if let Some(flag) = lock(&cancelled).get(&request.to_string()) {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
            }
            (_, Some(id)) => {
                send(
                    &out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": "method not found" },
                    }),
                );
            }
            (_, None) => {}
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Schreibt eine Nachricht an Claude Code; `false`, wenn das nicht ging.
fn send(out: &Out, message: &Value) -> bool {
    let mut out = lock(out);
    writeln!(out, "{message}").is_ok() && out.flush().is_ok()
}

fn respond(out: &Out, id: &Value, result: Value) -> bool {
    send(
        out,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

/// Ein Aufruf an claude-tui, bei gestörter lokaler Verbindung einige Male wiederholt. Nur für
/// Aufrufe, die eine Wiederholung verträgt (Warten, Nachfragen).
fn call_retrying(tool: &str, args: &Value) -> Value {
    let mut tries = 0;
    loop {
        let answer = call(tool, args);
        if answer.get("transport").is_none() || tries >= TRANSPORT_RETRIES {
            return answer;
        }
        tries += 1;
        thread::sleep(POLL_INTERVAL);
    }
}

/// Führt ein Werkzeug aus und baut das MCP-Ergebnis; dazu die Nummer herausgegebener Nachrichten,
/// deren Empfang zu bestätigen ist.
fn call_tool(params: &Value, out: &Out, cancelled: &AtomicBool) -> (Value, Option<u64>) {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let token = params
        .get("_meta")
        .and_then(|m| m.get("progressToken"))
        .cloned();
    // `message`: Stand einer Übertragung, wie claude-tui ihn bei `poll` mitliefert.
    let progress = |done: u64, message: Option<&str>| {
        if let Some(token) = &token {
            let mut params = json!({ "progressToken": token, "progress": done });
            if let Some(message) = message {
                params["message"] = json!(message);
            }
            let _ = send(
                out,
                &json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/progress",
                    "params": params,
                }),
            );
        }
    };
    let started = Instant::now();
    let dispatched = dispatch::client::mcp_call(&name, &args, |_| {
        progress(started.elapsed().as_secs(), Some("waiting for a free slot"));
        !cancelled.load(Ordering::SeqCst)
    });
    let answer = if let Some(answer) = dispatched {
        answer
    } else if name == "wait_message" {
        wait_message(&args, cancelled, progress)
    } else {
        let started = Instant::now();
        let mut answer = call(&name, &args);
        while let Some(id) = answer.get("pending").and_then(Value::as_u64) {
            if cancelled.load(Ordering::SeqCst) || started.elapsed() > PENDING_MAX {
                answer = json!({ "error": "no result yet; the operation goes on in claude-tui" });
                break;
            }
            thread::sleep(POLL_INTERVAL);
            let message = answer.get("progress").and_then(Value::as_str);
            progress(started.elapsed().as_secs(), message);
            answer = call_retrying("poll", &json!({ "id": id }));
        }
        answer
    };
    let delivery = answer.get("delivery").and_then(Value::as_u64);
    (result_of(&answer), delivery)
}

fn wait_message(
    args: &Value,
    cancelled: &AtomicBool,
    progress: impl Fn(u64, Option<&str>),
) -> Value {
    let total = args
        .get("timeout_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(WAIT_DEFAULT)
        .clamp(1, WAIT_MAX);
    let started = Instant::now();
    loop {
        let left = total.saturating_sub(started.elapsed().as_secs());
        if left == 0 || cancelled.load(Ordering::SeqCst) {
            return json!({ "text": "No message arrived." });
        }
        let mut slice = json!({ "timeout_seconds": left.min(WAIT_SLICE) });
        if let Some(from) = args.get("from") {
            slice["from"] = from.clone();
        }
        let answer = call_retrying("wait_message", &slice);
        if answer.get("empty").is_none() {
            return answer;
        }
        progress(started.elapsed().as_secs(), None);
    }
}

fn result_of(answer: &Value) -> Value {
    match answer.get("error").and_then(Value::as_str) {
        Some(error) => json!({
            "content": [{ "type": "text", "text": error }],
            "isError": true,
        }),
        None => {
            let text = answer
                .get("text")
                .and_then(Value::as_str)
                .map_or_else(|| answer.to_string(), str::to_string);
            json!({ "content": [{ "type": "text", "text": text }] })
        }
    }
}

/// Ein Aufruf an die laufende claude-tui.
fn call(tool: &str, args: &Value) -> Value {
    match post(tool, args) {
        Ok(answer) => answer,
        // Kennzeichen für `call_retrying`: die lokale Verbindung, nicht claude-tui, schlug fehl.
        Err(error) => json!({ "error": error, "transport": true }),
    }
}

fn post(tool: &str, args: &Value) -> Result<Value, String> {
    let url = std::env::var(API_ENV).map_err(|_| "claude-tui is not running".to_string())?;
    let session = std::env::var(SESSION_ENV)
        .map_err(|_| "this session was not started by claude-tui".to_string())?;
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "invalid claude-tui address".to_string())?;
    let (addr, path) = rest
        .split_once('/')
        .ok_or_else(|| "invalid claude-tui address".to_string())?;
    let body = json!({ "tool": tool, "args": args }).to_string();
    let mut stream =
        TcpStream::connect(addr).map_err(|_| "claude-tui is not running".to_string())?;
    let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         {SESSION_HEADER}: {session}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("claude-tui did not answer: {e}"))?;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .map_err(|e| format!("claude-tui did not answer: {e}"))?;
    let text = String::from_utf8_lossy(&response);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| "claude-tui sent an invalid answer".to_string())?;
    if !head.starts_with("HTTP/1.1 200") {
        return Err("claude-tui refused the request".to_string());
    }
    serde_json::from_str(body).map_err(|_| "claude-tui sent an invalid answer".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_become_error_results() {
        let result = result_of(&json!({ "error": "nope" }));
        assert_eq!(result["isError"], json!(true));
        assert_eq!(result["content"][0]["text"], json!("nope"));
        let result = result_of(&json!({ "text": "fine" }));
        assert!(result.get("isError").is_none());
        assert_eq!(result["content"][0]["text"], json!("fine"));
    }
}
