//! Dialog „Remote“ (Ctrl+A l): Rolle (aus, Server, Client), Port bzw. Rechner und Port, darunter
//! die gekoppelten Rechner, die sich hier entfernen lassen. ↑/↓ wechselt die Zeile, ←/→ die Rolle,
//! Tippen ändert das Feld der Zeile, Enter übernimmt alles.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::remote::{config::Peer, Mode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Mode,
    Port,
    Host,
    Peer(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Cancel,
    Save(Choice),
}

/// Übernommene Einstellungen.
#[derive(Debug, PartialEq, Eq)]
pub struct Choice {
    pub mode: Mode,
    pub port: u16,
    pub host: String,
    /// Schlüssel der Rechner, deren Kopplung aufgehoben wird.
    pub forget: Vec<String>,
}

#[derive(Debug)]
pub struct RemotePicker {
    pub mode: Mode,
    pub port: String,
    pub host: String,
    pub row: Row,
    pub peers: Vec<Peer>,
    /// Zum Entfernen vorgemerkte Kopplungen (Schlüssel).
    pub forget: Vec<String>,
    /// Name dieses Rechners, wie die Gegenseite ihn sieht.
    pub own_name: String,
    pub error: Option<&'static str>,
}

impl RemotePicker {
    pub fn new(mode: Mode, port: u16, host: &str, peers: Vec<Peer>, own_name: String) -> Self {
        Self {
            mode,
            port: port.to_string(),
            host: host.to_string(),
            row: Row::Mode,
            peers,
            forget: Vec::new(),
            own_name,
            error: None,
        }
    }

    /// Zeilen in Anzeigereihenfolge; Port und Rechner nur, wo die Rolle sie braucht.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Mode];
        match self.mode {
            Mode::Off => {}
            Mode::Server => rows.push(Row::Port),
            Mode::Client => rows.extend([Row::Host, Row::Port]),
        }
        rows.extend((0..self.peers.len()).map(Row::Peer));
        rows
    }

    pub fn on_key(&mut self, key: &KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        self.error = None;
        match key.code {
            KeyCode::Esc => return Outcome::Cancel,
            KeyCode::Enter => return self.save(),
            KeyCode::Up => self.step(-1),
            KeyCode::Down | KeyCode::Tab => self.step(1),
            KeyCode::BackTab => self.step(-1),
            KeyCode::Left if self.row == Row::Mode => self.cycle(-1),
            KeyCode::Right | KeyCode::Char(' ') if self.row == Row::Mode => self.cycle(1),
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x') if self.is_peer_row() => {
                self.toggle_forget()
            }
            KeyCode::Backspace => {
                if let Some(field) = self.field() {
                    field.pop();
                }
            }
            // Ctrl+Alt ist unter Windows AltGr.
            KeyCode::Char(c) if !ctrl || alt => {
                let port = self.row == Row::Port;
                if let Some(field) = self.field() {
                    if !port || c.is_ascii_digit() {
                        field.push(c);
                    }
                }
            }
            _ => {}
        }
        Outcome::Stay
    }

    pub fn paste(&mut self, text: &str) {
        let line = text.lines().next().unwrap_or_default().trim().to_string();
        let port = self.row == Row::Port;
        if let Some(field) = self.field() {
            field.extend(line.chars().filter(|c| !port || c.is_ascii_digit()));
        }
    }

    fn is_peer_row(&self) -> bool {
        matches!(self.row, Row::Peer(_))
    }

    fn field(&mut self) -> Option<&mut String> {
        match self.row {
            Row::Port => Some(&mut self.port),
            Row::Host => Some(&mut self.host),
            Row::Mode | Row::Peer(_) => None,
        }
    }

    fn step(&mut self, delta: isize) {
        let rows = self.rows();
        let index = rows.iter().position(|r| *r == self.row).unwrap_or(0);
        let next = index.saturating_add_signed(delta).min(rows.len() - 1);
        self.row = rows[next];
    }

    fn cycle(&mut self, delta: isize) {
        const MODES: [Mode; 3] = [Mode::Off, Mode::Server, Mode::Client];
        let index = MODES.iter().position(|m| *m == self.mode).unwrap_or(0);
        self.mode = MODES[(index as isize + delta).rem_euclid(3) as usize];
    }

    fn toggle_forget(&mut self) {
        let Row::Peer(i) = self.row else {
            return;
        };
        let Some(peer) = self.peers.get(i) else {
            return;
        };
        if let Some(at) = self.forget.iter().position(|k| *k == peer.key) {
            self.forget.remove(at);
        } else {
            self.forget.push(peer.key.clone());
        }
    }

    fn save(&mut self) -> Outcome {
        let port = match self.port.trim().parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ if self.mode == Mode::Off => 0,
            _ => {
                self.error = Some("port must be 1–65535");
                return Outcome::Stay;
            }
        };
        if self.mode == Mode::Client && self.host.trim().is_empty() {
            self.error = Some("enter the server's name or address");
            self.row = Row::Host;
            return Outcome::Stay;
        }
        Outcome::Save(Choice {
            mode: self.mode,
            port,
            host: self.host.trim().to_string(),
            forget: self.forget.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn picker() -> RemotePicker {
        let peers = vec![Peer {
            name: "vm".into(),
            key: "aa".into(),
        }];
        RemotePicker::new(Mode::Off, 7420, "", peers, "nb".into())
    }

    #[test]
    fn client_needs_a_host_and_saves_it() {
        let mut p = picker();
        p.on_key(&key(KeyCode::Left));
        assert_eq!(p.mode, Mode::Client);
        assert_eq!(p.on_key(&key(KeyCode::Enter)), Outcome::Stay);
        assert_eq!(p.row, Row::Host);
        for c in "build-server".chars() {
            p.on_key(&key(KeyCode::Char(c)));
        }
        assert_eq!(
            p.on_key(&key(KeyCode::Enter)),
            Outcome::Save(Choice {
                mode: Mode::Client,
                port: 7420,
                host: "build-server".into(),
                forget: Vec::new(),
            })
        );
    }

    #[test]
    fn port_takes_digits_only_and_must_be_valid() {
        let mut p = picker();
        p.on_key(&key(KeyCode::Right));
        assert_eq!(p.mode, Mode::Server);
        p.on_key(&key(KeyCode::Down));
        assert_eq!(p.row, Row::Port);
        for _ in 0..4 {
            p.on_key(&key(KeyCode::Backspace));
        }
        p.on_key(&key(KeyCode::Char('a')));
        assert_eq!(p.port, "");
        assert_eq!(p.on_key(&key(KeyCode::Enter)), Outcome::Stay);
        assert!(p.error.is_some());
        for c in "8080".chars() {
            p.on_key(&key(KeyCode::Char(c)));
        }
        assert!(matches!(
            p.on_key(&key(KeyCode::Enter)),
            Outcome::Save(Choice { port: 8080, .. })
        ));
    }

    #[test]
    fn peer_can_be_marked_for_removal_and_back() {
        let mut p = picker();
        p.on_key(&key(KeyCode::Down));
        assert_eq!(p.row, Row::Peer(0));
        p.on_key(&key(KeyCode::Delete));
        assert_eq!(p.forget, ["aa"]);
        p.on_key(&key(KeyCode::Char('x')));
        assert!(p.forget.is_empty());
        p.on_key(&key(KeyCode::Delete));
        assert!(matches!(
            p.on_key(&key(KeyCode::Enter)),
            Outcome::Save(Choice { forget, .. }) if forget == ["aa"]
        ));
    }
}
