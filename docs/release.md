# Build & Release

## Lokal

Voraussetzung: Rust über [rustup](https://rustup.rs) (unter Windows zusätzlich die
„Desktopentwicklung mit C++“-Build-Tools von Visual Studio).

```
cargo run --release        # bauen und starten
cargo build --release      # nur bauen → target/release/claude-tui(.exe)
```

Die fertige Binary bleibt, wie in Rust üblich, in `target/release/`. `target/` ist der Build-Cache
von Cargo, im Git ignoriert und jederzeit mit `cargo clean` löschbar.

## Branches

| Branch | Zweck |
|---|---|
| `develop` | Hauptbranch, hier wird entwickelt |
| `release` | Jeder Push hierauf erzeugt ein Release |

## GitHub Actions

| Workflow | Auslöser | Was passiert |
|---|---|---|
| `ci.yml` | Push auf `develop`, Pull Request | `cargo fmt --check`, `clippy -D warnings`, `cargo test` auf Windows, Linux, macOS |
| `release.yml` | Push auf `release` (oder manuell) | Version aus `Cargo.toml` lesen, ihren Abschnitt aus `CHANGELOG.md` holen, Build für 5 Ziele, GitHub-Release mit Tag `v<Version>`, Beschreibung, Binaries und Prüfsummen |

Ziele: `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`.
Für macOS gibt es keine Release-Dateien mehr: Die gehosteten macOS-Runner haben die Jobs mehrfach nicht
angenommen und damit das ganze Release blockiert. Die CI prüft macOS weiter; dort baut man selbst
(siehe oben).

## Release-Dateien

Je Ziel die nackte Binary `claude-tui-v<Version>-<Ziel>` (unter Windows mit `.exe`) — kein
Entpacken nötig, und genau diese Datei lädt auch `claude-tui update`. Dazu `sha256.sum` mit den
SHA-256-Prüfsummen aller Dateien (prüfen mit `sha256sum -c sha256.sum`).

Übergangsweise liegt je Ziel zusätzlich das alte Archiv bei (`.zip` unter Windows, sonst `.tar.gz`,
darin Binary und `README.md`), weil der Updater bis v0.5.0 danach sucht. Fällt weg, sobald keine
dieser Versionen mehr im Einsatz ist.

## Änderungsliste

`CHANGELOG.md` führt je Version (`## 1.17.0`) die wichtigsten Neuerungen für Nutzer, auf Deutsch, ein
Punkt je Zeile. Ein Eintrag entsteht mit der Änderung selbst, nicht erst beim Release; interne
Umbauten und kleine Korrekturen ohne spürbare Wirkung gehören nicht hinein.

Beim Release wird der Abschnitt der Version aus `Cargo.toml` zur Beschreibung des GitHub-Releases,
GitHub hängt den Link „Full Changelog“ an. Fehlt der Abschnitt oder ist er leer, bricht der Lauf vor
dem Build ab.

## Release erstellen

Released wird die Version, die gerade in `develop` steht; erst danach wird sie für die nächste
Runde erhöht.

1. Prüfen, dass `CHANGELOG.md` für diese Version vollständig ist.
2. `develop` in `release` mergen und pushen:

   ```
   git checkout release
   git merge --ff-only develop
   git push origin release
   ```

   Der Workflow legt Tag `v<Version>` und Release mit der Beschreibung aus `CHANGELOG.md` an.
3. Zurück auf `develop` die Version in `Cargo.toml` erhöhen (z. B. `0.1.0` → `0.2.0`), `cargo build`
   aktualisiert `Cargo.lock`; in `CHANGELOG.md` oben einen leeren Abschnitt für die neue Version
   anlegen, alles committen und pushen.

Wird die Erhöhung vergessen, bricht der nächste Release-Lauf vor dem Build ab, weil es den Tag
schon gibt. Weil `release` nur per Fast-Forward nachgezogen wird, enthält er nie eigene Commits.

`Cargo.lock` ist eingecheckt, und alle Workflows bauen mit `--locked` — Releases enthalten
damit exakt die getesteten Abhängigkeitsversionen. Abhängigkeiten aktualisieren: `cargo update`,
danach den geänderten `Cargo.lock` mit committen.
