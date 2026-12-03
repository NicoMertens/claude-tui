use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::{layout::Direction, windows::Spot};

pub const PREFIX_HINT: &str = "Ctrl+A";

pub fn is_prefix(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('a') && key.modifiers == KeyModifiers::CONTROL
}

/// Ctrl+F startet die Suche in der Sessionliste; erreicht Claude daher nie.
pub fn is_search(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('f') && key.modifiers == KeyModifiers::CONTROL
}

/// Ctrl+Space setzt die Session mit Fokus auf gelesen bzw. ungelesen; erreicht Claude daher nie.
pub fn is_toggle_unread(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char(' ') && key.modifiers == KeyModifiers::CONTROL
}

/// Ctrl+Enter öffnet in der Sessionliste das temporäre Fenster und schließt es wieder. Nur
/// Windows meldet die Taste unterscheidbar; andere Terminals schicken ohne erweitertes
/// Tastaturprotokoll ein einfaches Enter.
pub fn is_temporary_toggle(key: &KeyEvent) -> bool {
    key.code == KeyCode::Enter && key.modifiers == KeyModifiers::CONTROL
}

/// Ziel einer Zeile der Sessionliste (Session, Notizblock, Todo-Liste …) je Taste: `Enter` wie
/// gewohnt (`None`: vorhandenes Fenster bzw. Fensterauswahl), `1`–`4` dieses Fenster, `0` und
/// `Ctrl+Enter` das temporäre Fenster. Keine Öffnen-Taste: `None`.
pub fn destination(key: &KeyEvent) -> Option<Option<Spot>> {
    if is_temporary_toggle(key) {
        return Some(Some(Spot::Temporary));
    }
    match key.code {
        KeyCode::Enter => Some(None),
        KeyCode::Char('0') => Some(Some(Spot::Temporary)),
        KeyCode::Char(d @ '1'..='4') => Some(Some(Spot::Window(d as usize - '1' as usize))),
        _ => None,
    }
}

/// Übersetzt einen Tastendruck in die Bytefolge, die ein xterm-kompatibles Terminal senden würde.
pub fn to_bytes(key: &KeyEvent, application_cursor: bool) -> Option<Vec<u8>> {
    let mods = key.modifiers;
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    let shift = mods.contains(KeyModifiers::SHIFT);

    let mut bytes = match key.code {
        // AltGr meldet Windows als Ctrl+Alt — auf deutscher Tastatur kommen so @, €, {, [ usw.
        KeyCode::Char(c) if ctrl && alt && !c.is_ascii_alphabetic() => {
            return Some(c.to_string().into_bytes())
        }
        KeyCode::Char(c) if ctrl => vec![control_byte(c)?],
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter if shift => b"\x1b\r".to_vec(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => return Some(cursor(b'A', mods, application_cursor)),
        KeyCode::Down => return Some(cursor(b'B', mods, application_cursor)),
        KeyCode::Right => return Some(cursor(b'C', mods, application_cursor)),
        KeyCode::Left => return Some(cursor(b'D', mods, application_cursor)),
        KeyCode::Home => return Some(cursor(b'H', mods, application_cursor)),
        KeyCode::End => return Some(cursor(b'F', mods, application_cursor)),
        KeyCode::Insert => b"\x1b[2~".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::F(n) => function_key(n)?,
        _ => return None,
    };
    if alt {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

fn control_byte(c: char) -> Option<u8> {
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        ' ' | '@' | '2' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        _ => None,
    }
}

fn cursor(code: u8, mods: KeyModifiers, application_cursor: bool) -> Vec<u8> {
    let modifier = 1
        + u8::from(mods.contains(KeyModifiers::SHIFT))
        + 2 * u8::from(mods.contains(KeyModifiers::ALT))
        + 4 * u8::from(mods.contains(KeyModifiers::CONTROL));
    if modifier > 1 {
        format!("\x1b[1;{modifier}{}", code as char).into_bytes()
    } else if application_cursor {
        vec![0x1b, b'O', code]
    } else {
        vec![0x1b, b'[', code]
    }
}

fn function_key(n: u8) -> Option<Vec<u8>> {
    let seq: &[u8] = match n {
        1 => b"\x1bOP",
        2 => b"\x1bOQ",
        3 => b"\x1bOR",
        4 => b"\x1bOS",
        5 => b"\x1b[15~",
        6 => b"\x1b[17~",
        7 => b"\x1b[18~",
        8 => b"\x1b[19~",
        9 => b"\x1b[20~",
        10 => b"\x1b[21~",
        11 => b"\x1b[23~",
        12 => b"\x1b[24~",
        _ => return None,
    };
    Some(seq.to_vec())
}

/// Ctrl+Pfeil wechselt den Fokus und erreicht die Session nie; Claudes Wortsprung geht dafür über
/// Alt+←/→. Nur reines Ctrl — Ctrl+Alt ist unter Windows AltGr.
pub fn focus_direction(key: &KeyEvent) -> Option<Direction> {
    if key.modifiers != KeyModifiers::CONTROL {
        return None;
    }
    match key.code {
        KeyCode::Left => Some(Direction::Left),
        KeyCode::Right => Some(Direction::Right),
        KeyCode::Up => Some(Direction::Up),
        KeyCode::Down => Some(Direction::Down),
        _ => None,
    }
}

/// Schnellwahl über die Zifferntasten 1–9.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagKey {
    /// `Alt+Zahl`: Nummer vergeben bzw. wieder entfernen.
    Toggle(u8),
    /// `Ctrl+Zahl`: Session mit dieser Nummer zeigen.
    Show(u8),
}

/// Nur reines Alt bzw. reines Ctrl — Ctrl+Alt ist unter Windows AltGr, auf deutscher Tastatur
/// liegen darauf ², ³, {, [, ], }.
pub fn tag_key(key: &KeyEvent) -> Option<TagKey> {
    let KeyCode::Char(c @ '1'..='9') = key.code else {
        return None;
    };
    let number = c as u8 - b'0';
    if key.modifiers == KeyModifiers::ALT {
        Some(TagKey::Toggle(number))
    } else if key.modifiers == KeyModifiers::CONTROL {
        Some(TagKey::Show(number))
    } else {
        None
    }
}

/// Das Zeichen, das ein Tastendruck als Teil eingefügten Textes bedeutet: Zeichen ohne Ctrl/Alt
/// (AltGr = Ctrl+Alt mit Nicht-Buchstabe zählt mit), Enter als Zeilenumbruch, Tab.
pub fn pasted_char(key: &KeyEvent) -> Option<char> {
    let mods = key.modifiers;
    let ctrl = mods.contains(KeyModifiers::CONTROL);
    let alt = mods.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Char(c) if ctrl && alt && !c.is_ascii_alphabetic() => Some(c),
        KeyCode::Char(c) if !ctrl && !alt => Some(c),
        KeyCode::Enter if mods.is_empty() => Some('\n'),
        KeyCode::Tab if mods.is_empty() => Some('\t'),
        _ => None,
    }
}

