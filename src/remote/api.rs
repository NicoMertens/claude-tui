//! Lokale Schnittstelle für den MCP-Server: `claude-tui mcp` (von Claude Code je Session gestartet)
//! schickt jeden Werkzeugaufruf per `POST` an `/api/<Token>` des Hook-Servers. Der Hook-Server-Thread
//! reicht ihn hier an die App weiter und wartet auf ihre Antwort; die App beantwortet die Aufrufe in
//! ihrer Hauptschleife.

use std::{
    sync::{
        mpsc::{self, Receiver, Sender},
        Mutex, PoisonError,
    },
    time::Duration,
};

use serde_json::{json, Value};

/// Längste Antwortzeit der App; Werkzeuge, die länger brauchen, antworten mit `pending` und werden
/// vom MCP-Server weiter abgefragt.
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// Ein Werkzeugaufruf einer Session.
#[derive(Debug)]
pub struct Call {
    /// `CLAUDE_TUI_SESSION` der aufrufenden Session.
    pub session: String,
    pub tool: String,
    pub args: Value,
    pub reply: Sender<Value>,
}

static CALLS: Mutex<Option<Sender<Call>>> = Mutex::new(None);

/// Die App nimmt ab jetzt die Aufrufe an.
pub fn register() -> Receiver<Call> {
    let (tx, rx) = mpsc::channel();
    *CALLS.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
    rx
}

/// Reicht einen Aufruf an die App und wartet auf ihre Antwort (im Thread des Hook-Servers).
pub fn dispatch(session: Option<String>, body: &[u8]) -> Value {
    let Some(session) = session else {
        return error("no session (CLAUDE_TUI_SESSION missing)");
    };
    let Ok(request) = serde_json::from_slice::<Value>(body) else {
        return error("invalid request");
    };
    let tool = request
        .get("tool")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let args = request.get("args").cloned().unwrap_or(Value::Null);
    let (tx, rx) = mpsc::channel();
    let sent = CALLS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|calls| {
            calls
                .send(Call {
                    session,
                    tool,
                    args,
                    reply: tx,
                })
                .is_ok()
        });
    if !sent {
        return error("claude-tui is not ready");
    }
    rx.recv_timeout(REPLY_TIMEOUT)
        .unwrap_or_else(|_| error("claude-tui did not answer"))
}

pub fn error(message: &str) -> Value {
    json!({ "error": message })
}

pub fn ok(text: impl Into<String>) -> Value {
    json!({ "text": text.into() })
}

pub fn pending(id: u64) -> Value {
    json!({ "pending": id })
}
