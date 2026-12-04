use std::time::Duration;

use ratatui::style::Color;

use crate::session::Status;

/// Claude-Orange, die Akzentfarbe des Themes.
pub const ACCENT: Color = Color::Rgb(0xD9, 0x77, 0x57);
/// Kennzeichnet den Bereich mit Fokus: seine ganze Kopfzeile (bzw. Rahmen des temporären
/// Fensters) — dasselbe Blau wie die Menübox.
pub const FOCUS: Color = Color::Rgb(0x00, 0x9F, 0xDA);
/// Rahmen des temporären Fensters ohne Fokus (grau).
pub const UNFOCUS: Color = Color::Rgb(0x6B, 0x68, 0x64);
/// Hintergrund der Sessionliste: etwas heller als das Terminal, so hebt sie sich ohne Trennlinie
/// von den Fenstern ab.
pub const SIDEBAR_BG: Color = Color::Rgb(0x18, 0x17, 0x16);
/// Statusleiste unten in der Sessionliste (Filter, Suche, Markierte, Update, Remote, Hinweise):
/// heller als die Liste, damit sie sich von den Sessions abhebt.
pub const STATUS_BG: Color = Color::Rgb(0x2A, 0x28, 0x25);
/// Kopfzeile der Bereiche ohne Fokus (die mit Fokus ist hinterlegt wie eine Auswahl): dunkles,
/// entsättigtes Blau statt Grau, damit sie sich von Claudes grau hinterlegter Prompt-Zeile abhebt.
pub const HEADER_BG: Color = Color::Rgb(0x1C, 0x28, 0x30);
/// Feld der Kennung `[n]` in Kopfzeilen ohne Fokus: gedämpftes Fokus-Blau.
pub const HEADER_LABEL_BG: Color = Color::Rgb(0x24, 0x4E, 0x66);
/// Trennlinie zwischen nebeneinanderliegenden Fenstern (ohne Farben auch neben der Sessionliste).
pub const SEPARATOR: Color = Color::Rgb(0x3D, 0x3A, 0x37);
/// Hintergrund der TUI: der Standardhintergrund des Terminals, denselben nutzt Claude Code. So
/// gehen Rand und Sessionfenster ohne Farbsprung ineinander über.
pub const BG: Color = Color::Reset;
/// Schrift auf farbig hinterlegter Auswahl (Menü).
pub const ON_ACCENT: Color = Color::Rgb(0x1A, 0x19, 0x18);
/// Rand, Titel und Auswahl des Menüs (eigene Box unter der Sessionliste).
pub const MENU: Color = Color::Rgb(0x00, 0x9F, 0xDA);
/// Hintergrund der ausgewählten Zeile überall (Sessionliste, Todo, Notizen, Menüs), solange ihr
/// Bereich den Fokus hat: das Blau der Kopfzeile mit Fokus, halb so hell. So hebt sich die Kopfzeile
/// von der Auswahl ab, und die Zeile behält ihre Textfarben.
pub const SELECTED_BG: Color = Color::Rgb(0x00, 0x50, 0x6D);
/// Hintergrund der ausgewählten Zeile, wenn ein Fenster den Fokus hat.
pub const SELECTED_DIM_BG: Color = Color::Rgb(0x33, 0x2D, 0x29);
pub const TEXT: Color = Color::Rgb(0xEC, 0xE9, 0xE4);
pub const MUTED: Color = Color::Rgb(0x8C, 0x88, 0x82);

/// Notizen: Zeile unten im Fenster und ✎ in der Sessionliste.
pub const NOTE: Color = Color::Rgb(0xFF, 0x8C, 0x00);
/// Kennzeichnet Sessions mit Notiz. Einfach breit und unter Windows kein Emoji (anders als ✏).
pub const NOTE_ICON: &str = "✎";

/// Todo-Liste: Symbol in Sessionliste und Fensterleiste, Kästchen offener und Häkchen erledigter
/// Einträge.
pub const TODO: Color = Color::Rgb(0x8F, 0xBF, 0x7F);
/// Wie alle Symbole einfach breit und unter Windows kein Emoji (anders als ☑ oder ✔). `☰` steht
/// ohne Leerzeichen vor „Todo“: mit Leerzeichen wirkte der Abstand im Terminal größer als bei
/// `✎ Notepad`.
pub const TODO_ICON: &str = "☰";
pub const OPEN_ICON: &str = "☐";
pub const DONE_ICON: &str = "✓";

