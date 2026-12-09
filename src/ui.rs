use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, List, ListItem, ListState, Padding, Paragraph,
        Scrollbar, ScrollbarOrientation, ScrollbarState,
    },
    Frame,
};

use std::time::{Duration, SystemTime};

use crate::{
    app::{App, ListHits, View},
    dirpick::DirPicker,
    grouppick::{Choice, GroupPicker},
    help::{self, Help},
    keys, layout,
    list::{self, Cursor, Entry, Group, Heading, Row},
    menu::Menu,
    noteedit::{Kind as EditorKind, NoteEditor},
    notelist,
    remote::Mode,
    remotepick::{RemotePicker, Row as RemoteRow, Screen as RemoteScreen},
    session::Status,
    tags,
    term_view::TermView,
    theme, update,
    windows::{Focus, Pane, SessionId, Spot},
};

const SIDEBAR_WIDTH: u16 = 42;
/// Kennzeichnen die Verzeichnis-Überschriften in der Sessionliste: eingeklappt bzw. ausgeklappt.
const FOLDER_ICON: &str = "▸";
const FOLDER_OPEN_ICON: &str = "▾";
/// Kennzeichnet eigene Gruppen. Bewusst kein Emoji: die erscheinen unter Windows immer bunt.
const GROUP_ICON: &str = "⚑";
/// Zustand eines verbundenen Clients in seiner Überschrift.
const ONLINE: &str = "online";

/// Teilt den Bildschirm in Sessionliste und Fensterfläche; bei ausgeblendeter Liste bekommen die
/// Fenster die volle Breite (die Liste ist dann leer).
fn split(area: Rect, list_hidden: bool) -> [Rect; 2] {
    if list_hidden {
        return [Rect::new(area.x, area.y, 0, area.height), area];
    }
    Layout::horizontal([Constraint::Length(SIDEBAR_WIDTH), Constraint::Min(10)]).areas(area)
}

/// Teilt den Bildschirm in den Inhalt und die Statusleiste: die unterste Zeile über die ganze
/// Breite. Sie ist immer da — käme und ginge sie mit ihren Meldungen, änderte sich jedes Mal die
/// Größe aller Sessions.
fn body_and_bar(screen: Rect) -> [Rect; 2] {
    Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(screen)
}

/// Fläche, auf die die Fenster verteilt werden: rechts neben der Sessionliste bzw. der ganze
/// Bildschirm, wenn sie ausgeblendet ist — jeweils über der Statusleiste.
pub fn windows_area(screen: Rect, list_hidden: bool) -> Rect {
    split(body_and_bar(screen)[0], list_hidden)[1]
}

pub fn draw(f: &mut Frame, app: &App) {
    let [body, bar] = body_and_bar(f.area());
    let [sidebar, _] = split(body, app.list_hidden);
    f.render_widget(
        Block::default().style(Style::default().bg(theme::BG)),
        f.area(),
    );
    if app.list_hidden {
        // Keine sichtbare Liste: alte Klickflächen dürfen nicht mehr greifen.
        app.list_hits.replace(ListHits::default());
    } else {
        draw_sidebar(f, app, sidebar);
    }
    draw_status_bar(f, app, bar);
    draw_windows(f, app);
    draw_overlay(f, app);
    if colors_disabled() {
        mark_without_colors(f.buffer_mut());
    }
}

/// `NO_COLOR` ist gesetzt: crossterm gibt keine Farben aus (dieselbe Regel wie dort).
fn colors_disabled() -> bool {
    crossterm::style::Colored::ansi_color_disabled_memoized()
}

/// Mit `NO_COLOR` (no-color.org) gibt crossterm keine Farben aus; Fokus und Auswahl, die nur an
/// ihrer Hinterlegung zu erkennen sind, wären dann unsichtbar. Kräftig blau Hinterlegtes (Kennung
/// mit Fokus, Auswahl mit Fokus, Menüauswahl) wird deshalb invertiert, dezent Hinterlegtes (Auswahl
/// ohne Fokus) unterstrichen.
///
/// Danach verlieren alle Zellen ihre Farben: ratatui setzt je Zelle erst die Attribute, dann die
/// Farben, und für eine Farbe schreibt crossterm mit `NO_COLOR` ein leeres `ESC[;m` — das setzt im
/// Terminal auch alle Attribute zurück. Ohne Farben im Puffer entfällt dieser Befehl.
fn mark_without_colors(buf: &mut Buffer) {
    for cell in &mut buf.content {
        if cell.bg == theme::FOCUS || cell.bg == theme::SELECTED_BG {
            cell.modifier.insert(Modifier::REVERSED);
        } else if cell.bg == theme::SELECTED_DIM_BG {
            cell.modifier.insert(Modifier::UNDERLINED);
        }
        cell.fg = Color::Reset;
        cell.bg = Color::Reset;
        cell.underline_color = Color::Reset;
    }
}

fn rounded(color: Color) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(color))
}

fn frame_color(focused: bool) -> Color {
    if focused {
        theme::FOCUS
    } else {
        theme::UNFOCUS
    }
}

/// Hinterlegt die oberste Zeile von `area` als Kopfzeile, nachdem ihr Titel gezeichnet ist.
/// Sessionliste und Fensterplätze haben statt eines Rahmens nur diese Zeile. Mit Fokus ist sie wie
/// eine ausgewählte Zeile ganz blau mit dunkler Schrift (ohne Farben invertiert), sonst dunkelblau; dort
/// behält die Kennung ihr eigenes Feld (siehe [`header_label_style`]).
fn draw_header(f: &mut Frame, area: Rect, focused: bool) {
    let row = Rect {
        height: area.height.min(1),
        ..area
    }
    .intersection(f.area());
    let buf = f.buffer_mut();
    for x in row.left()..row.right() {
        let cell = &mut buf[(x, row.y)];
        if focused {
            cell.set_fg(theme::ON_ACCENT).set_bg(theme::FOCUS);
        } else if cell.bg != theme::HEADER_LABEL_BG {
            cell.set_bg(theme::HEADER_BG);
        }
    }
}

/// Kennung vorn in der Kopfzeile: mit Fokus als blaues Feld, sonst als gedämpft blaues — daran ist der
/// Fokus auch über mehrere Fenster hinweg auf einen Blick zu erkennen.
fn header_label_style(focused: bool) -> Style {
    let style = Style::default().add_modifier(Modifier::BOLD);
    if focused {
        style.fg(theme::ON_ACCENT).bg(theme::FOCUS)
    } else {
        style.fg(theme::TEXT).bg(theme::HEADER_LABEL_BG)
    }
}

/// Fensterplatz ohne Rahmen: links die Trennlinie zum Nachbarfenster. Am linken Bildschirmrand
/// fehlt sie, neben der Sessionliste ebenso — die trennt ihr hellerer Hintergrund; nur ohne Farben
/// bleibt die Linie dort. Ihre Spalte bleibt in jedem Fall frei (siehe `layout::body`).
fn has_left_line(app: &App, rect: Rect) -> bool {
    let beside_list = !app.list_hidden && rect.x == SIDEBAR_WIDTH;
    rect.x > 0 && (!beside_list || colors_disabled())
}

/// Block eines Fensterplatzes ohne Rahmen, mit der Trennlinie links, falls `left_line`.
fn separated(left_line: bool) -> Block<'static> {
    let block = Block::default().border_style(Style::default().fg(theme::SEPARATOR));
    if left_line {
        block.borders(Borders::LEFT)
    } else {
        block
    }
}

/// Waagrechte Trennlinie über einem Fensterplatz, der nicht ganz oben liegt; trifft sie links auf
/// die senkrechte Linie, beginnt sie mit `├`.
fn draw_top_separator(f: &mut Frame, rect: Rect, left_line: bool) {
    let style = Style::default().fg(theme::SEPARATOR);
    let buf = f.buffer_mut();
    for x in rect.left()..rect.right() {
        let symbol = if x == rect.x && left_line {
            "├"
        } else {
            "─"
        };
        buf[(x, rect.y)].set_symbol(symbol).set_style(style);
    }
}

/// Wo eine waagrechte Trennlinie rechts auf die senkrechte Linie des Nachbarfensters stößt, wird
/// daraus `┤` bzw. — beginnt dort die Linie des Nachbarn — `┼`. Erst nach allen Fensterplätzen
/// möglich, weil der Nachbar später gezeichnet werden kann.
fn join_separators(f: &mut Frame, views: &[View]) {
    let screen = f.area();
    for view in views.iter().filter(|v| !v.framed() && v.rect.y > 0) {
        let at = (view.rect.right(), view.rect.y);
        if at.0 >= screen.right() || at.1 >= screen.bottom() {
            continue;
        }
        let cell = &mut f.buffer_mut()[at];
        match cell.symbol() {
            "│" => {
                cell.set_symbol("┤");
            }
            "├" => {
                cell.set_symbol("┼");
            }
            _ => {}
        }
    }
}

fn draw_sidebar(f: &mut Frame, app: &App, area: Rect) {
    let focused = app.windows.active().is_none();
    let name_style = if focused {
        header_label_style(true)
    } else {
        Style::default()
            .fg(theme::ACCENT)
            .add_modifier(Modifier::BOLD)
    };
    let title = vec![
        Span::styled(" ✻ claude-tui ", name_style),
        Span::styled(
            format!(" v{} ", update::CURRENT),
            Style::default().fg(theme::MUTED),
        ),
    ];
    let block = Block::default()
        .padding(Padding::horizontal(1))
        .title(Line::from(title));
    let inner = block.inner(area);
    f.render_widget(block.style(Style::default().bg(theme::SIDEBAR_BG)), area);
    draw_header(f, area, focused);
    draw_session_list(f, app, inner);
}

