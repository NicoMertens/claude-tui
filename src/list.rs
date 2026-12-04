//! Sessionliste: gespeicherte Claude-Sessions und laufende Prozesse, oben eigene Gruppen
//! (alphabetisch), darunter nach Verzeichnis (ebenfalls alphabetisch).

use std::{
    collections::{hash_map::Entry as MapEntry, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{
    claude_store::StoredSession, groups::Assignments, session::Status, windows::SessionId,
};

/// Ein laufender Claude-Prozess in claude-tui.
#[derive(Clone, Debug)]
pub struct Running {
    pub id: SessionId,
    pub claude_id: String,
    pub cwd: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub claude_id: String,
    pub title: String,
    /// Letzte Aktivität laut Protokoll; `None` für eine neue Session ohne Protokoll.
    pub modified: Option<SystemTime>,
    /// Laufender Prozess, falls die Session gerade in claude-tui läuft.
    pub running: Option<SessionId>,
    /// Läuft außerhalb von claude-tui (siehe `external.rs`); Öffnen fragt erst nach.
    pub external: bool,
    /// Session auf einem Client (nur auf dem Server) mit ihrem Zustand dort; `claude_id` ist dann
    /// `<Rechner>/<Claude-ID>`. Sie lässt sich hier nur ansehen, nicht öffnen oder ändern.
    pub remote: Option<Status>,
}

/// Überschrift eines Listenabschnitts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Heading {
    /// Eigene Gruppe (siehe `groups.rs`).
    Group(String),
    /// Arbeitsverzeichnis der nicht gruppierten Sessions.
    Dir(PathBuf),
    /// Client-Rechner mit seinen Sessions (nur auf dem Server, unter den Verzeichnissen): Name und
    /// ob er verbunden ist.
    Node(String, bool),
}

impl Heading {
    /// Dauerhafter Schlüssel (eingeklappte Abschnitte in `state.json`, Cursor auf der Überschrift).
    pub fn key(&self) -> String {
        match self {
            Self::Group(name) => format!("group:{name}"),
            Self::Dir(path) => format!("dir:{}", dir_key(path).display()),
            Self::Node(name, _) => format!("node:{name}"),
        }
    }
}

/// Position des Cursors in der Liste: auf einer Session, einer Überschrift, dem Notizblock, der
/// Todo-Liste oder der Notizübersicht (eigene Zeilen ganz oben, gehören zu keinem Abschnitt).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cursor {
    /// Claude-ID der Session.
    Session(String),
    /// Schlüssel der Überschrift (siehe [`Heading::key`]).
    Heading(String),
    Notepad,
    /// Die Todo-Liste (Zeile unter dem Notizblock).
    Todo,
    /// Die Notizübersicht (Zeile unter der Todo-Liste).
    Notes,
}