/// Ohne Pause angekommene Zeichen sind eingefügt, sobald auf einen Zeilenumbruch noch etwas folgt —
/// so schnell tippt niemand nach Enter weiter. Ein Enter am Ende bleibt ein Absenden.
pub fn is_paste_burst(chars: &[char]) -> bool {
    chars
        .iter()
        .position(|&c| c == '\n')
        .is_some_and(|i| i + 1 < chars.len())
}

/// Kommen Zeichen so kurz nach eingefügtem Text, gehören sie noch dazu (die Konsole liefert lange
/// Texte stückweise) — auch ein einzelnes abschließendes Enter, das sonst abschicken würde.
pub const PASTE_CONTINUE: Duration = Duration::from_millis(150);

/// Eingefügt oder getippt: ein Stoß nach [`is_paste_burst`] oder die Fortsetzung eines gerade
/// eingefügten Textes (`since_paste` = Zeit seit dessen Ende).
pub fn is_paste(chars: &[char], since_paste: Option<Duration>) -> bool {
    is_paste_burst(chars) || (!chars.is_empty() && since_paste.is_some_and(|d| d < PASTE_CONTINUE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_keys_name_window_or_temporary_window() {
        let dest = |code, mods| destination(&KeyEvent::new(code, mods));
        assert_eq!(dest(KeyCode::Enter, KeyModifiers::NONE), Some(None));
        let temporary = Some(Some(Spot::Temporary));
        assert_eq!(dest(KeyCode::Enter, KeyModifiers::CONTROL), temporary);
        assert_eq!(dest(KeyCode::Char('0'), KeyModifiers::NONE), temporary);
        let window_3 = Some(Some(Spot::Window(2)));
        assert_eq!(dest(KeyCode::Char('3'), KeyModifiers::NONE), window_3);
        assert_eq!(dest(KeyCode::Char('5'), KeyModifiers::NONE), None);
    }

    #[test]
    fn only_ctrl_enter_toggles_the_temporary_window() {
        let toggles = |mods| is_temporary_toggle(&KeyEvent::new(KeyCode::Enter, mods));
        assert!(toggles(KeyModifiers::CONTROL));
        assert!(!toggles(KeyModifiers::NONE));
        assert!(!toggles(KeyModifiers::SHIFT));
        assert!(!is_temporary_toggle(&KeyEvent::new(
            KeyCode::Char('j'),
            KeyModifiers::CONTROL
        )));
    }

    #[test]
    fn pasted_chars_include_enter_tab_and_altgr_but_not_shortcuts() {
        let ch = |code, mods| pasted_char(&KeyEvent::new(code, mods));
        assert_eq!(ch(KeyCode::Char('A'), KeyModifiers::SHIFT), Some('A'));
        assert_eq!(ch(KeyCode::Enter, KeyModifiers::NONE), Some('\n'));
        assert_eq!(ch(KeyCode::Tab, KeyModifiers::NONE), Some('\t'));
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        assert_eq!(ch(KeyCode::Char('{'), altgr), Some('{'));
        assert_eq!(ch(KeyCode::Char('a'), KeyModifiers::CONTROL), None);
        assert_eq!(ch(KeyCode::Char('1'), KeyModifiers::ALT), None);
        assert_eq!(ch(KeyCode::Enter, KeyModifiers::SHIFT), None);
        assert_eq!(ch(KeyCode::Up, KeyModifiers::NONE), None);
    }

    #[test]
    fn tail_right_after_a_paste_belongs_to_it() {
        let soon = Some(Duration::from_millis(20));
        let later = Some(PASTE_CONTINUE);
        // Rest der letzten Zeile samt Enter, kurz nach dem ersten Teil.
        assert!(is_paste(&['e', 'n', 'd', '\n'], soon));
        assert!(is_paste(&['\n'], soon));
        assert!(!is_paste(&['\n'], later));
        assert!(!is_paste(&['\n'], None));
        assert!(!is_paste(&[], soon));
    }

    #[test]
    fn burst_is_paste_only_if_text_follows_a_newline() {
        assert!(is_paste_burst(&['a', '\n', 'b']));
        assert!(is_paste_burst(&['\n', '\n']));
        assert!(!is_paste_burst(&['a', 'b', '\n']));
        assert!(!is_paste_burst(&['a', 'b']));
        assert!(!is_paste_burst(&[]));
    }

    #[test]
    fn tag_keys_need_pure_alt_or_ctrl() {
        let digit = |mods| tag_key(&KeyEvent::new(KeyCode::Char('3'), mods));
        assert_eq!(digit(KeyModifiers::ALT), Some(TagKey::Toggle(3)));
        assert_eq!(digit(KeyModifiers::CONTROL), Some(TagKey::Show(3)));
        assert_eq!(digit(KeyModifiers::CONTROL | KeyModifiers::ALT), None);
        assert_eq!(digit(KeyModifiers::NONE), None);
        let zero = KeyEvent::new(KeyCode::Char('0'), KeyModifiers::ALT);
        assert_eq!(tag_key(&zero), None);
    }

    #[test]
    fn ctrl_arrow_is_focus_change_but_alt_arrow_is_not() {
        let alt_left = KeyEvent::new(KeyCode::Left, KeyModifiers::ALT);
        let ctrl_left = KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL);
        let altgr_left = KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL | KeyModifiers::ALT);
        assert_eq!(focus_direction(&ctrl_left), Some(Direction::Left));
        assert_eq!(focus_direction(&alt_left), None);
        assert_eq!(focus_direction(&altgr_left), None);
    }

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    #[test]
    fn ctrl_c_sends_etx() {
        assert_eq!(
            to_bytes(&key(KeyCode::Char('c'), KeyModifiers::CONTROL), false),
            Some(vec![3])
        );
    }

    #[test]
    fn altgr_char_is_sent_verbatim() {
        let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        assert_eq!(
            to_bytes(&key(KeyCode::Char('@'), altgr), false),
            Some(b"@".to_vec())
        );
    }

    #[test]
    fn arrows_respect_application_cursor_mode() {
        assert_eq!(
            to_bytes(&key(KeyCode::Up, KeyModifiers::NONE), true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            to_bytes(&key(KeyCode::Up, KeyModifiers::NONE), false),
            Some(b"\x1b[A".to_vec())
        );
    }

    #[test]
    fn ctrl_arrow_uses_modifier_parameter() {
        assert_eq!(
            to_bytes(&key(KeyCode::Right, KeyModifiers::CONTROL), false),
            Some(b"\x1b[1;5C".to_vec())
        );
    }
}