/// Abstand zwischen den Angaben der Statusleiste.
const STATUS_GAP: &str = "   ";

/// Statusleiste in der untersten Zeile über die ganze Breite: links Suche, Filter und Hinweise,
/// rechts Markierte, Update und Verbindung zu anderen Rechnern. Ist links nichts zu melden, steht
/// dort `Ctrl+A menu`.
fn draw_status_bar(f: &mut Frame, app: &App, area: Rect) {
    f.render_widget(
        Block::default().style(Style::default().bg(theme::STATUS_BG)),
        area,
    );
    let inner = Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    };
    let width = inner.width as usize;
    let mut right: Vec<Line<'static>> = Vec::new();
    if !app.marked.is_empty() {
        let text = format!("{} marked", app.marked.len());
        right.push(status_line("■ ", theme::MENU, &text, width));
    }
    if let Some(update) = &app.update {
        let text = format!("v{} available · {} u", update.version, keys::PREFIX_HINT);
        right.push(status_line("↑ ", theme::MENU, &text, width));
    }
    if let Some(text) = app.transfer_text() {
        // Der Text beginnt mit dem Pfeil (senden ↑, empfangen ↓); der bekommt die Farbe.
        let mut chars = text.chars();
        let arrow = chars.next().unwrap_or(' ');
        let rest = chars.as_str().trim_start();
        right.push(status_line(
            &format!("{arrow} "),
            theme::ACCENT,
            rest,
            width,
        ));
    }
    right.extend(remote_lines(app, width));
    let right = joined(right);
    // Die rechte Seite höchstens halb so breit, den Rest bekommen die Hinweise.
    let right_width = (right.width()).min(width / 2) as u16;

    let mut left: Vec<Line<'static>> = Vec::new();
    if let Some(search) = &app.search {
        left.push(search_line(app, search, width));
    }
    if app.active_only {
        left.push(filter_line(app, width));
    }
    // Gewählte, über das Netz gestartete Session: wer sie angestoßen hat.
    if let Some(by) = app
        .selected_any()
        .and_then(|e| app.started_by(&e.claude_id))
    {
        left.push(status_line(
            "⇆ ",
            theme::MENU,
            &format!("started by {by}"),
            width,
        ));
    }
    if let Some(notice) = &app.notice {
        left.push(Line::from(Span::styled(
            notice.clone(),
            Style::default().fg(theme::WAITING),
        )));
    }
    // Gibt es nichts zu melden, steht links der Weg ins Menü.
    if left.is_empty() {
        left.push(muted(&format!("{} menu", keys::PREFIX_HINT)));
    }
    let [left_area, right_area] =
        Layout::horizontal([Constraint::Min(0), Constraint::Length(right_width)])
            .spacing(if right_width > 0 { 2 } else { 0 })
            .areas(inner);
    f.render_widget(Paragraph::new(joined(left)), left_area);
    f.render_widget(
        Paragraph::new(right).alignment(ratatui::layout::Alignment::Right),
        right_area,
    );
}

/// Mehrere Angaben in einer Zeile, getrennt durch [`STATUS_GAP`].
fn joined(lines: Vec<Line<'static>>) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, line) in lines.into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(STATUS_GAP));
        }
        spans.extend(line.spans);
    }
    Line::from(spans)
}

/// Zeile der Statusleiste: farbiges Symbol, gedämpfter Text.
fn status_line(symbol: &str, color: Color, text: &str, width: usize) -> Line<'static> {
    Line::from(vec![
        Span::styled(symbol.to_string(), Style::default().fg(color)),
        Span::styled(
            head(text, width.saturating_sub(symbol.chars().count())),
            Style::default().fg(theme::MUTED),
        ),
    ])
}

/// Verbindung zu anderen Rechnern unten in der Sessionliste: Rolle und Zustand. Die Clients des
/// Servers stehen als eigene Abschnitte in der Liste.
fn remote_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let Some(summary) = app.remote.summary() else {
        return Vec::new();
    };
    vec![Line::from(vec![
        Span::styled("⇄ ", Style::default().fg(theme::ACCENT)),
        Span::styled(
            head(&summary, width.saturating_sub(2)),
            Style::default().fg(theme::MUTED),
        ),
    ])]
}

/// Sessions in der (ggf. gefilterten) Liste.
fn entry_count(app: &App) -> usize {
    app.list_rows()
        .iter()
        .filter(|r| matches!(r, Row::Entry(_)))
        .count()
}

/// Hinweis unten in der Sessionliste, solange der Filter an ist: `▼ active only · 3 · Ctrl+A i`.
fn filter_line(app: &App, width: usize) -> Line<'static> {
    let text = format!(
        "active only · {} · {} i",
        entry_count(app),
        keys::PREFIX_HINT
    );
    Line::from(vec![
        Span::styled("▼ ", Style::default().fg(theme::ACCENT)),
        Span::styled(
            head(&text, width.saturating_sub(2)),
            Style::default().fg(theme::MUTED),
        ),
    ])
}

/// Eingabezeile der Suche unten in der Sessionliste: `/ begriff█ · 3 hits · Esc`.
fn search_line(app: &App, search: &str, width: usize) -> Line<'static> {
    let hits = app.search_query().map(|_| entry_count(app));
    let info = match hits {
        Some(1) => " · 1 hit · Esc".to_string(),
        Some(n) => format!(" · {n} hits · Esc"),
        None => " · Esc".to_string(),
    };
    let room = width.saturating_sub(3 + info.chars().count());
    Line::from(vec![
        Span::styled("/ ", Style::default().fg(theme::ACCENT)),
        Span::styled(tail(search, room), Style::default().fg(theme::TEXT)),
        Span::styled("█", Style::default().fg(theme::ACCENT)),
        Span::styled(info, Style::default().fg(theme::MUTED)),
    ])
}

/// Box mit blauem Rand für Menü, Fensterauswahl, Löschabfrage und Verzeichnisauswahl. Passt der
/// Inhalt nicht ganz hinein, bleiben die unteren Zeilen sichtbar.
fn draw_panel(f: &mut Frame, title: &str, mut lines: Vec<Line<'static>>, area: Rect) {
    let mut block = rounded(theme::MENU);
    if !title.is_empty() {
        block = block.title(Line::from(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(theme::MENU)
                .add_modifier(Modifier::BOLD),
        )));
    }
    let inner = block.inner(area);
    let skip = lines.len().saturating_sub(inner.height as usize);
    lines.drain(..skip);
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn section_title(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("── {title} "),
        Style::default().fg(theme::MUTED),
    ))
}

fn muted(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        Style::default().fg(theme::MUTED),
    ))
}

/// Zeile über die ganze Breite, ausgewählt hinterlegt wie jede Auswahl.
fn selectable(text: String, selected: bool, width: usize) -> Line<'static> {
    let style = Style::default().fg(theme::TEXT);
    let style = if selected {
        style.bg(theme::SELECTED_BG)
    } else {
        style
    };
    Line::from(Span::styled(format!("{text:<width$}"), style))
}

/// Kürzt vorne mit „…“, damit bei Pfaden das Ende (der Ordnername) sichtbar bleibt.
fn tail(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        return text.to_string();
    }
    let keep = width.saturating_sub(1);
    let rest: String = text.chars().skip(count - keep).collect();
    format!("…{rest}")
}

const DIR_PICKER_HINT: &str = " Tab complete · Enter · Esc";
const MENU_FOOTER: &str = " Esc close";

fn dir_picker_lines(picker: &DirPicker, width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(vec![
        Span::styled("> ", Style::default().fg(theme::ACCENT)),
        Span::styled(
            tail(&picker.input, width.saturating_sub(3)),
            Style::default().fg(theme::TEXT),
        ),
        Span::styled("█", Style::default().fg(theme::ACCENT)),
    ])];
    if !picker.recent.is_empty() {
        lines.push(section_title("recent"));
        for (i, dir) in picker.recent.iter().enumerate() {
            let text = format!(
                " {}",
                tail(&dir.display().to_string(), width.saturating_sub(1))
            );
            lines.push(selectable(text, picker.selected == Some(i), width));
        }
    }
    lines.push(match picker.error {
        Some(error) => Line::from(Span::styled(
            format!(" {error}"),
            Style::default().fg(theme::WAITING),
        )),
        None => muted(DIR_PICKER_HINT),
    });
    lines
}