/// Eine sichtbare Zeile der Liste.
#[derive(Clone, Copy, Debug)]
pub enum Row<'a> {
    Heading(&'a Group),
    Entry(&'a Entry),
}

impl Row<'_> {
    pub fn cursor(&self) -> Cursor {
        match self {
            Self::Heading(group) => Cursor::Heading(group.heading.key()),
            Self::Entry(entry) => Cursor::Session(entry.claude_id.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub heading: Heading,
    pub entries: Vec<Entry>,
}

pub const NEW_SESSION_TITLE: &str = "new session";

/// Baut die Abschnitte. Reihenfolge: eigene Gruppen (`assigned`) alphabetisch, danach die
/// Verzeichnisse alphabetisch; darin laufende Sessions zuerst (in Startreihenfolge), dann nach
/// letzter Aktivität. `external`: Claude-IDs, die außerhalb von claude-tui laufen.
pub fn build(
    stored: Vec<StoredSession>,
    running: &[Running],
    external: &HashSet<String>,
    assigned: &Assignments,
) -> Vec<Group> {
    let mut entries: Vec<(PathBuf, Entry)> = stored
        .into_iter()
        .map(|s| {
            let running = running.iter().find(|r| r.claude_id == s.id).map(|r| r.id);
            let entry = Entry {
                external: running.is_none() && external.contains(&s.id),
                claude_id: s.id,
                title: s.title,
                modified: Some(s.modified),
                running,
                remote: None,
            };
            (s.cwd, entry)
        })
        .collect();
    for r in running {
        if !entries.iter().any(|(_, e)| e.claude_id == r.claude_id) {
            entries.push((
                r.cwd.clone(),
                Entry {
                    claude_id: r.claude_id.clone(),
                    title: NEW_SESSION_TITLE.to_string(),
                    modified: None,
                    running: Some(r.id),
                    external: false,
                    remote: None,
                },
            ));
        }
    }

    // Schlüssel je Verzeichnis einmal berechnen: die Liste wird oft neu gebaut, und unter Windows
    // kostete jeder Vergleich zwei kleingeschriebene Kopien. Gruppennamen sind schon bereinigt
    // (eine Schreibweise je Gruppe), Verzeichnisse und Gruppen haben getrennte Schlüssel.
    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<Heading, usize> = HashMap::new();
    for (cwd, entry) in entries {
        let (key, heading) = match assigned.get(&entry.claude_id) {
            Some(name) => (Heading::Group(name.clone()), Heading::Group(name.clone())),
            None => (Heading::Dir(dir_key(&cwd)), Heading::Dir(cwd)),
        };
        match index.entry(key) {
            MapEntry::Occupied(slot) => groups[*slot.get()].entries.push(entry),
            MapEntry::Vacant(slot) => {
                slot.insert(groups.len());
                groups.push(Group {
                    heading,
                    entries: vec![entry],
                });
            }
        }
    }
    for group in &mut groups {
        group.entries.sort_by(order);
    }
    groups.sort_by(|a, b| {
        let rank = |h: &Heading| match h {
            Heading::Group(_) => 0,
            Heading::Dir(_) => 1,
            Heading::Node(..) => 2,
        };
        match (&a.heading, &b.heading) {
            (Heading::Group(x), Heading::Group(y)) | (Heading::Node(x, _), Heading::Node(y, _)) => {
                x.to_lowercase().cmp(&y.to_lowercase())
            }
            (Heading::Dir(x), Heading::Dir(y)) => dir_key(x).cmp(&dir_key(y)),
            (x, y) => rank(x).cmp(&rank(y)),
        }
    });
    groups
}

/// Abschnitt eines Client-Rechners mit seinen Sessions (`sessions`: Claude-ID, Titel, Zustand) —
/// gehört unter die Verzeichnisse, also ans Ende der Liste.
pub fn node_group(
    name: &str,
    online: bool,
    sessions: impl Iterator<Item = (String, String, Status)>,
) -> Group {
    Group {
        heading: Heading::Node(name.to_string(), online),
        entries: sessions
            .map(|(id, title, status)| Entry {
                claude_id: format!("{name}/{id}"),
                title,
                modified: None,
                running: None,
                external: false,
                remote: Some(status),
            })
            .collect(),
    }
}

/// Reihenfolge im Abschnitt: laufende zuerst, untereinander in Startreihenfolge (stabil, sonst
/// springen sie bei jeder Ausgabe); danach gespeicherte, jüngste Aktivität zuerst.
fn order(a: &Entry, b: &Entry) -> std::cmp::Ordering {
    match (a.running, b.running) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => b.modified.cmp(&a.modified),
    }
}

/// Vergleichsschlüssel eines Verzeichnisses; unter Windows ohne Groß-/Kleinschreibung.
fn dir_key(path: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

/// Sichtbare Zeilen: jede Überschrift, darunter ihre Sessions, sofern der Abschnitt nicht
/// eingeklappt ist (`collapsed`: Schlüssel nach [`Heading::key`]). Mit Suchbegriff (`search`, nicht
/// leer) bzw. Filter (`keep`) nur die Sessions, die beides erfüllen, unter ihren Überschriften —
/// auch aus eingeklappten Abschnitten; Abschnitte ohne Treffer fallen weg.
pub fn rows<'a>(
    groups: &'a [Group],
    collapsed: &BTreeSet<String>,
    search: Option<&str>,
    keep: Option<&dyn Fn(&Entry) -> bool>,
) -> Vec<Row<'a>> {
    let filtering = search.is_some() || keep.is_some();
    let mut rows = Vec::new();
    for group in groups {
        if filtering {
            let hits: Vec<Row> = group
                .entries
                .iter()
                .filter(|e| search.is_none_or(|query| matches(group, e, query)))
                .filter(|e| keep.is_none_or(|keep| keep(e)))
                .map(Row::Entry)
                .collect();
            if !hits.is_empty() {
                rows.push(Row::Heading(group));
                rows.extend(hits);
            }
        } else {
            rows.push(Row::Heading(group));
            if !collapsed.contains(&group.heading.key()) {
                rows.extend(group.entries.iter().map(Row::Entry));
            }
        }
    }
    rows
}

/// Trifft die Suche die Session? Jedes Wort von `query` muss — ohne Rücksicht auf Groß- und
/// Kleinschreibung — im Titel, im Gruppennamen bzw. Verzeichnis oder in der Claude-ID vorkommen.
pub fn matches(group: &Group, entry: &Entry, query: &str) -> bool {
    let heading = match &group.heading {
        Heading::Group(name) | Heading::Node(name, _) => name.clone(),
        Heading::Dir(path) => path.display().to_string(),
    };
    let text = format!("{} {heading} {}", entry.title, entry.claude_id).to_lowercase();
    query
        .split_whitespace()
        .all(|word| text.contains(&word.to_lowercase()))
}

/// Abschnitt, in dem die Session steht.
pub fn group_with<'a>(groups: &'a [Group], claude_id: &str) -> Option<&'a Group> {
    groups
        .iter()
        .find(|g| g.entries.iter().any(|e| e.claude_id == claude_id))
}

