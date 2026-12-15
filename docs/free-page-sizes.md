# Freie Seitengrößen für „Docura PDF“ (Issue #50)

Stand: 15.12.2026, Machbarkeit belegt, Konverter noch nicht gebaut.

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
