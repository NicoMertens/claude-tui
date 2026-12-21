# Architektur

## Bausteine

| Crate | Zweck |
|---|---|
| `ratatui` 0.30 + `crossterm` 0.29 | Oberfläche, Tastatur-, Maus- und Resize-Ereignisse |
| `portable-pty` | echtes Pseudo-Terminal je Session (ConPTY unter Windows) |
| `vt100` 0.18 | Terminal-Emulation: wertet die Ausgabe der Session zu einem Bildschirm aus |
| `serde` + `serde_json`, `uuid` | Claude-Protokolle und `state.json` lesen/schreiben, Session-IDs |
| `snow` 0.10 | Noise-Protokoll für die Verbindung zu anderen Rechnern (nur X25519, ChaCha20-Poly1305, SHA-256) |

**Größe der Binary:** Das Release-Profil optimiert auf Größe (`opt-level = "z"`, `panic = "abort"`,
LTO, gestrippt). Für HTTPS steckt bewusst kein eigener TLS-Stack in der Datei (`rustls` + `ring` +
Mozilla-Zertifikate hätten rund 1,3 MB gekostet): Updates laden über `curl` bzw. das TLS des
Betriebssystems. Ergebnis unter Windows x64: rund 1,75 MB, davon rund 0,45 MB für die Verbindung
zu anderen Rechnern (`snow` samt Kryptografie, MCP-Server). Ein Panic-Hook in
`main.rs` setzt das Terminal auch beim Abbruch zurück.

Den `vt100`-Bildschirm zeichnet das eigene Widget `term_view.rs`, nicht `tui-term`: dessen Version
für ratatui 0.29 hing an `vt100` 0.15, und das verwirft das Attribut *dim* (SGR 2), mit dem Claude
Code z. B. Prompt-Vorschläge grau darstellt. Neuere `vt100` brauchen `unicode-width` ≥ 0.2.1, was
ratatui 0.29 (exakt 0.2.0) ausschließt — daher ratatui 0.30.

## Module (`src/`)

