# claude-tui

Ein Terminal-Arbeitsplatz für mehrere Claude-Code-Sessions, geschrieben in Rust. Links eine
Seitenleiste mit allen Sessions und ihrem Zustand (working, waiting),
rechts bis zu vier Sessions in echten PTYs. Die Idee stammt von
[herdr](https://github.com/ogulcancelik/herdr); Code ist nicht übernommen.

![claude-tui mit drei Sessions: working, waiting, ready](docs/screenshot.png)

## Features

Details zu allem stehen in der [Bedienung](docs/bedienung.md).

**Fenster und Layout**

- Bis zu **4 Sessions gleichzeitig** in echten PTYs.
- **Feste Fensterplätze**: 1 oben links, 2 oben rechts, 3 unten links, 4 unten rechts; fehlende
  Fenster lassen keine Lücke (z. B. 1 und 3 übereinander, 2 allein über die ganze Fläche).
- **Zoom** wie in tmux: ein Fenster bekommt die ganze Fläche, die übrigen Sessions laufen weiter.
- **Sessionliste ausblendbar**, damit die Fenster die volle Breite bekommen.
- **Todo-Liste** (`Ctrl+A d`): Einträge zum Abhaken, mehrzeilig, Reihenfolge per Verschieben;
  steht als `☰Todo (offene)` unter dem Notizblock in der Sessionliste.
- **Notizübersicht** (`Ctrl+A m`): die Notizen aller Sessions untereinander, je Session mit
  Zustand und Farbe wie in der Sessionliste; `Enter` bzw. `1`–`4` öffnet die gewählte Session.
- **Notizblock** (`Ctrl+A p`): freier Text unabhängig von den Sessions, in einem Fenster nach Wahl,
  mit Zeilenumbruch und Scrollbar; steht als `✎ Notepad (Zeilen)` ganz oben in der Sessionliste
  und wird automatisch gespeichert.
- Fokuswechsel mit `Ctrl+Pfeil`, Fokus erkennbar an der blau hinterlegten Kopfzeile.
- Der Hintergrund ist der des Terminals, also derselbe wie in Claude Code.

**Sessionliste**

- Alle gespeicherten Claude-Code-Sessions (`~/.claude/projects`), gruppiert nach Arbeitsverzeichnis,
  laufende zuerst (in Startreihenfolge, springen also nicht).
- Je Session: Zustand, Titel (`/rename`, KI-Titel oder letzter Prompt), Fensternummer und Zeit seit
  der letzten Aktivität bzw. Wartezeit.
- **Wichtig** (`Ctrl+A w` oder Claudes `/color`): eigener Arbeitsstand je Session, wichtige
  Sessions mit orangem Titel.
- **Eigene Gruppen** (⚑) unabhängig vom Verzeichnis.
- **Notizen** je Session (`Ctrl+A t`): mehrzeilig unten im Fenster, `✎` in der Liste.
- Abschnitte mit **Anzahl** der Sessions, **einklappbar** (`←`/`→`, Menü); eingeklappt zeigt die
  Überschrift den dringlichsten Zustand.
- **Suche** (`Ctrl+F`): filtert die Liste beim Tippen nach Titel, Gruppe oder Verzeichnis.
- **Filter** (`Ctrl+A i`): nur Sessions in Fenstern und solche, die arbeiten, warten oder wichtig sind.
- **Schnellwahl:** `Alt+1`–`9` gibt einer Session eine Nummer, `Ctrl+1`–`9` springt zu ihr.
- Sessions **fortsetzen** (`--resume`), **löschen**, mehrere markiert oder nach Alter (älter als
  1 Tag / 1 Woche / 1 Monat) löschen.
- Neue Session mit **Verzeichnisauswahl**: Tab-Ergänzung und zuletzt genutzte Verzeichnisse.
- Startet sofort aus einem Cache, neue Sessions werden im Hintergrund nachgelesen.

**Zustände**

- **working** (rot, animiert), **waiting** (gelb, nur bei einer Rückfrage), gespeichert, **läuft
  anderswo** (`⇄`), in der Liste und in der Fensterleiste; ist Claude fertig, steht kein Zustand da.
- Zustand kommt über **Hooks** direkt von Claude Code. Die eigene `~/.claude/settings.json` bleibt
  dabei unverändert, und ohne Hook-Meldung greift eine Heuristik.
- **Hinweis auf wartende Sessions:** Terminal-Glocke und Meldung, wenn eine Session außerhalb des
  Fokus auf dich wartet.
- Erkennt Sessions, die **außerhalb von claude-tui** laufen, und fragt vor dem Öffnen nach.
  Hintergrund-Sessions (`claude --bg`) verbindet es per `claude attach`.
- Sessionwechsel in Claude (`/resume`, `/clear`, `/branch`) übernehmen Fenster und Liste.

**Andere Rechner (Remote)**

- Eine Session lagert Arbeit auf einen anderen Rechner aus (z. B. lange Testläufe auf einer VM):
  Ein Rechner ist **Server**, die anderen verbinden sich als **Client** (`Ctrl+A l`). Verbindung
  verschlüsselt (Noise), Kopplung per Code-Vergleich am Server.
- Claude bekommt dafür **MCP-Werkzeuge**: Sessions auf dem Client starten (mit Modell und
  Berechtigungsmodus), fortsetzen, unterbrechen, beenden oder ganz löschen; Nachrichten in beide
  Richtungen; Dateien und ganze Ordner abgleichen (nur Änderungen), Verzeichnisse ansehen.
- **Antworten kommen von allein:** Ist die auftraggebende Session untätig, tippt claude-tui
  eingehende Nachrichten als Prompt ein. Hängt eine Remote-Session (z. B. am Ordner-Vertrauen) oder
  endet sie unerwartet, meldet der Client das mit den letzten Bildschirmzeilen.
- Auf dem Server stehen die Clients mit ihren Sessions in der Liste (`online` grün, offline ohne
  Sessions); `Entf` löscht eine Remote-Session, auch eine am Client selbst gestartete. `⇆` markiert über das Netz gestartete Sessions,
  die Statusleiste nennt ihren Auftraggeber.
- **Dispatcher für Build- und Testläufe:** Sessions fragen vor einem Lauf an und bekommen
  „lokal“, „auf Rechner X“ oder „warten“ — nach Grenzen aus `dispatch.json` und der gemessenen
  Last, auch von Läufen, die nicht fragen. Per MCP-Werkzeug, Kommandozeile oder HTTP (für Hooks).
- **Fortschritt** großer Übertragungen (Dateien, Bytes, Tempo, Restzeit) in der Statusleiste und
  für Claude. Alte Remote-Sessions und lange offline gebliebene Clients werden aufgeräumt.

**Bedienung**

- Alle Befehle im **`Ctrl+A`-Menü**, das über dem Bereich mit dem Fokus erscheint.
- **Hilfeseite** im Menü (`h`) mit allen Tasten, Zuständen und Menüpunkten.
- **Maus:** Klick setzt den Fokus, Doppelklick öffnet eine Session, das Mausrad scrollt den Verlauf
  (bis zu 10 000 Zeilen).
- **Markieren und Kopieren:** Claudes eigene Markierung im Fullscreen-Modus oder die von claude-tui
  (mit `Alt`), direkt in die Zwischenablage.
- `Shift+Enter` fügt in Claude einen Zeilenumbruch ein.

**Start und Wiederherstellen**

- Beim Start kommen die Sessions des letzten Laufs in ihre Fenster zurück, samt Fokus, Layout,
  Gruppen, Notizen, Notizblock, Todo-Liste und Schnellwahl-Nummern.
- Die Claude-Prozesse starten **nacheinander**, damit sie sich nicht gegenseitig ausbremsen.
- Eigener Startbefehl möglich, z. B. `claude-tui "claude --model opus"`.
- Zeitmessung für die Fehlersuche mit `CLAUDE_TUI_TRACE=1`.

**Installation und Updates**

- Eine einzelne Datei für Windows, Linux und macOS. `install` / `uninstall` tragen sie in den PATH
  ein bzw. entfernen sie, ohne Adminrechte.
- **Tägliche Update-Prüfung** auf GitHub. Updates werden nie ungefragt installiert (`Ctrl+A u`), die
  heruntergeladene Datei wird per SHA-256 geprüft.

## Aufbau

| Ordner | Inhalt |
|---|---|
| `src/` | Rust-Quellcode; `Cargo.toml` liegt im Wurzelordner |
| `docs/` | Dokumentation: [Bedienung](docs/bedienung.md), [Architektur](docs/architektur.md), [Build & Release](docs/release.md), [Code-Richtlinien](docs/code-richtlinien.md) |

## Installieren

Fertige Programme für Windows und Linux gibt es unter
[Releases](https://github.com/NicoMertens/claude-tui/releases) — je Plattform eine einzelne Datei
`claude-tui-v<Version>-<Ziel>[.exe]`. Herunterladen (unter Linux `chmod +x`), dann:

```
claude-tui install     # kopiert sich an einen festen Ort und trägt ihn in den PATH ein
```

Unter macOS selbst bauen ([Selbst bauen](#selbst-bauen)) und die Binary aus `target/release/`
genauso installieren; `claude-tui update` findet dort keine Release-Datei.

Danach startet `claude-tui` in jedem neuen Terminal. Unter Windows landet es in
`%LOCALAPPDATA%\Programs\claude-tui` (Benutzer-PATH, keine Adminrechte), unter Linux/macOS in
`~/.local/bin`. Windows in einem Schritt (PowerShell):

```powershell
$exe = "$env:TEMP\claude-tui.exe"
$url = (irm https://api.github.com/repos/NicoMertens/claude-tui/releases/latest).assets |
  ? name -like '*x86_64-pc-windows-msvc.exe' | % browser_download_url
iwr $url -OutFile $exe; & $exe install
```

**Updates:** claude-tui schaut beim Start höchstens einmal am Tag auf GitHub nach einer neuen
Version und zeigt sie in der Menübox an (`Ctrl+A u` installiert sie). Von Hand: `claude-tui update`.
Abschalten: Umgebungsvariable `CLAUDE_TUI_NO_UPDATE_CHECK=1`. Entfernen: `claude-tui uninstall`.

`install`, `update` und `uninstall` gibt es ab v0.2.0.

## Selbst bauen

```
cargo run --release    # bauen und starten, jede Session startet `claude`
```

Die gebaute App liegt danach unter `target/release/claude-tui`.

## Lizenz

[MIT](LICENSE)