fn draw_session_list(f: &mut Frame, app: &App, area: Rect) {
    let width = area.width as usize;
    let selected = app.visible_cursor();
    // Blau mit dunkler Schrift nur, solange die Liste den Fokus hat; sonst dezent hinterlegt.
    let focused = app.windows.active().is_none();
    let search = app.search_query();
    let rows = app.list_rows();
    let mut items: Vec<ListItem> = Vec::with_capacity(rows.len());
    // Je Bildschirmzeile die Listenzeile dahinter; `None` = Leerzeile zwischen Abschnitten.
    let mut cursors: Vec<Option<Cursor>> = Vec::with_capacity(rows.len());
    let mut selected_item = None;
    // Während einer Suche zeigt die Liste nur Treffer.
    let extras = if search.is_some() {
        Vec::new()
    } else {
        vec![
            (Cursor::Notepad, notepad_line(app, width)),
            (Cursor::Todo, todo_line(app, width)),
            (Cursor::Notes, notes_line(app, width)),
        ]
    };
    for (cursor, line) in extras {
        let is_selected = selected.as_ref() == Some(&cursor);
        if is_selected {
            selected_item = Some(items.len());
        }
        items.push(if is_selected {
            selected_item_of(line, focused)
        } else {
            ListItem::new(line)
        });
        cursors.push(Some(cursor));
    }
    for row in &rows {
        if matches!(row, Row::Heading(_)) && !items.is_empty() {
            items.push(ListItem::new(Line::default()));
            cursors.push(None);
        }
        let cursor = row.cursor();
        let is_selected = selected.as_ref() == Some(&cursor);
        if is_selected {
            selected_item = Some(items.len());
        }
        let line = match row {
            Row::Heading(group) => heading_line(app, group, width),
            Row::Entry(entry) => entry_line(app, entry, is_selected, width),
        };
        items.push(if is_selected {
            selected_item_of(line, focused)
        } else {
            ListItem::new(line)
        });
        cursors.push(Some(cursor));
    }
    if app.loading() && rows.is_empty() {
        items.push(ListItem::new(muted("loading sessions …")));
    }
    // Der Ausschnitt vom letzten Frame bleibt stehen; `List` verschiebt ihn nur, wenn die Auswahl
    // sonst nicht sichtbar wäre. Mehr Versatz als nötig (Liste kürzer geworden) wird gekappt.
    let offset = app
        .list_offset
        .get()
        .min(items.len().saturating_sub(area.height as usize));
    let mut state = ListState::default()
        .with_selected(selected_item)
        .with_offset(offset);
    f.render_stateful_widget(List::new(items), area, &mut state);
    app.list_offset.set(state.offset());

    // Sichtbare Zeilen merken — für Mausklicks; Leerzeilen treffen nichts.
    let hits = cursors
        .into_iter()
        .skip(state.offset())
        .take(area.height as usize)
        .enumerate()
        .filter_map(|(i, cursor)| cursor.map(|c| (area.y + i as u16, c)))
        .collect();
    app.list_hits.replace(ListHits { area, rows: hits });
}

/// Überschrift eines Abschnitts: `▸ Name (Anzahl) ─────`. Eingeklappt steht davor der
/// dringlichste Zustand seiner laufenden Sessions, damit keine Rückfrage untergeht.
fn heading_line(app: &App, group: &Group, width: usize) -> Line<'static> {
    // Suche und Filter zeigen die Treffer auch aus eingeklappten Abschnitten.
    let collapsed = app.is_collapsed(group) && !app.filtering();
    let status = if collapsed {
        group_status(app, group)
    } else {
        None
    };
    let prefix = match status {
        Some(status) => {
            let (symbol, color) = theme::status_symbol(Some(status), clock());
            Span::styled(format!("{symbol} "), Style::default().fg(color))
        }
        None => Span::raw(""),
    };
    let count = format!(" ({})", group.entries.len());
    // Wie bei Sessions: Häkchen, wenn alle Sessions des Abschnitts markiert sind.
    let all_marked = !group.entries.is_empty()
        && group
            .entries
            .iter()
            .all(|e| app.marked.contains(&e.claude_id));
    let mark = if all_marked { "✓ " } else { "" };
    // Symbol + Leerzeichen, davor ggf. Zustand + Leerzeichen bzw. Häkchen, dahinter Anzahl und
    // Platz für die Linie. Alle Symbole sind eine Spalte breit.
    let fixed =
        2 + prefix.content.chars().count() + mark.chars().count() + count.chars().count() + 1;
    let room = width.saturating_sub(fixed);
    // Gruppennamen hinten kürzen, Pfade vorne (der Ordnername am Ende ist der aussagekräftige
    // Teil).
    let (icon, label) = match &group.heading {
        Heading::Group(name) => (GROUP_ICON, head(name, room)),
        Heading::Node(name, online) => {
            let state = if *online { ONLINE } else { "offline" };
            (theme::ELSEWHERE.0, head(&format!("{name} · {state}"), room))
        }
        Heading::Dir(cwd) => (
            if collapsed {
                FOLDER_ICON
            } else {
                FOLDER_OPEN_ICON
            },
            tail(&cwd.display().to_string(), room),
        ),
    };
    let text = Style::default().fg(theme::MUTED);
    // „online“ grün, sofern die Kürzung es stehen gelassen hat.
    let online = matches!(group.heading, Heading::Node(_, true)) && label.ends_with(ONLINE);
    let (label, state) = if online {
        let name = label[..label.len() - ONLINE.len()].to_string();
        (
            name,
            Span::styled(ONLINE, Style::default().fg(theme::ONLINE)),
        )
    } else {
        (label, Span::raw(""))
    };
    // Der Rest der Zeile wird mit einer Linie gefüllt, damit sich Überschriften abheben.
    let rest = room.saturating_sub(label.chars().count() + state.content.chars().count());
    let rule = if rest > 0 {
        format!(" {}", "─".repeat(rest))
    } else {
        String::new()
    };
    Line::from(vec![
        prefix,
        Span::raw(format!("{icon} ")),
        Span::styled(mark, Style::default().fg(theme::MENU)),
        Span::styled(label, text),
        state,
        Span::styled(count, text),
        Span::styled(rule, Style::default().fg(theme::MUTED)),
    ])
}

/// Ausgewählte Zeile in ihren normalen Farben: mit Fokus auf der Liste dunkelblau hinterlegt, sonst
/// dezent.
fn selected_item_of(line: Line<'static>, focused: bool) -> ListItem<'static> {
    ListItem::new(selected_line(line, focused)).style(selected_style(focused))
}

/// Dringlichster Zustand der laufenden Sessions eines Abschnitts: wartet vor arbeitet vor bereit.
fn group_status(app: &App, group: &Group) -> Option<Status> {
    let urgency = |status: &Status| match status {
        Status::Waiting => 4,
        Status::Working => 3,
        Status::Starting => 2,
        Status::Idle => 1,
        Status::Exited => 0,
    };
    group
        .entries
        .iter()
        .filter_map(|e| app.list_status(e))
        .max_by_key(urgency)
}

/// Eine Zeile: Zustandssymbol, Titel, Fensternummer, Zeit seit der letzten Aktivität.
fn entry_line(app: &App, entry: &Entry, selected: bool, width: usize) -> Line<'static> {
    let session = entry.running.and_then(|id| app.session(id));
    // Externe kennzeichnet ein Symbol in der Fensterspalte (unter der Ziffer von „ [1]“).
    let (symbol, color) = match app.list_status(entry) {
        None => (" ", theme::MUTED),
        status => theme::status_symbol(status, clock()),
    };
    let slot = entry.running.and_then(|id| app.windows.window_of(id));
    let (window, window_color) = match slot {
        Some(s) => (format!(" [{}]", s + 1), theme::TEXT),
        None if entry.external => (format!("  {} ", theme::ELSEWHERE.0), theme::ELSEWHERE.1),
        None => (" ".repeat(4), theme::TEXT),
    };
    let since = match session {
        Some(s) => Some(s.last_output().elapsed()),
        None => entry
            .modified
            .map(|m| SystemTime::now().duration_since(m).unwrap_or_default()),
    };
    let time = since.map(short_age).unwrap_or_default();
    // Markierte Sessions (Leertaste) tragen ein Häkchen vor dem Titel.
    let marked = app.marked.contains(&entry.claude_id);
    let mark = if marked { "✓ " } else { "" };
    let tag = tag_label(app, &entry.claude_id);
    let note = match app.note_of(&entry.claude_id) {
        Some(_) => format!(" {}", theme::NOTE_ICON),
        None => String::new(),
    };
    // Ungelesene Nachrichten anderer Rechner; über das Netz gestartete Session (auf dem Client vom
    // Server, auf dem Server von einer eigenen Session).
    let unread = entry.running.map_or(0, |id| app.unread_of(id));
    let badges = format!(
        "{}{}",
        if unread > 0 { " ✉" } else { "" },
        if app.started_by(&entry.claude_id).is_some() {
            " ⇆"
        } else {
            ""
        }
    );
    let important = app.is_important(&entry.claude_id);
    let important_mark = important_mark(important);
    // Symbol + Leerzeichen, Häkchen, Wichtig ohne Farben, Notiz, Fensterspalte, Leerzeichen + Zeit
    // (max. 5 Zeichen).
    let fixed = 2
        + mark.chars().count()
        + important_mark.chars().count()
        + note.chars().count()
        + badges.chars().count()
        + tag.chars().count()
        + 4
        + 6;
    let title_width = width.saturating_sub(fixed);
    let title = head(&entry.title, title_width);
    let padding = " ".repeat(title_width.saturating_sub(title.chars().count()));

    // Wichtige Sessions tragen einen orangen Titel; sonst hell (laufend/gewählt) bzw. grau
    // (gespeichert).
    let name_style = if important {
        Style::default().fg(theme::IMPORTANT)
    } else if session.is_some() || entry.remote.is_some() || selected {
        Style::default().fg(theme::TEXT)
    } else {
        Style::default().fg(theme::MUTED)
    };
    // Die Schnellwahl-Nummer steht hinter dem Titel, vor der Fensternummer.
    let tag = match tag.trim_end() {
        "" => String::new(),
        number => format!(" {number}"),
    };
    Line::from(vec![
        Span::styled(format!("{symbol} "), Style::default().fg(color)),
        Span::styled(mark, Style::default().fg(theme::MENU)),
        Span::styled(format!("{important_mark}{title}{padding}"), name_style),
        Span::styled(note, Style::default().fg(theme::NOTE)),
        Span::styled(badges, Style::default().fg(theme::MENU)),
        Span::styled(tag, tag_style()),
        Span::styled(window, Style::default().fg(window_color)),
        Span::styled(format!(" {time:>5}"), Style::default().fg(theme::MUTED)),
    ])
}