| Datei | Aufgabe |
|---|---|
| `main.rs` | Terminal einrichten/zurücksetzen, Ereignisschleife (16 ms Takt; bis zu 64 anstehende Ereignisse je Bild). Gezeichnet wird nur nach Ereignissen, neuer Ausgabe oder geändertem Zustand (`App::tick` meldet das), sonst alle 120 ms bei Spinnern bzw. jede Sekunde; die Sessionliste baut `App::tick` nur nach Änderungen bzw. sekündlich neu |
| `app.rs` | Zustand: Sessions, Listenauswahl, offenes Menü; verteilt Tasten und führt Menü-Aktionen aus |
| `windows.rs` | welche Session (oder Notizblock, Todo-Liste bzw. Notizübersicht, `Pane`) in welchem Fenster liegt (4 feste Plätze, auch mit Lücken; Tauschen), wo der Fokus ist und ob das Fenster mit Fokus gezoomt ist (endet bei Fokuswechsel, Öffnen, Schließen, Ersetzen) und was im temporären Fenster liegt — ohne PTY testbar. `Spot` nennt den Ort: Fensterplatz oder temporäres Fenster (siehe [Fenster und Inhalte](#fenster-und-inhalte)) |
| `layout.rs` | Fensterrechtecke der belegten Plätze (Spalten 1/3 und 2/4, fehlende Fenster ohne Lücke), sichtbare Fenster bei Zoom und Nachbarsuche für `Ctrl+Pfeil`; Innenfläche eines Fensters, aufgeteilt in Terminal und Notizzeilen (bis 5, höchstens ein Drittel der Höhe; `window_content` — einzige Quelle für Zeichnen, PTY-Größe und Mauszellen); Textfläche von Notizblock, Todo-Liste und Notizübersicht (`panel_text`); Rechteck des temporären Fensters (`temporary`) |
| `menu.rs` | Ctrl+A-Menü je Fokus und Fensterauswahl; Auswahl per Taste oder Pfeil + Enter. `ENTRIES` ist die gemeinsame Tabelle der Menüpunkte (Taste, Beschriftung, Hilfetext) für Menü und Hilfe |
| `help.rs` | Hilfeseite (`Ctrl+A h`): Aufbau, Zustände, alle Tasten, Menüpunkte aus `menu::ENTRIES`, Maus; Umbruch nach Anzeigebreite und Scrollen |
| `dirpick.rs` | Verzeichnisauswahl vor einer neuen Session: Eingabe mit Tab-Ergänzung, zuletzt genutzte |
| `recent.rs` | zuletzt genutzte Startverzeichnisse laden, merken, speichern |
| `closed.rs` | zuletzt geschlossene Fenster laufender Sessions (Ctrl+A v): gleicht die Sessions in Fenstern je Durchlauf der Ereignisschleife ab (`App::track_closed`), damit jeder Weg des Schließens erfasst ist |
| `claude_store.rs` | liest `~/.claude/projects/*/*.jsonl` inkrementell: Arbeitsverzeichnis, Titel, `/color` (`agent-color`) und Version je Claude-Session; ein Farbwechsel setzt in `App::follow_colors` das Wichtig-Kennzeichen; Lesestand als `sessions-cache.json`, beim Start im Hintergrund nachgelesen |
| `list.rs` | baut die Sessionliste aus gespeicherten Sessions und laufenden Prozessen: eigene Gruppen alphabetisch oben, die übrigen nach Verzeichnis (ebenfalls alphabetisch, Sessions darin zeitlich); sichtbare Zeilen (Überschriften und, sofern nicht eingeklappt, Sessions) und der Listen-Cursor, der auf einer Session oder einer Überschrift steht |
| `groups.rs` | eigene Gruppen: Claude-ID → Gruppenname, Namen bereinigen (eine Schreibweise je Gruppe), zuletzt verwendete Gruppen |
| `grouppick.rs` | Gruppen-Dialog (`Ctrl+A g`): Eingabe eines neuen Namens, Auswahl aus „None“ und vorhandenen bzw. zuletzt verwendeten Gruppen |
| `textbuf.rs` | Text mit Cursor für Notiz-Editor, Notizblock und Todo-Liste: Einfügen, Löschen, Cursor links/rechts, Bereinigen eingefügten Texts (AltGr-Regel wie bei der Session) |
| `noteedit.rs` | Notiz-Editor (`Ctrl+A t`): mehrzeiliger Text mit Cursor; Enter speichert, leerer Text oder `Ctrl+D` entfernt die Notiz |
| `notepad.rs` | Notizblock (`Ctrl+A p`): Umbruch nach Anzeigebreite an Wortgrenzen, Cursor nach Bildschirmzeilen (am Umbruch steht er am Anfang der nächsten); in der Sessionliste die eigene erste Zeile `list::Cursor::Notepad` mit der Zeilenzahl, Scrollen mit dem Cursor bzw. Mausrad; speichert `notepad.txt` über `filesync.rs` |
| `todo.rs` | Todo-Liste (`Ctrl+A d`): Einträge in eigener Reihenfolge (Abhaken lässt sie stehen, Verschieben um eine Stelle), Auswahl, Eingabefeld direkt in der Liste (Regeln des Notiz-Editors); eine gemeinsame Zeilenaufteilung (`layout`, Umbruch aus `notepad::wrap` mit hängendem Einzug) für Zeichnen, Scrollen und Klicks; Zeile `list::Cursor::Todo` mit der Zahl offener Einträge; speichert `todo.json` über `filesync.rs`, nie mit einem eben angelegten leeren Eintrag, und liest nichts neu, solange bearbeitet wird |
| `notelist.rs` | Notizübersicht (`Ctrl+A m`): Auswahl (als Claude-ID, weil sich die Liste laufend neu ordnet; verschwindet die Notiz, gilt die Stelle) und Scrollen über den Notizen aus `App::notes` in der Reihenfolge der Sessionliste; eine gemeinsame Zeilenaufteilung (`layout`: Kopfzeile, Notiz mit Umbruch aus `notepad::wrap`) für Zeichnen, Scrollen und Klicks. `Enter`, `1`–`4` und Doppelklick liefern `Open`, das `App` wie eine Listenzeile öffnet (`open_entry`); Zeile `list::Cursor::Notes` mit der Zahl der Sessions mit Notiz. Speichert nichts Eigenes außer seinem Fensterplatz |
| `filesync.rs` | gemeinsame Datei im Konfigurationsordner (Notizblock, Todo-Liste): speichert spätestens eine Sekunde nach der ersten Änderung, liest neu, wenn eine andere Instanz sie geändert hat (nur ohne Ungespeichertes), und überschreibt sie nie, wenn sie sich nicht lesen ließ |
| `external.rs` | erkennt Sessions, die außerhalb von claude-tui laufen (`~/.claude/sessions`, Prozessliste, Rückfall-Heuristik), und Sessions, die Claude Code als Hintergrund-Job mit neuer ID weiterführt (`parkedJobId` → `jobId`); liefert außerdem je laufender Session ihren Namen für andere Sessions (`name`, Anzeige als `@name` in der Fensterleiste); claude-tui übernimmt dann die neue ID samt Nummer, Gruppe, Notiz und eigenem Titel und blendet das alte Protokoll aus (`state.json`, `superseded`) |
| `state.rs` | Fensterlayout (Claude-ID je Fensterplatz, Fokus, Sessionliste ausgeblendet, Filter „nur aktive“, Schnellwahl-Nummern, Gruppen und zuletzt verwendete Gruppen, eingeklappte Abschnitte, wichtige Sessions, zuletzt gesehene `/color`-Farben, Notizen, eigene Titel, Fenster von Notizblock, Todo-Liste und Notizübersicht) als `state.json` für den Neustart |
| `tags.rs` | Schnellwahl-Nummern 1–9 → Claude-ID: vergeben, umhängen, entfernen (`Alt+Zahl` / `Ctrl+Zahl`) |
| `paths.rs` | Konfigurationsordner von claude-tui (unter Unix `0700`) und Datenordner von Claude Code; atomares Schreiben dorthin (temporäre Datei, dann umbenennen) |
| `session.rs` | eine Session: PTY öffnen, Prozess sofort oder später starten (Startreihe beim Wiederherstellen), Lese-Thread, Statuserkennung (Hooks, sonst Heuristik), Schreiben, Resize |
| `trace.rs` | Zeitmessung bei `CLAUDE_TUI_TRACE=1`: Zeilen mit Unix-ms und PID nach `trace.log` (App und Hook-Prozesse) |
| `hooks.rs` | Claude-Code-Hooks: `--settings`-Datei erzeugen (HTTP-Hooks, sonst Befehls-Hooks), Event → Zustand → Statusdatei, Statusdateien lesen und aufräumen |
| `hook_server.rs` | HTTP-Server auf `127.0.0.1` für die Hook-Meldungen (eine Anfrage je Event, Token im Pfad) und die Werkzeug-Aufrufe des MCP-Servers (`/api/<Token>`, Antwort als JSON) |
| `mcp.rs` | `claude-tui mcp`: MCP-Server über stdin/stdout, den Claude Code je Session startet; reicht Werkzeugliste und Aufrufe per HTTP an die laufende claude-tui weiter, zerlegt `wait_message` in Abschnitte von 20 s und fragt Aufrufe mit `pending` über `poll` nach (mit Fortschrittsmeldungen, damit Claude Code lange Aufrufe nicht abbricht) |
| `remote/config.rs` | `remote.json` (Rolle, Port, Server, Name, erlaubte Verzeichnisse, Höchstzahl Sessions), eigener Schlüssel (`remote-key.json`), gekoppelte Rechner (`remote-peers.json`), Kopplungscode |
| `remote/wire.rs` | Noise-Handshake `XX_25519_ChaChaPoly_SHA256` über TCP, Rahmen mit Längenpräfix; eine Nachricht darf mehrere Noise-Rahmen umfassen (bis 4 MiB) |
| `remote/proto.rs` | Nachrichten zwischen Server und Client (JSON): Hello, Kopplung, `Reliable` mit Quittung, `Data` ohne; Inhalte Start (mit Modell und Berechtigungsmodus), Nachricht, Stop, Sessionliste mit Angaben zum Client, Dateien, Ordnerliste, Ordnerabgleich; Dateistücke binär |
| `remote/link.rs` | Verbindungen: Server nimmt an und fragt bei Unbekannten nach der Kopplung, Client verbindet sich mit wachsendem Abstand neu; Ping alle 20 s; Warteschlange `remote-outbox.json` für quittierte Nachrichten, Doppeltes wird verworfen |
| `remote/files.rs` | Dateien in Teilstücken von 256 KiB: Pfade der Gegenseite auf den Arbeitsordner beschränken, in eine Teil-Datei schreiben und erst nach Prüfung von Größe und SHA-256 umbenennen; Ordnerabgleich (Liste, Ausschlüsse, Vergleich, Ziel mit Ergebnis) |
| `remote/progress.rs` | Fortschritt einer Übertragung: Zähler für Dateien und Bytes, Text mit Tempo und Restzeit für Statusleiste und `poll` |
| `dispatch/config.rs` | `dispatch.json`: Port, Pools, Arten von Läufen (Pool, Erkennungsmuster, Schwellen), Clients, Fristen |
| `dispatch/broker.rs` | Entscheidung lokal / Client / warten, Zusagen mit Ablauf (Herzschlag oder PID), gemessene Läufe je Wurzelprozess, Warteschlange je Pool, Status |
| `dispatch/load.rs` | Lastmessung alle 10 s: Prozesse mit Eltern-PID, CPU-Zeit und Kommandozeile (Windows: ein dauerhaftes PowerShell, sonst `ps`), Anteil je Prozess und Gesamtauslastung |
| `dispatch/server.rs` | Dispatcher in der App: HTTP auf festem Port (über `hook_server::serve`), liest `dispatch.json` bei Änderung neu, bekommt die Clients von `app/remote.rs` |
| `dispatch/client.rs` | `claude-tui dispatch …` und die MCP-Werkzeuge `dispatch_*`: Anfrage, Warten mit Ticket, Rückfall „lokal“ ohne Dispatcher |
| `remote/api.rs` | Brücke vom HTTP-Thread zur App: Aufruf in einen Kanal, Antwort abwarten (höchstens 60 s) |
| `app/remote.rs` | Remote-Zustand der App: Werkzeuge je Rolle ausführen, Sessions auf dem Client starten, Nachrichten in `remote-state.json` puffern und in die fertige Session eintippen, Sessionliste an den Server melden, Kopplungsabfrage |
| `remotepick.rs` | Dialog `Ctrl+A l` in Ansichten: Rolle wählen, Details (Port bzw. Server und Port), bei laufender Verbindung Status mit Beenden, Neu-Einrichten und Entfernen gekoppelter Rechner |
| `waiting.rs` | Hinweis auf wartende Sessions: Wechsel auf „wartet“ erkennen (außer im Fenster mit Fokus), `CLAUDE_TUI_NO_BELL` |
| `keys.rs` | Tastendruck → xterm-Bytefolge (inkl. Application-Cursor-Mode und AltGr), `Ctrl+Pfeil` als Fokuswechsel, `Alt`/`Ctrl+Zahl` als Schnellwahl |
| `ui.rs` | Zeichnen: Statusleiste in der untersten Zeile über die ganze Breite (immer da, damit sich die Fenstergröße nicht mit den Meldungen ändert), Sessionliste (ausblendbar, dann Fenster in voller Breite), Fenster ohne Rahmen mit Kopfzeile (Nummer, Zustand, Fokus) und Trennlinie, nur das temporäre mit Rahmen, Menü als blaues Overlay mittig über dem Bereich mit dem Fokus (Fenster oder Sessionliste) |
| `selection.rs` | eigene Mausmarkierung im Fenster (wenn das Programm die Maus nicht selbst will oder mit Alt), Wort per Doppelklick, Text für die Zwischenablage (`arboard`) |
| `mouse.rs` | Mausereignisse im xterm-Protokoll (SGR, UTF-8, klassisch) für Programme, die die Maus einschalten — Claude Code markiert und kopiert dann selbst |
| `install.rs` | `install` / `uninstall`: Binary an festen Ort, Benutzer-PATH (Windows über PowerShell/Registry) |
| `update.rs` | Update über GitHub-Releases: tägliche Prüfung im Hintergrund, SHA-256 (`sha2`), Austausch der laufenden Datei (`self-replace`; die neue Binary wird neben der laufenden unter Zufallsnamen abgelegt, nicht im gemeinsamen Temp-Ordner) |
| `http.rs` | HTTPS-Abrufe ohne eigenen TLS-Stack: `curl` des Systems, Rückfall auf `ureq` mit System-TLS (nur Windows/macOS) |
| `term_view.rs` | zeichnet einen `vt100`-Bildschirm (Farben, fett, *dim*, kursiv, unterstrichen, invers, Cursor) |
| `theme.rs` | Farben (Claude-Orange `#D97757` auf dunklem Grund) und Status-Beschriftungen |

## Datenfluss

1. `Session::spawn` öffnet ein PTY und startet den Befehl mit `--session-id <neue UUID>` bzw.
   `--resume <ID>`; so ist jeder Prozess einer Claude-Session zugeordnet. Dazu kommen
   `--settings <Konfigurationsordner>/hooks-<PID>.json` (siehe [Hooks](#hooks)) und die
   Umgebungsvariable `CLAUDE_TUI_SESSION=<ID>`. `Windows::place` legt ihn
   in ein Fenster, `state.rs` speichert das Layout nach jeder Änderung.
2. Ein Lese-Thread je Session schreibt die Ausgabe in einen `vt100::Parser` (hinter `Mutex`) und
   merkt sich den Zeitpunkt der letzten Ausgabe.
3. Die Hauptschleife fragt bei jedem Takt den Status ab, zeichnet und leitet Tastendrücke als
   Bytes an das PTY der Session im Fenster mit Fokus weiter. Unter Windows kann crossterm kein
   Bracketed Paste, eingefügter Text kommt dort als Tastendrücke an. `main.rs` wartet nach jedem
   Zeichen kurz (10 ms) auf ein weiteres. Kommen mindestens zwei ohne Pause, ist es eingefügter
   Text, wenn eine Session, die Todo-Liste oder die Notizübersicht den Fokus hat (sonst nur, wenn auf ein Enter noch
   Text folgt). Dann sammelt `main.rs`, bis 50 ms Ruhe ist, und gibt alles als einen Text weiter
   (mit Bracketed-Paste-Rahmen, wenn die Session ihn verlangt). So schickt Claude weder nach der
   ersten Zeile noch bei einem Enter am Ende ab. Die Konsole liefert lange Texte stückweise, auch
   mitten in einer Zeile; entschiede jedes Stück für sich, käme der Anfang als Tippen und der Rest
   als eigener Block an. Mausbewegungen unterbrechen das Sammeln nicht, und was bis 150 ms nach
   eingefügtem Text kommt, gehört noch dazu. Beendete Prozesse verlieren ihr Fenster; die Claude-Session bleibt in der Liste. Alle 2 s liest
   `claude_store` neue Protokollzeilen (nur das seit dem letzten Lesen Angehängte). Wechselt eine
   Session dabei auf „wartet“, setzt `App::tick` einen Hinweis und `ring_bell`; `main.rs` schreibt
   das BEL nach dem Zeichnen direkt über das Terminal-Backend.
4. Nach jeder Layout-Änderung und bei Resize bekommt jeder sichtbare Inhalt die Maße seines
   Fensters. Sessions im Hintergrund behalten ihre letzte Größe; sie wird erst beim Anzeigen angepasst.

## Fenster und Inhalte

Zwei unabhängige Achsen: **wo** etwas liegt (`windows::Spot` — einer der vier Fensterplätze oder
das temporäre Fenster, dazu Fokus und Zoom) und **was** es zeigt (`windows::Pane` — Session,
Notizblock, Todo-Liste, Notizübersicht). Jeder Inhalt passt in jede Art Fenster.

- `App::views` liefert die sichtbaren Fenster von unten nach oben als `View` (Ort, Inhalt,
  Rechteck): die Plätze (beim Zoom nur der gezoomte über die ganze Fensterfläche), darüber das
  temporäre Fenster aus `layout::temporary`. Zeichnen, Größen und Maus (oberstes Fenster zuerst,
  `view_at`) gehen alle darüber; nur die Nachbarsuche für `Ctrl+Pfeil` nimmt das ungezoomte Layout.
- `Windows::input_pane` ist der Inhalt, der Tasten und Einfügen bekommt: der des temporären
  Fensters, solange es offen ist, sonst der des Fensters mit Fokus. Das temporäre Fenster belegt
  keinen Platz und zeigt nie, was schon in einem Fenster liegt (dann bekommt dieses den Fokus);
  jeder Fokuswechsel schließt es, Fokus und Zoom darunter bleiben sonst unverändert.
- Was von der Art des Fensters abhängt (Kennung `[n]` bzw. „temporary“, Kopfzeile oder Rahmen, Fokus, „zoomed“,
  Hinweiszeile), baut `ui::Chrome`; die Inhalte liefern nur Titel und Inhalt.
- Je Belang gibt es genau eine Stelle, die nach dem Inhalt verzweigt — erschöpfend, ohne `_`:
  Zeichnen (`ui::draw_windows`), Taste (`App::pane_key`), Einfügen (`on_paste`,
  `takes_bursts_as_paste`), Maus (`panel_mouse` bzw. die Session-Wege), Inhaltsfläche
  (`content_rect`), Größe (`pane_resize`), Name (`pane_title`). Ein neuer Inhalt ist eine neue
  `Pane`-Variante plus je ein Zweig dort — der Compiler zählt die Stellen auf —, dazu seine
  Listenzeile (`list::Cursor`, zugeordnet in `App::cursor_pane`), ggf. sein Menüpunkt und sein
  Platz in `state.json`. Am Fenstercode ändert sich nichts.

## Statuserkennung

- **beendet:** Lese-Thread am Ende *oder* `child.try_wait()` liefert einen Exit-Status. Beides, weil
  unter ConPTY der Lesekanal nach Prozessende nicht zuverlässig schließt.
- Sonst gilt die letzte **Hook-Meldung** (siehe unten). Liegt (noch) keine vor, z. B. bei einem
  eigenen Befehl ohne Hook-Unterstützung, entscheidet die **Heuristik**:
  - **arbeitet:** letzte Ausgabe jünger als 1,5 s.
  - **wartet auf dich:** sonst, wenn der sichtbare Bildschirm eine Rückfrage-Markierung enthält
    (`session.rs`, `waits_for_decision`).
  - **bereit:** alles andere. Die Oberfläche zeigt dafür keinen Zustand.
- Hooks melden nicht jeden Übergang: Nach einer beantworteten Rückfrage kommt die nächste Meldung
  erst mit dem Ende des Tools, ein per `Esc` abgebrochener Lauf meldet kein `Stop`. Gab es nach
  „wartet“ oder „arbeitet“ eine Eingabe in die Session, entscheidet deshalb bis zur nächsten
  Meldung wieder die Heuristik (`session.rs`, `resolve`). Nach „bereit“ nicht — das Echo beim
  Tippen soll nicht als „arbeitet“ gelten.

## Hooks

claude-tui gibt jedem gestarteten Claude-Prozess per `--settings <Datei>` eigene Hooks mit. Laut
[CLI-Referenz](https://code.claude.com/docs/en/cli-reference) überschreibt `--settings` nur die
gesetzten Schlüssel für diese Session; die `~/.claude/settings.json` des Nutzers wird nicht
angefasst. Hook-Einträge mehrerer Ebenen werden zusammengeführt
([Hooks](https://code.claude.com/docs/en/hooks)), eigene Hooks des Nutzers laufen also weiter.

Die Datei `hooks-<PID>.json` im Konfigurationsordner gehört zu genau einem laufenden claude-tui (sie
enthält die URL seines Hook-Servers). Sie wird beim ersten Session-Start geschrieben — über eine
temporäre Datei und Umbenennen, damit ein startendes Claude nie eine halbe Datei liest — und beim
Beenden gelöscht. Reste abgebrochener Läufe und die gemeinsame `hooks.json` älterer Versionen räumt
`hooks::purge_stale` nach sieben Tagen ohne Änderung weg.

**HTTP-Hooks (Normalfall).** Beim Start öffnet claude-tui einen kleinen HTTP-Server auf
`127.0.0.1:<freier Port>` (`hook_server.rs`). Jeder Eintrag ist ein Hook vom Typ `http`:
Claude schickt das Event-JSON per `POST` an `http://127.0.0.1:<Port>/hook/<Token>`. Das Token ist
je Lauf zufällig, damit andere Programme keine Zustände unterschieben. Die Session-ID kommt im
Header `X-Claude-Tui-Session` aus `${CLAUDE_TUI_SESSION}` (per `allowedEnvVars` freigegeben). Der
Server antwortet sofort mit leerem `200` — für Claude „Erfolg, keine Anweisungen“. HTTP-Hooks
laufen synchron, aber eine Anfrage an localhost dauert Millisekunden. Läuft claude-tui nicht mehr,
scheitert die Verbindung sofort, und Claude macht weiter. Damit ein Firmen-Proxy die Anfragen nicht
abfängt, ergänzt claude-tui `NO_PROXY` der Claude-Prozesse um `127.0.0.1,localhost`.

Der Grund: Befehls-Hooks starten je Event einen Prozess. Auf einem Rechner, dessen Virenscanner
die unsignierte `claude-tui.exe` bei **jedem** Start prüft, kostete das 3–4 s pro Event — beim
Absenden jeder Nachricht und vor und nach jedem Werkzeug. Selbst `async` half nicht, weil schon das
Anlegen des Prozesses Claude aufhält.

`SessionStart` unterstützt laut [Hooks-Doku](https://code.claude.com/docs/en/hooks) nur
Befehls- und MCP-Hooks (mit 2.1.322 geprüft: der HTTP-Hook lief nicht). Für dieses Event trägt
claude-tui deshalb einen Befehls-Hook ein, der das `curl` des Systems startet (unter Windows fest
`%SystemRoot%\System32\curl.exe`, signiert, vom Virenscanner nicht bei jedem Start ausgebremst):
Es schickt das Event-JSON von stdin an denselben Server, die Session-ID setzt curl über
`--variable %CLAUDE_TUI_SESSION` und `--expand-header` (ab curl 8.3) in den Header.

Die Einstellungsdatei setzt außerdem **`disableAgentView: true`**. Mit Agent View verlegt Claude
Code eine Session bei `/resume` oder `←` in einen Hintergrund-Job und hängt das Fenster nur noch
daran; ein angehängtes Terminal meldet laut [Agent-View-Doku](https://code.claude.com/docs/en/agent-view)
nichts nach außen, welche Session es zeigt, lässt sich also nicht verlässlich verfolgen. Ohne Agent
View wechselt `/resume` im selben Prozess, und die Hooks melden den Wechsel. Gilt nur für Sessions,
die claude-tui startet; die eigene `~/.claude/settings.json` bleibt unberührt.

**Befehls-Hooks (Rückfall),** wenn sich kein Port öffnen lässt: **Exec-Form** (`command` = Pfad der
eigenen Binary aus `std::env::current_exe()`, `args` = `["hook", "<Event>"]`), Claude startet die
Binary direkt ohne Shell. Sie laufen **asynchron** (`"async": true`) mit 30 s Timeout; eine
verspätete Meldung kann dabei eine neuere überschreiben. `claude-tui hook <Event>` liest das
Hook-JSON von stdin, gibt nie etwas aus (bei `SessionStart`/`UserPromptSubmit` landete Ausgabe in
Claudes Kontext) und endet immer mit Exit-Code 0.

Der Hook-Server läuft im Prozess der App und legt den Zustand im Speicher ab
(`hooks::receive`); er gilt beim nächsten Durchlauf der Hauptschleife. Die Befehls-Hooks sind
eigene Prozesse und schreiben `<Zustand> <Unix-ms>` nach `<Konfigurationsordner>/status/<ID>`
(erst temporäre Datei, dann umbenennen). Als `<ID>` dient `CLAUDE_TUI_SESSION`, sonst `session_id`
aus dem JSON — die Umgebungsvariable bleibt gleich, wenn Claude im selben Prozess die Session
wechselt (`/clear`, `/resume`).

**Sessionwechsel im Prozess.** Lädt Claude mit `/resume` eine andere Session oder beginnt mit
`/clear` eine neue, melden die Hooks weiter unter der Start-ID; die aktuelle Session steht in
`session_id` im Event-JSON. Hauptsignal ist der weitergeleitete `SessionStart` mit `source`
`resume`, `clear` oder `fork` (`/branch`): er nennt die geladene Session direkt. Rückfall:
`hooks::note_switch` merkt sich ein `SessionEnd` mit `reason` `resume` oder `clear` und wertet das
nächste Event mit anderer (gültiger) `session_id` als Wechsel.
Ohne vorheriges `SessionEnd` zählt eine andere ID nicht: Auch die Hooks einer von Claude in den
Hintergrund verlegten Session (siehe [Extern laufende Sessions](#extern-laufende-sessions)) kommen
unter der Start-ID an. `App::follow_switch` führt Fenster und Liste dann unter der neuen ID; die
alte bleibt als gespeicherte Session in der Liste. Schnellwahl-Nummer, Gruppe und Notiz wandern nur bei
`/clear` mit (dieselbe Arbeit), bei `/resume` bleiben sie bei der alten Session. Das nächste Event ist in der Regel der
weitergeleitete `SessionStart` des Wechsels selbst. Läuft die neue Session schon in einem anderen Fenster von claude-tui, wird der
Wechsel ignoriert.

| Event | Zustand |
|---|---|
| `SessionStart` (über `curl`), `Stop`, `StopFailure`, `Notification` mit `idle_prompt` | bereit |
| `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PostToolUseFailure`, `PreCompact` | arbeitet |
| `PermissionRequest` (sofort beim Freigabedialog), `Notification` mit `permission_prompt` / `elicitation_dialog` (erst nach ca. 6 s ohne Eingabe) | wartet auf dich |
| `SessionEnd` | Meldung verwerfen |

Ohne Meldung im Speicher liest die App die Statusdatei je Session alle 250 ms. Vor dem Start einer
Session und beim Beenden ihres Prozesses werden Meldung und Statusdatei verworfen; Dateien, die
älter als 7 Tage sind, räumt der Programmstart weg.

Unter Windows übergibt claude-tui den Befehl wortweise an `cmd.exe /C`: `portable-pty` quotet
Argumente nach den C-Runtime-Regeln (`\"`), die `cmd.exe` nicht versteht. So bekommt nur der
`--settings`-Pfad (bei Leerzeichen) äußere Anführungszeichen. Unter Linux/macOS wird er für
`sh -c` in einfache Anführungszeichen gesetzt.

## Extern laufende Sessions

Wird eine Session, die schon in einem anderen Terminal läuft, mit `--resume` ein zweites Mal
gestartet, schreiben zwei Prozesse in dasselbe Protokoll. `external.rs` erkennt solche Sessions:

1. **`~/.claude/sessions/<PID>.json`** (bzw. unter `$CLAUDE_CONFIG_DIR`): Claude Code legt die
   Datei je laufendem Prozess an — auch ohne `--resume` in der Kommandozeile — mit `pid` und
   `sessionId`, und entfernt sie beim Beenden. Weil ein abgestürzter Prozess sie liegen lassen kann,
   zählt sie nur, solange die PID noch läuft: Windows über `%SystemRoot%\System32\tasklist.exe`
   (fester Pfad wie bei `curl`), Linux über `/proc/<PID>`, sonst `ps -A -o pid=`. Keine neue
   Abhängigkeit (`sysinfo` o. Ä. hätte die Binary deutlich vergrößert; Windows-API direkt ginge nur
   mit `unsafe`).
   Hintergrund-Sessions (`"kind":"bg"`) haben zusätzlich eine `jobId`; `external::Claimed` hält
   sie je Session-ID fest.
2. **Rückfall** für Versionen ohne diese Datei: Protokoll seit dem Start von claude-tui und in den
   letzten 10 s geändert (`RECENT_WRITE`).

In beiden Fällen zählen Sessions nicht, die in claude-tui laufen oder dort vor weniger als 30 s
endeten (`ENDED_GRACE` in `app.rs`) — deren Datei und letzte Schreibzugriffe stammen von claude-tui
selbst. Ein Hintergrund-Thread liest das Verzeichnis alle 2 s; `tasklist` (unter Windows knapp 1 s)
läuft nur, wenn sich die PIDs geändert haben, sonst alle 20 s. Die Hauptschleife holt das Ergebnis
per Kanal ab und verrechnet es beim Neuaufbau der Liste (`list::Entry::external`). Öffnen einer
solchen Session (`Enter`, `1`–`4`) geht erst über `Menu::confirm_open` (Vorauswahl „No“); beim
Wiederherstellen aus `state.json` prüft `external::claimed_now` einmal synchron (die Prozessliste nur,
wenn eine der Sessions in einer Datei steht) und überspringt solche Sessions.

Ausnahme Hintergrund-Sessions: `claude --resume` lehnt sie ab, solange sie laufen. Mit bekannter
`jobId` startet `App::spawn` deshalb `claude attach <jobId>` (`Launch::Attach`, ohne `--settings`,
denn der Hintergrundprozess läuft mit seinen eigenen Einstellungen; Hook-Status gibt es dafür nicht,
es gilt die Heuristik). Das ist keine zweite Instanz — die Rückfrage entfällt, und beim
Wiederherstellen wird verbunden statt übersprungen.

Grenzen: Eine PID, die nach einem Absturz an einen anderen Prozess vergeben wurde, hält eine
liegengebliebene Datei am Leben (nur eine überflüssige Rückfrage). Ohne Datei (alte
Versionen) wird eine untätige externe Session nicht erkannt.

## Andere Rechner

Bedienung siehe [Bedienung](bedienung.md#andere-rechner-remote). Ablauf:

1. **Verbindung:** Der Client baut eine TCP-Verbindung zum Server auf, beide führen den
   Noise-Handshake `XX` aus und kennen danach den statischen Schlüssel der Gegenseite. Ein
   unbekannter Client bekommt `Pending` mit einem Code aus SHA-256 beider Schlüssel; der Server
   koppelt erst nach Bestätigung im Menü. Der Client vertraut dem ersten Server, dem er begegnet
   (danach nur noch diesem Schlüssel). Reines TCP statt WebSocket: beide Seiten sind claude-tui,
   kein Browser und kein Proxy dazwischen.
2. **Werkzeuge:** Jede Session startet mit `--mcp-config mcp-<PID>.json` (immer als letztes
   Argument, weil Claude Code dort mehrere Werte annimmt) und der Freigabe `mcp__claude-tui` in
   der `--settings`-Datei. Der MCP-Prozess erbt `CLAUDE_TUI_SESSION` und schickt jeden Aufruf mit
   dieser Kennung an `/api/<Token>`; der Token liegt nur in der Konfigurationsdatei.
3. **Start:** `session_start` schickt `Start` an den Client. Der startet eine neue Session im
   genannten Verzeichnis (sofern erlaubt und unter der Höchstzahl), legt sie in ein freies Fenster,
   merkt sich die auftraggebende Session (`origin`) und stellt den Auftrag als erste Nachricht zu.
   Bis dahin liegt er als Nachricht ohne Absender vorn im Postfach. Wechselt die Session in der
   Zeit nach „waiting“ (je Bildschirmstand einmal) oder endet sie, schickt der Client der
   auftraggebenden Session ein `Deliver` mit den letzten 15 Bildschirmzeilen
   (`report_stuck_starts`); beim Ende verwirft er den Auftrag. Endet sie nach dem Auftrag mit dem
   Zustand „exited“, meldet er das genauso; ein `Stop` des Servers entfernt den Prozess ohne diesen
   Zustand und bleibt still. `Resume` setzt eine beendete Session mit `--resume` fort (Antwort
   `Started`), `Interrupt` schickt ihr `Esc` (Antwort `Stopped`) — beides nur für Sessions dieses
   Servers.
4. **Nachrichten:** `Deliver` geht als `Reliable` (quittiert, bei Abbruch erneut gesendet). Beim
   Empfänger landet sie im Postfach der Session; eingetippt wird sie, wenn der Hook die Session als
   fertig meldet und seit 3 s keine Taste kam (Text einfügen, `Enter` 400 ms später). Über
   `wait_message` oder `inbox` herausgegebene Nachrichten bleiben vorgemerkt, bis der MCP-Server
   ihren Empfang mit `ack` bestätigt — erst nachdem die Antwort bei Claude Code ist und nur, wenn
   der Aufruf nicht abgebrochen wurde; ohne Bestätigung kommen sie nach 30 s zurück ins Postfach.
   Bricht die lokale Verbindung ab (Windows meldet dann z. B. `os error 10054`), wiederholt der
   MCP-Server Warten und Nachfragen einige Male, statt den Aufruf scheitern zu lassen. Die
   Sessionliste des Clients geht als `Data` (ohne Quittung) bei jeder Änderung und in festen Abständen an den Server.
5. **Dateien:** `FilePut`/`FileGet`, dann `FileOpen`, `FileChunk` …, `FileClose` mit der
   SHA-256 (die Quelle liest die Datei so nur einmal); die Teilstücke gehen als `Data` mit
   Gegendruck (höchstens 16 unterwegs), das Ergebnis meldet `FileResult`. `FileChunk` ist als
   einzige Nachricht binär (Kennbyte `1`, `req`, `reply`, rohe Bytes) — JSON beginnt nie mit
   diesem Byte, Base64 kostete ein Drittel mehr. Lange Aufrufe beantwortet die App mit `pending`,
   der MCP-Server fragt mit `poll` nach.
6. **Ordnerabgleich:** Das Ziel schickt seine Dateiliste (`DirEntries`, Pfad, Größe,
   Änderungszeit, je 1000 Einträge) — bei `dir_put` die Gegenseite auf `DirPut` hin, bei `dir_get`
   der Auftraggeber gleich nach `DirGet`. Die Quelle vergleicht (`files::plan`: gleich heißt gleiche
   Größe und Änderungszeit, Pfade ohne Groß-/Kleinschreibung), meldet mit `DirPlan`, wie viele
   Dateien und Bytes kommen, schickt jede abweichende Datei als
   `FileOpen` mit Pfad und Änderungszeit …, `FileClose`, dann die Löschliste (`DirRemove`, nur mit
   `delete`, ohne Ausgeschlossenes) und `DirEnd` mit ihrer Zusammenfassung. Das Ziel übernimmt die
   Änderungszeit, so gilt die Datei beim nächsten Abgleich als gleich, und ein abgebrochener
   Abgleich setzt beim nächsten Aufruf fort. Fehler einzelner Dateien beenden den Abgleich nicht,
   sie stehen im Ergebnis.
7. **Ende und Aufräumen:** `Stop` (mit `req`, optional `delete`) beantwortet der Client mit
   `Stopped`; er handelt nur bei Sessions, deren `origin` dieser Server ist. In seiner Sessionliste
   meldet er auch beendete, noch gespeicherte Sessions des Servers (`exited`). Stündlich löscht er
   davon, was `keep_days` nicht geändert wurde; der Server vergisst Clients, deren letzte
   Verbindung (`seen` in `remote-state.json`) länger als `forget_after_days` zurückliegt.

**Fortschritt:** Jede laufende Übertragung hat auf beiden Seiten einen Zähler (`remote/progress.rs`,
Schlüssel Gegenstelle, Auftragsnummer, eigener Auftrag ja/nein). Der Sende-Thread zählt Bytes und
fertige Dateien, der Empfänger ebenso beim Eintreffen; die Gesamtzahlen kommen aus dem Vergleich
(`DirPlan`) bzw. aus `FileOpen`. Die Statusleiste zeigt den zuletzt begonnenen, `poll` liefert den
Text als `progress` mit, und der MCP-Server reicht ihn in `notifications/progress` als `message`
weiter.

Die Kennung im Handshake (`claude-tui remote 3`) bleibt ab jetzt gleich. Die Fassung des Protokolls
steht in `Hello` (`proto::PROTOCOL`) neben der Version von claude-tui: Weicht sie ab, lehnt der
Server mit `Rejected` ab und der Client meldet beide Versionen, statt dass die Verbindung mittendrin
an unbekannten Nachrichten scheitert.

Unter Windows gelten Lese- und Schreibgrenzen eines Sockets nur für das Handle, an dem sie gesetzt
werden, nicht für dessen Klone — Leser und Schreiber setzen ihre Grenzen deshalb selbst
(`Reader::set_timeout`, `Writer::set_timeout`).

## Dispatcher

Bedienung und `dispatch.json` siehe [Bedienung](bedienung.md#dispatcher-für-build--und-testläufe).

- **Ort:** Der Dispatcher lebt in der App, weil nur sie die Clients kennt (online, Sessions,
  Auftraggeber). Er lauscht auf einem festen Port, damit Hooks und Skripte ihn ohne
  Konfigurationsdatei mit Token finden; den Port kann nur eine claude-tui je Rechner belegen, die
  anderen versuchen es alle 30 s erneut. Der Zustand (`Broker`) liegt hinter einem `Mutex` und
  wird direkt in den HTTP-Threads beantwortet; die Hauptschleife meldet nur die Clients
  (`report_dispatch_nodes`, bei Änderung, sonst alle 5 s).
- **Schutz:** nur `127.0.0.1`, nur `POST` mit `Content-Type: application/json` — ein Browser
  schickt so etwas an eine fremde Adresse nur nach einer CORS-Vorabfrage, die nie beantwortet wird.
  Ein Token gibt es nicht: Auch Prozesse außerhalb von claude-tui sollen fragen können, und mehr als
  Plätze belegen kann eine Anfrage nicht.
- **Zählen:** Je Art im Pool zählt `max(Zusagen, gemessene Läufe)`. Ein gemessener Lauf ist der
  oberste Prozess der Elternkette (höchstens 64 Schritte), auf den ein `watch`-Muster passt, samt
  allen Prozessen darunter; die Art der Wurzel gilt für alle. So zählen Build-Knoten in der
  Build-Phase von `dotnet test` zum Testlauf, und die Knoten eines Laufs ergeben einen Lauf, nicht
  viele. Hooks können weder Herzschlag noch PID liefern; ihre Zusagen verfallen, und die Messung
  muss jeden Lauf einzeln tragen. „Tätig“ heißt: die Prozesse des Laufs zusammen mindestens 5 %
  eines Kerns seit der letzten Messung; untätige, wiederverwendbare Build-Knoten zählen nicht.
  Lebt der Elternprozess nicht mehr (abgekoppelte Knoten bei `nodeReuse`), endet die Kette dort.
  Eine wiedervergebene Eltern-PID wird nicht erkannt. Messungen älter als 60 s gelten nicht.
- **Ablauf:** Eine Zusage mit `pid` lebt, solange die Messung den Prozess sieht (erst ab einer
  Messung nach der Zusage); ohne `pid` oder ohne frische Messung bis `heartbeat_seconds` nach dem
  letzten Herzschlag. Wartende verlieren ihren Platz nach derselben Frist ohne erneute Anfrage.
- **Messung unter Windows:** `tasklist` liefert keine CPU-Zeiten, und jeder Start von PowerShell
  kostet dort über 2 s. Deshalb läuft ein PowerShell dauerhaft (`-EncodedCommand`, über stdin liest
  es mehrzeilige Blöcke unzuverlässig), schreibt alle 10 s `PID, Eltern-PID, Ticks, Name, Kommandozeile` und
  holt Eltern-PID und Kommandozeile per CIM nur für neue Prozesse (rund 0,1 s CPU je Messung). Es beendet sich,
  sobald die PID von claude-tui verschwindet.
- **Rückfall:** `claude-tui dispatch` und die MCP-Werkzeuge antworten ohne Dispatcher `local` mit
  `fallback: true`. Hooks sollten direkt `curl` nehmen statt der Kommandozeile: auf Rechnern, deren
  Virenscanner jede `claude-tui.exe` beim Start prüft, kostet jeder Aufruf Sekunden (siehe
  [Hooks](#hooks)).

## Grenzen / nächste Schritte

- Kein Scrollen in den Verlauf (der Parser hält 10 000 Zeilen, es fehlt nur die Bedienung).
- Keine frei teilbaren Fenster (feste Layouts für 1–4).
- Sessions überleben das Beenden von claude-tui nicht (kein Detach wie bei herdr/tmux).
