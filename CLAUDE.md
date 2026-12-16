# Docura PDF – Regeln für die Arbeit am Repository

Diese Regeln hat der Owner festgelegt. Sie gelten in jeder Sitzung, auf
jedem Rechner und für jeden Agenten, der hier arbeitet.

## Versionsnummern (MAJOR.MINOR.PATCH)

- **Fehlerkorrektur (Bug-Issue) = Patch:** nur die dritte Stelle, z. B.
  1.9.0 → 1.9.1.
- **Feature = Minor:** die zweite Stelle, Patch auf 0, z. B. 1.9.1 → 1.10.0.
- Minor und Patch zählen bis 99: **1.10 ist nicht 2.0**; nach 1.9 kommt 1.10.
- **Major nur auf ausdrückliche Anweisung des Owners**, bei grundlegendem
  Umbau mit deutlich spürbarem, sichtbarem Unterschied für die Nutzer
  (komplettes Refactoring, Rebuild, Redesign). Nie von selbst erhöhen.
- **Jeder PR, der ein Issue umsetzt, erhöht die Version** an der passenden
  Stelle, im selben PR:
  - Workspace-`Cargo.toml` (`[workspace.package] version`) und
    `Cargo.lock` (nur die Workspace-Crates, `cargo build` aktualisiert sie),
    `apps/desktop-tauri/src-tauri/tauri.conf.json`,
    `apps/desktop-tauri/ui/package.json`, Versionsangabe im README;
  - `CHANGELOG.md`: der Eintrag steht unter `## [x.y.z] — JJJJ-MM-TT`
    (darüber bleibt ein leeres `## [Unreleased]`).
  - Bauen mehrere offene PRs aufeinander auf, bekommt jeder seine eigene
    Nummer in Merge-Reihenfolge; nach einem Merge die Nummern der übrigen
    prüfen.
- Ein GitHub-Release (signierter Build) entsteht auf Anweisung; die
  Version steht dann schon fest.

## Doku im selben Commit

Vor jedem Commit, der Verhalten ändert: README, `docs/roadmap.md` und
`CHANGELOG.md` (Keep a Changelog, Englisch) im selben Commit nachziehen.
Ausnahme: rein interne Änderungen ohne Verhaltensänderung (Refactoring,
nur Tests, Werkzeuge).

## Abhängigkeiten aktuell halten

- **Regelmäßig prüfen**, mindestens vor jedem Release und zu Beginn eines
  neuen Arbeitsblocks, wenn die letzte Prüfung länger als etwa zwei Wochen
  her ist:
  - Rust: `cargo update --dry-run` (kompatible Updates aller Pakete;
    **nicht** `--workspace`, das nimmt nur die eigenen Crates) und
    neue Major-Versionen der direkten Abhängigkeiten (`Cargo.toml` der
    Crates, z. B. mit `cargo search <crate>` oder crates.io);
  - UI: `pnpm --dir apps/desktop-tauri/ui outdated`;
  - Toolchain in `mise.toml` / `rust-toolchain.toml`, Tauri-CLI.
- **Aktualisieren, solange Build und Entwicklung funktionieren:** alle
  Tests (`cargo test --workspace`, `pnpm test`, `pnpm test:browser`),
  `cargo clippy`, `tsc`, ein Release-Build (`mise run build`) und, wo
  betroffen, die PDF/A-Prüfung (`mise run pdfa-check`) müssen danach grün
  sein. Was bricht und sich nicht mit vertretbarem Aufwand anpassen lässt,
  bleibt auf der alten Version; der Grund kommt in den PR.
- Ein Update der Tauri-CLI verlangt, die „Docura:“-Blöcke von
  `nsis/installer.nsi` auf die neue Upstream-Vorlage zu übertragen
  (`tests/installer.rs` erzwingt das).
- Updates kommen als eigener PR („Abhängigkeiten aktualisiert“) und zählen
  als Patch.

## Druckweg: mindestens so schnell wie Ghostscript

Der virtuelle Drucker und seine Konverter (`pdf_ps`, `pdf_xps`) müssen auf
denselben Aufträgen mindestens so schnell sein wie Ghostscript. Bei
Änderungen am Druckweg messen (`scripts/printer-bench.ps1`,
`xps2pdf --bench`) und das Ergebnis in den PR schreiben.