/// Zeile des Notizblocks ganz oben in der Liste: `✎ Notepad (Zeilen)` und wie bei einer Session
/// die Fensternummer, falls er sichtbar ist.
fn notepad_line(app: &App, width: usize) -> Line<'static> {
    let title = format!("Notepad ({})", app.notepad.line_count());
    let icon = format!("{} ", theme::NOTE_ICON);
    panel_line(app, Pane::Notepad, (&icon, theme::NOTE), &title, width)
}

/// Zeile der Todo-Liste unter dem Notizblock: `☰Todo (offene Einträge)`.
fn todo_line(app: &App, width: usize) -> Line<'static> {
    let title = format!("Todo ({})", app.todo.open_count());
    panel_line(
        app,
        Pane::Todo,
        (theme::TODO_ICON, theme::TODO),
        &title,
        width,
    )
}

/// Zeile der Notizübersicht unter der Todo-Liste: `☷Notes (Sessions mit Notiz)`.
fn notes_line(app: &App, width: usize) -> Line<'static> {
    let title = format!("Notes ({})", app.note_items().len());
    panel_line(
        app,
        Pane::Notes,
        (theme::NOTES_ICON, theme::NOTE),
        &title,
        width,
    )
}

/// `icon` samt Abstand zum Namen; ohne Abstand rückt der Name nach links, die Fensterspalte
/// bleibt an ihrem Platz.
fn panel_line(
    app: &App,
    pane: Pane,
    (icon, color): (&str, Color),
    title: &str,
    width: usize,
) -> Line<'static> {
    let window = match app.windows.slot_of(pane) {
        Some(s) => format!(" [{}]", s + 1),
        None => " ".repeat(4),
    };
    // Symbol mit Abstand, Fensterspalte, Platz der Zeitspalte wie bei den Sessions.
    let title_width = width.saturating_sub(unicode_width::UnicodeWidthStr::width(icon) + 4 + 6);
    let title = head(title, title_width);
    let padding = " ".repeat(title_width.saturating_sub(title.chars().count()));
    Line::from(vec![
        Span::styled(icon.to_string(), Style::default().fg(color)),
        Span::styled(
            format!("{title}{padding}"),
            Style::default().fg(theme::TEXT),
        ),
        Span::styled(window, Style::default().fg(theme::TEXT)),
    ])
}

/// Uhr für den Spinner; alle Spinner laufen damit im Gleichtakt.
fn clock() -> Duration {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
}

/// Kürzt hinten mit „…“ (für Titel).
fn head(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let keep: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{keep}…")
}

/// „jetzt“, „5m“, „3h“, „2d“.
fn short_age(since: Duration) -> String {
    let secs = since.as_secs();
    match secs {
        0..=59 => "now".to_string(),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn menu_lines(menu: &Menu, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (i, item) in menu.items.iter().enumerate() {
        let text = format!(" {:<3}{}", item.hotkey, item.label);
        lines.push(selectable(text, i == menu.selected, width));
    }
    lines.push(muted(MENU_FOOTER));
    lines
}

/// Mindestbreite des Inhalts der Verzeichnisauswahl, damit Platz zum Tippen bleibt.
const DIR_PICKER_MIN_WIDTH: usize = 40;

/// Menü, Fensterauswahl, Löschabfrage oder Verzeichnisauswahl als Overlay über dem fokussierten
/// Fenster; merkt sich die Fläche für die Maus.
fn draw_overlay(f: &mut Frame, app: &App) {
    if let Some(help) = &app.help {
        draw_help(f, app, help);
        return;
    }
    let overlays = (
        &app.dir_picker,
        &app.group_picker,
        &app.note_editor,
        &app.menu,
    );
    let remote = app.remote_picker.as_ref();
    let (title, rows, content_width) = match (remote, overlays) {
        (Some(picker), _) => {
            let lines = remote_picker_lines(app, picker, 0);
            let width = lines.iter().map(Line::width).max().unwrap_or(0);
            (
                remote_picker_title(picker).to_string(),
                lines.len(),
                width.max(REMOTE_PICKER_MIN_WIDTH),
            )
        }
        (None, overlays) => match overlays {
            (Some(picker), ..) => (
                "Directory".to_string(),
                dir_picker_rows(picker),
                dir_picker_width(picker),
            ),
            (None, Some(picker), ..) => (
                picker.title.clone(),
                group_picker_lines(picker, 0).len(),
                group_picker_width(picker),
            ),
            (None, None, Some(editor), _) => (
                editor.title.clone(),
                note_editor_rows(editor),
                note_editor_width(editor),
            ),
            (None, None, None, Some(menu)) => {
                (menu.title.clone(), menu.items.len() + 1, menu_width(menu))
            }
            (None, None, None, None) => {
                app.overlay.set(None);
                return;
            }
        },
    };
    // Über der Statusleiste, damit ihre Hinweise sichtbar bleiben.
    let screen = body_and_bar(f.area())[0];
    let [sidebar, windows] = split(screen, app.list_hidden);
    // Fokus auf der Liste: mittig über der Sessionliste und auf sie begrenzt (kein Ausweichen).
    let (target, fallback) = match app.windows.focus() {
        Focus::Window(slot) => (app.window_rect(slot).unwrap_or(windows), windows),
        Focus::List => (sidebar, sidebar),
    };
    let target = target.intersection(screen);
    let fallback = fallback.intersection(screen);
    // Rahmen links/rechts; der Titel braucht zusätzlich je ein Leerzeichen davor und dahinter.
    let width = content_width.max(title.chars().count() + 2) + 2;
    let height = rows + 2;
    let area = overlay_rect(
        target,
        fallback,
        u16::try_from(width).unwrap_or(u16::MAX),
        u16::try_from(height).unwrap_or(u16::MAX),
    );
    let inner_width = area.width.saturating_sub(2) as usize;
    let lines = match (remote, overlays) {
        (Some(picker), _) => remote_picker_lines(app, picker, inner_width),
        (None, overlays) => match overlays {
            (Some(picker), ..) => dir_picker_lines(picker, inner_width),
            (None, Some(picker), ..) => group_picker_lines(picker, inner_width),
            (None, None, Some(editor), _) => note_editor_lines(editor, inner_width),
            (None, None, None, Some(menu)) => menu_lines(menu, inner_width),
            (None, None, None, None) => Vec::new(),
        },
    };
    f.render_widget(Clear, area);
    draw_panel(f, &title, lines, area);
    app.overlay.set(Some(area));
}

/// Ist die Fensterfläche schmaler, steht die Hilfe mittig über dem ganzen Bildschirm.
const HELP_MIN_WIDTH: u16 = 50;

/// Hilfe als Overlay mittig über allen Fenstern (unabhängig vom Fokus); was nicht passt, wird
/// gescrollt.
fn draw_help(f: &mut Frame, app: &App, help: &Help) {
    let screen = f.area();
    let [_, windows] = split(screen, app.list_hidden);
    let mut target = windows.intersection(screen);
    if target.width < HELP_MIN_WIDTH {
        target = screen;
    }
    let preferred = u16::try_from(help::PREFERRED_WIDTH + 4).unwrap_or(u16::MAX);
    let width = preferred.min(target.width);
    // Rahmen und je ein Leerzeichen Abstand links und rechts.
    let lines = help::lines(usize::from(width.saturating_sub(4)));
    let total = lines.len();
    // Rahmen oben/unten und die Fußzeile.
    let wanted = u16::try_from(total + 3).unwrap_or(u16::MAX);
    let area = overlay_rect(target, target, width, wanted);
    let body = usize::from(area.height.saturating_sub(3));
    let top = help.view(total, body);
    let mut out: Vec<Line<'static>> = lines.iter().skip(top).take(body).map(help_line).collect();
    let footer = if total > body {
        let last = (top + body).min(total);
        format!(
            " {}–{last} of {total} · ↑↓ PgUp PgDn scroll · Esc close",
            top + 1
        )
    } else {
        MENU_FOOTER.to_string()
    };
    out.push(muted(&footer));
    f.render_widget(Clear, area);
    draw_panel(f, "Help", out, area);
    app.overlay.set(Some(area));
}

fn help_line(line: &help::Line) -> Line<'static> {
    let text = |t: &str| Span::styled(t.to_string(), Style::default().fg(theme::TEXT));
    match line {
        help::Line::Blank => Line::default(),
        help::Line::Heading(title) => Line::from(Span::styled(
            format!(" {title}"),
            Style::default()
                .fg(theme::MENU)
                .add_modifier(Modifier::BOLD),
        )),
        help::Line::Text(t) => Line::from(vec![Span::raw(" "), text(t)]),
        help::Line::Key { keys, text: t } => {
            let pad = help::KEYS_WIDTH.saturating_sub(help::width_of(keys));
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    format!("{keys}{}", " ".repeat(pad)),
                    Style::default().fg(theme::ACCENT),
                ),
                text(t),
            ])
        }
    }
}

