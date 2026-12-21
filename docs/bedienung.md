# Bedienung

## Start

```
claude-tui                      # Claude Code über `claude` starten
claude-tui "claude --model opus" # anderer Befehl bzw. zusätzliche Optionen
claude-tui --version
```

claude-tui hängt an den Befehl selbst `--session-id <neue ID>` (neue Session) bzw. `--resume <ID>`
(gespeicherte Session fortsetzen) an — Optionen wie `-c` oder `--resume` gehören deshalb nicht in den
Befehl. Dazu kommt `--settings <Konfigurationsordner>/hooks-<PID>.json`: Hooks, über die Claude Code
seinen Zustand meldet (siehe [Zustände](#zustände-in-der-seitenleiste)). Sie gelten nur für die von
claude-tui gestarteten Prozesse; die eigene `~/.claude/settings.json` bleibt unverändert. Unter Windows läuft er über `cmd.exe /C`, unter Linux/macOS über `sh -c`, damit
PATH-Auflösung und npm-Wrapper (`claude.cmd`) funktionieren.

**Wiederherstellen:** claude-tui merkt sich, welche Session in welchem Fenster lag und wo der Fokus
war (`state.json` im Konfigurationsordner). Beim nächsten Start werden genau diese Sessions mit
`--resume` fortgesetzt und in ihre Fenster gelegt. Gibt es nichts wiederherzustellen, startet keine
neue Session; der Fokus liegt auf der Sessionliste.

Die Fenster erscheinen sofort, die Claude-Prozesse starten aber **nacheinander**: zuerst das Fenster
mit Fokus, dann die übrigen in Fensterreihenfolge — jeweils sobald die vorige Session etwas anzeigt,
spätestens nach 3 s. Mehrere Claude-Prozesse, die gleichzeitig ihr Protokoll und ihre MCP-Server
laden, bremsen sich sonst gegenseitig aus. Ein wartendes Fenster zeigt „queued – starts after the
previous window“; wer hineintippt, startet es sofort. Bis eine Session die erste Ausgabe zeigt,
steht im Fenster „starting claude … Ns“ und in der Leiste der Zustand `starting`.

**Sessionliste beim Start:** Den Lesestand der Protokolle merkt sich claude-tui in
`sessions-cache.json` im Konfigurationsordner. Beim Start erscheint die Liste damit sofort; was seit
dem letzten Lauf dazukam, liest ein Hintergrund-Thread nach. Ohne Cache (erster Start) steht dort
kurz „loading sessions …“.

**Zeitmessung:** Mit `CLAUDE_TUI_TRACE=1` schreibt claude-tui Zeitstempel nach `trace.log` im
Konfigurationsordner: Start (Cache, Einlesen, Wiederherstellen, erstes Bild), je Session
Prozessstart, erste Ausgabe und erste Hook-Meldung sowie jeden Hook-Aufruf. Damit lässt sich
klären, ob Wartezeit in claude-tui oder in Claude Code liegt — ein großer Abstand zwischen „process
started“ und „first output“ ist Claude Code selbst.

**Virenscanner:** Die Hooks melden per HTTP an claude-tui, Claude startet dafür keine Prozesse.
Prüft ein Virenscanner die unsignierte `claude-tui.exe` bei jedem Start, trifft das daher nur noch
den Start von claude-tui selbst. Messen lässt sich das mit
`Measure-Command { '{}' | claude-tui hook Test }` (normal unter 100 ms). Dauert es Sekunden, hilft
eine Ausnahme für `%LOCALAPPDATA%\Programs\claude-tui`, soweit die eigene IT das zulässt.

## Installieren, aktualisieren, entfernen

```
claude-tui install     # an festen Ort kopieren und in den PATH eintragen
claude-tui update      # neuestes Release von GitHub installieren
claude-tui uninstall   # Programm und PATH-Eintrag entfernen (Einstellungen bleiben)
```

| | Windows | Linux / macOS |
|---|---|---|
| Ort | `%LOCALAPPDATA%\Programs\claude-tui\claude-tui.exe` | `~/.local/bin/claude-tui` |
| PATH | Eintrag im **Benutzer**-PATH, ohne Adminrechte; gilt für neu geöffnete Terminals | nicht verändert — steht `~/.local/bin` nicht im PATH, nennt `install` die Zeile fürs Shell-Profil |

**Update-Prüfung:** Beim Start fragt claude-tui höchstens einmal am Tag im Hintergrund die GitHub-API
nach dem neuesten Release (Zeitpunkt in `update-check.json` im Konfigurationsordner). Ist es neuer,
zeigt die [Statusleiste](#aufbau) `↑ vX.Y.Z available · Ctrl+A u`, und im Ctrl+A-Menü erscheint **`u` Update to vX.Y.Z**.
Das Update lädt die Binary für die eigene Plattform, vergleicht sie mit `sha256.sum` und ersetzt die
laufende Datei; wirksam ab dem nächsten Start (die Fenster kommen über `state.json` zurück).
Installiert wird nie ungefragt. `CLAUDE_TUI_NO_UPDATE_CHECK=1` schaltet die Prüfung ab.

Heruntergeladen wird mit dem `curl` des Systems (unter Windows fest
`C:\Windows\System32\curl.exe`, vorhanden seit Windows 10 1803) — mit dessen Zertifikaten und
Proxy-Einstellungen. Fehlt `curl`, nimmt claude-tui unter Windows und macOS das TLS des
Betriebssystems; unter Linux muss `curl` installiert sein.

## Aufbau

Links die **Sessionliste**: alle gespeicherten Claude-Code-Sessions (`~/.claude/projects`). Ganz
oben stehen der [Notizblock](#notizblock) (`✎ Notepad (N)`), die [Todo-Liste](#todo-liste)
(`☰Todo (N)`) und die [Notizübersicht](#notizübersicht) (`☷Notes (N)`), darunter die [eigenen Gruppen](#gruppen) (⚑, alphabetisch), darunter die übrigen Sessions gruppiert
nach Arbeitsverzeichnis (▾, alphabetisch). Jede Überschrift zeigt
die Anzahl ihrer Sessions, z. B. `▾ C:\dev\webshop (3) ────`. In jedem Abschnitt
stehen laufende Sessions zuerst (in der Reihenfolge, in der sie gestartet wurden, damit sie
nicht bei jeder Ausgabe springen), danach die übrigen nach letzter Aktivität. Je Session eine Zeile: Zustandssymbol, Titel (eigener Titel aus `Ctrl+A r`, sonst Name aus `/rename`, sonst der KI-Titel,
sonst der letzte Prompt), Schnellwahl-Nummer (`#3`, falls vergeben, siehe
[Schnellwahl](#schnellwahl-altzahl--ctrlzahl)), Fensternummer (`[1]`, falls sichtbar) und die Zeit seit der letzten
Aktivität (`now`, `5m`, `3h`, `2d`); bei einer wartenden Session ist das die Wartezeit. Laufende Sessions ohne Fenster
arbeiten im Hintergrund weiter. Die Liste aktualisiert sich alle 2 Sekunden.

**Statusleiste:** Die unterste Zeile, heller hinterlegt, geht über die ganze Breite. Links stehen
die Suche, der Filter „nur aktive“ und kurze Hinweise, rechts markierte Sessions, ein verfügbares
Update und die Verbindung zu [anderen Rechnern](#andere-rechner-remote). Die Zeile ist immer da,
auch leer — so ändert sich die Größe der Fenster nicht mit jeder Meldung. Gibt es links nichts zu
melden, steht dort `Ctrl+A menu`.

**Einklappen:** Jeder Abschnitt lässt sich einklappen; dann steht nur noch seine Überschrift da
(Verzeichnisse zeigen `▸` statt `▾`). Arbeitet oder wartet darin eine Session, steht ihr Zustandssymbol vor der
Überschrift — bei mehreren das dringlichste (waiting vor working). Eingeklappte Abschnitte
bleiben über einen Neustart erhalten. Springt man per [Schnellwahl](#schnellwahl-altzahl--ctrlzahl)
zu einer Session darin, klappt ihr Abschnitt auf.

**Wichtig:** Neben dem Zustand, den Claude bestimmt, hat jede Session einen eigenen Arbeitsstand:
wichtig oder normal. `w` im Menü schaltet die Session mit Fokus (im Fenster bzw. die in der Liste
gewählte) bzw. — mit Fokus auf der Liste — alle markierten Sessions um; sind nicht alle markierten
wichtig, werden alle wichtig. Wichtige Sessions haben in der Liste, in der Fensterleiste und in der
Notizübersicht einen **orangen Titel**, ohne Farben (`NO_COLOR`) ein `!` davor. Das Kennzeichen
bleibt über einen Neustart erhalten (`state.json`), gilt auch für gespeicherte Sessions und geht
mit dem Löschen der Session verloren.

Auch Claudes **`/color`** setzt das Kennzeichen, damit z. B. ein Review-Skill eine Session markieren
kann: Jede Farbe macht die Session wichtig, `/color default` macht sie normal. Es zählt nur der
Wechsel gegenüber der zuletzt gesehenen Farbe — wer danach mit `w` umschaltet, behält seinen Stand
bis zum nächsten `/color`, auch über einen Neustart hinweg. Die gesehenen Farben stehen in
`state.json`; so zählen auch Farben, die gesetzt wurden, während claude-tui nicht lief, und beim
ersten Start werden alle schon gefärbten Sessions wichtig. claude-tui liest dafür die
`agent-color`-Zeilen aus dem Protokoll der Session (alle 2 s); die Farbe selbst zeigt es nicht.

**Nur aktive Sessions:** `i` im Menü filtert die Sessionliste auf Sessions, die in einem Fenster offen
sind, einen Zustand haben — Claude arbeitet (bzw. startet) oder wartet auf dich — oder wichtig sind; Abschnitte ohne solche
Sessions fallen weg, eingeklappte Abschnitte zeigen ihre Treffer trotzdem. Unten in der Liste steht
dann `▼ active only · 3 · Ctrl+A i` mit der Zahl der gezeigten Sessions; noch einmal `i` („Show all
sessions“) zeigt wieder alle. Wird die gewählte Session fertig, bleibt sie stehen, bis die Auswahl
weiterrückt; beim Einschalten springt die Auswahl von einer Session ohne Zustand auf die erste
gezeigte. Notizblock, Todo-Liste und Notizübersicht bleiben in der Liste, die
[Suche](#suche-in-der-sessionliste) wirkt zusätzlich. Der Filter bleibt über einen Neustart
erhalten (`state.json`).

Rechts bis zu **4 Fenster**, jedes mit einer Session, dem [Notizblock](#notizblock), der
[Todo-Liste](#todo-liste) oder der [Notizübersicht](#notizübersicht). Jede
Nummer hat einen **festen Platz**: 1 oben links, 2 oben rechts,
3 unten links, 4 unten rechts. Jede Nummer lässt sich öffnen, auch wenn kleinere fehlen. Fehlende
Fenster lassen keine Lücke: Die linke Spalte gehört 1 und 3, die rechte 2 und 4. Ist eine Spalte
leer, nimmt die andere die ganze Breite; steht ein Fenster allein in seiner Spalte, bekommt es die
ganze Höhe.

```
nur 2        1, 2         1, 3         1, 2, 3      1, 2, 4      1, 2, 3, 4
┌───────┐    ┌───┬───┐    ┌───────┐    ┌───┬───┐    ┌───┬───┐    ┌───┬───┐
│   2   │    │ 1 │ 2 │    │   1   │    │ 1 │   │    │   │ 2 │    │ 1 │ 2 │
│       │    │   │   │    ├───────┤    ├───┤ 2 │    │ 1 ├───┤    ├───┼───┤
│       │    │   │   │    │   3   │    │ 3 │   │    │   │ 4 │    │ 3 │ 4 │
└───────┘    └───┴───┘    └───────┘    └───┴───┘    └───┴───┘    └───┴───┘
```

Wird ein Fenster geschlossen, behalten die übrigen ihre Nummer und ihren Platz; die Fläche wird
nach derselben Regel neu aufgeteilt. Welche Session in welchem Fenster liegt, bleibt über einen
Neustart erhalten (`state.json`). Fenster und Sessionliste haben keinen Rahmen: Jeder Bereich hat oben eine
hinterlegte Kopfzeile. Die Sessionliste hebt sich durch einen etwas helleren Hintergrund ab,
Fenster neben- und untereinander trennt eine dünne Linie. Beim Bereich mit dem
**Fokus** (ein Fenster oder die Sessionliste) ist die ganze Kopfzeile blau hinterlegt (`#009fda`,
wie der Rand des Menüs), bei allen anderen dunkelblau (`#1c2830`, anders als das Grau von Claudes Prompt-Zeile) mit der Kennung `[n]`
auf gedämpft blauem Feld (`#244e66`).
Ausgewählte Zeilen (Sessionliste, Todo, Notizen, Menüs) sind im Bereich mit Fokus halb so hell
blau hinterlegt (`#00506d`) und behalten ihre Textfarben, ohne Fokus dezent grau. Nur das temporäre Fenster hat einen Rahmen, weil es über den anderen
schwebt. Ist `NO_COLOR` gesetzt ([no-color.org](https://no-color.org/)), erscheinen keine
Farben; die Kopfzeile und die Auswahl des Bereichs mit Fokus sind dann invertiert, die Auswahl ohne Fokus
ist unterstrichen, und auch die Sessionliste ist durch eine Linie abgetrennt.

Die Fensterleiste zeigt Nummer, Titel und den Zustand als Text: **working** (rot), **waiting**
(gelb) — z. B. `[1] claude-tui-rust #3 · ✻ working` (`#3` nur mit
Schnellwahl-Nummer) — mit demselben Symbol wie in der Sessionliste; ist Claude fertig, steht dort
kein Zustand. Die Sessionliste nutzt dieselben Farben.
Hinter dem Titel steht gedämpft der Name, unter dem andere Claude-Sessions diese finden, z. B.
`@dataline-96` (Claude Code meldet ihn in `~/.claude/sessions/<PID>.json`). Ohne `/rename` bildet
Claude Code ihn aus dem Ordner und zwei zufälligen Zeichen, er weicht dann vom angezeigten Titel ab:
Wer einer anderen Session etwas ausrichten lassen will, nennt diesen Namen. Er gilt nur, solange der
Prozess läuft — nach einem Neustart (auch von claude-tui, das die Sessions mit `--resume` neu
startet) vergibt Claude Code einen neuen; nur ein Name aus `/rename` bleibt. claude-tui speichert ihn
deshalb nirgends und verweist dauerhaft immer über die Session-ID.
Rechts in der Fensterleiste steht die Claude-Code-Version der Session (z. B. `v2.1.326`), gelesen aus
ihrem Protokoll; sie erscheint, sobald Claude die erste Nachricht dort festgehalten hat. Gehört die
Session zu einer Gruppe, steht davor deren Name mit ⚑ (z. B. `⚑ Kunde A · v2.1.326`).

## Tasten

### Überall

| Taste | Wirkung |
|---|---|
| `Ctrl+←/→/↑/↓` | Fokus zum Nachbarfenster in Pfeilrichtung; `Ctrl+←` aus einem linken Fenster geht in die Sessionliste, `Ctrl+→` aus der Liste ins Fenster der gewählten Session (sonst ins offene Fenster mit der kleinsten Nummer). In der Liste springen `Ctrl+↑`/`Ctrl+↓` zur Überschrift der vorigen bzw. nächsten Gruppe oder des Verzeichnisses (von einer Session aus führt `Ctrl+↑` zuerst auf ihre eigene Überschrift) |
| `Ctrl+A` | öffnet das Menü mittig über dem Bereich mit dem Fokus (Fenster oder Sessionliste) |
| `Alt+1`–`Alt+9` | Schnellwahl-Nummer für die Session mit Fokus vergeben bzw. mit derselben Zahl wieder entfernen |
| `Ctrl+1`–`Ctrl+9` | Session mit dieser Schnellwahl-Nummer zeigen |
| `Ctrl+F` | [Suche in der Sessionliste](#suche-in-der-sessionliste) starten |

`Ctrl+Pfeil`, `Alt+Zahl`, `Ctrl+Zahl` und `Ctrl+F` erreichen Claude dadurch nie; Wortsprünge im Eingabefeld
gehen über `Alt+←/→`.

### Schnellwahl (`Alt+Zahl` / `Ctrl+Zahl`)

`Alt+Zahl` gibt der Session mit Fokus — der im Fenster mit Fokus bzw. der in der Liste gewählten —
eine Nummer von 1 bis 9. Sie steht als `#3` hinter dem Titel in der Sessionliste und in der
Fensterleiste. Jede Nummer gehört höchstens einer Session: Vergibt man sie neu, verliert die
bisherige Session sie. Eine Session hat höchstens eine Nummer; eine andere Zahl ersetzt sie.
Dieselbe Zahl noch einmal entfernt die Nummer.

`Ctrl+Zahl` zeigt die Session mit dieser Nummer:

- Hat sie schon ein Fenster, bekommt es den Fokus.
- Sonst, bei Fokus auf einem Fenster: Sie ersetzt dort die bisherige Session, die im Hintergrund
  weiterläuft.
- Sonst, bei Fokus auf der Sessionliste: wie `Enter` (Fensterauswahl bzw. Fenster 1).

Eine gespeicherte Session wird dabei mit `--resume` fortgesetzt; läuft sie anderswo, kommt dieselbe
Rückfrage wie in der Liste. Die Nummern bleiben über einen Neustart erhalten (`state.json`).
Gelöschte Sessions verlieren ihre Nummer, auch wenn ihr Protokoll außerhalb von claude-tui
gelöscht oder von Claude Code aufgeräumt wurde.

Nur reines `Alt` bzw. `Ctrl` zählt: `Ctrl+Alt` ist unter Windows AltGr (`²`, `³`, `{`, `[` …) und
geht weiter an die Session. Ob `Ctrl+Zahl` ankommt, hängt vom Terminal ab; unter Linux/macOS kommt
es in vielen Terminals nicht an.

### Fokus auf einem Fenster

Alle anderen Tasten gehen an die Session. `Shift+Enter` sendet `ESC CR` — Claude Code fügt damit
einen Zeilenumbruch ein.

### Fokus auf der Sessionliste

| Taste | Wirkung |
|---|---|
| `↑` / `↓` | Session oder Überschrift auswählen |
| `PgUp` / `PgDn` | Auswahl seitenweise verschieben |
| `←` / `→` | Abschnitt der Auswahl einklappen (die Auswahl springt auf die Überschrift) / ausklappen |
| `Enter` auf einer Überschrift | Abschnitt ein- bzw. ausklappen |
| `Leertaste` auf einer Überschrift | alle Sessions des Abschnitts markieren; sind schon alle markiert, Markierung aufheben |
| `Enter` | hat die Session ein Fenster: Fokus dorthin; sonst Fensterauswahl (eine gespeicherte Session wird dabei mit `--resume` fortgesetzt) |
| `1`–`4` | Session in dieses Fenster legen, auch wenn es noch nicht offen ist (eine sichtbare Session tauscht den Platz bzw. wandert ins freie Fenster) |
| `0` / `Ctrl+Enter` | Session im [temporären Fenster](#temporäres-fenster) zeigen (ebenso auf den Zeilen von Notizblock, Todo-Liste und Notizübersicht); hat sie schon ein Fenster, bekommt stattdessen dieses den Fokus |

### Suche in der Sessionliste

`Ctrl+F` (bzw. `Ctrl+A f`) startet die Suche, von überall aus: Die Sessionliste wird eingeblendet und
bekommt den Fokus, unten in der Liste erscheint die Eingabezeile `/ begriff█ · 3 hits · Esc`.
Während man tippt, zeigt die Liste nur noch die Sessions, bei denen jedes Wort des Suchbegriffs im
Titel, im Gruppennamen bzw. Verzeichnis oder in der Claude-ID vorkommt — ohne Rücksicht auf Groß-
und Kleinschreibung (`api fix` findet „Fix im API-Client“). Die Treffer stehen unter ihren
Überschriften, auch aus eingeklappten Abschnitten; Notizblock, Todo-Liste und Notizübersicht sind
solange ausgeblendet. Fällt die Auswahl aus den Treffern, springt sie auf den ersten.

| Taste | Wirkung |
|---|---|
| Zeichen | Suchbegriff erweitern (auch Leertaste und Ziffern) |
| `Backspace` | letztes Zeichen löschen |
| `↑` / `↓`, `PgUp` / `PgDn` | Treffer auswählen |
| `Enter` / `Ctrl+Enter` | Treffer öffnen wie `Enter` bzw. `0` in der Liste; die Suche endet |
| `Esc` | Suche beenden, die Auswahl bleibt stehen |

Läuft die gewählte Session **außerhalb von claude-tui** (Kennzeichnung `⇄`, siehe
[Zustände](#zustände-in-der-seitenleiste)), fragen `Enter`, Doppelklick, `1`–`4` und `0` erst nach:
„<Titel> runs elsewhere – open anyway?“. `y` startet sie trotzdem ein zweites Mal (bei `Enter` folgt
danach die Fensterauswahl), `n`, `Esc` und `Enter` brechen ab — die Vorauswahl ist „No“, denn zwei
Prozesse schreiben sonst in dasselbe Protokoll.

Läuft sie als **Hintergrund-Session** von Claude Code (`claude --bg`), entfällt die Rückfrage:
claude-tui verbindet sich mit `claude attach <Job-ID>` mit dem laufenden Prozess, statt einen
zweiten zu starten (`--resume` lehnt laufende Hintergrund-Sessions ab). Schließt man das Fenster,
trennt sich nur claude-tui; die Hintergrund-Session läuft weiter.

### Temporäres Fenster

Für einen schnellen Prompt oder Blick, ohne die Fenster umzubauen: `0` oder `Ctrl+Enter` auf einer
Zeile der Liste — Session, Notizblock, Todo-Liste oder Notizübersicht — (bzw. `0` in der
Fensterauswahl) zeigt sie in einem Fenster mittig über allen anderen, mit etwas Abstand zum Rand.
Es belegt keinen der vier Fensterplätze, und der Fokus darunter bleibt, wo er war. Eine gespeicherte
Session wird dafür fortgesetzt, eine neue gestartet.

Liegt der Inhalt schon in einem Fenster, öffnet sich kein temporäres Fenster — der Fokus springt in
sein Fenster.

Solange es offen ist, verhält es sich wie ein Fenster mit Fokus: Tasten, eingefügter Text, Mausrad
und Klicks gehen an seinen Inhalt; bei einer Session gilt ihr auch `Alt+Zahl` (Nummer setzen). Öffnet die Notizübersicht darin eine Session, schließt es
sich. Geschlossen wird es mit:

| Taste | Wirkung |
|---|---|
| `Ctrl+Enter` | schließen; eine Session läuft im Hintergrund weiter |
| `Ctrl+A` | schließen und das Menü öffnen |
| `Ctrl+Zahl`, `Ctrl+Pfeil` | schließen und wie gewohnt springen |
| Klick daneben | schließen; der Klick wirkt dann wie gewohnt |

`Ctrl+Enter` unterscheiden nur Windows-Konsolen von `Enter`; unter Linux und macOS kommt es meist als
einfaches `Enter` an. Dort öffnet `0` das Fenster, `Ctrl+A` und danach `Esc` schließen es.

### Menü (`Ctrl+A`)

Das Menü erscheint als Box mit blauem Rand mittig über dem Bereich mit dem Fokus: über dem
fokussierten Fenster bzw. über der Sessionliste. Ist das fokussierte Fenster zu klein für das Menü,
weicht es auf die ganze Fensterfläche aus; über der Sessionliste wird es auf deren Breite begrenzt.
Genauso erscheinen Fensterauswahl, Löschabfrage und Verzeichnisauswahl. Punkte per Taste oder mit
`↑`/`↓` und `Enter` wählen, `Esc` oder erneut `Ctrl+A` schließt. Welche Punkte erscheinen, hängt
vom Fokus ab:

| Taste | Fokus auf der Liste | Fokus auf einem Fenster |
|---|---|---|
| `n` | neue Session: Verzeichnis, dann Fensterauswahl | neue Session: Verzeichnis, dann in diesem Fenster |
| `c` | Fenster der gewählten Session schließen | Fenster schließen |
| `v` | zuletzt geschlossene Fenster wieder öffnen (siehe unten) | wie links |
| `r` | gewählte Session umbenennen (siehe unten) | Session dieses Fensters umbenennen (nicht in Notizblock, Todo-Liste und Notizübersicht) |
| `x` | gewählte Session endgültig löschen; sind Sessions markiert, alle markierten | Session dieses Fensters endgültig löschen (nicht in Notizblock, Todo-Liste und Notizübersicht) |
| `g` | gewählte Session einer [Gruppe](#gruppen) zuordnen; sind Sessions markiert, alle markierten | Session dieses Fensters einer Gruppe zuordnen (nicht in Notizblock, Todo-Liste und Notizübersicht) |
| `w` | gewählte Session zwischen [wichtig](#aufbau) (oranger Titel) und normal umschalten („Mark important“ / „Mark normal“); sind Sessions markiert, alle markierten | Session dieses Fensters umschalten (nicht in Notizblock, Todo-Liste und Notizübersicht) |
| `t` | [Notiz](#notizen) der gewählten Session schreiben, bearbeiten oder entfernen | Notiz der Session dieses Fensters schreiben, bearbeiten oder entfernen (nicht in Notizblock, Todo-Liste und Notizübersicht) |
| `p` | [Notizblock](#notizblock) in einem Fenster zeigen: Fensterauswahl (ohne offenes Fenster gleich in Fenster 1) | Notizblock in diesem Fenster zeigen (ersetzt dessen Inhalt) |
| `d` | [Todo-Liste](#todo-liste) in einem Fenster zeigen, wie `p` | Todo-Liste in diesem Fenster zeigen, wie `p` |
| `m` | [Notizübersicht](#notizübersicht) in einem Fenster zeigen, wie `p` | Notizübersicht in diesem Fenster zeigen, wie `p` |
| `f` | [Suche in der Sessionliste](#suche-in-der-sessionliste) starten | Suche starten; der Fokus geht auf die Liste |
| `k` | Abschnitt der Auswahl ein- bzw. ausklappen („Collapse group“ / „Expand group“) | — |
| `a` | alle Abschnitte einklappen (solange einer ausgeklappt ist) | — |
| `e` | alle Abschnitte ausklappen (solange einer eingeklappt ist) | — |
| `o` | gespeicherte Sessions älter als 1 Tag / 1 Woche / 1 Monat löschen | — |
| `1`–`4` / `0` | Fokus auf Fenster / Sessionliste | Fokus auf Fenster / Sessionliste |
| `s` | Sessionliste aus- bzw. einblenden | Sessionliste aus- bzw. einblenden |
| `i` | [nur aktive Sessions](#aufbau) zeigen („Show active sessions only“) bzw. wieder alle („Show all sessions“) | wie links |
| `z` | — | ab 2 Fenstern: Fenster zoomen; gezoomt: Zoom aufheben |
| `l` | [andere Rechner](#andere-rechner-remote): Server oder Client einrichten; läuft eins, Zustand, beenden, neu einrichten, Kopplungen entfernen | wie links |
| `h` | [Hilfe](#hilfe) anzeigen | Hilfe anzeigen |
| `q` | claude-tui beenden (alle Sessions enden; laufen noch welche, fragt es nach, Enter = Nein) | claude-tui beenden |

`s` blendet die Sessionliste aus, damit die Fenster die volle Breite bekommen (nur mit
mindestens einem offenen Fenster; hatte die Liste den Fokus, geht er ins Fenster ihrer Session bzw.
ins offene Fenster mit der kleinsten Nummer). Bei ausgeblendeter Liste heißt der Punkt „Show session list“. Die Liste erscheint auch
von selbst wieder, sobald sie den Fokus bekommt (`Ctrl+←`, `0`) oder das letzte Fenster schließt.
Hinweise, die sonst unten in der Liste stehen, zeigt dann rechts die Kopfzeile des Fensters mit Fokus.
Der Zustand bleibt über einen Neustart erhalten (`state.json`).

`z` zoomt wie in tmux: Das Fenster mit Fokus bekommt die ganze Fensterfläche, die übrigen Fenster
werden nicht gezeichnet, ihre Sessions laufen weiter. Die Fensterleiste zeigt dann `· zoomed`, der
Menüpunkt heißt „Unzoom“. Die Sessionliste bleibt, wie sie ist (`s` wirkt unabhängig). Der Zoom endet
von selbst, sobald sich das Layout ändert: Fokus auf ein anderes Fenster oder die Liste (`Ctrl+Pfeil`
— der Nachbar wird im normalen Layout gesucht —, `0`–`4`, Mausklick), Fenster öffnen, schließen
oder ersetzen, `l`. Er wird nicht in `state.json` gespeichert.

`c` lässt die Session im Hintergrund weiterlaufen. `x` fragt nach („Delete …?“, `y`/Enter bestätigt,
`n`/Esc bricht ab), schließt dann Fenster und Prozess und **löscht das Protokoll endgültig**
(`~/.claude/projects/<Ordner>/<id>.jsonl` samt gleichnamigem Unterordner) — die Session ist danach
auch für `claude --resume` weg.

**Mehrere Sessions löschen:**

- **Markieren:** In der Sessionliste markiert bzw. entmarkiert `Leertaste` die gewählte Session (✓ vor
  dem Titel) und springt zur nächsten; `Esc` hebt alle Markierungen auf. Die
  [Statusleiste](#aufbau) zeigt `■ N marked`. Solange Sessions markiert sind, heißt `x` bei Fokus auf der Liste „Delete N
  marked“ und löscht alle markierten — laufende samt Fenster und Prozess, wie beim Einzellöschen.
- **Nach Alter:** `o` („Delete sessions older than …“) bietet `d` 1 Tag, `w` 1 Woche, `m` 1 Monat.
  Maßgeblich ist die letzte Aktivität laut Protokoll (die Zeit in der Liste), über alle
  Verzeichnisse. Sessions, die in claude-tui oder anderswo laufen, bleiben immer stehen; die
  Rückfrage nennt, wie viele übersprungen werden.

Beide fragen vorher nach („Delete N sessions …?“). Anders als beim Einzellöschen wählt `Enter` hier
„No“ — bestätigt wird mit `y`.

**Zuletzt geschlossene Fenster:** `v` („Recently closed …“) listet die laufenden Sessions, deren
Fenster zuletzt zuging, die neueste zuerst (höchstens 9, Tasten `1`–`9`). Dazu zählt jedes
Schließen: `c`, Ersetzen durch einen anderen Inhalt, Schließen des
[temporären Fensters](#temporäres-fenster). Aus einem Fenster heraus ersetzt die Wahl dieses Fenster, aus der Sessionliste
kommt die Fensterauswahl. Endet ihr Prozess oder bekommt sie wieder ein Fenster, fällt sie heraus; ohne
Einträge fehlt der Menüpunkt. Notizblock, Todo-Liste und Notizübersicht werden nicht gemerkt, und
nach einem Neustart ist die Auswahl leer (dann läuft keine Session mehr).

**Umbenennen:** `r` („Rename …“) öffnet ein Eingabefeld mit dem bisherigen Titel der Session; `Enter` übernimmt,
`Esc` bricht ab. Der Titel gilt nur in claude-tui (Liste, Fensterleiste, Menüs) und bleibt über einen
Neustart erhalten (`state.json`); das geht für jede Session, ob laufend, gespeichert oder anderswo
laufend. Claude Code erfährt davon nichts: Sein Titel (`/resume`) und der Name für andere Sessions
(`@name`) bleiben, so dass man einer Session weiter sagen kann „frag Session `dataline-96`“. Ein
leeres Feld (oder Claudes eigener Titel) entfernt den eigenen Titel wieder.

**Verzeichnisauswahl:** Vor jeder neuen Session (`n`) fragt claude-tui im Overlay, in
welchem Verzeichnis sie starten soll — erst danach kommt, falls nötig, die Fensterauswahl.

| Taste | Wirkung |
|---|---|
| Tippen / Einfügen | Pfad im Eingabefeld bearbeiten (vorbelegt mit dem zuletzt genutzten Verzeichnis) |
| `Tab` | Ordnernamen ergänzen; bei mehreren Treffern erst den gemeinsamen Anfang, dann reihum |
| `↑` / `↓` | zuletzt genutztes Verzeichnis ins Eingabefeld übernehmen |
| `Enter` | Verzeichnis übernehmen (muss existieren) |
| `Esc` | abbrechen |

Die zuletzt genutzten Verzeichnisse (höchstens 10) stehen in `%APPDATA%\claude-tui\recent-dirs.txt`
bzw. `~/.config/claude-tui/recent-dirs.txt`. Ohne zuletzt genutztes Verzeichnis ist das Verzeichnis
vorgewählt, in dem claude-tui gestartet wurde.

**Fensterauswahl:** listet alle vier Fenster mit ihrer Nummer als Taste, belegte als „Replace
Window n“, freie als „New Window n“, dazu `0` „Temporary window“ (siehe
[Temporäres Fenster](#temporäres-fenster)). Eine ersetzte Session läuft im Hintergrund weiter. Ist noch kein Fenster offen, entfällt die Auswahl und Fenster 1 wird genommen.

### Hilfe

`h` im Menü öffnet die Hilfe: ein Overlay mittig über allen Fenstern (ist die Fensterfläche
schmaler als 50 Spalten, über dem ganzen Bildschirm). Es erklärt den Aufbau, die Zustandssymbole,
alle Tasten, die Menüpunkte und die Maus — auf Englisch, wie die übrige Oberfläche. Die Menüpunkte
stammen aus derselben Tabelle wie das Menü selbst.

| Taste | Wirkung |
|---|---|
| `↑` / `↓` (`k` / `j`), Mausrad | zeilenweise scrollen |
| `PgUp` / `PgDn`, `Leertaste` | seitenweise scrollen |
| `Home` / `End` | Anfang / Ende |
| `Esc`, `q`, `Ctrl+A` | schließen (auch ein Klick daneben) |

Passt alles hinein, entfällt das Scrollen; sonst nennt die Fußzeile den sichtbaren Ausschnitt
(`12–40 of 85`).

### Gruppen

Sessions lassen sich in eigene Gruppen packen, unabhängig vom Verzeichnis. Eine gruppierte Session
steht nicht mehr unter ihrem Verzeichnis, sondern unter der Gruppe; die Gruppen stehen oben in der
Sessionliste, alphabetisch sortiert. Eine Session gehört höchstens einer Gruppe.

`g` im Menü öffnet den Gruppen-Dialog für die Session mit Fokus (im Fenster bzw. die in der Liste
gewählte) oder — mit Fokus auf der Liste — für alle markierten Sessions:

| Taste | Wirkung |
|---|---|
| Tippen / Einfügen | Namen einer neuen Gruppe eingeben; filtert zugleich die Liste darunter |
| `↑` / `↓` | Eintrag wählen: **None** (aus der Gruppe nehmen, nur wenn eine der Sessions in einer Gruppe ist), dann die zuletzt verwendeten und die übrigen vorhandenen Gruppen |
| `Enter` | gewählten Eintrag übernehmen, sonst den getippten Namen |
| `Esc` | abbrechen |

Groß-/Kleinschreibung trennt keine Gruppen: `backend` landet in einer vorhandenen Gruppe `Backend`.
„None“ ist als Name reserviert. Eine Gruppe besteht, solange ihr eine Session angehört. Zuordnung
und die 10 zuletzt verwendeten Gruppen bleiben über einen Neustart erhalten (`state.json`);
gelöschte Sessions verlieren ihre Gruppe, auch außerhalb von claude-tui gelöschte.

### Notizen

Jede Session kann eine Notiz tragen, z. B. worauf sie wartet oder was als Nächstes ansteht. Sie
steht orange unten im Fenster (`✎ …`), mehrzeilig bis zu 5 Zeilen und höchstens ein Drittel der
Fensterhöhe; was nicht passt, zählt `(+N)` am Ende. Das Terminal der Session wird dafür
entsprechend niedriger. In der Sessionliste
kennzeichnet ein `✎` hinter dem Titel Sessions mit Notiz, auch gespeicherte, die gerade nicht laufen.

`t` im Menü öffnet den Notiz-Editor für die Session mit Fokus (im Fenster bzw. die in der Liste
gewählte), mit der vorhandenen Notiz vorbelegt:

| Taste | Wirkung |
|---|---|
| Tippen / Einfügen | Text eingeben; Eingefügtes behält seine Zeilenumbrüche |
| `Shift+Enter` / `Ctrl+J` | neue Zeile |
| `←` `→` `↑` `↓` `Pos1` `Ende` | Cursor bewegen |
| `Enter` | speichern; leerer Text entfernt die Notiz |
| `Ctrl+D` | Notiz entfernen |
| `Esc` | abbrechen |

Notizen bleiben über einen Neustart erhalten (`state.json`) und gehen wie die Gruppe bei `/clear`
auf die neue Session über. Gelöschte Sessions verlieren ihre Notiz.

### Notizblock

Neben den Notizen je Session gibt es einen **Notizblock** für freien Text, der keiner Session
gehört. Er steht als erste Zeile in der Sessionliste, über allen Abschnitten: `✎ Notepad (12)` mit
der Anzahl seiner Textzeilen (umbrochene Zeilen zählen einfach) und, falls sichtbar, der
Fensternummer. Auf dieser Zeile zeigt `Enter` ihn (Fokus auf sein Fenster bzw. Fensterauswahl),
`1`–`4` legt ihn in dieses Fenster, `0` bzw. `Ctrl+Enter` zeigt ihn im temporären Fenster, ein Doppelklick wirkt wie `Enter` und `c` im Menü schließt sein
Fenster. Hat sein Fenster den Fokus, steht die Listenauswahl auf dieser Zeile.

`p` im Menü zeigt ihn in einem Fenster nach Wahl, aus einem Fenster heraus direkt in diesem — wie eine Session: Er nimmt einen der
vier Plätze ein, tauscht beim Verschieben den Platz, lässt sich zoomen und mit `c` schließen. Die
Fensterleiste zeigt `[N] ✎ Notepad`. Es gibt nur einen Notizblock; ein zweites `p` verschiebt ihn.

Der Text wird an Wortgrenzen umbrochen (kein waagerechtes Scrollen, ein Wort länger als die Zeile
wird geteilt). Ist er länger als das Fenster, scrollt die Ansicht mit dem Cursor, und am rechten
Rand erscheint eine Scrollbar. Mit Fokus auf dem Notizblock:

| Taste | Wirkung |
|---|---|
| Tippen / Einfügen | Text eingeben; Eingefügtes behält seine Zeilenumbrüche |
| `Enter` / `Tab` | neue Zeile / vier Leerzeichen |
| `←` `→` | Cursor um ein Zeichen |
| `↑` `↓` `Pos1` `Ende` | Cursor nach Bildschirmzeilen (eine umbrochene Zeile zählt mehrfach) |
| `Ctrl+Pos1` / `Ctrl+Ende` | an den Anfang / das Ende des Texts |
| `PgUp` / `PgDn` | seitenweise |
| `Backspace` / `Entf` | Zeichen löschen |

Ein Klick setzt den Cursor, das Mausrad scrollt (der Cursor bleibt, wo er ist). `Ctrl+A`, `Ctrl+Pfeil`
und die Schnellwahl wirken wie in einem Session-Fenster.

Löschen gibt es nicht, der Notizblock ist ein reiner Editor: Der Text bleibt beim Schließen des
Fensters erhalten und wird spätestens eine Sekunde nach einer Änderung sowie beim Beenden als
`notepad.txt` im Konfigurationsordner gespeichert (`%APPDATA%\claude-tui` bzw.
`~/.config/claude-tui`). Das Fenster des Notizblocks kommt nach einem Neustart wie die Sessions
zurück (`state.json`). Laufen mehrere claude-tui, teilen sie sich den Notizblock: Ändert ein
anderes die Datei, liest dieses sie neu, solange es selbst nichts Ungespeichertes hat; sonst gewinnt,
wer zuletzt speichert. Lässt sich `notepad.txt` nicht lesen (z. B. nicht UTF-8), meldet claude-tui das
beim Start und überschreibt die Datei nicht.

### Todo-Liste

Unter dem Notizblock steht die **Todo-Liste**: `☰Todo (3)` mit der Anzahl der offenen Einträge
und, falls sichtbar, der Fensternummer. Auf ihrer Zeile wirken `Enter`, `1`–`4`, Doppelklick und
`c` wie beim Notizblock; `d` im Menü zeigt sie in einem Fenster nach Wahl (aus einem Fenster heraus in diesem). Die Fensterleiste zeigt
`[N] ☰Todo (3 open · 2 done)`.

Die Reihenfolge bestimmt man selbst: Abhaken lässt einen Eintrag an seiner Stelle, erledigte
erscheinen gedämpft, durchgestrichen und mit `✓`. Ein Eintrag kann mehrere Zeilen haben; lange
Zeilen werden umbrochen und unter dem Text eingerückt. Mit Fokus auf der Todo-Liste:

| Taste | Wirkung |
|---|---|
| `↑` / `↓`, `PgUp` / `PgDn`, `Pos1` / `Ende` | Eintrag wählen |
| `Shift+↑` / `Shift+↓` (auch `Alt+↑` / `Alt+↓`) | gewählten Eintrag um eine Stelle nach oben bzw. unten verschieben; die Auswahl geht mit |
| `Leertaste` | erledigt ↔ offen; Eintrag und Auswahl bleiben an ihrer Stelle |
| `a` | neuer Eintrag unter dem gewählten, gleich zum Schreiben; `Enter` auf leerer Liste ebenso |
| `e` / `Enter` / `F2` | gewählten Eintrag bearbeiten |
| `Shift+X` | gewählten Eintrag löschen — bewusst mit Shift, Gelöschtes lässt sich nicht zurückholen |

Beim Schreiben und Bearbeiten gilt, was der [Notiz-Editor](#notizen) kennt: `Enter` übernimmt,
`Shift+Enter` bzw. `Ctrl+J` beginnt eine neue Zeile, `Esc` bricht ab, Einfügen behält
Zeilenumbrüche. Ein neuer Eintrag ohne Text wird verworfen; leert man einen bestehenden, wird er
gelöscht. In der untersten Zeile stehen die wichtigsten Tasten.

Ein Klick wählt einen Eintrag, ein Klick auf sein Kästchen hakt ihn ab bzw. öffnet ihn wieder, das
Mausrad scrollt. Ein offenes Eingabefeld wird übernommen, wenn man einen anderen Eintrag anklickt
oder claude-tui beendet. Außerhalb des Eingabefelds wirkt Einfügen nicht: Mehrere ohne Pause
ankommende Zeichen gelten dort als eingefügt und werden ignoriert, sonst liefen sie als Befehle
(Windows-Konsolen liefern Einfügen als Tastendrücke).

Gespeichert wird wie beim Notizblock — spätestens eine Sekunde nach einer Änderung und beim Beenden,
geteilt mit anderen claude-tui —, als `todo.json` im Konfigurationsordner. Solange ein Eintrag
bearbeitet wird, übernimmt claude-tui keine Änderungen anderer Instanzen. Lässt sich `todo.json`
nicht lesen, meldet claude-tui das beim Start und überschreibt die Datei nicht.

### Notizübersicht

Unter der Todo-Liste steht die **Notizübersicht**: `☷Notes (2)` mit der Anzahl der Sessions, die
eine [Notiz](#notizen) haben. Auf ihrer Zeile wirken `Enter`, `1`–`4`, Doppelklick und `c` wie beim
Notizblock; `m` im Menü zeigt sie in einem Fenster nach Wahl (aus einem Fenster heraus in diesem). Die Fensterleiste zeigt
`[N] ☷Notes (2)`.

Sie zeigt die Notizen aller Sessions in der Reihenfolge der Sessionliste: je Session deren Zeile
wie in der Liste (Zustand, Titel — orange, wenn wichtig —, Schnellwahl-Nummer, Fensternummer, Zeit),
darunter eingerückt die Notiz mit allen Zeilen, lange Zeilen umbrochen. Mit Fokus auf der
Notizübersicht:

| Taste | Wirkung |
|---|---|
| `↑` / `↓`, `PgUp` / `PgDn`, `Pos1` / `Ende` | Session wählen |
| `Enter` | gewählte Session zeigen wie `Enter` in der Sessionliste: Hat sie ein Fenster, bekommt es den Fokus, sonst Fensterauswahl; eine gespeicherte wird fortgesetzt |
| `1`–`4` | gewählte Session in diesem Fenster zeigen bzw. fortsetzen (ersetzt dort auch die Notizübersicht) |

Ein Klick wählt eine Session, ein Doppelklick wirkt wie `Enter`, das Mausrad scrollt. Bearbeitet
werden Notizen weiter mit `Ctrl+A t` an der Session; die Übersicht folgt sofort. Eingefügter Text
wirkt hier nicht.

### Andere Rechner (Remote)

Eine Session kann Arbeit an einen anderen Rechner abgeben, etwa eine lange Testkette: Dort startet
claude-tui eine neue Session mit einem Auftrag, beide Sessions schicken sich Nachrichten und
kopieren Dateien und Ordner. Ein Rechner ist der **Server** und öffnet einen Port; ein oder mehrere
**Clients** verbinden sich zu ihm. Aufträge vergibt nur der Server, die Clients führen aus.

**Einrichten** (`Ctrl+A l`): Ist noch nichts eingerichtet, fragt der Dialog zuerst nach der Rolle
(`s` Server, `c` Client). `Enter` führt zu den Details: beim Server der Port (Vorgabe 7420),
beim Client Server-Name oder -Adresse und Port; `Enter` startet den Server bzw. verbindet, `Esc`
führt zurück zur Rollenwahl. Der Server braucht eine Freigabe des Ports in seiner Firewall. Beim
ersten Verbinden eines Clients fragt der Server „Pair …?“ mit einem sechsstelligen Code, den der
Client unten in seiner Statusleiste zeigt — stimmen beide überein, mit `y` bestätigen.

Läuft Server oder Client, zeigt `Ctrl+A l` Rolle, Port bzw. Server, den eigenen Namen und den
Zustand, darunter `r` **Set up again …** (zurück zur Rollenwahl, die Werte sind vorbelegt) und
`s` **Stop server** bzw. **Disconnect**. Ganz unten stehen die gekoppelten Rechner (beim Server
mit online/offline und Zahl der Sessions); `Entf` hebt die gewählte Kopplung sofort auf. Die Verbindung ist mit dem Noise-Protokoll verschlüsselt
und an die Schlüssel beider Rechner gebunden; ändert sich der Schlüssel des Servers, verbindet
sich der Client nicht mehr, bis die Kopplung entfernt ist. Bricht die Verbindung ab, verbindet
der Client sich selbst neu; Nachrichten gehen dabei nicht verloren.

In der Statusleiste steht der Zustand (`⇄ server on port 7420`, `⇄ connected to …`), während einer
Übertragung auf beiden Rechnern auch ihr Fortschritt, z. B. `↑ vm 340/1200 files · 1.2 GB/3.4 GB ·
45.0 MB/s · 0:52 left` (`↑` senden, `↓` empfangen; `(+1)`, wenn mehrere laufen). Denselben Text
bekommt Claude Code während des Aufrufs als Fortschrittsmeldung. In der Liste trägt eine Session mit
ungelesenen Nachrichten ` ✉`, eine über das Netz gestartete ` ⇆` — auf dem Client die vom Server
gestarteten, auf dem Server die Sessions eines Clients, die eine eigene Session gestartet hat. Ist
eine solche Session gewählt, nennt die Statusleiste ihren Auftraggeber: auf dem Client
`⇆ started by <Server> · "<Titel>"`, auf dem Server `⇆ started by "<Titel>"` (bzw.
`"an ended session"`, wenn die auftraggebende Session nicht mehr da ist).

Auf dem Server steht unter den Verzeichnissen jeder gekoppelte Client als eigener Abschnitt
(`⇄ <Rechner> · online` in Grün bzw. `· offline`) mit Titel und Zustand seiner Sessions — offline nur die Überschrift, weil der letzte Stand veraltet wäre; er lässt sich ein-
und ausklappen wie die anderen. Diese Sessions laufen auf dem Client: `Enter` zeigt nur, wo und in
welchem Verzeichnis, dazu die Adresse `<Rechner>/<Session-ID>`, unter der Sessions sie mit den
Werkzeugen erreichen, und als Merkhilfe ihren aktuellen `@name` (wie in der Fensterleiste auf dem
Client). `Entf` löscht nach einer
Rückfrage die Session auf dem Client endgültig (Prozess, Protokoll samt Einträgen in claude-tui) —
jede, auch eine am Client selbst gestartete; der Client meldet das mit einem Hinweis. Die Werkzeuge
(`session_stop` mit `delete`) dürfen dagegen nur vom Server gestartete Sessions löschen.
Öffnen, Markieren oder Umbenennen gibt es hier nicht. Den Titel einer neuen Remote-Session bestimmt die auftraggebende
Session (`title` bei `session_start`, angelehnt an ihren eigenen); claude-tui setzt ihn auf dem
Client als eigenen Titel wie `Ctrl+A r`.

**Werkzeuge für Claude:** Jede von claude-tui gestartete Session bekommt den MCP-Server
`claude-tui` (freigegeben, ohne Rückfrage). Auf dem Server:

| Werkzeug | Wirkung |
|---|---|
| `nodes` | Clients mit ihren Sessions, dazu je Client Version, Betriebssystem, erlaubte Verzeichnisse und Höchstzahl der Sessions |
| `session_start` | Session auf einem Client starten: Rechner, Verzeichnis dort, Auftrag als Prompt; optional `model` und `permission_mode` (`default`, `acceptEdits`, `plan`, `auto` — Modi ganz ohne Rückfragen nur am Client selbst) |
| `send` | Nachricht an eine Session auf einem Client (`<Rechner>/<Session-ID>`; `<Rechner>/@name` geht auch, aber nur, solange die Session nicht neu gestartet wurde) |
| `inbox` / `wait_message` | eingegangene Nachrichten abholen bzw. auf eine warten; `wait_message` mit `from` nur auf Nachrichten, deren Absender den Text enthält (Rechner, Session-ID oder Titel) |
| `session_status` / `session_stop` | Zustand einer Remote-Session abfragen bzw. sie beenden; mit `delete` wird sie auf dem Client auch gelöscht (Protokoll samt Einträgen in claude-tui), sonst bleibt sie dort gespeichert. `session_stop` wartet auf die Antwort des Clients und meldet einen Fehler (etwa „not running“) zurück |
| `session_resume` | beendete Remote-Session auf dem Client fortsetzen (mit ihrem Verlauf), optional mit neuem Auftrag (`prompt`) sowie `model` und `permission_mode` |
| `session_interrupt` | laufende Remote-Session unterbrechen wie `Esc` am Client; sie bleibt offen |
| `file_put` / `file_get` | eine Datei an die Remote-Session schicken bzw. von ihr holen |
| `dir_put` / `dir_get` | einen Ordner dort bzw. hier auf den Stand der anderen Seite bringen |
| `dir_list` | Dateien eines Ordners auf der anderen Seite mit Größe auflisten, ohne etwas zu übertragen (höchstens 500 einzeln) |

Eine vom Server gestartete Session hat `send`, `inbox`, `wait_message`, `file_put`, `file_get`,
`dir_put`, `dir_get` und `dir_list` mit dem Ziel `origin`, der auftraggebenden Session. Nachrichten tippt
claude-tui von selbst als Prompt ein (`[claude-tui message from …]`), sobald die Empfängerin fertig
ist und 3 s lang nichts getippt wurde — eine Session kann also ihren Zug beenden, statt zu warten.
Kommt eine neue Session gar nicht bis zu ihrem Auftrag, meldet der Client das der auftraggebenden
Session mit den letzten Zeilen ihres Bildschirms: wenn sie vorher auf eine Entscheidung wartet (etwa
ob dem Ordner vertraut wird — die muss jemand am Client treffen) und wenn sie vorher endet. Endet
sie später, ohne dass der Server sie beendet hat (Absturz, am Client geschlossen), kommt ebenfalls
eine Nachricht; `session_resume` setzt sie fort.
Pfade der Gegenseite gelten relativ zum Arbeitsordner ihrer Session und dürfen ihn nicht verlassen;
Dateien bis 1 GiB, geprüft per SHA-256.

**Ordnerabgleich:** `dir_put` und `dir_get` übertragen nur Dateien, die im Ziel fehlen oder sich in
Größe oder Änderungszeit unterscheiden; das Ziel übernimmt die Änderungszeit der Quelle. Ein
zweiter Aufruf nach einem Abbruch oder Fehler setzt deshalb dort fort, wo der erste aufhörte, und
ein Aufruf ohne Änderungen überträgt nichts. `exclude` überspringt Namen (`["bin", "obj",
"*.pdb"]`; `*` und `?`, ein Muster mit `/` gilt für den Pfad ab dem Ordner), `delete` löscht im
Ziel, was es in der Quelle nicht gibt (Ausgeschlossenes bleibt). Das Ergebnis nennt kopierte,
unveränderte und gelöschte Dateien, die übertragene Menge und einzelne Fehler.

**Grenzen:** Wie der Code auf den Client kommt, entscheidet die auftraggebende Session (Auftrag,
Dateien, Ordner, Repository). Auf dem Client braucht Claude
Code eine eigene Anmeldung, und das Verzeichnis muss dort schon vertraut sein (Claude fragt sonst
beim Start danach, und die Session wartet). Ein Client nimmt höchstens 4 Sessions des Servers an;
`remote.json` im Konfigurationsordner kann das (`max_sessions`) und die erlaubten Verzeichnisse
(`allowed_roots`) ändern. Server und Client brauchen dieselbe Protokollfassung — nach einem Update
beide aktualisieren; sonst nennt die Statusleiste des Clients beide Versionen.

**Aufräumen:** Beendete Sessions des Servers stehen auf dem Server weiter in der Gruppe des Clients
(`○`, Zustand `exited`) und lassen sich dort mit `Entf` löschen. Von selbst löscht der Client sie,
wenn sie 14 Tage nicht mehr geändert wurden (`keep_days`, 0 = nie); der Server vergisst Clients,
die 30 Tage nicht verbunden waren (`forget_after_days`, 0 = nie) — beides in `remote.json`.

### Dispatcher für Build- und Testläufe

Arbeiten mehrere Sessions auf einem Rechner, bauen und testen sie leicht gleichzeitig und legen ihn
lahm. Der Dispatcher verteilt solche Läufe: Eine Session fragt vor dem Lauf an und bekommt
`local` (hier laufen lassen), `remote:<Rechner>` (auf diesem Client, siehe
[Andere Rechner](#andere-rechner-remote)) oder `wait:<Platz>` (warten und später erneut fragen).
claude-tui kennt dabei keine Projekte: Welche Arten von Läufen es gibt und wie viele davon lokal
zugleich laufen dürfen, legt `dispatch.json` im Konfigurationsordner fest. Ohne diese Datei ist der
Dispatcher aus.

```json
{
  "port": 47611,
  "pools": { "test": 1, "build": 2 },
  "kinds": {
    "build": { "watch": ["MSBuild.dll", "MSBuild.exe"] },
    "unit":  { "pool": "test", "watch": ["dotnet test", "testhost", "vstest.console"],
               "remote_from_size": 4, "overflow_remote": true },
    "e2e":   { "pool": "test", "watch": ["e2e-runner"], "remote_from_size": 1 }
  },
  "nodes": [ { "name": "build-pc" }, { "name": "laptop", "on_request": true } ]
}
```

| Schlüssel | Bedeutung (Vorgabe) |
|---|---|
| `port` | fester Port auf `127.0.0.1` (47611); gilt nach einem Neustart von claude-tui |
| `pools` | lokale Läufe zugleich je Pool; ein Pool ohne Eintrag erlaubt 1 |
| `kinds.<Art>.pool` | Pool der Art (ihr eigener Name) — Arten im selben Pool teilen sich die Grenze |
| `kinds.<Art>.watch` | Textstücke in Prozessname oder Kommandozeile (ohne Groß-/Kleinschreibung), an denen die Lastmessung Läufe dieser Art erkennt — auch den startenden Befehl (`dotnet test`), damit seine Kindprozesse zu ihm zählen |
| `kinds.<Art>.remote_from_size` | ab dieser Größe lieber auf einem Client (nie) |
| `kinds.<Art>.overflow_remote` | ist lokal kein Platz, auf einen Client ausweichen statt zu warten (`false`) |
| `nodes` | Clients für Läufe, in der Reihenfolge der Bevorzugung; `on_request`: nur, wenn die Anfrage ihn nennt; je Client `max_runs`, `max_sessions` |
| `node_max_runs` / `node_max_sessions` | Vorgaben je Client: Läufe (2) und Sessions (4, höchstens so viele, wie der Client selbst annimmt) |
| `heartbeat_seconds` | ohne Herzschlag wird eine Zusage nach so vielen Sekunden frei (120) |
| `max_lease_hours` | Obergrenze jeder Zusage (12) |
| `cpu_busy_percent` | ab dieser Gesamtauslastung startet lokal nichts Neues (85; 0 = aus) |

Änderungen an der Datei gelten bei der nächsten Anfrage, außer `port`. Von mehreren claude-tui auf
einem Rechner führt die erste den Dispatcher; endet sie, übernimmt binnen 30 s eine andere.

**Entscheidung:** Ist die Anfrage groß genug (`remote_from_size`), nennt sie einen Client (`node`)
oder wünscht sie es (`remote: "prefer"`), geht sie an den ersten passenden Client: verbunden, unter
seiner Grenze für Läufe und mit Platz für eine Session — außer die anfragende Session hat dort schon
eine. Sonst lokal, wenn im Pool ein Platz frei ist, niemand davor wartet und die CPU nicht voll ist.
Sonst ausweichen (`overflow_remote`) oder warten. Wartende behalten ihren Platz, solange sie mit
ihrem Ticket wenigstens alle `heartbeat_seconds` erneut fragen.

**Was zählt:** Zusagen und gemessene Läufe, je Art das Größere von beiden. Alle 10 s misst
claude-tui die Prozesse samt Elternprozess (unter Windows mit einem dauerhaft laufenden
PowerShell, sonst mit `ps`). Ein **Lauf** ist der oberste Prozess der Elternkette, auf den ein
`watch`-Muster passt, mit allen Prozessen darunter, und er hat dessen Art: Build-Knoten und
Testhosts unter `dotnet test` zählen zusammen als ein Testlauf, nicht als Build. Ein Lauf belegt
einen Platz, solange seine Prozesse zusammen mindestens 5 % eines Kerns brauchen — auch ohne
Anfrage (Build in der IDE, Tests von Hand) und nach Ablauf seiner Zusage. Liegengebliebene,
untätige Prozesse zählen nicht; arbeitende ohne lebenden Elternprozess zählen nach ihrem eigenen
Muster. Ein neuer Lauf erscheint mit der ersten Messung nach seinem Start (bis 10 s), bis dahin
hält ihn die Zusage. Passen auf einen Prozess Muster mehrerer Arten, gilt das längste.
Eine Zusage endet mit `release`, ohne Herzschlag nach `heartbeat_seconds` oder, wenn sie an eine
`pid` gebunden ist, mit dem Ende dieses Prozesses (Absturz eingeschlossen). Wer weder Herzschlag
noch PID liefern kann (etwa ein Hook), lässt die Zusage nach `heartbeat_seconds` verfallen; danach
hält die Messung den Platz.

**Anfragen:** Als MCP-Werkzeug (Sessions in claude-tui), auf der Kommandozeile oder per HTTP:

| MCP-Werkzeug | Kommandozeile | HTTP (`POST`, JSON) |
|---|---|---|
| `dispatch_request` (`kind`, `size`, `pid`, `node`, `remote`, `ticket`, `wait_seconds`) | `claude-tui dispatch request --kind unit --size 5 [--wait 600]` | `/dispatch/request` |
| `dispatch_heartbeat` (`ticket`) | `claude-tui dispatch heartbeat --ticket T` | `/dispatch/heartbeat` |
| `dispatch_release` (`ticket`) | `claude-tui dispatch release --ticket T` | `/dispatch/release` |
| `dispatch_status` | `claude-tui dispatch status` | `/dispatch/status` |

Die MCP-Werkzeuge gibt es nur, wenn `dispatch.json` existiert. Die Session ist `session` im JSON
bzw. `--session`, sonst `CLAUDE_TUI_SESSION`. HTTP geht an `http://127.0.0.1:<port>` und braucht
`Content-Type: application/json` (so kann keine Webseite im Browser Anfragen unterschieben), z. B.
aus einem Hook:

```
curl -s -H "Content-Type: application/json" -d "{\"kind\":\"unit\",\"size\":5}" http://127.0.0.1:47611/dispatch/request
```

Antwort (eine Zeile JSON): `answer` (`local`, `remote:<Rechner>` oder `wait:<Platz>`), `decision`,
`ticket`, `reason`, bei einer Zusage `heartbeat_seconds`, bei `remote` `node`, beim Warten
`position` und `retry_seconds`. **Ist der Dispatcher nicht erreichbar, blockiert nichts:**
Kommandozeile und MCP-Werkzeug antworten `local` mit `"fallback": true`, `"priority":
"below_normal"` und `"max_local_runs": 1` — dann lokal mit niedriger Priorität und höchstens einem
Lauf. Wer HTTP direkt nutzt, behandelt einen Verbindungsfehler genauso.

## Maus

Das **Mausrad** über einem Fenster scrollt dessen Verlauf (3 Zeilen je Raste, bis zu 10 000 Zeilen;
über dem [Notizblock](#notizblock) dessen Text, über der [Todo-Liste](#todo-liste) deren Einträge, über der
[Notizübersicht](#notizübersicht) deren Sessions);
die Fensterleiste zeigt dann `↑ N lines`. Jede Eingabe in die Session springt zurück ans Ende.
Schaltet das Programm im Fenster selbst die Maus ein, bekommt es das Rad-Ereignis durchgereicht.

**Auswählen per Klick:** Ein Klick in ein Fenster (auch auf die Kopfzeile) gibt ihm den Fokus.
Ein Klick auf eine Session in der Sessionliste wählt sie aus und gibt der Liste den Fokus; ein
**Doppelklick** darauf wirkt wie `Enter` (ins Fenster der Session springen bzw. Fensterauswahl).
Ein Klick auf eine Überschrift wählt sie aus; ein weiterer Klick auf die gewählte Überschrift klappt
ihren Abschnitt ein bzw. aus.

**Offenes Menü:** Ein Klick außerhalb des Menü-Overlays schließt es und wirkt wie oben beschrieben.
Klicks und Mausrad auf dem Overlay selbst tun nichts (das Menü wird per Tastatur bedient) und
erreichen das Fenster darunter nicht. Einzige Ausnahme: Über der [Hilfe](#hilfe) scrollt das Mausrad
deren Text.

**Markieren und Kopieren in Claude:** Schaltet das Programm im Fenster selbst die Maus ein — Claude
Code tut das im Fullscreen-Modus, der bei neueren Installationen Standard ist (`/tui fullscreen`
bzw. `/tui default` schaltet um) —, gehen Klicks und Ziehen mit allen Tasten an das Programm.
Claude markiert dann selbst im Gesprächsverlauf: Ziehen markiert, Doppelklick ein Wort bzw. einen
ganzen Pfad oder eine URL, Dreifachklick eine Zeile, `Shift+Pfeil` erweitert per Tastatur (am
Rand scrollt die Ansicht mit). Kopiert wird von Claude selbst beim Loslassen (abschaltbar über
`/config` → *Copy on select*, dann `Ctrl+C` bei aktiver Markierung). Der Klick gibt dem Fenster
zugleich den Fokus. Reine Mausbewegungen (Hover) werden nicht weitergereicht.

**Eigene Markierung:** Hat das Programm die Maus nicht eingeschaltet, oder wird **Alt** beim
Klicken gehalten, markiert claude-tui selbst: Ziehen mit der linken Maustaste markiert Text (blau
hinterlegt) — nur innerhalb dieses Fensters, auch wenn die Maus darüber hinaus gezogen wird.
Beim Loslassen landet der Text in der Zwischenablage, unten in der Sessionliste steht
`copied N characters`. **Doppelklick** markiert und kopiert ein Wort. Ein einfacher Klick setzt nur
den Fokus auf das Fenster. Die Markierung verschwindet mit der nächsten Taste, dem nächsten Klick
oder beim Scrollen; markiert wird der sichtbare Ausschnitt (zum Markieren älterer Ausgabe vorher
hochscrollen). `Ctrl+C` bleibt bei Claude.

claude-tui fängt dafür die Maus ab; die Markierung des Terminals selbst gibt es weiter mit
**Shift + Ziehen**, sie erfasst aber ganze Bildschirmzeilen samt Sessionliste.

## Zustände in der Seitenleiste

| Symbol | Farbe | Zustand | Bedeutung |
|---|---|---|---|
| ✻ (animiert) | rot | working | Claude bearbeitet einen Prompt oder nutzt ein Tool. |
| ▲ | gelb | waiting | Claude fragt nach einer Freigabe (Berechtigungsdialog) oder braucht eine Eingabe. |
| (keins) | — | fertig | Claude ist fertig und wartet auf den nächsten Prompt. |
| (keins) | grau (Titel) | gespeichert | Läuft nicht, lässt sich fortsetzen. Endet ein Prozess von selbst, schließt sich sein Fenster und die Session steht wieder so in der Liste. |
| ⇄ (statt Fensternummer) | orange | läuft anderswo | Ein Claude-Prozess außerhalb von claude-tui (z. B. in einem anderen Terminal) hat die Session offen. Öffnen fragt erst nach (Hintergrund-Sessions: `claude attach`, ohne Rückfrage). |

Die Formen unterscheiden sich auch ohne Farbe.

Die Erkennung ist eine Heuristik über Ausgabe-Aktivität und Bildschirmtext, siehe
[Architektur](architektur.md).

**Läuft anderswo** erkennt claude-tui an der Datei, die Claude Code je laufendem Prozess unter
`~/.claude/sessions/<PID>.json` ablegt, solange der Prozess noch existiert; bei älteren
Claude-Code-Versionen ohne diese Datei daran, dass das Protokoll in den letzten 10 s geschrieben
wurde, ohne dass die Session in claude-tui läuft (dann nur, solange sie arbeitet). Die Kennzeichnung
folgt mit einigen Sekunden Verzögerung. Beim Start setzt claude-tui eine Session aus `state.json`, die
gerade anderswo läuft, nicht fort, sondern meldet „… runs elsewhere – not reopened“ — eine
Hintergrund-Session öffnet es dagegen mit `claude attach`.

**Sessionwechsel in Claude:** Lädt man in einem Fenster mit `/resume` eine andere Session oder
beginnt mit `/clear` eine neue, zeigen Fensterleiste und Sessionliste kurz danach die neue Session; die vorherige steht weiter als gespeicherte Session in
der Liste. Schnellwahl-Nummer, Gruppe, Wichtig-Kennzeichen und Notiz gehen bei `/clear` auf die neue Session über, bei
`/resume` bleiben sie bei der vorherigen. Dafür schaltet claude-tui in den Sessions, die es startet,
Claudes Agent View ab (`disableAgentView`): `/resume` wechselt dann im selben Prozess, statt die
Session in den Hintergrund zu verlegen, und `←` am leeren Prompt öffnet keine Agent View.

Eine Kopie der Unterhaltung, zu der man wechseln kann, legt **`/branch`** an: Das Fenster zeigt
danach die Kopie, das Original steht weiter in der Sessionliste. `/fork` erzeugt ohne Agent View
dagegen nur einen Subagenten innerhalb der Session — keine eigene Session, also auch kein Eintrag
in der Liste.

Endet ein Prozess in einem Fenster, nennt der Hinweis „… has exited: …“ die letzte Zeile, die er auf
den Bildschirm geschrieben hat (meist die Fehlermeldung).

**Hinweis auf wartende Sessions:** Wechselt eine Session, die nicht im Fenster mit Fokus liegt
(auch eine Hintergrund-Session ohne Fenster), auf **waiting**, läutet claude-tui einmal die
Terminal-Glocke (BEL) und zeigt unten in der Sessionliste `"<Titel>" is waiting`. Das
passiert nur beim Wechsel, nicht dauerhaft.
`CLAUDE_TUI_NO_BELL=1` schaltet die Glocke ab; der Hinweis bleibt. Ob und wie die Glocke zu hören
oder zu sehen ist, stellt das Terminal ein (Windows Terminal: `bellStyle`).

Den Zustand meldet Claude Code selbst über **Hooks**: claude-tui startet jede Session mit
`--settings` und eigenen Hook-Einträgen, die per HTTP an claude-tui melden (Prompt abgeschickt
oder Tool genutzt = working, Freigabedialog = waiting, Antwort fertig = kein Zustand). Liegt für
eine Session (noch) keine Meldung vor — etwa bei einem eigenen Befehl ohne Hook-Unterstützung —,
greift die frühere Heuristik: Ausgabe in den letzten 1,5 s = working (ohne das Neuzeichnen kurz
nach Scrollen oder Klicken mit der Maus), Rückfrage-Text auf dem
Bildschirm („Do you want to …“) = waiting, sonst fertig. Nach einer Eingabe in eine Session,
die gerade wartet oder arbeitet, entscheidet bis zur nächsten Meldung ebenfalls die Heuristik
(z. B. nach einer abgelehnten Freigabe oder einem Abbruch mit `Esc`). Details in
[Architektur](architektur.md#hooks).