/// Notizübersicht aller Sessions: Symbol in Sessionliste und Fensterleiste (Farbe der Notizen).
/// Aus derselben Zeichengruppe wie `☰`, damit es gleich groß wirkt (`▤` war deutlich kleiner); wie
/// dort ohne Leerzeichen vor „Notes“.
pub const NOTES_ICON: &str = "☷";

pub const WAITING: Color = Color::Rgb(0xE5, 0xC0, 0x7B);
/// Rot für „arbeitet“ (Fensterleiste und Sessionliste).
const BUSY: Color = Color::Rgb(0xE0, 0x5A, 0x4F);

/// Bilder des Claude-Spinners; läuft vor und zurück wie in Claude Code. Kein `✳` (U+2733): das
/// stellt Windows als Emoji dar (grünes Quadrat, doppelt breit).
const SPINNER: [&str; 6] = ["·", "✢", "✣", "✶", "✻", "✽"];
pub const SPINNER_FRAME: Duration = Duration::from_millis(120);

/// Symbol und Farbe eines Zustands; `None` = gespeichert, läuft nicht. `elapsed` treibt den
/// Spinner an.
pub fn status_symbol(status: Option<Status>, elapsed: Duration) -> (&'static str, Color) {
    match status {
        Some(Status::Starting) => (spinner(elapsed), MUTED),
        Some(Status::Working) => (spinner(elapsed), BUSY),
        Some(Status::Waiting) => ("▲", WAITING),
        Some(Status::Idle | Status::Exited) | None => ("○", MUTED),
    }
}

/// Statustext in der Fensterleiste: rot = arbeitet, gelb = Rückfrage, grau = bereit.
pub fn status_label(status: Status) -> (&'static str, Color) {
    match status {
        Status::Starting => ("starting", MUTED),
        Status::Working => ("working", BUSY),
        Status::Waiting => ("waiting", WAITING),
        Status::Idle => ("ready", MUTED),
        Status::Exited => ("exited", MUTED),
    }
}

/// Grün für einen verbundenen Client.
pub const ONLINE: Color = Color::Rgb(0x7F, 0xC8, 0x7F);

/// Symbol und Farbe einer gespeicherten Session, die außerhalb von claude-tui läuft.
pub const ELSEWHERE: (&str, Color) = ("⇄", ACCENT);

/// Titel einer als wichtig gekennzeichneten Session (Ctrl+A w).
pub const IMPORTANT: Color = Color::Rgb(0xE8, 0x8A, 0x4F);
/// Kennzeichen vor dem Titel einer wichtigen Session, wenn keine Farben ausgegeben werden.
pub const IMPORTANT_MARK: &str = "! ";

fn spinner(elapsed: Duration) -> &'static str {
    let cycle = 2 * SPINNER.len() - 2;
    let step = (elapsed.as_millis() / SPINNER_FRAME.as_millis()) as usize % cycle;
    let index = if step < SPINNER.len() {
        step
    } else {
        cycle - step
    };
    SPINNER[index]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinner_runs_forth_and_back() {
        let frames: Vec<&str> = (0..10).map(|i| spinner(SPINNER_FRAME * i)).collect();
        assert_eq!(frames, ["·", "✢", "✣", "✶", "✻", "✽", "✻", "✶", "✣", "✢"]);
    }

    #[test]
    fn symbols_have_no_emoji_characters() {
        // Zeichen mit Emoji-Darstellung unter Windows (✳ ✴ ❇ u. a.) verschieben die Zeile.
        const EMOJI: [char; 7] = ['✳', '✴', '❇', '❄', '☑', '✔', '✅'];
        assert!(SPINNER
            .iter()
            .chain(&[NOTE_ICON, TODO_ICON, OPEN_ICON, DONE_ICON, NOTES_ICON])
            .all(|frame| !frame.chars().any(|c| EMOJI.contains(&c))));
    }
}