/// Fläche des Overlays: `width` × `height`, zentriert in `target` und auf dessen Größe begrenzt.
/// Passt es nicht in `target` (zu kleines Fenster), weicht es auf `fallback` aus (die ganze
/// Fensterfläche).
fn overlay_rect(target: Rect, fallback: Rect, width: u16, height: u16) -> Rect {
    let fits = |r: Rect| r.width >= width && r.height >= height;
    let area = if fits(target) || target.area() >= fallback.area() {
        target
    } else {
        fallback
    };
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

fn menu_width(menu: &Menu) -> usize {
    menu.items
        .iter()
        .map(|item| 4 + item.label.chars().count())
        .chain([MENU_FOOTER.chars().count()])
        .max()
        .unwrap_or(0)
}

fn dir_picker_rows(picker: &DirPicker) -> usize {
    let recent = if picker.recent.is_empty() {
        0
    } else {
        1 + picker.recent.len()
    };
    2 + recent
}

fn dir_picker_width(picker: &DirPicker) -> usize {
    let input = picker.input.chars().count() + 3;
    let recent = picker
        .recent
        .iter()
        .map(|dir| dir.display().to_string().chars().count() + 1);
    let error = picker.error.map_or(0, |e| e.chars().count() + 1);
    recent
        .chain([input, error, DIR_PICKER_HINT.chars().count()])
        .max()
        .unwrap_or(0)
        .max(DIR_PICKER_MIN_WIDTH)
}

const REMOTE_PICKER_MIN_WIDTH: usize = 44;

fn remote_picker_title(picker: &RemotePicker) -> &'static str {
    match (picker.screen, picker.running) {
        (RemoteScreen::Server, _) => "Set up server",
        (RemoteScreen::Client, _) => "Set up client",
        (RemoteScreen::Status, Mode::Server) => "Remote · server",
        (RemoteScreen::Status, Mode::Client) => "Remote · client",
        (RemoteScreen::Choose | RemoteScreen::Status, _) => "Remote",
    }
}

/// Inhalt des Remote-Dialogs je Ansicht. Mit `width` 0 ungekürzt und ohne Auffüllen — daraus
/// ergibt sich die Breite des Dialogs.
fn remote_picker_lines(app: &App, picker: &RemotePicker, width: usize) -> Vec<Line<'static>> {
    let field = |row: RemoteRow, label: &str, value: &str| {
        let selected = picker.row == row;
        let cursor = if selected { "█" } else { "" };
        selectable(format!(" {label:<8}{value}{cursor}"), selected, width)
    };
    let action = |row: RemoteRow, key: char, label: &str| {
        // Wie eine Menüzeile: Taste orange, die Auswahl über die ganze Breite hinterlegt.
        let base = if picker.row == row {
            Style::default().bg(theme::SELECTED_BG)
        } else {
            Style::default()
        };
        let rest = width.saturating_sub(4);
        Line::from(vec![
            Span::styled(format!(" {key}  "), base.fg(theme::ACCENT)),
            Span::styled(format!("{label:<rest$}"), base.fg(theme::TEXT)),
        ])
    };
    let info = |label: &str, value: String| {
        Line::from(vec![
            Span::styled(format!(" {label:<8}"), Style::default().fg(theme::MUTED)),
            Span::styled(value, Style::default().fg(theme::TEXT)),
        ])
    };
    let mut lines = Vec::new();
    let hint = match picker.screen {
        RemoteScreen::Choose => {
            lines.push(muted(" Set up this machine as"));
            lines.push(action(
                RemoteRow::Role(Mode::Server),
                's',
                "Server – other machines connect here",
            ));
            lines.push(action(
                RemoteRow::Role(Mode::Client),
                'c',
                "Client – connect to a server",
            ));
            lines.push(Line::default());
            lines.push(info("Name", picker.own_name.clone()));
            if picker.running == Mode::Off {
                " Enter next · ↑↓ move · Esc close"
            } else {
                " Enter next · ↑↓ move · Esc back"
            }
        }
        RemoteScreen::Server => {
            lines.push(field(RemoteRow::Port, "Port", &picker.port));
            lines.push(Line::default());
            lines.push(muted(&format!(
                " Clients connect to {}:{}",
                picker.own_name, picker.port
            )));
            lines.push(muted(" The port must be open in the firewall."));
            " Enter start server · Esc back"
        }
        RemoteScreen::Client => {
            lines.push(field(RemoteRow::Host, "Server", &picker.host));
            lines.push(field(RemoteRow::Port, "Port", &picker.port));
            lines.push(Line::default());
            lines.push(info("Name", picker.own_name.clone()));
            " Enter connect · ↑↓ move · Esc back"
        }
        RemoteScreen::Status => {
            let (role, address, stop) = match picker.running {
                Mode::Client => (
                    "client",
                    format!("{}:{}", picker.host, picker.port),
                    "Disconnect",
                ),
                _ => ("server", format!("port {}", picker.port), "Stop server"),
            };
            lines.push(info("Role", role.to_string()));
            lines.push(info(
                if picker.running == Mode::Client {
                    "Server"
                } else {
                    "Listens"
                },
                address,
            ));
            lines.push(info("Name", picker.own_name.clone()));
            if let Some(summary) = app.remote.summary() {
                lines.push(info("State", summary));
            }
            lines.push(Line::default());
            lines.push(action(RemoteRow::Setup, 'r', "Set up again …"));
            lines.push(action(RemoteRow::Stop, 's', stop));
            if !picker.peers.is_empty() {
                lines.push(Line::default());
                lines.push(section_title("paired machines · Del removes"));
                let nodes = app.remote_nodes();
                for (i, peer) in picker.peers.iter().enumerate() {
                    let state = nodes
                        .iter()
                        .find(|(name, ..)| *name == peer.name)
                        .map(|(_, online, sessions)| {
                            if *online {
                                format!(" · online · {sessions} sessions")
                            } else {
                                " · offline".to_string()
                            }
                        })
                        .unwrap_or_default();
                    lines.push(selectable(
                        format!(" {}{state}", peer.name),
                        picker.row == RemoteRow::Peer(i),
                        width,
                    ));
                }
            }
            " Enter select · ↑↓ move · Esc close"
        }
    };
    lines.push(Line::default());
    lines.push(match picker.error {
        Some(error) => Line::from(Span::styled(
            format!(" {error}"),
            Style::default().fg(theme::WAITING),
        )),
        None => muted(hint),
    });
    lines
}

const GROUP_PICKER_HINT: &str = " Enter · ↑↓ pick · Esc";
/// Mindestbreite des Inhalts im Gruppen-Dialog, damit Platz zum Tippen bleibt.
const GROUP_PICKER_MIN_WIDTH: usize = 30;

fn choice_label(choice: &Choice) -> String {
    match choice {
        Choice::None => " None (remove from group)".to_string(),
        Choice::Group(name) => format!(" {name}"),
    }
}

fn group_picker_lines(picker: &GroupPicker, width: usize) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(vec![
        Span::styled("> ", Style::default().fg(theme::ACCENT)),
        Span::styled(
            tail(&picker.input, width.saturating_sub(3)),
            Style::default().fg(theme::TEXT),
        ),
        Span::styled("█", Style::default().fg(theme::ACCENT)),
    ])];
    let visible = picker.visible();
    if !visible.is_empty() {
        lines.push(section_title("groups"));
        for (i, choice) in visible.iter().enumerate() {
            let text = head(&choice_label(choice), width);
            lines.push(selectable(text, picker.selected == Some(i), width));
        }
    }
    lines.push(match picker.error {
        Some(error) => Line::from(Span::styled(
            format!(" {error}"),
            Style::default().fg(theme::WAITING),
        )),
        None => muted(GROUP_PICKER_HINT),
    });
    lines
}

fn group_picker_width(picker: &GroupPicker) -> usize {
    let input = picker.input.chars().count() + 3;
    let error = picker.error.map_or(0, |e| e.chars().count() + 1);
    picker
        .visible()
        .iter()
        .map(|c| choice_label(c).chars().count())
        .chain([input, error, GROUP_PICKER_HINT.chars().count()])
        .max()
        .unwrap_or(0)
        .max(GROUP_PICKER_MIN_WIDTH)
}

/// Zwei Zeilen, damit der Hinweis auch über der Sessionliste ganz zu sehen ist.
const NOTE_EDITOR_HINT: [&str; 2] = [
    "Enter save · Shift+Enter new line",
    "Ctrl+D remove · Esc cancel",
];
/// Höhe des Textfelds: mindestens so viele Zeilen, höchstens so viele sichtbar; längere Notizen
/// scrollen mit dem Cursor.
const NOTE_EDITOR_MIN_ROWS: usize = 6;
const NOTE_EDITOR_MAX_ROWS: usize = 12;
/// Gewünschte Breite des Textfelds; schmaler, wenn der Platz fehlt.
const NOTE_EDITOR_MIN_WIDTH: usize = 64;

const RENAME_HINT: [&str; 1] = ["Enter rename (empty: Claude's title) · Esc cancel"];

fn note_editor_hint(editor: &NoteEditor) -> &'static [&'static str] {
    match editor.kind {
        EditorKind::Note => &NOTE_EDITOR_HINT,
        EditorKind::Rename => &RENAME_HINT,
    }
}

