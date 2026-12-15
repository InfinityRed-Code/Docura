# Freie Seitengrößen für „Docura PDF“ (Issue #50)

Stand: 15.12.2026, **umgesetzt** (Branch `InfinityRed-Code/free-sizes-xps`):
Treiberpaket 2.0 (GPD, XPS) und Konverter `pdf_xps` in der App, über einen
signierten Testbuild auf dem Entwicklungsrechner von 1.8.0 aus installiert
und mit Word und Excel über den echten Drucker geprüft (siehe unten,
„Ende-zu-Ende über den installierten Drucker“). Die Prototyp-Varianten
(`printer-driver-xps*`, `printer-driver-xps-proto.ps1`) liegen nur noch in
der Git-Historie.

## Problem

Das Paket „Docura PDF Driver“ (#31, 1.8.0) nutzt Microsofts PostScript-
Konfiguration (`PrintConfig.dll` mit PPD) und den Filter `MSxpsPS.dll`.
`PrintConfig.dll` setzt im PPD-Modus `DMPAPER_USER` nicht in eine
PostScript-Sondergröße um: Freie Seitengrößen aus Word kommen als Letter
an (`docs/printer-driver.md`).

## Ansatz: GPD-Treiber mit XPS-Ausgabe

`PrintConfig.dll` kennt im **GPD-Modus** (Unidrv-Beschreibung) die Option
`CUSTOMSIZE` und übernimmt `DMPAPER_USER`. Microsofts eigener Treiber
„Microsoft enhanced Point and Print driver“ (`prnms004`) ist so gebaut:
GPD und eine **leere Filter-Pipeline** (`<Filters />`). Der Spooler
schreibt den Auftrag dann als **XPS** an den Anschluss, ohne jeden eigenen
Code im Treiber. Docura wandelt das XPS selbst in PDF (`pdf_xps`, neu).

Microsofts eigener XPS→PDF-Filter (`PDFRenderFilter.dll`, „Microsoft Print
to PDF“) kommt nicht in Frage: Er war im Testbuild 1.4.90 1,1- bis 2,2-mal
langsamer als der Ghostscript-Weg (`docs/replace-ghostscript.md`), und die
Vorgabe ist: mindestens so schnell wie Ghostscript.

## Prototyp und Messung (15.12.2026)

`apps/desktop-tauri/src-tauri/printer-driver-xps-b/` („Docura XPS Test B“:
GPD wie `unisharev4.gpd` mit `*Name`-Texten, Letter/A4/A3/A0 und
`CUSTOMSIZE` bis 3277 mm, leere Pipeline), signiert mit
`build-printer-driver.ps1 -Files … -Catalog docuraxpsb.cat`, importiert mit
`scripts/printer-driver-xps-proto.ps1` (eine UAC-Abfrage), geprüft mit
`scripts/printer-driver-xps-probe.ps1` (ohne Rechte). Belege:
`Documents\rustpdf-evidence\issue-50\probe1`, Korpus unter `…\corpus`.

| Auftrag | Seite im XPS |
|---|---|
| Word, eigene Seitengröße 123 × 456, 300 × 500, 400 × 550 mm | exakt |
| Word, 500 × 300 mm (quer) | 500 × 300 mm |
| Word A3, A4, A3 quer | exakt |
| GDI `DMPAPER_USER` 500 × 300, 1000 × 700 mm | exakt |
| GDI A0, A1, A2, Arch D, ANSI E (als Maße geschickt) | exakt |
| Excel A3 | exakt |

Damit ist der Weg belegt: **Words freie Größen kommen bis in die
Seitenbeschreibung durch.**

Weitere Befunde:

- Variante A (gleiche GPD mit `StdNames.gpd`/`*rcNameID`) wird importiert,
  aber eine Warteschlange damit scheitert (`0x800703EB`). Ursache offen
  (Kandidat: fehlende Raster-Befehle in `Resolution`, die B von Microsoft
  übernommen hat).
- In Variante B erscheinen die Papiernamen der Treiber-Formate in .NET
  verstümmelt (ASCII als UTF-16 gelesen, z. B. „敌瑴牥“ für „Letter“);
  Windows-Standardformate (Letter, A3, A4 mit DMPAPER-Nummern) stimmen.
  Muss vor einer Auslieferung gelöst werden (Namen über Ressourcen oder
  Standard-Optionsnamen).
- Excel A0/ANSI E (Papiernummern 258/280 des PPD-Treibers) gibt es in B
  nicht; die endgültige GPD bekommt alle 29 Formate aus #31.
- Das XPS stammt vom „Microsoft XPS Document Converter (MXDC)“: ZIP mit
  gestückelten Teilen (`[0].piece` …, „interleaved“), Schriften als
  verschleierte ganze TrueType-Dateien (`.odttf`, z. B. Arial 340 KB),
  Text als `Glyphs` mit `Indices` und `UnicodeString`.

## Plan: Konverter `pdf_xps`

Neues Crate `crates/pdf_xps` (reines Rust), Gegenstück zu `pdf_ps`:

1. Paket lesen: ZIP mit gestückelten Teilen, `[Content_Types].xml`,
   Beziehungen, `FixedDocumentSequence` → `FixedDocument` → `FixedPage`.
2. Seiten: `Width`/`Height` → `MediaBox`; `Canvas` (RenderTransform, Clip,
   Opacity, OpacityMask), `Path` (Geometrie-Minisprache und
   `PathGeometry`, Füllregeln, Striche mit Dash/Join/Cap), Pinsel
   (`SolidColorBrush`, Linear-/RadialGradient, `ImageBrush` mit Kacheln,
   `VisualBrush` nachrangig), Bilder (JPEG direkt, PNG, TIFF, JPEG XR/WDP).
3. Text: `.odttf` entschleiern (GUID-XOR der ersten 32 Byte), Schrift als
   Untermenge (vorhandenes `pdf_fonts`/`pdf_reduce`), `Glyphs` → PDF-Text
   mit `Indices`, Vorschüben und `ToUnicode` aus `UnicodeString` → Text
   durchsuchbar und kopierbar.
4. Transparenz: `Opacity` → `ExtGState` `ca/CA`, `OpacityMask` → Softmask.
5. App: Anschluss `docura-spool.xps`, Erkennung am Inhalt (ZIP gegen
   `%!PS`), Rest der Kette (Jobname, PDF/A, Öffnen) wie bisher.
6. Treiber: endgültige GPD mit allen Formaten aus #31 und `CUSTOMSIZE`,
   Setup migriert „Docura PDF Driver“ → neuer Treiber; Rückfall wie bisher.

**Abnahme:** Jeder Auftrag des Korpus (Word, Excel, GDI, schwerer Inhalt,
A0) in exakter Größe, Text durchsuchbar, und **schneller als Ghostscript**
auf dem PostScript desselben Auftrags (`just printer-bench` um XPS
erweitern).

## Stand `pdf_xps` (15.12.2026)

`crates/pdf_xps`, Beispiel `cargo run --release -p pdf_xps --example xps2pdf -- <in.xps> [out.pdf]`
(`--dir`, `--bench n`). Umgesetzt: Paket mit gestückelten Teilen und
Beziehungen, `Canvas`/`Path`/`Glyphs`, Pfadsprache mit Bögen und
`PathGeometry`, `RenderTransform`, `Clip`, `Opacity` (verschachtelt),
Volltonfarben (`#`, `sc#`, `ContextColor` ohne Profil), lineare und radiale
Verläufe (Pad), `ImageBrush` (JPEG unverändert, PNG mit Alpha), Striche
(Breite, Strichelung, Enden, Ecken), Schriften (entschleiert, nach Inhalt
zusammengelegt – der Spooler bettet jede Schrift je Seite neu ein –, als
Untermenge, `ToUnicode` aus `UnicodeString`), fett/kursiv simuliert.
Näherungsweise mit Warnung: Deckkraftmasken, gekachelte Bildpinsel,
gespiegelte/wiederholte Verläufe, Verläufe mit wechselnder Transparenz,
`VisualBrush`, TIFF/JPEG XR.

Fehler gefunden und behoben: Die Byte-Reihenfolge des Schlüssels ist die
Schreibreihenfolge der GUID (nicht die Speicher-Reihenfolge); ein Test mit
echten Spool-Bytes hält das fest.

Messung (gleiche Druckaufträge, einmal als XPS über den Prototyp, einmal
als PostScript über „Docura PDF Driver“; Median, Ghostscript 10.07.1
`pdfwrite`):

| Auftrag | `pdf_xps` | `pdf_ps` | Ghostscript |
|---|---|---|---|
| Testseite (3 Seiten, 5 Schriften) | 21 ms, 98 KB | 66 ms, 105 KB | 502 ms, 114 KB |
| schwer A4 (5 Seiten Foto, Verlauf, Transparenz) | 17 ms, 386 KB | 194 ms, 411 KB | 1303 ms, 474 KB |
| schwer A3 quer | 17 ms, 387 KB | 338 ms, 697 KB | 2286 ms, 822 KB |
| schwer A0 | 17 ms, 387 KB | 719 ms, 455 KB | 4489 ms, 534 KB |

Text der Testseite vollständig durchsuchbar (Umlaute, €, ‰, „“, →).

Nächste Schritte: App (Anschluss `.xps`, Erkennung am Inhalt), endgültige
GPD (29 Formate, Namen), Setup-Migration, `printer-bench` um XPS
erweitern, Tests mit Office über den echten Treiber.

## Papiernamen und Formulardatenbank (15.12.2026)

Varianten V1–V5 (`apps/desktop-tauri/src-tauri/printer-driver-xps-v*`,
Import mit `scripts/printer-driver-xps-proto.ps1 -Only vN -Cleanup`):

- **Ohne `*CodePage` liest Windows die Bytes von `*Name` als UTF-16**
  („Letter“ → „敌瑴牥“) und trägt für jede Papier-Option ein Formular mit
  diesem Namen in die Formulardatenbank des Druckservers ein. Die bleiben
  nach dem Entfernen des Treibers und erscheinen in der Papierliste anderer
  Drucker (hier 7 Einträge bei „Docura PDF“). `scripts/printer-forms.ps1`
  listet die Formulare und entfernt mit `-RemoveBroken` (Admin) genau
  solche falsch gelesenen Namen; hier 14 entfernt, „A“ und „B“ (Reste von
  V4) stehen noch aus.
- Hex-UTF-16 in `*Name` (V4): am ersten Null-Byte abgeschnitten → „A“, „B“.
- UTF-16-Datei (V2): Warteschlange scheitert (`0x800703EB`).
- `StdNames.gpd` ohne Raster-Befehle in `Resolution` (V3 vorher, A):
  Warteschlange scheitert (`0x800703EB`); mit den Befehlen geht es.
- **V5 (endgültig, `scripts/gen-printer-gpd.ps1`)**: `*Include:
  "StdNames.gpd"`, `*CodePage: 1252`; Windows-Standardformate über ihr
  Schlüsselwort und `*rcNameID: =RCID_DMPAPER_SYSTEM_NAME` (Systemname, auf
  Deutsch „C-Blatt“ usw.), die übrigen mit ASCII-`*Name`. Alle 29 Formate
  und „Benutzerdefinierte Größe“ mit richtigen Namen, keine kaputten
  Formulare. Doppelte Einträge (A2–A6, B4/B5 JIS) stammen von den
  Formularen des PPD-Treibers aus 1.8.0 („A2 420 x 594 mm“ …); die
  Migration muss sie entfernen.

Ende-zu-Ende mit V5 (`probe-v5`): Word (A3, A4, A3 quer, 123 × 456,
300 × 500, 400 × 550, 500 × 300 mm), Excel (A3, A0), GDI (A0–A4, Arch D,
ANSI E, freie Größen), WPF/XPS-Programme (benannt, frei, auch ohne
Querformat-Angabe) – alle Seiten exakt, mit `pdf_xps` in 1–5 ms je Auftrag
umgewandelt, Text durchsuchbar. Nur ein PostScript-eigenes PrintTicket
(`psk:PSCustomMediaSize`, gibt es bei GPD nicht) fällt auf A4.

## Ende-zu-Ende über den installierten Drucker (15.12.2026)

Signierter Testbuild aus dem Branch (`verify-signature.ps1` grün, auch für
den neuen Katalog) still über die installierte 1.8.0: Protokoll
`Driver package in the driver store as …oem9.inf`, `Removed 16 paper forms
of the old PPD package that duplicate Windows' own sizes`, `Result:
printer 'Docura PDF' uses 'Docura PDF Driver'`; der Treiber ist jetzt die
GPD (2.0.0.0). Papierliste von „Docura PDF“: 29 Formate mit richtigen
Namen und „Benutzerdefinierte Größe“ (dazu „A“ und „B“, Reste der
Prototyp-Variante V4 nur auf diesem Rechner, mit `printer-forms.ps1
-Remove A,B` als Administrator zu entfernen).

`scripts/printer-e2e-real.ps1` druckt bei laufender App aus Word und Excel
auf „Docura PDF“ und prüft die PDFs im Ausgabeordner (Größe und Text mit
Ghostscript `-dPDFINFO`/`txtwrite`):

| Auftrag | PDF |
|---|---|
| Word 500 × 300 mm (quer) | 500 × 300 mm, Text gefunden |
| Word 123 × 456 mm | 123 × 456 mm, Text gefunden |
| Word A3 quer | 420 × 297 mm, Text gefunden |
| Excel A0 | 841 × 1189 mm, Text gefunden |

Dateinamen kommen wie bisher aus dem Jobnamen („E2E Word 500x300.pdf“).

## Offen

- Windows 10 und Windows Protected Print Mode (wie bei #31).
- `printer-bench.ps1` vergleicht nur PostScript; XPS-Aufträge sind mit
  `cargo run --release -p pdf_xps --example xps2pdf -- --bench` zu messen
  (Ergebnisse oben).
