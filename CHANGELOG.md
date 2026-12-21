# Änderungen

Je Version die wichtigsten Neuerungen für Nutzer, ein Punkt je Zeile (GitHub bricht im Release-Text
jede Zeile um). Der Abschnitt der Version aus `Cargo.toml` wird beim Release als Beschreibung
übernommen (siehe [docs/release.md](docs/release.md)).

## 1.24.0

## 1.23.0

- Releases enthalten keine macOS-Dateien mehr (GitHub stellte die macOS-Runner nicht zuverlässig bereit); unter macOS selbst bauen.
- Dispatcher: Die Lastmessung zählt jeden laufenden Build- oder Testlauf einzeln (je oberstem Prozess) und ordnet Kindprozesse über die Elternkette zu — Build-Knoten in der Build-Phase von `dotnet test` belegen den Platz des Testlaufs, nicht eines Builds.
- Dispatcher für Build- und Testläufe: Sessions fragen vor einem Lauf an (MCP-Werkzeug `dispatch_request`, `claude-tui dispatch` oder HTTP) und bekommen „lokal“, „auf Rechner X“ oder „warten“; Grenzen und Arten von Läufen stehen in `dispatch.json`, gemessene Last zählt mit.
- `Entf` auf dem Server löscht jede Session eines Clients, nicht mehr nur die vom Server gestarteten; der Client meldet das mit einem Hinweis (Client und Server brauchen 1.23.0).
- Beenden, Unterbrechen, Fortsetzen und Dateizugriffe aus der Ferne lehnt der Client nicht mehr mit „not started by this server“ ab, wenn sich die Session-ID einer vom Server gestarteten Session geändert hat (etwa nach `/clear`).

## 1.22.0

- Remote-Sessions werden überall mit `<Rechner>/<Session-ID>` adressiert (`nodes`, `Enter` auf dem Server); der `@name` steht nur noch als Merkhilfe daneben, weil Claude Code ihn bei jedem Neustart der Session neu vergibt.

## 1.21.0

- `session_resume` setzt eine beendete Remote-Session auf dem Client mit ihrem Verlauf fort, auf Wunsch mit neuem Auftrag.
- `session_interrupt` unterbricht eine Remote-Session wie `Esc` am Client.
- Endet eine Remote-Session, ohne dass der Server sie beendet hat (Absturz, am Client geschlossen), erfährt das die auftraggebende Session mit den letzten Bildschirmzeilen.
- Über das Netz gestartete Sessions tragen auf beiden Rechnern ` ⇆`; ist eine gewählt, nennt die Statusleiste die auftraggebende Session (auf dem Client mit dem Server).
- Ist ein Client offline, zeigt der Server in dessen Gruppe keine Sessions mehr an (ihr letzter Zustand wäre veraltet); `nodes` nennt ihren Zustand dann „unknown“.
- Neue Protokollfassung 4: Server und Client brauchen beide 1.21.0; bei einem Unterschied nennt der Client beide Versionen.

## 1.20.0

- In der Überschrift eines Clients ist „online“ grün, solange er verbunden ist.
- Kommt eine Remote-Session nicht bis zu ihrem Auftrag – sie wartet vorher auf eine Entscheidung, etwa ob dem Ordner vertraut wird, oder endet –, erfährt das die auftraggebende Session samt den letzten Bildschirmzeilen.
- `session_stop` kann eine Remote-Session mit `delete` auf dem Client auch löschen, statt sie dort nur zu beenden – so bleiben dort keine Protokolle liegen. In der Sessionliste des Servers geht das mit `Entf` auf der Remote-Session.
- `session_stop` und `Entf` melden zurück, ob der Client die Session beendet bzw. gelöscht hat.
- Beendete Remote-Sessions bleiben auf dem Server in der Gruppe ihres Clients sichtbar und lassen sich dort löschen.
- Automatisch aufräumen: Der Client löscht beendete Sessions des Servers nach 14 Tagen, der Server vergisst Clients nach 30 Tagen ohne Verbindung (einstellbar in `remote.json`).
- Neue Protokollfassung: Server und Client müssen beide auf 1.20.0 sein. Künftig nennt der Client bei verschiedenen Fassungen beide Versionen, statt dass die Verbindung ohne Grund scheitert.
- `session_start` kann Modell (`model`) und Berechtigungsmodus (`permission_mode`: `default`, `acceptEdits`, `plan`, `auto`) der Remote-Session wählen.
- `nodes` zeigt je Client Version, Betriebssystem, erlaubte Verzeichnisse und die Höchstzahl der Sessions.
- `dir_list` listet einen Ordner auf der anderen Seite mit Dateigrößen, ohne etwas zu übertragen.
- `wait_message` kann mit `from` nur auf Nachrichten eines bestimmten Absenders warten.
- Fortschritt bei Datei- und Ordnerübertragungen: Die Statusleiste zeigt auf beiden Rechnern Dateien, Bytes, Tempo und Restzeit; Claude Code bekommt denselben Stand als Fortschrittsmeldung.

## 1.19.0

- Sessions können Arbeit an andere Rechner abgeben: `Ctrl+A l` macht claude-tui zum Server (Port) oder Client (Server und Port), verschlüsselt mit dem Noise-Protokoll und nach Bestätigung eines Kopplungscodes. Über die Werkzeuge des MCP-Servers `claude-tui` startet eine Session auf dem Server eine Session auf einem Client, beide schicken sich Nachrichten, kopieren Dateien und gleichen Ordner ab (übertragen wird nur, was fehlt oder sich geändert hat); Nachrichten tippt claude-tui ein, sobald die Empfängerin fertig ist.
- Auf dem Server zeigt die Sessionliste unter den Verzeichnissen jeden gekoppelten Client als einklappbaren Abschnitt (online/offline) mit dessen Sessions und ihrem Zustand; den Titel einer neuen Remote-Session bestimmt die auftraggebende Session.
- Die unterste Zeile ist eine heller hinterlegte Statusleiste über die ganze Breite: links Suche, Filter und Hinweise, rechts markierte Sessions, Update und Remote-Verbindung. Links steht `Ctrl+A menu`, solange es nichts anderes zu melden gibt.

## 1.18.0

- Kopfzeilen ohne Fokus sind dunkelblau statt grau, die Kennung `[n]` auf gedämpft blauem Feld: so sind sie nicht mehr mit Claudes grau hinterlegter Prompt-Zeile zu verwechseln.

## 1.17.0

- `Ctrl+A r` gibt der Session einen eigenen Titel in claude-tui: ein Eingabefeld zeigt den bisherigen. Claude Code und der `@name` für andere Sessions bleiben unverändert; leer heißt wieder Claudes Titel.
- „Recently closed …“ liegt jetzt auf `Ctrl+A v` (vorher `r`).

## 1.16.0

- Die Fensterleiste zeigt hinter dem Titel den Namen, unter dem andere Claude-Sessions diese Session finden (z. B. `@dataline-96`). Ohne `/rename` weicht er vom angezeigten Titel ab – wer Claude eine andere Session nennen will, nimmt diesen Namen.
- Mit `/color` gesetzte Farben markieren eine Session als wichtig, jetzt auch Farben, die schon vor dem Start von claude-tui gesetzt waren. Ein mit `Ctrl+A w` geänderter Stand bleibt über Neustarts erhalten, solange die Farbe gleich bleibt.