fn note_editor_text_rows(editor: &NoteEditor) -> usize {
    match editor.kind {
        EditorKind::Note => editor
            .lines()
            .len()
            .clamp(NOTE_EDITOR_MIN_ROWS, NOTE_EDITOR_MAX_ROWS),
        EditorKind::Rename => 1,
    }
}

/// Leerzeile, Textfeld, Leerzeile, Hinweis, Leerzeile.
fn note_editor_rows(editor: &NoteEditor) -> usize {
    note_editor_text_rows(editor) + note_editor_hint(editor).len() + 3
}

/// Textfeld samt Cursorzelle und je einer Spalte Abstand links und rechts.
fn note_editor_width(editor: &NoteEditor) -> usize {
    let longest = editor
        .lines()
        .iter()
        .map(|l| l.chars().count() + 1)
        .max()
        .unwrap_or(0);
    longest.max(NOTE_EDITOR_MIN_WIDTH) + 2
}

/// Inhalt des Notiz-Editors mit einer Zeile bzw. Spalte Abstand zum Rahmen.
fn note_editor_lines(editor: &NoteEditor, width: usize) -> Vec<Line<'static>> {
    let width = width.saturating_sub(2).max(1);
    let (row, col) = editor.cursor_position();
    let rows = note_editor_text_rows(editor);
    let first = (row + 1).saturating_sub(rows);
    let text = editor.lines();
    let mut lines = vec![Line::default()];
    lines.extend((first..first + rows).map(|i| {
        let line = text.get(i).copied().unwrap_or_default();
        let mut spans = vec![Span::raw(" ")];
        spans.extend(note_editor_spans(line, (i == row).then_some(col), width));
        Line::from(spans)
    }));
    lines.push(Line::default());
    lines.extend(
        note_editor_hint(editor)
            .iter()
            .map(|hint| muted(&format!(" {hint}"))),
    );
    lines.push(Line::default());
    lines
}

/// Eine Zeile des Textfelds; `cursor` = Spalte des Cursors (invertierte Zelle), falls er in dieser
/// Zeile steht. Die Cursorzeile wird so weit nach links geschoben, dass der Cursor sichtbar bleibt;
/// die übrigen Zeilen werden rechts gekürzt.
fn note_editor_spans(text: &str, cursor: Option<usize>, width: usize) -> Vec<Span<'static>> {
    let text_style = Style::default().fg(theme::TEXT);
    let Some(col) = cursor else {
        return vec![Span::styled(head(text, width), text_style)];
    };
    let chars: Vec<char> = text.chars().collect();
    let start = (col + 1).saturating_sub(width);
    let before: String = chars[start..col].iter().collect();
    let at = chars
        .get(col)
        .map_or_else(|| " ".to_string(), char::to_string);
    let after: String = chars
        .iter()
        .skip(col + 1)
        .take(width.saturating_sub(col - start + 1))
        .collect();
    vec![
        Span::styled(before, text_style),
        Span::styled(at, Style::default().fg(theme::ON_ACCENT).bg(theme::ACCENT)),
        Span::styled(after, text_style),
    ]
}

/// Ohne Farben kennzeichnet `!` eine wichtige Session, sonst die Farbe des Titels.
fn important_mark(important: bool) -> &'static str {
    if important && colors_disabled() {
        theme::IMPORTANT_MARK
    } else {
        ""
    }
}

/// Schnellwahl-Nummer vor dem Titel (`#3 `), leer ohne Nummer.
fn tag_label(app: &App, claude_id: &str) -> String {
    tags::number_of(&app.tags, claude_id).map_or_else(String::new, |n| format!("#{n} "))
}

fn tag_style() -> Style {
    Style::default()
        .fg(theme::MENU)
        .add_modifier(Modifier::BOLD)
}

/// Notizzeilen unten im Fenster: `✎` vor der ersten, die übrigen eingerückt. Passt die Notiz
/// nicht in `rows`, trägt die letzte Zeile die Zahl der fehlenden.
fn note_lines(note: &str, width: usize, rows: usize) -> Vec<Line<'static>> {
    let lines: Vec<&str> = note.lines().collect();
    let hidden = lines.len().saturating_sub(rows);
    let style = Style::default().fg(theme::NOTE);
    lines
        .iter()
        .take(rows)
        .enumerate()
        .map(|(i, text)| {
            let prefix = if i == 0 {
                format!("{} ", theme::NOTE_ICON)
            } else {
                "  ".to_string()
            };
            let more = if hidden > 0 && i + 1 == rows {
                format!(" (+{hidden})")
            } else {
                String::new()
            };
            let text_width = width.saturating_sub(prefix.chars().count() + more.chars().count());
            Line::from(vec![
                Span::styled(prefix, style),
                Span::styled(head(text, text_width), style),
                Span::styled(more, Style::default().fg(theme::MUTED)),
            ])
        })
        .collect()
}

fn draw_windows(f: &mut Frame, app: &App) {
    let views = app.views();
    if !views.iter().any(|v| matches!(v.spot, Spot::Window(_))) {
        let [_, area] = split(f.area(), app.list_hidden);
        let hint = format!(" No window open – {} n starts a session", keys::PREFIX_HINT);
        let text = Paragraph::new(Span::styled(hint, Style::default().fg(theme::MUTED)));
        f.render_widget(
            text.block(separated(has_left_line(app, area)).padding(Padding::top(1))),
            area,
        );
    }
    for view in &views {
        // Die Fensterrechtecke stammen aus der zuletzt gemeldeten Größe; ist das Terminal
        // inzwischen kleiner, nur den sichtbaren Teil zeichnen.
        let rect = view.rect.intersection(f.area());
        if rect.is_empty() {
            continue;
        }
        if view.spot == Spot::Temporary {
            // Das temporäre Fenster kommt zuletzt und verdeckt die Kreuzungen darunter.
            join_separators(f, &views);
            f.render_widget(Clear, rect);
        }
        let view = *view;
        let chrome = Chrome::of(app, view, rect);
        match view.pane {
            Pane::Session(id) => draw_session(f, app, id, &chrome),
            Pane::Notepad => draw_notepad(f, app, &chrome),
            Pane::Todo => draw_todo(f, app, &chrome),
            Pane::Notes => draw_notes(f, app, &chrome),
        }
    }
    if !views.iter().any(|v| v.spot == Spot::Temporary) {
        join_separators(f, &views);
    }
}

/// Schließhinweis im Titel des temporären Fensters; `Ctrl+Enter` meldet nur die Windows-Konsole
/// unterscheidbar (siehe `keys`).
const TEMPORARY_CLOSE: &str = if cfg!(windows) {
    "Ctrl+Enter closes"
} else {
    "Ctrl+A closes"
};

/// Was am Rahmen eines Fensters von seiner Art abhängt (Fensterplatz oder temporäres Fenster):
/// Kennung, Fokus, Zoom. Die Quellen (Session, Notizblock …) liefern nur Titel und Inhalt und
/// fragen nie selbst nach der Art des Fensters.
struct Chrome {
    view: View,
    rect: Rect,
    focused: bool,
    /// Senkrechte Trennlinie links (nur Fensterplätze, siehe [`has_left_line`]).
    left_line: bool,
    label: String,
    zoomed: bool,
}

impl Chrome {
    fn of(app: &App, view: View, rect: Rect) -> Self {
        let (label, zoomed) = match view.spot {
            Spot::Window(slot) => (
                format!("[{}]", slot + 1),
                app.windows.zoomed() == Some(slot),
            ),
            Spot::Temporary => (format!("temporary · {TEMPORARY_CLOSE}"), false),
        };
        Self {
            view: View { rect, ..view },
            rect,
            // Unter dem temporären Fenster hat kein Fenster den Fokus (kein zweiter Cursor).
            focused: app.windows.active() == Some(view.spot),
            left_line: has_left_line(app, rect),
            label,
            zoomed,
        }
    }

    /// Farbe der Trennpunkte im Titel und der Scrollbar: am Rahmen des temporären Fensters dessen
    /// Farbe, in der Kopfzeile gedämpft.
    fn color(&self) -> Color {
        if self.view.framed() {
            frame_color(self.focused)
        } else {
            theme::MUTED
        }
    }

    /// Kopfzeile (bzw. Rahmen des temporären Fensters) mit Kennung, fett gesetztem `title`, danach
    /// `plain` (eigene Stile) und ggf. „zoomed“; dazu der Hinweis, wenn die Sessionliste
    /// ausgeblendet ist. Gezeichnet wird mit [`Self::render`].
    fn block<'a>(&self, app: &App, title: Vec<Span<'a>>, plain: Vec<Span<'a>>) -> Block<'a> {
        let framed = self.view.framed();
        let (label_style, title_style) = if framed {
            let title_style = Style::default()
                .fg(self.color())
                .add_modifier(Modifier::BOLD);
            (title_style.fg(theme::TEXT), title_style)
        } else {
            (
                header_label_style(self.focused),
                Style::default()
                    .fg(theme::TEXT)
                    .add_modifier(Modifier::BOLD),
            )
        };
        let mut spans = vec![Span::styled(format!(" {} ", self.label), label_style)];
        if !framed {
            spans.push(Span::raw(" "));
        }
        spans.extend(
            title
                .into_iter()
                .map(|span| Span::styled(span.content, title_style.patch(span.style))),
        );
        spans.extend(plain);
        if self.zoomed {
            spans.push(Span::styled("· zoomed ", Style::default().fg(theme::MENU)));
        }
        let block = if framed {
            rounded(self.color())
        } else {
            separated(self.left_line)
        };
        with_notice(block.title(Line::from(spans)), app, self)
    }

