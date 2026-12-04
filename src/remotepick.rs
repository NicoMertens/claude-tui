//! Dialog „Remote“ (Ctrl+A l). Ist nichts eingerichtet, fragt er zuerst nach der Rolle (Server
//! oder Client) und dann in einer eigenen Ansicht nach deren Details. Läuft Server oder Client,
//! zeigt er die Einstellungen, den Zustand und die gekoppelten Rechner; von dort lässt sich die
//! Verbindung beenden oder neu einrichten.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::remote::{config::Peer, Mode};

/// Ansicht des Dialogs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Rolle wählen.
    Choose,
    /// Details des Servers (Port).
    Server,
    /// Details des Clients (Server, Port).
    Client,
    /// Server oder Client läuft: Einstellungen, Zustand, Aktionen.
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Rolle in der Auswahl.
    Role(Mode),
    Host,
    Port,
    /// Neu einrichten.
    Setup,
    /// Server bzw. Client beenden.
    Stop,
    Peer(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Cancel,
    /// Server bzw. Client mit diesen Einstellungen starten.
    Save(Choice),
    /// Server bzw. Client beenden.
    Stop,
    /// Kopplung mit diesem Rechner (Schlüssel) aufheben.
    Forget(String),
}

/// Übernommene Einstellungen.
#[derive(Debug, PartialEq, Eq)]
pub struct Choice {
    pub mode: Mode,
    pub port: u16,
    pub host: String,
}

#[derive(Debug)]
pub struct RemotePicker {
    pub screen: Screen,
    /// Rolle, die gerade läuft (`Off`: nichts eingerichtet).
    pub running: Mode,
    pub port: String,
    pub host: String,
    pub row: Row,
    pub peers: Vec<Peer>,
    /// Name dieses Rechners, wie die Gegenseite ihn sieht.
    pub own_name: String,
    pub error: Option<&'static str>,
}

impl RemotePicker {
    pub fn new(running: Mode, port: u16, host: &str, peers: Vec<Peer>, own_name: String) -> Self {
        let mut picker = Self {
            screen: Screen::Status,
            running,
            port: port.to_string(),
            host: host.to_string(),
            row: Row::Setup,
            peers,
            own_name,
            error: None,
        };
        if running == Mode::Off {
            picker.show(Screen::Choose);
        }
        picker
    }

    /// Wählbare Zeilen der aktuellen Ansicht in Anzeigereihenfolge.
    pub fn rows(&self) -> Vec<Row> {
        match self.screen {
            Screen::Choose => vec![Row::Role(Mode::Server), Row::Role(Mode::Client)],
            Screen::Server => vec![Row::Port],
            Screen::Client => vec![Row::Host, Row::Port],
            Screen::Status => {
                let mut rows = vec![Row::Setup, Row::Stop];
                rows.extend((0..self.peers.len()).map(Row::Peer));
                rows
            }
        }
    }

    fn show(&mut self, screen: Screen) {
        self.screen = screen;
        self.row = match screen {
            // Die laufende Rolle (sonst Server) ist vorgewählt.
            Screen::Choose if self.running == Mode::Client => Row::Role(Mode::Client),
            Screen::Choose => Row::Role(Mode::Server),
            Screen::Server => Row::Port,
            Screen::Client => Row::Host,
            Screen::Status => Row::Setup,
        };
    }