/// Alle Einträge in Anzeigereihenfolge (ohne Gruppenüberschriften).
pub fn flatten(groups: &[Group]) -> impl Iterator<Item = &Entry> {
    groups.iter().flat_map(|g| g.entries.iter())
}

/// Nachfolger für einen verschwundenen Eintrag `gone`: der nächste noch vorhandene Eintrag
/// darunter in der alten Reihenfolge `before`, sonst der nächste darüber.
pub fn successor<'a>(before: &[&'a str], gone: &str, still: &HashSet<&str>) -> Option<&'a str> {
    let index = before.iter().position(|&id| id == gone)?;
    let (above, below) = (&before[..index], &before[index + 1..]);
    below
        .iter()
        .chain(above.iter().rev())
        .find(|id| still.contains(*id))
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn session(id: &str, title: &str) -> Entry {
        Entry {
            claude_id: id.to_string(),
            title: title.to_string(),
            modified: None,
            running: None,
            external: false,
            remote: None,
        }
    }

    #[test]
    fn node_groups_sort_after_directories_and_carry_remote_ids() {
        let mut groups = [
            node_group(
                "vm",
                true,
                [("abc".to_string(), "Tests".to_string(), Status::Working)].into_iter(),
            ),
            Group {
                heading: Heading::Dir(PathBuf::from("z")),
                entries: vec![],
            },
            Group {
                heading: Heading::Group("G".into()),
                entries: vec![],
            },
        ];
        let rank = |h: &Heading| match h {
            Heading::Group(_) => 0,
            Heading::Dir(_) => 1,
            Heading::Node(..) => 2,
        };
        groups.sort_by_key(|g| rank(&g.heading));
        assert!(matches!(groups[2].heading, Heading::Node(..)));
        let entry = &groups[2].entries[0];
        assert_eq!(entry.claude_id, "vm/abc");
        assert_eq!(entry.remote, Some(Status::Working));
        assert_eq!(groups[2].heading.key(), "node:vm");
        assert!(matches(&groups[2], entry, "vm tests"));
    }

    #[test]
    fn search_matches_all_words_in_title_heading_or_id() {
        let group = Group {
            heading: Heading::Group("Kunde A".to_string()),
            entries: vec![],
        };
        let entry = session("3f2a-77", "Fix im API-Client");
        assert!(matches(&group, &entry, "api FIX"));
        assert!(matches(&group, &entry, "kunde client"));
        assert!(matches(&group, &entry, "3f2a"));
        assert!(matches(&group, &entry, ""));
        assert!(!matches(&group, &entry, "api login"));
    }

    #[test]
    fn search_rows_skip_misses_and_ignore_collapsing() {
        let groups = vec![
            Group {
                heading: dir("/a"),
                entries: vec![session("1", "alpha"), session("2", "beta")],
            },
            Group {
                heading: dir("/b"),
                entries: vec![session("3", "gamma")],
            },
        ];
        let collapsed: BTreeSet<String> = [dir("/a").key()].into();
        let cursors = |search| -> Vec<Cursor> {
            rows(&groups, &collapsed, search, None)
                .iter()
                .map(Row::cursor)
                .collect()
        };
        assert_eq!(
            cursors(Some("beta")),
            [
                Cursor::Heading(dir("/a").key()),
                Cursor::Session("2".to_string())
            ]
        );
        assert!(cursors(Some("delta")).is_empty());
        assert_eq!(cursors(None).len(), 3);
    }

    #[test]
    fn filter_keeps_only_matching_sessions_and_combines_with_search() {
        let groups = vec![
            Group {
                heading: dir("/a"),
                entries: vec![session("1", "alpha"), session("2", "beta")],
            },
            Group {
                heading: dir("/b"),
                entries: vec![session("3", "gamma")],
            },
        ];
        let collapsed: BTreeSet<String> = [dir("/a").key()].into();
        let keep = |e: &Entry| e.claude_id != "2";
        let cursors = |search| -> Vec<Cursor> {
            rows(&groups, &collapsed, search, Some(&keep))
                .iter()
                .map(Row::cursor)
                .collect()
        };
        assert_eq!(
            cursors(None),
            [
                Cursor::Heading(dir("/a").key()),
                Cursor::Session("1".to_string()),
                Cursor::Heading(dir("/b").key()),
                Cursor::Session("3".to_string()),
            ]
        );
        assert!(cursors(Some("beta")).is_empty());
    }

    #[test]
    fn successor_prefers_entry_below_then_above() {
        let before = ["a", "b", "c", "d"];
        let still: HashSet<&str> = ["a", "b", "d"].into();
        assert_eq!(successor(&before, "c", &still), Some("d"));
        let still: HashSet<&str> = ["a", "b"].into();
        assert_eq!(successor(&before, "c", &still), Some("b"));
        assert_eq!(successor(&before, "x", &still), None);
        assert_eq!(successor(&before, "c", &HashSet::new()), None);
    }

    fn stored(id: &str, cwd: &str, age_secs: u64) -> StoredSession {
        StoredSession {
            id: id.to_string(),
            cwd: PathBuf::from(cwd),
            title: id.to_uppercase(),
            color: None,
            version: None,
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 - age_secs),
        }
    }

    fn dir(path: &str) -> Heading {
        Heading::Dir(PathBuf::from(path))
    }

    #[test]
    fn directories_alphabetical_sessions_newest_first() {
        let groups = build(
            vec![
                stored("a", "/y", 50),
                stored("b", "/x", 100),
                stored("c", "/y", 5),
            ],
            &[],
            &HashSet::new(),
            &Assignments::new(),
        );
        let dirs: Vec<_> = groups.iter().map(|g| g.heading.clone()).collect();
        assert_eq!(dirs, [dir("/x"), dir("/y")]);
        let ids: Vec<_> = flatten(&groups).map(|e| e.claude_id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
    }

    #[test]
    fn running_sessions_keep_start_order_regardless_of_activity() {
        let running = [
            Running {
                id: 1,
                claude_id: "alt".into(),
                cwd: "/x".into(),
            },
            Running {
                id: 2,
                claude_id: "jung".into(),
                cwd: "/x".into(),
            },
        ];
        let ids = |alt_age, jung_age| {
            let groups = build(
                vec![
                    stored("alt", "/x", alt_age),
                    stored("jung", "/x", jung_age),
                    stored("ruht", "/x", 0),
                ],
                &running,
                &HashSet::new(),
                &Assignments::new(),
            );
            flatten(&groups)
                .map(|e| e.claude_id.clone())
                .collect::<Vec<_>>()
        };
        // Wer zuletzt geschrieben hat, ändert nichts an der Reihenfolge der laufenden.
        assert_eq!(ids(5, 50), ["alt", "jung", "ruht"]);
        assert_eq!(ids(50, 5), ["alt", "jung", "ruht"]);
    }

    #[test]
    fn running_sessions_come_first_and_new_ones_appear() {
        let running = [
            Running {
                id: 1,
                claude_id: "a".into(),
                cwd: "/x".into(),
            },
            Running {
                id: 2,
                claude_id: "neu".into(),
                cwd: "/z".into(),
            },
        ];
        let external = HashSet::from(["a".to_string(), "b".to_string()]);
        let groups = build(
            vec![stored("a", "/x", 500), stored("b", "/y", 1)],
            &running,
            &external,
            &Assignments::new(),
        );
        // Verzeichnisse alphabetisch, auch wenn darin Sessions laufen.
        let dirs: Vec<_> = groups.iter().map(|g| g.heading.clone()).collect();
        assert_eq!(dirs, [dir("/x"), dir("/y"), dir("/z")]);
        let neu = flatten(&groups)
            .find(|e| e.claude_id == "neu")
            .expect("neu");
        assert_eq!(neu.title, NEW_SESSION_TITLE);
        assert_eq!(neu.running, Some(2));
        let a = flatten(&groups).find(|e| e.claude_id == "a").expect("a");
        assert_eq!(a.running, Some(1));
        assert!(!a.external, "läuft in claude-tui, also nicht extern");
        let b = flatten(&groups).find(|e| e.claude_id == "b").expect("b");
        assert!(b.external);
    }

    #[test]
    fn own_groups_come_first_alphabetically_and_leave_their_directory() {
        let assigned = Assignments::from([
            ("b".to_string(), "zeta".to_string()),
            ("c".to_string(), "Alpha".to_string()),
            ("d".to_string(), "Alpha".to_string()),
        ]);
        let groups = build(
            vec![
                stored("a", "/x", 50),
                stored("b", "/x", 1),
                stored("c", "/y", 30),
                stored("d", "/z", 10),
            ],
            &[],
            &HashSet::new(),
            &assigned,
        );
        let headings: Vec<_> = groups.iter().map(|g| g.heading.clone()).collect();
        // /y und /z sind leer geworden und verschwinden; /x behält nur a.
        assert_eq!(
            headings,
            [
                Heading::Group("Alpha".into()),
                Heading::Group("zeta".into()),
                dir("/x")
            ]
        );
        let ids: Vec<_> = flatten(&groups).map(|e| e.claude_id.as_str()).collect();
        assert_eq!(ids, ["d", "c", "b", "a"]);
    }

    #[test]
    fn collapsed_sections_show_only_their_heading() {
        let groups = build(
            vec![stored("a", "/x", 50), stored("b", "/y", 10)],
            &[],
            &HashSet::new(),
            &Assignments::new(),
        );
        let collapsed = BTreeSet::from([dir("/y").key()]);
        let cursors: Vec<_> = rows(&groups, &collapsed, None, None)
            .iter()
            .map(Row::cursor)
            .collect();
        assert_eq!(
            cursors,
            [
                Cursor::Heading(dir("/x").key()),
                Cursor::Session("a".into()),
                Cursor::Heading(dir("/y").key()),
            ]
        );
        assert_eq!(
            group_with(&groups, "b").map(|g| &g.heading),
            Some(&dir("/y"))
        );
    }

    #[test]
    fn heading_keys_separate_groups_from_directories() {
        assert_ne!(Heading::Group("x".into()).key(), dir("x").key());
        if cfg!(windows) {
            assert_eq!(dir(r"C:\Dev").key(), dir(r"c:\dev").key());
        }
    }

    #[test]
    fn new_running_session_can_be_grouped() {
        let running = [Running {
            id: 7,
            claude_id: "neu".into(),
            cwd: "/x".into(),
        }];
        let assigned = Assignments::from([("neu".to_string(), "G".to_string())]);
        let groups = build(Vec::new(), &running, &HashSet::new(), &assigned);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].heading, Heading::Group("G".into()));
    }
}