    /// Zeichnet `block` über das Fenster; ohne Rahmen ist die Kopfzeile hinterlegt und ein Fenster,
    /// das nicht ganz oben liegt, durch eine waagrechte Linie abgetrennt.
    fn render(&self, f: &mut Frame, block: Block) {
        if self.view.framed() {
            f.render_widget(block, self.rect);
            return;
        }
        let area = layout::below_separator(self.rect);
        if area.y > self.rect.y {
            draw_top_separator(f, self.rect, self.left_line);
        }
        f.render_widget(block, area);
        let line = u16::from(area.x > 0).min(area.width);
        let header = Rect {
            x: area.x + line,
            width: area.width - line,
            ..area
        };
        draw_header(f, header, self.focused);
    }
}

/// Fenster einer Session: Titel und Zustand, darin Terminal und Notiz.
fn draw_session(f: &mut Frame, app: &App, id: SessionId, chrome: &Chrome) {
    let Some(session) = app.session(id) else {
        return;
    };
    let (focused, color) = (chrome.focused, chrome.color());
    // Wie in der Liste ist der Titel einer wichtigen Session orange; dahinter die
    // Schnellwahl-Nummer.
    let important = app.is_important(&session.claude_id);
    let name_style = if important {
        Style::default().fg(theme::IMPORTANT)
    } else {
        Style::default()
    };
    let title = vec![Span::styled(
        format!("{}{} ", important_mark(important), app.title_of(id)),
        name_style,
    )];
    let mut plain = Vec::new();
    // Name für ListAgents/SendMessage: weicht ohne `/rename` vom angezeigten Titel ab.
    if let Some(name) = app.peer_name_of(&session.claude_id) {
        plain.push(Span::styled(
            format!("@{name} "),
            Style::default().fg(theme::MUTED),
        ));
    }
    plain.push(Span::styled(
        tag_label(app, &session.claude_id),
        tag_style(),
    ));
    // Wie in der Liste: ohne Arbeit und ohne Rückfrage kein Zustand.
    if session.status != Status::Idle {
        let (label, label_color) = theme::status_label(session.status);
        let (symbol, _) = theme::status_symbol(Some(session.status), clock());
        plain.push(Span::styled("· ", Style::default().fg(color)));
        plain.push(Span::styled(
            format!("{symbol} {label} "),
            Style::default().fg(label_color),
        ));
    }
    let scrolled = session.scroll_offset();
    if scrolled > 0 {
        plain.push(Span::styled(
            format!("· ↑ {scrolled} lines "),
            Style::default().fg(theme::MENU),
        ));
    }
    let mut block = chrome.block(app, title, plain);
    // Rechts oben: Gruppe der Session (wie in der Liste mit ⚑), dahinter die Claude-Code-Version.
    let mut right = Vec::new();
    if let Some(group) = app.group_of.get(&session.claude_id) {
        right.push(Span::styled(
            format!(" {GROUP_ICON} {group} "),
            Style::default().fg(theme::TEXT),
        ));
    }
    if let Some(version) = app.version_of(&session.claude_id) {
        let sep = if right.is_empty() { " " } else { "· " };
        right.push(Span::styled(
            format!("{sep}v{version} "),
            Style::default().fg(theme::MUTED),
        ));
    }
    if !right.is_empty() {
        block = block.title(Line::from(right).right_aligned());
    }
    chrome.render(f, block);
    let (inner, note_row) = app.window_content(id, chrome.view);
    if let (Some(area), Some(note)) = (note_row, app.note_of(&session.claude_id)) {
        let lines = note_lines(note, area.width as usize, area.height as usize);
        f.render_widget(Paragraph::new(lines), area);
    }
    // Bis Claude etwas anzeigt, steht im Fenster, worauf es wartet — sonst wirkt es hängend.
    let waiting_text = if session.is_pending() {
        Some("queued – starts after the previous window".to_string())
    } else {
        session.starting_since().map(|since| {
            let (spinner, _) = theme::status_symbol(Some(session.status), clock());
            format!("{spinner} starting claude … {}s", since.elapsed().as_secs())
        })
    };
    if let Some(text) = waiting_text {
        let line = Line::from(Span::styled(text, Style::default().fg(theme::MUTED)));
        let middle = Rect {
            y: inner.y + inner.height / 2,
            height: inner.height.min(1),
            ..inner
        };
        f.render_widget(Paragraph::new(line).centered(), middle);
        return;
    }
    let parser = session.screen();
    let selection = app
        .selection
        .filter(|s| s.session == id && !s.is_empty())
        .map(|s| s.range());
    f.render_widget(
        TermView::new(parser.screen())
            .show_cursor(focused)
            .selection(selection),
        inner,
    );
}

/// Ohne Sessionliste fehlt deren Hinweiszeile; der Hinweis steht dann unten im Fenster mit Fokus.
fn with_notice<'a>(block: Block<'a>, app: &App, chrome: &Chrome) -> Block<'a> {
    let Some(notice) = app
        .notice
        .as_deref()
        .filter(|_| app.list_hidden && chrome.focused)
    else {
        return block;
    };
    let width = (chrome.rect.width as usize).saturating_sub(4);
    let line = Line::from(Span::styled(
        format!(" {} ", head(notice, width)),
        Style::default().fg(theme::WAITING),
    ));
    // Ohne Rahmen ist die unterste Zeile Inhalt: der Hinweis steht dann rechts in der Kopfzeile.
    if chrome.view.framed() {
        block.title_bottom(line)
    } else {
        block.title(line.right_aligned())
    }
}

/// Fenster mit dem Notizblock: umbrochener Text, Cursor nur mit Fokus, rechts am Rahmen eine
/// Scrollbar, sobald der Text nicht in das Fenster passt.
fn draw_notepad(f: &mut Frame, app: &App, chrome: &Chrome) {
    let (rect, focused) = (chrome.rect, chrome.focused);
    let title = vec![Span::styled(
        format!("{} Notepad ", theme::NOTE_ICON),
        Style::default().fg(theme::NOTE),
    )];
    chrome.render(f, chrome.block(app, title, Vec::new()));
    let text = layout::panel_text(rect, chrome.view.framed());
    if text.is_empty() {
        return;
    }
    let (width, height) = (usize::from(text.width), usize::from(text.height));
    let shown = app.notepad.render(width, height);
    let lines: Vec<Line> = shown.lines.into_iter().map(Line::raw).collect();
    f.render_widget(
        Paragraph::new(lines).style(Style::default().fg(theme::TEXT)),
        text,
    );
    if let Some((row, col)) = shown.cursor.filter(|_| focused) {
        // Am Ende einer vollen Zeile steht der Cursor auf deren letzter Spalte.
        let x = text.x + u16::try_from(col.min(width - 1)).unwrap_or(0);
        let y = text.y + u16::try_from(row).unwrap_or(0);
        f.buffer_mut()[(x, y)].set_style(Style::default().add_modifier(Modifier::REVERSED));
    }
    draw_scrollbar(f, text, shown.total, shown.scroll, height);
}

/// Scrollbar in der Spalte rechts neben der Textfläche `text`, sobald `total` Zeilen nicht in
/// `height` passen.
fn draw_scrollbar(f: &mut Frame, text: Rect, total: usize, scroll: usize, height: usize) {
    if total <= height {
        return;
    }
    let mut state = ScrollbarState::new(total - height + 1)
        .position(scroll)
        .viewport_content_length(height);
    let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(None)
        .thumb_style(Style::default().fg(theme::TEXT));
    let column = Rect {
        width: text.width + 1,
        ..text
    };
    f.render_stateful_widget(bar, column, &mut state);
}

/// Tastenhinweise unten im Rahmen der Todo-Liste (mit Fokus): in der Liste bzw. beim Bearbeiten.
const TODO_HINT: &str = "a add · e edit · space done · shift+x delete · shift+↑↓ move";
const TODO_EDIT_HINT: &str = "enter save · shift+enter new line · esc cancel";

/// Fenster mit der Todo-Liste: je Eintrag Häkchen und umbrochener Text (Folgezeilen eingerückt),
/// erledigte gedämpft und durchgestrichen; der gewählte Eintrag ist hinterlegt.
fn draw_todo(f: &mut Frame, app: &App, chrome: &Chrome) {
    let (rect, focused) = (chrome.rect, chrome.focused);
    let todo = &app.todo;
    let counts = match todo.done_count() {
        0 => format!("({} open) ", todo.open_count()),
        n => format!("({} open · {n} done) ", todo.open_count()),
    };
    let title = vec![
        Span::styled(
            format!("{}Todo ", theme::TODO_ICON),
            Style::default().fg(theme::TODO),
        ),
        Span::styled(counts, Style::default().fg(theme::MUTED)),
    ];
    let mut block = chrome.block(app, title, Vec::new());
    // Ein Hinweis (Fehler o. Ä.) belegt den unteren Rahmen schon.
    let notice_shown = app.notice.is_some() && app.list_hidden;
    if focused && !notice_shown {
        let hint = if todo.is_editing() {
            TODO_EDIT_HINT
        } else {
            TODO_HINT
        };
        let width = usize::from(rect.width).saturating_sub(4);
        block = block.title_bottom(Line::from(Span::styled(
            format!(" {} ", head(hint, width.saturating_sub(2))),
            Style::default().fg(theme::MUTED),
        )));
    }
    chrome.render(f, block);
    let area = layout::panel_text(rect, chrome.view.framed());
    if area.is_empty() {
        return;
    }
    let (width, height) = (usize::from(area.width), usize::from(area.height));
    let shown = todo.render(width, height);
    if shown.lines.is_empty() {
        f.render_widget(
            Paragraph::new("No todos yet. Press a to add one.")
                .style(Style::default().fg(theme::MUTED))
                .wrap(ratatui::widgets::Wrap { trim: true }),
            area,
        );
        return;
    }
    let lines: Vec<Line> = shown
        .lines
        .into_iter()
        .map(|line| todo_row(line, focused, width))
        .collect();
    f.render_widget(Paragraph::new(lines), area);
    if let Some((row, col)) = shown.cursor.filter(|_| focused) {
        let col = (crate::todo::MARK_WIDTH + col).min(width - 1);
        let x = area.x + u16::try_from(col).unwrap_or(0);
        let y = area.y + u16::try_from(row).unwrap_or(0);
        f.buffer_mut()[(x, y)].set_style(Style::default().add_modifier(Modifier::REVERSED));
    }
    draw_scrollbar(f, area, shown.total, shown.scroll, height);
}