    pub fn on_key(&mut self, key: &KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        self.error = None;
        match key.code {
            KeyCode::Esc => return self.back(),
            KeyCode::Enter => return self.confirm(),
            KeyCode::Up | KeyCode::BackTab => self.step(-1),
            KeyCode::Down | KeyCode::Tab => self.step(1),
            _ if self.screen == Screen::Choose => match key.code {
                KeyCode::Char('s') => self.show(Screen::Server),
                KeyCode::Char('c') => self.show(Screen::Client),
                _ => {}
            },
            _ if self.screen == Screen::Status => match key.code {
                KeyCode::Char('r') => self.show(Screen::Choose),
                KeyCode::Char('s') => return Outcome::Stop,
                KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('x') => {
                    return self.forget();
                }
                _ => {}
            },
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

    /// Esc: aus den Details zurück zur Auswahl, aus der Auswahl zurück zum Status (falls etwas
    /// läuft), sonst schließen.
    fn back(&mut self) -> Outcome {
        match self.screen {
            Screen::Server | Screen::Client => self.show(Screen::Choose),
            Screen::Choose if self.running != Mode::Off => self.show(Screen::Status),
            Screen::Choose | Screen::Status => return Outcome::Cancel,
        }
        Outcome::Stay
    }

    fn confirm(&mut self) -> Outcome {
        match (self.screen, self.row) {
            (Screen::Choose, Row::Role(Mode::Client)) => self.show(Screen::Client),
            (Screen::Choose, _) => self.show(Screen::Server),
            (Screen::Server, _) => return self.save(Mode::Server),
            (Screen::Client, _) => return self.save(Mode::Client),
            (Screen::Status, Row::Setup) => self.show(Screen::Choose),
            (Screen::Status, Row::Stop) => return Outcome::Stop,
            (Screen::Status, _) => return self.forget(),
        }
        Outcome::Stay
    }

    fn field(&mut self) -> Option<&mut String> {
        match self.row {
            Row::Port => Some(&mut self.port),
            Row::Host => Some(&mut self.host),
            _ => None,
        }
    }

    fn step(&mut self, delta: isize) {
        let rows = self.rows();
        let index = rows.iter().position(|r| *r == self.row).unwrap_or(0);
        let next = index.saturating_add_signed(delta).min(rows.len() - 1);
        self.row = rows[next];
    }

    /// Hebt die Kopplung des gewählten Rechners auf (sofort; er kann sich neu koppeln).
    fn forget(&mut self) -> Outcome {
        let Row::Peer(i) = self.row else {
            return Outcome::Stay;
        };
        if i >= self.peers.len() {
            return Outcome::Stay;
        }
        let peer = self.peers.remove(i);
        let rows = self.rows();
        if !rows.contains(&self.row) {
            self.row = rows[rows.len() - 1];
        }
        Outcome::Forget(peer.key)
    }

    fn save(&mut self, mode: Mode) -> Outcome {
        if mode == Mode::Client && self.host.trim().is_empty() {
            self.error = Some("enter the server's name or address");
            self.row = Row::Host;
            return Outcome::Stay;
        }
        let Some(port) = self.port.trim().parse::<u16>().ok().filter(|&p| p > 0) else {
            self.error = Some("port must be 1–65535");
            self.row = Row::Port;
            return Outcome::Stay;
        };
        Outcome::Save(Choice {
            mode,
            port,
            host: self.host.trim().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn peers() -> Vec<Peer> {
        vec![Peer {
            name: "vm".into(),
            key: "aa".into(),
        }]
    }

    #[test]
    fn nothing_running_asks_for_the_role_then_the_details() {
        let mut p = RemotePicker::new(Mode::Off, 7420, "", peers(), "nb".into());
        assert_eq!(p.screen, Screen::Choose);
        p.on_key(&key(KeyCode::Down));
        p.on_key(&key(KeyCode::Enter));
        assert_eq!(p.screen, Screen::Client);
        assert_eq!(p.on_key(&key(KeyCode::Enter)), Outcome::Stay);
        assert!(p.error.is_some());
        for c in "build-server".chars() {
            p.on_key(&key(KeyCode::Char(c)));
        }
        assert_eq!(
            p.on_key(&key(KeyCode::Enter)),
            Outcome::Save(Choice {
                mode: Mode::Client,
                port: 7420,
                host: "build-server".into(),
            })
        );
        // Esc führt aus den Details zurück zur Auswahl, von dort schließt es.
        p.on_key(&key(KeyCode::Esc));
        assert_eq!(p.screen, Screen::Choose);
        assert_eq!(p.on_key(&key(KeyCode::Esc)), Outcome::Cancel);
    }

    #[test]
    fn server_port_takes_digits_only_and_must_be_valid() {
        let mut p = RemotePicker::new(Mode::Off, 7420, "", Vec::new(), "nb".into());
        p.on_key(&key(KeyCode::Char('s')));
        assert_eq!((p.screen, p.row), (Screen::Server, Row::Port));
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
            Outcome::Save(Choice {
                mode: Mode::Server,
                port: 8080,
                ..
            })
        ));
    }

    #[test]
    fn running_shows_status_with_stop_setup_and_peers() {
        let mut p = RemotePicker::new(Mode::Server, 7420, "", peers(), "nb".into());
        assert_eq!((p.screen, p.row), (Screen::Status, Row::Setup));
        assert_eq!(p.on_key(&key(KeyCode::Char('s'))), Outcome::Stop);
        p.on_key(&key(KeyCode::Down));
        p.on_key(&key(KeyCode::Down));
        assert_eq!(p.row, Row::Peer(0));
        assert_eq!(
            p.on_key(&key(KeyCode::Delete)),
            Outcome::Forget("aa".into())
        );
        assert!(p.peers.is_empty());
        assert_eq!(p.row, Row::Stop);
        // Neu einrichten: Auswahl mit der laufenden Rolle, Esc kehrt zum Status zurück.
        p.on_key(&key(KeyCode::Char('r')));
        assert_eq!((p.screen, p.row), (Screen::Choose, Row::Role(Mode::Server)));
        p.on_key(&key(KeyCode::Esc));
        assert_eq!(p.screen, Screen::Status);
    }
}
