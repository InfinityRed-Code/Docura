# Glossar und Regeln der Übersetzung (Issue #63)

Die Oberfläche ist Deutsch (Standard) und Englisch (`apps/desktop-tauri/ui/src/i18n.ts`).
`ui/tests/i18n.test.mjs` prüft die Regeln, die sich prüfen lassen.

## Regeln für das Englische

- **US-Englisch**, wie Windows und die meisten PDF-Programme: *color*, *gray*,
  *center*, *rasterize*, *canceled*, *license*.
- **Satz-Großschreibung** für Beschriftungen, Knöpfe, Menüs, Gruppen und
  Titel (Windows-Stil): *Fit width*, *Save as*, *Text recognition*. Groß
  bleiben nur Eigennamen und Abkürzungen (PDF, PDF/A, OCR, Office, Windows,
  Ghostscript, Excel …).
- **Choose**, nicht *pick*, für Dateien, Ordner und Optionen.
- **Fehlermeldungen als Satz**, der sagt, was nicht ging: *Could not save
  the signature: {e}*, *Merging failed: {e}* – nicht *save signature error*.
- **Keine Großbuchstaben zur Betonung** (*not*, nicht *NOT*).
- Platzhalter (`{name}`) in beiden Sprachen gleich; beide Wörterbücher haben
  dieselben Schlüssel.
- Kurz genug für die Stelle: Ribbon-Beschriftungen ein bis zwei Wörter,
  Erklärungen in den Tooltips.

## Kernbegriffe

| Deutsch | Englisch | Bemerkung |
|---|---|---|
| Anmerkung | annotation | Oberbegriff für Kommentare, Markierungen, Formen |
| Kommentar | comment | |
| Notiz (Haftnotiz) | note | nicht *sticky* |
| Hervorheben / Unterstreichen / Durchstreichen | highlight / underline / strikethrough | nicht *strikeout* |
| Stift (Freihand) | pen | Anmerkungsart *Ink* heißt *Pen* |
| Schwärzen, Schwärzung | redact, redaction | |
| Metadaten bereinigen | clean metadata | |
| Formularfeld | form field | |
| Unterschrift (handschriftlich) | signature | |
| digitale Signatur / digital signieren | digital signature / sign digitally | |
| Zertifikat | certificate | |
| Miniaturen (Seitenleiste) | pages (tab), page thumbnails | Tab heißt *Pages* |
| Gliederung | outline / bookmarks | |
| Seiten zusammenführen / teilen | merge / split | |
| Wasserzeichen | watermark | |
| Kopf-/Fußzeile | header/footer | |
| Texterkennung | text recognition (OCR) | |
| PDF/A-Stufe | PDF/A level | |
| Konverter | converter | integriert = *built-in* |
| virtueller Drucker | virtual printer | „Als PDF drucken“ = *Print to PDF* |
| Druckauftrag | print job | |
| Treiber, Klassentreiber | driver, class driver | |
| freie Formate (Papier) | custom sizes | |
| Ausgabeordner | output folder | |
| Einstellungen speichern / verwerfen | save / discard | |
| Abbrechen | cancel | |
| Durchsuchen… | browse… | |
| Auswählen | choose | |

## Was nicht übersetzt ist

- Meldungen, die der Rust-Teil als Text liefert (`Err(format!(…))`), zeigen
  sich in Hinweisen wie „Speichern fehlgeschlagen: {e}“ als `{e}` auf
  Englisch. Wo der Grund wichtig ist, liefert das Backend inzwischen eine
  Fehlerart, die die Oberfläche übersetzt (Speichern #40, Druckaufträge,
  PDF/A); die übrigen sind technische Details für Fehlerberichte.
- `printer-setup.log` und andere Protokolle bleiben Englisch.