/// Eine Bildschirmzeile der Todo-Liste, auf `width` aufgefüllt, damit die Hinterlegung der
/// Auswahl über die ganze Breite reicht.
fn todo_row(line: crate::todo::Line, focused: bool, width: usize) -> Line<'static> {
    let (mark, mark_color) = match line.mark {
        Some(true) => (theme::DONE_ICON, theme::TODO),
        Some(false) => (theme::OPEN_ICON, theme::TEXT),
        None => (" ", theme::TEXT),
    };
    let text_style = if line.done && !line.editing {
        Style::default()
            .fg(theme::MUTED)
            .add_modifier(Modifier::CROSSED_OUT)
    } else {
        Style::default().fg(theme::TEXT)
    };
    let mark_style = Style::default().fg(mark_color);
    let mut row_style = Style::default();
    // Wie in der Sessionliste: blau nur mit Fokus, sonst dezent hinterlegt. Das Eingabefeld bleibt
    // dezent, damit der Cursor erkennbar ist.
    if line.selected {
        if focused && !line.editing {
            row_style = row_style.bg(theme::SELECTED_BG);
        } else {
            row_style = row_style.bg(theme::SELECTED_DIM_BG);
        }
    }
    let used = crate::todo::MARK_WIDTH + unicode_width::UnicodeWidthStr::width(line.text.as_str());
    let padding = " ".repeat(width.saturating_sub(used));
    Line::from(vec![
        Span::styled(format!("{mark} "), mark_style),
        Span::styled(line.text, text_style),
        Span::raw(padding),
    ])
    .style(row_style)
}

/// Tastenhinweis unten im Rahmen der Notizübersicht (mit Fokus).
const NOTES_HINT: &str = "enter open · 1…4 open in window";

/// Fenster mit der Notizübersicht: je Session mit Notiz deren Zeile wie in der Sessionliste
/// (Zustand, Titel in Sessionfarbe, Fensternummer, Zeit), darunter eingerückt die Notiz. Der
/// gewählte Eintrag ist über alle seine Zeilen hinterlegt.
fn draw_notes(f: &mut Frame, app: &App, chrome: &Chrome) {
    let (rect, focused) = (chrome.rect, chrome.focused);
    let items = app.note_items();
    let title = vec![
        Span::styled(
            format!("{} Notes ", theme::NOTES_ICON),
            Style::default().fg(theme::NOTE),
        ),
        Span::styled(
            format!("({}) ", items.len()),
            Style::default().fg(theme::MUTED),
        ),
    ];
    let mut block = chrome.block(app, title, Vec::new());
    let notice_shown = app.notice.is_some() && app.list_hidden;
    if focused && !notice_shown && !items.is_empty() {
        let width = usize::from(rect.width).saturating_sub(4);
        block = block.title_bottom(Line::from(Span::styled(
            format!(" {} ", head(NOTES_HINT, width.saturating_sub(2))),
            Style::default().fg(theme::MUTED),
        )));
    }
    chrome.render(f, block);
    let area = layout::panel_text(rect, chrome.view.framed());
    if area.is_empty() {
        return;
    }
    let (width, height) = (usize::from(area.width), usize::from(area.height));
    if items.is_empty() {
        let hint = format!(
            "No session has a note yet. {} t writes one for the selected session.",
            keys::PREFIX_HINT
        );
        f.render_widget(
            Paragraph::new(hint)
                .style(Style::default().fg(theme::MUTED))
                .wrap(ratatui::widgets::Wrap { trim: true }),
            area,
        );
        return;
    }
    let shown = app.note_list.render(&items, width, height);
    let entry_of = |index: usize| {
        let claude_id = items[index].0;
        list::flatten(&app.groups).find(|e| e.claude_id == claude_id)
    };
    let lines: Vec<Line> = shown
        .rows
        .into_iter()
        .map(|row| {
            let selected = Some(row.item()) == shown.selected;
            let line = match &row {
                notelist::Row::Header(index) => match entry_of(*index) {
                    Some(entry) => entry_line(app, entry, selected, width),
                    None => Line::default(),
                },
                notelist::Row::Note(_, text) => {
                    let used =
                        notelist::INDENT + unicode_width::UnicodeWidthStr::width(text.as_str());
                    Line::from(vec![
                        Span::raw(" ".repeat(notelist::INDENT)),
                        Span::styled(text.clone(), Style::default().fg(theme::TEXT)),
                        Span::raw(" ".repeat(width.saturating_sub(used))),
                    ])
                }
            };
            if selected {
                selected_line(line, focused)
            } else {
                line
            }
        })
        .collect();
    f.render_widget(Paragraph::new(lines), area);
    draw_scrollbar(f, area, shown.total, shown.scroll, height);
}

/// Hinterlegung der ausgewählten Zeile: mit Fokus dunkelblau, sonst dezent.
fn selected_style(focused: bool) -> Style {
    Style::default().bg(if focused {
        theme::SELECTED_BG
    } else {
        theme::SELECTED_DIM_BG
    })
}

/// Ausgewählte Zeile in ihren normalen Farben, über die ganze Breite hinterlegt: mit Fokus
/// dunkelblau, sonst dezent.
fn selected_line(line: Line<'static>, focused: bool) -> Line<'static> {
    let style = selected_style(focused);
    Line::from(
        line.spans
            .into_iter()
            .map(|span| span.patch_style(style))
            .collect::<Vec<_>>(),
    )
    .style(style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_colors_focus_is_reversed_and_dim_selection_underlined() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
        buf[(0, 0)].set_bg(theme::FOCUS);
        buf[(1, 0)].set_bg(theme::SELECTED_DIM_BG);
        buf[(2, 0)].set_bg(theme::HEADER_BG);
        mark_without_colors(&mut buf);
        assert_eq!(buf[(0, 0)].modifier, Modifier::REVERSED);
        assert_eq!(buf[(1, 0)].modifier, Modifier::UNDERLINED);
        assert_eq!(buf[(2, 0)].modifier, Modifier::empty());
        assert!(buf.content.iter().all(|c| c.bg == Color::Reset));
    }

    const WINDOWS: Rect = Rect::new(42, 0, 100, 40);

    #[test]
    fn todo_rows_strike_done_items_and_fill_the_selection() {
        let row = |done, selected| {
            todo_row(
                crate::todo::Line {
                    mark: Some(done),
                    text: "abc".into(),
                    done,
                    selected,
                    editing: false,
                },
                true,
                10,
            )
        };
        let done = row(true, false);
        assert_eq!(done.spans[0].content, format!("{} ", theme::DONE_ICON));
        assert!(done.spans[1]
            .style
            .add_modifier
            .contains(Modifier::CROSSED_OUT));
        let open = row(false, true);
        assert_eq!(open.spans[0].content, format!("{} ", theme::OPEN_ICON));
        assert_eq!(open.style.bg, Some(theme::SELECTED_BG));
        assert_eq!(open.width(), 10, "Hinterlegung über die ganze Breite");
    }

    #[test]
    fn note_editor_fits_over_the_session_list() {
        // Rahmen und je eine Spalte Abstand links und rechts.
        let inner = SIDEBAR_WIDTH as usize - 2 - 2;
        assert!(NOTE_EDITOR_HINT.iter().all(|h| h.chars().count() <= inner));
    }

    #[test]
    fn overlay_is_centered_in_target() {
        let target = Rect::new(42, 0, 50, 20);
        assert_eq!(
            overlay_rect(target, WINDOWS, 20, 10),
            Rect::new(57, 5, 20, 10)
        );
    }

    #[test]
    fn overlay_falls_back_to_windows_area_when_target_too_small() {
        let target = Rect::new(92, 20, 50, 8);
        assert_eq!(
            overlay_rect(target, WINDOWS, 30, 12),
            Rect::new(77, 14, 30, 12)
        );
    }

    #[test]
    fn overlay_is_limited_to_area() {
        assert_eq!(
            overlay_rect(WINDOWS, WINDOWS, 200, 60),
            WINDOWS,
            "Ziel ist schon die ganze Fläche"
        );
        let target = Rect::new(42, 0, 50, 20);
        assert_eq!(
            overlay_rect(target, WINDOWS, 120, 10),
            Rect::new(42, 15, 100, 10),
            "auch die Ausweichfläche ist zu schmal"
        );
    }
}
