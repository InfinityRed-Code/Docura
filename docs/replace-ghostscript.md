# Ghostscript ablösen — Analyse, Entscheidung, Umsetzung (Issue #2)

Stand: 29.11.2026. Gemessen und getestet unter Windows 11 Enterprise 26H2
(Build 26300), Ghostscript 10.07.0 lokal installiert (nur für den Vergleich
und den Rückfall).

> **Neue Richtung (Entscheidung des Owners nach dem Test von 1.4.90):** „Dann
> ist Print to PDF der falsche Weg, auch weil wir Linux- und Mac-Support
> wollen. Baue den Ghostscript-Teil selbst nach.“ Maßgeblich ist jetzt **§11:
> eigener PostScript→PDF-Konverter `pdf_ps`**. Die Abschnitte 1–10 beschreiben
> den Stand von PR #29 (Druckweg über „Microsoft Print To PDF“) und bleiben als
> Analyse und Messung stehen; wo §11 ihnen widerspricht, gilt §11.

**Kurzfassung (Stand PR #29, überholt durch §11).** Nichts in Docura braucht Ghostscript mehr. Der virtuelle
Drucker „Docura PDF“ nutzt den in Windows eingebauten Treiber **„Microsoft
Print To PDF“** auf unserem eigenen Datei-Port; die App holt das fertige PDF
ab, verkleinert die Schriften, setzt Metadaten und Dateinamen aus dem Jobnamen
und wandelt bei Bedarf mit dem integrierten Konverter nach PDF/A. PDF/A-Export
und Stapelkonvertierung laufen seit 1.4.0 ohnehin mit dem integrierten
Konverter. Der alte Weg (PostScript-Treiber + Ghostscript) und der
Ghostscript-PDF/A-Konverter bleiben auf Wunsch des Owners als **Rückfall**
wählbar, solange Ghostscript installiert ist. Der Installer stellt bestehende
Drucker um, schaltet das Windows-Feature bei Bedarf ein und fragt nicht mehr
nach Ghostscript.

Der neue Weg liefert durchsuchbaren Text, echte Formate bis A0, keine Ränder
und den Jobnamen als Titel; die Dateien sind nach der Nachbearbeitung etwa so
groß wie bisher. Er ist **langsamer**: 1,1- bis 2,2-mal so lange, bis das PDF
fertig ist (§5).

## 1. Wo Ghostscript steckte und was jetzt gilt

| # | Funktion | Bis 1.4.0 | Jetzt ohne Ghostscript | Rückfall mit Ghostscript | Tests |
|---|---|---|---|---|---|
| 1 | Virtueller Drucker: Druckauftrag → PDF | „Microsoft PS Class Driver“ → `.ps` → Ghostscript `pdfwrite`. Ohne Ghostscript scheiterte jeder Auftrag. | „Microsoft Print To PDF“ → `docura-spool.pdf` → Nachbearbeitung in Rust (`vprinter.rs`: `claim_pdf`, `postprocess_pdf`, `finish_pdf_job`; `pdf_pdfa::reduce`) | Druckweg „PostScript-Treiber + Ghostscript“ in den Einstellungen; der Watcher verarbeitet weiterhin `.ps`-Aufträge | `vprinter::tests` (10 Unit-Tests, 3 Ende-zu-Ende-Tests gegen den Spooler), `pdf_pdfa::reduce::tests` |
| 2 | Drucker mit PDF/A-Standardstufe | `-dPDFA` im Ghostscript-Aufruf oder integrierter Konverter danach | integrierter Konverter nach der Nachbearbeitung (alle Stufen) | wie bisher im PostScript-Weg | `driver_output_becomes_pdfa_with_the_builtin_converter`, `e2e_print_to_a_test_queue` |
| 3 | PDF/A-Export „Speichern als PDF/A“ | integriert (Standard) oder Ghostscript | integriert; ein gespeichertes „Ghostscript“ zählt nur, solange Ghostscript installiert ist (`pdfa::effective_engine`) | Konverter „Ghostscript (Rückfall)“ | `pdfa::tests`, `pdf_pdfa` (105 Tests, veraPDF), `vpview.test.mjs` |
| 4 | Stapelkonvertierung nach PDF/A | wie 3 | wie 3 | wie 3 | wie 3 |
| 5 | Erkennung von Ghostscript | Status, „nicht gefunden“ in Rot, Warnung „wird benötigt“ | nur noch Hinweis neben den Rückfall-Auswahlen, mit Download-Link; kein Fehler | Erkennung unverändert (`check_ghostscript`) | `hidden.test.mjs`, `vpview.test.mjs` |
| 6 | Oberfläche | Konverter-Auswahl, Drucker-Warnung | Einstellungen › Virtueller Drucker: Auswahl „Druckweg“, „Drucker umstellen“; Rückfall-Optionen sind gesperrt, solange Ghostscript fehlt | Optionen wählbar, als „Rückfall“ beschriftet | `vpview.test.mjs` (12 Tests) |
| 7 | Einstellungen | `pdfa_engine` | neu `vprinter_route` (`pdf` Standard, `postscript` Rückfall) | — | `route_setting`, `engine_and_levels` |
| 8 | Installer | fragte bei der Erstinstallation nach Ghostscript | Frage entfällt; `printer-setup.ps1 -Mode Auto` richtet den PDF-Weg ein, stellt alte Drucker um, schaltet das Windows-Feature ein | bewusst gewählter Rückfall bleibt bei Updates erhalten (`route.txt`) | `installer_printer_setup_matches_app`, `e2e_setup_script_installs_switches_and_falls_back` |
| 9 | Entwicklerwerkzeuge | `pdfa_bench` vergleicht mit Ghostscript | unverändert (Ghostscript optional); neu `scripts/printer-bench.ps1` | — | — |

Nicht betroffen (geprüft): Drucken aus Docura (`print_win.rs`, PDFium →
GDI), OCR (Tesseract), Office → PDF (LibreOffice), Komprimieren/Optimieren,
Vorschaubilder. Weitere Aufrufe externer Programme gibt es nicht.

## 2. Was der alte Drucker lieferte und warum „Microsoft Print To PDF“

Der „Microsoft PS Class Driver“ ist ein v4-Treiber: Windows wandelt den
GDI-Druck der Anwendung in XPS um, der Filter `MSxpsPS.dll` macht daraus
PostScript, Ghostscript daraus PDF. Verglichen auf Testwarteschlangen (ohne
Adminrechte, wieder entfernt) mit einer GDI+-Testseite (A4 hoch, A3 quer, A0
hoch; fünf Schriften, Umlaute, €, ‰, „“, →, 4-pt-Text, Linien, Kurve, Verlauf,
Transparenz):

| | PS + Ghostscript (alt) | Microsoft Print To PDF (neu) |
|---|---|---|
| Angebotene Formate | **nur Letter und A4** | A0–A6, B4/B5, Letter, Legal, Tabloid, ANSI C/D/E, Architektur-, Foto- und Umschlagformate (84 Einträge in der Papierliste, 35 in den PrintCapabilities). Keine freien Formate. |
| A3 quer / A0 angefordert | landet auf A4 / Letter | 420 × 297 mm / 841 × 1189 mm |
| Text durchsuchbar | **nein** (Schriften ohne ToUnicode, Extraktion liefert Zeichensalat) | **ja**, alle Zeichen korrekt |
| Ränder | 0,5″ unbedruckbar, Inhalt verschoben | randlos |
| Titel im PDF | „MSxpsPS“ | Jobname |
| Vektor, Verlauf, Transparenz, Foto | ja | ja (optisch gleich) |

Bewertete Wege (Entscheidung des Owners: **(a)**):

- **(a) „Microsoft Print To PDF“ auf eigenem Port.** Nur Windows-Bordmittel,
  kein eigener Treiber, keine Signatur. Nachteile: langsamer, ohne
  Nachbearbeitung größere Dateien, keine freien Formate (wie bisher).
- **(b) XPS-Warteschlange + eigener XPS→PDF-Konverter in Rust.** Schnell und
  potenziell beste Treue, aber derselbe Formatdeckel wie bisher (nur Letter
  und A4 ohne eigenes, signiertes Treiberpaket) und 3–5 Wochen Aufwand.
- **(c) PostScript-Interpreter in Rust oder frei lizenziert.** Gibt es nicht
  produktionsreif; der PostScript-Strom entsteht ohnehin aus XPS und hat die
  Unicode-Zuordnung schon verloren. (b) in jeder Hinsicht unterlegen.
- **(d) Print-Support-App mit virtuellem Drucker** (der von Microsoft
  vorgesehene Weg unter dem „Windows Protected Print Mode“): nur Windows 11,
  braucht eine MSIX-Paketidentität und ein Code-Signing-Zertifikat. Für
  später.
- **(e) eigener Treiber/Portmonitor:** Signatur nötig, Microsoft baut
  Drittanbieter-Druckertreiber ab (keine neuen Treiber über Windows Update
  seit 15.01.2026, nur noch Sicherheitskorrekturen ab 01.07.2027).
- **(f) kommerzielle Ghostscript-Lizenz:** löst weder die Treueprobleme noch
  die Abhängigkeit.

## 3. Entscheidungen des Owners (29.11.2026)

1. Druckerweg (a), als Standard für „Docura PDF“; die längere Umwandlung ist
   damit akzeptiert.
2. Ghostscript bleibt **optionaler Rückfall**: Codepfade bleiben, wählbar nur
   bei installiertem Ghostscript und als Rückfall beschriftet. Nichts darf
   Ghostscript voraussetzen. Die Installer-Frage entfällt, stattdessen ein
   Hinweis mit Download-Link in den Einstellungen.
3. Dateiname der Druckausgabe aus dem Jobnamen.
4. Der Installer schaltet das Windows-Feature „Microsoft Print to PDF“ selbst
   ein.

## 4. Umsetzung

### Druckereinrichtung (`nsis/printer-setup.ps1`)

Ein Skript für Installer und App. `-Mode Pdf` richtet „Docura PDF“ mit
„Microsoft Print To PDF“ auf `%ProgramData%\DocuraPDF\spool\docura-spool.pdf`
ein, `-Mode PostScript` den Rückfall auf `docura-spool.ps`. Ein vorhandener
Drucker wird umgestellt (Treiber, dann Port), nie entfernt; der Port des
anderen Wegs wird entfernt. `-Mode Auto` (Standard, vom Installer benutzt)
wählt den PDF-Weg, außer der Rückfall wurde auf diesem Rechner ausdrücklich
gewählt (`route.txt` im selben Ordner, geschrieben bei `-Mode PostScript` /
`-Mode Pdf` aus der App). Damit wird ein Drucker aus 1.4.0 beim Update
umgestellt, ein bewusst gewählter Rückfall bleibt.

Fehlt der Treiber, schaltet das Skript das Feature
`Printing-PrintToPDFServices-Features` per DISM ein (`/NoRestart /Quiet`,
fragt nichts) und protokolliert das in `printer-setup.log`. Klappt das nicht
oder ist ein Neustart nötig, bleibt bzw. entsteht im Modus Auto der
PostScript-Drucker (Exit-Code 2 bzw. 3); der Installer zeigt dazu eine
Meldung mit Standardantwort (`/SD IDOK`), stille Installationen (`/S`) hängen
also nicht. Nach dem Neustart bietet die App „Drucker umstellen“ an.

Die App ruft dasselbe Skript erhöht auf („Drucker installieren“ / „Drucker
umstellen“), und zwar die Kopie im Programmverzeichnis, die nur
Administratoren ändern können.

### Abholen des fertigen PDFs (`vprinter.rs`)

Der Spooler hält die Port-Datei geöffnet, solange er einen Auftrag schreibt,
und teilt sie nicht zum Löschen: **Umbenennen schlägt fehl, bis der Auftrag
vollständig ist, und gelingt direkt danach.** Der Watcher versucht deshalb
alle 20 ms, die Port-Datei in eine eigene Auftragsdatei umzubenennen
(`claim_pdf`), und übergibt sie einem Arbeitsthread. Das ersetzt den
bisherigen Größenvergleich über 400 ms und löst zugleich das Problem
gleichzeitiger Aufträge: Der Spooler schreibt den nächsten Auftrag der
Warteschlange etwa 90–170 ms nach dem vorigen in dieselbe Datei; mit dem alten
Verfahren (750 ms Ruhe + 400 ms Prüfung) ginge der erste verloren. Im
Ende-zu-Ende-Test kommen drei gleichzeitig abgeschickte Aufträge vollständig
und getrennt an. Zur Sicherheit wird jede Datei noch auf `%PDF-` und `%%EOF`
geprüft; abgebrochene Aufträge (leere Datei) werden still entfernt, kaputte
als `failed-…pdf` im Spool-Ordner aufbewahrt und gemeldet.

### Nachbearbeitung (`pdf_pdfa::reduce`, `postprocess_pdf`)

- **Schriften:** Der Treiber bettet je Schrift alle Layout-Tabellen und viele
  ungenutzte Glyphen ein. `pdf_pdfa::reduce` wendet den vorhandenen
  Schriften-Verkleinerer an, ohne nach PDF/A zu wandeln: Glyph-IDs, Breiten,
  ToUnicode und Seiteninhalt bleiben, jede behaltene Glyphe wird vorher und
  nachher verglichen. Testseite: 526 → 106 KiB in 48 ms.
- **Metadaten:** `Producer` „Docura PDF“, `Creator` „Docura PDF (virtual
  printer)“, leere Einträge (`/Author ()`) entfallen, Erstellungsdatum bleibt.
- **Titel:** der Jobname, ohne das Präfix der Anwendung („Microsoft Word - “
  usw.); nichtssagende Namen („Print Document“, „Unbenannt“) gelten nicht als
  Titel.
- **PDF/A:** mit der Standardstufe aus den Einstellungen, integrierter
  Konverter; schlägt er fehl, wird das normale PDF geliefert.
- **Dateiname:** aus dem Titel (`file_stem_from_title`): in Windows
  unzulässige Zeichen (`< > : " / \ | ? *`, Steuerzeichen) werden zu `_`,
  Dokumentendungen (`.docx`, `.xlsx`, `.pdf` …) entfallen, Punkte und
  Leerzeichen am Ende ebenso, Gerätenamen (`CON`, `COM1` …) bekommen ein `_`
  davor, höchstens 120 Zeichen. Existiert die Datei, folgt ` (2)`, ` (3)` …;
  der Name wird beim Anlegen reserviert, zwei gleichzeitige Aufträge
  überschreiben sich nicht. Ohne brauchbaren Jobnamen:
  `Docura PDF 2026-11-29 08.05.09.pdf`. Der Rückfall-Weg bekommt immer diesen
  Zeitnamen, weil der Jobname im PostScript nicht ankommt (`%%Title: MSxpsPS`).

### Rückfall und Einstellungen

- Einstellungen › Virtueller Drucker › **Druckweg**: „Microsoft Print To PDF
  (Standard, ohne Ghostscript)“ oder „PostScript-Treiber + Ghostscript
  (Rückfall)“. Der Rückfall ist nur wählbar, solange Ghostscript installiert
  ist (oder er schon gewählt/installiert ist). Weicht der installierte Drucker
  von der Auswahl ab, heißt der Knopf „Drucker umstellen“.
- Einstellungen › PDF/A-Export › Konverter: „Ghostscript (Rückfall, nur
  1b/2b/3b)“ ist gesperrt, solange Ghostscript fehlt; ein früher gespeichertes
  „Ghostscript“ wird dann als „Integriert“ behandelt (auch im Backend).
- Neben beiden Auswahlen steht ein kurzer Hinweis mit Link auf die
  Ghostscript-Download-Seite. Der Watcher verarbeitet Aufträge beider Wege,
  gleich was gewählt ist; liegt ein `.ps`-Auftrag vor und Ghostscript fehlt,
  nennt die Meldung beide Auswege (Drucker umstellen oder Ghostscript
  installieren).

### Behobener Fehler: Schriften der Microsoft-Ausgabe wurden nicht verkleinert

Offener Punkt der ersten Analyse. Ursache: „Microsoft Print To PDF“ schreibt
CIDFont und FontDescriptor **direkt in das Type0-Wörterbuch**
(`/DescendantFonts [ << … /FontDescriptor << … /FontFile2 8 0 R >> >> ]`),
`fonts/shrink.rs` sah nur Wörterbücher, die eigene Objekte sind (ISO 32000
verlangt für den FontDescriptor eine indirekte Referenz). `hoist_inline` macht
sie vorab zu Objekten. Das wirkt auch beim PDF/A-Export solcher Dateien
(Testseite als PDF/A-2b: 719 → 152 KiB statt 718 KiB).

## 5. Benchmark alt gegen neu

`scripts/printer-bench.ps1` (`just printer-bench`): Testwarteschlangen auf
Datei-Ports, je Dokument 5 Läufe, Median. Zeit ab Druckbefehl; „Datei“ = bis
die Port-Datei vollständig ist, „danach“ = Ghostscript (alt) bzw.
`pdf_reduce` (neu), „gesamt“ = worauf der Nutzer wartet. „XPS“ ist eine
Warteschlange ohne Umwandlung (OpenXPS-Treiber) als Maß für das reine Drucken.

| Dokument | alt: Datei + GS = gesamt | neu: Datei + danach = gesamt | Faktor | Größe alt | Größe neu (roh → geliefert) | XPS |
|---|---|---|---|---|---|---|
| Text, 1 Seite, 1 Schrift | 681 + 451 = **1 132 ms** | 1 792 + 42 = **1 840 ms** | 1,6 | 24 KiB | 92 → 24 KiB | 684 ms |
| Text, 1 Seite, 6 Schriften | 848 + 536 = **1 369 ms** | 2 023 + 70 = **2 093 ms** | 1,5 | 97 KiB | 554 → 109 KiB | 842 ms |
| Text, 10 Seiten, 1 Schrift | 2 108 + 2 448 = **4 529 ms** | 5 704 + 90 = **5 794 ms** | 1,3 | 42 KiB | 117 → 47 KiB | 2 534 ms |
| Text, 10 Seiten, 6 Schriften | 3 499 + 2 850 = **6 303 ms** | 10 007 + 186 = **10 178 ms** | 1,6 | 197 KiB | 607 → 153 KiB | 9 838 ms |
| Foto 1600 × 1200 auf A4 | 1 664 + 308 = **1 930 ms** | 2 203 + 44 = **2 216 ms** | 1,1 | 114 KiB | 175 → 113 KiB | 1 103 ms |
| Zeichnung A3 quer, 5 000 Linien | 1 085 + 290 = **1 401 ms** | 3 097 + 50 = **3 132 ms** | 2,2 | 40 KiB | 148 → 85 KiB | 1 320 ms |
| Testseite A4 + A3 + A0 | 2 591 + 779 = **3 129 ms** | 4 130 + 48 = **4 176 ms** | 1,3 | 137 KiB (auf A4/Letter) | 526 → 106 KiB | 2 043 ms |
| Excel, 200 Zeilen × 8 Spalten | 1 519 + 1 120 = **2 639 ms** | 3 750 + 56 = **3 795 ms** | 1,4 | 41 KiB | 85 → 61 KiB | 1 437 ms |
| Word, 5 Seiten Text | (Lauf fehlgeschlagen) | 4 349 + 46 = **4 393 ms** | — | — | 24 → 5 KiB | 1 260 ms |
| Großformat als Bild (A0 quer, 4000 × 2828 px, wie Docuras eigener Druck), 3 Läufe | 1 733 + 963 = **2 696 ms** | 3 227 + 38 = **3 265 ms** | 1,2 | 651 KiB (auf A4) | 516 → 515 KiB (auf A0) | 1 273 ms |
| A0-Plan (181 KiB, Vektor) aus Acrobat, 3 Läufe, inkl. Programmstart | 9 428 + 446 = **10 046 ms** | 10 447 + 21 = **10 467 ms** | 1,0 | 531 KiB | 457 → 456 KiB | 10 119 ms |

Lesart:

- **Der neue Weg braucht 1,1- bis 2,2-mal so lange**, im Mittel etwa das
  1,5-Fache; absolut 0,3 bis 3,9 s mehr je Auftrag.
- **Wo die Zeit bleibt:** (1) Schon der Druckaufruf in der Anwendung dauert
  mit dem Microsoft-Treiber länger (Text 1 Seite: 756 gegen 499 ms; 10 Seiten:
  2,9 gegen 1,6 s) — die Umwandlung GDI → XPS samt Schriften im Prozess der
  Anwendung. (2) Der Filter XPS → PDF im Spooler kostet etwa 1 s je Auftrag
  und 0,2–0,3 s je Seite (Differenz zur XPS-Warteschlange); viele
  Vektorobjekte kosten mehr (Zeichnung: +1,8 s), Fotos und Schriften kaum.
  Beides liegt in Microsofts Treiber, nicht in Docura.
- **Der Anteil von Docura** ist klein: Abholen ≤ 20 ms nach Freigabe,
  Nachbearbeitung 20–190 ms (Ghostscript brauchte 0,3–2,9 s). Bei vielen
  Seiten holt der neue Weg deshalb auf (10 Seiten Text: Faktor 1,3).
- **Größe:** roh ist die Ausgabe des Treibers bis 5,7-mal so groß wie die
  alte, nach der Nachbearbeitung vergleichbar (im Mittel etwa gleich; bei
  Vektor und Excel etwas größer, bei Schriften-lastigem etwas kleiner).
- Schneller wird der Weg auf unserer Seite nicht mehr: Was bleibt, ist die
  Zeit des Treibers. Der einzige schnellere Weg wäre (b), mit den dort
  genannten Nachteilen.

## 6. Ergebnisse der offenen Analysepunkte

- **Fertig-Erkennung der Spool-Datei:** gelöst über das Umbenennen (§4).
  Gemessen: Während der Spooler schreibt, scheitern exklusives Öffnen und
  Umbenennen; die Datei erscheint mit 0 Bytes und wird in einem Stück
  geschrieben.
- **Gleichzeitige Aufträge:** Der Spooler arbeitet die Warteschlange
  nacheinander ab und überschreibt die Port-Datei etwa 90–170 ms nach dem
  Ende des vorigen Auftrags. Mit dem 20-ms-Takt geht keiner verloren
  (getestet mit drei Aufträgen). Läuft Docura nicht, überlebt wie bisher nur
  der letzte Auftrag.
- **Mehrere Benutzer:** Der Port ist wie bisher rechnerweit. Sind zwei
  Benutzer angemeldet und läuft bei beiden Docura, bekommt den Auftrag, wer
  zuerst umbenennt — unverändert gegenüber 1.4.0. Neu gefunden: Die Port-Datei
  gehört dem druckenden Benutzer (der Spooler schreibt in dessen Namen); damit
  ließe sich künftig filtern. Nicht umgesetzt, weil hier kein zweiter Benutzer
  zum Testen eingerichtet werden sollte.
- **Leere Seiten im alten Weg (A0-Pläne):** nicht als Fehler des Filters
  bestätigt. Acrobat druckte denselben Plan auf die PostScript-Warteschlange
  mit Inhalt (531 KiB), verkleinert auf das angebotene Format. Die leeren
  Seiten des ersten Spikes entstanden, weil das Testprogramm in A0-Koordinaten
  auf die tatsächlich gelieferte Letter-Seite zeichnete: sichtbar war nur die
  linke obere Ecke, bei Plänen weißer Rand. Für Nutzer heißt das beim alten
  Weg: große Formate kommen verkleinert oder abgeschnitten an, je nach
  Programm.
- **Port-Pfad in Kurzschreibweise:** Ein Port, dessen Pfad einen 8.3-Teil
  enthält (`C:\Users\LOCALA~1\…`), lässt jeden Auftrag mit „Fehler“ hängen.
  `%ProgramData%\DocuraPDF` ist nicht betroffen; die Tests lösen ihren
  Temp-Pfad auf.
- **Standarddrucker:** Mit „Windows verwaltet Standarddrucker“ macht Windows
  den zuletzt benutzten Drucker zum Standard. Das gilt für jeden Drucker und
  ist kein Docura-Verhalten; Tests und Benchmark stellen den Standarddrucker
  nach jedem Druck wieder her.
- **Windows Protected Print Mode (WPP):** Microsoft dokumentiert nicht, ob
  „Microsoft Print To PDF“ auf einem lokalen Datei-Port dort erhalten bleibt.
  Die Dokumentation sagt nur: Treiber von Drittanbietern werden entfernt und
  lassen sich nicht installieren; „viele ältere Konfigurationen sind nicht mehr
  gültig“; es werden nur von Microsoft signierte, für IPP nötige Module
  geladen; XPS und Fax entfallen laut FAQ. WPP ist auf dem Testrechner aus und
  wurde nicht eingeschaltet (es entfernt Drucker unwiderruflich). Das gilt für
  den alten Weg genauso. Zukunftssicher wäre (d).
- **Hyperlinks, Lesezeichen, Formularfelder** der druckenden Programme gehen
  in jedem Druckweg verloren (GDI-Druck); unverändert.

## 7. Was schlechter oder inkompatibel wird

1. **Zeit bis zum fertigen PDF:** 1,1- bis 2,2-mal so lange (§5). Die
   druckende Anwendung ist je nach Dokument ebenfalls etwas länger beschäftigt.
2. **Freie Seitenformate** gibt es weiterhin nicht (ein Plan 841 × 1500 mm
   landet auf dem vom Programm gewählten nächsten Format). Bisher: nur
   Letter/A4.
3. **Abhängigkeit vom Windows-Feature** „Microsoft Print to PDF“ (seit
   Windows 10 standardmäßig an). Ist es per Richtlinie entfernt und lässt es
   sich nicht einschalten, bleibt nur der Rückfall mit Ghostscript.
4. **Papierformat-Vorgabe** des Druckers „Docura PDF“ geht beim Treiberwechsel
   verloren; Name und Freigaben bleiben.
5. **Dateinamen** der Druckausgabe ändern sich (`printed-<Zahl>.pdf` →
   Jobname). Wer per Skript auf `printed-*.pdf` wartet, muss das anpassen.
6. **Unverarbeitete `.ps`-Aufträge**, die beim Update noch im Spool-Ordner
   liegen, lassen sich ohne Ghostscript nicht mehr umwandeln (Meldung, Datei
   bleibt liegen).
7. **Ghostscript-Frage im Installer entfällt.** Wer den Rückfall will,
   installiert Ghostscript selbst (Link in den Einstellungen).
8. **Drucker nach fehlgeschlagener Feature-Aktivierung:** Dann steht der
   Rückfall-Drucker da, der ohne Ghostscript keine Aufträge umwandeln kann,
   bis das Feature aktiv und der Drucker umgestellt ist. Installer und App
   sagen das.

## 8. Tests

- `cargo test -p pdf_pdfa`: 105 Unit-Tests (neu: `reduce::tests`, 4 Tests:
  Inline-Schriften mit und ohne eigenes Array-Objekt, PDF/A-Umwandlung
  derselben Datei, Metadaten und Titel, andere Eingaben) plus `fidelity`,
  `large_image`, `verapdf`.
- `cargo test -p desktop-tauri --lib vprinter`: Jobname → Titel, vollständige
  PDFs erkennen, Abholen (belegt/frei/nächster Auftrag), Nachbearbeitung
  (kleiner, Text extrahierbar, Metadaten), PDF/A 1b/2b/2u/3b/4, Ablage im
  Ausgabeordner mit Zähler/Zeitname/Fehlerfällen, Dateinamen (unzulässige
  Zeichen, Endungen, Gerätenamen, Länge, Reservierung), Druckerstatus und
  Aufruf des Einrichtungsskripts, Einstellung, Abgleich Skript/Installer/App.
- **Ende-zu-Ende gegen den echten Spooler** (`just printer-e2e`, legen
  Testwarteschlangen an und entfernen sie, ohne Adminrechte, laufen nur mit
  `DOCURA_PRINTER_E2E=1`):
  - `e2e_print_to_a_test_queue`: GDI-Druck A4 + A3 quer + A0, Formate,
    durchsuchbarer Text mit Sonderzeichen, Titel und Dateiname aus dem
    Jobnamen, kleiner als roh, PDF/A-2b, drei gleichzeitige Aufträge.
  - `e2e_setup_script_installs_switches_and_falls_back`: Neuinstallation,
    Wiederholung, Update eines 1.4-Druckers, gewählter Rückfall überlebt das
    Update, zurück auf PDF, Feature fehlt (DISM simuliert: fehlgeschlagen,
    Neustart nötig, „eingeschaltet“ ohne Treiber), ausdrücklicher PDF-Modus
    ohne Treiber, Protokoll, Deinstallation ohne Reste.
  - `e2e_fallback_postscript_route`: Rückfall-Warteschlange, PostScript →
    Ghostscript → PDF (läuft nur, wenn Ghostscript installiert ist).
- UI: `tsc --noEmit`, `pnpm test` (37 Tests; neu `vpview.test.mjs`).

## 9. Manuelle Prüfliste (braucht den Owner an der UAC-Abfrage)

Nicht automatisiert getestet, weil es Adminrechte, den echten Drucker oder
einen anderen Rechner braucht:

1. **Update von 1.4.0 mit dem echten Installer** auf diesem Rechner: „Docura
   PDF“ existiert danach weiter, Treiber „Microsoft Print To PDF“, Port
   `docura-spool.pdf`, alter Port entfernt; `printer-setup.log` zeigt die
   Umstellung. Aus Word/Browser drucken: PDF öffnet sich, Name = Jobname.
2. **App › Einstellungen › Virtueller Drucker:** Druckweg auf Rückfall
   (Ghostscript ist hier installiert) → „Drucker umstellen“ → UAC → Drucker
   auf PS-Treiber; drucken; zurück auf Standard → „Drucker umstellen“.
   Erneutes Update behält den gewählten Weg.
3. **Deinstallation:** Drucker und beide Ports sind weg.
4. **Stille Installation** `…-setup.exe /S`: läuft ohne Dialog durch.
5. **Feature abgeschaltet** (auf einer Test-VM, nicht auf dem Arbeitsrechner):
   `dism /online /disable-feature /featurename:Printing-PrintToPDFServices-Features`,
   dann Installer: Feature wird eingeschaltet, Drucker auf dem PDF-Weg; falls
   Windows einen Neustart verlangt: Meldung, Rückfall-Drucker, nach Neustart
   „Drucker umstellen“. Dasselbe mit `/S`.
6. **Rechner ohne Ghostscript:** Neuinstallation, drucken, PDF/A-Export,
   Stapelkonvertierung; in den Einstellungen sind die Rückfall-Optionen
   gesperrt und der Download-Hinweis steht daneben.
7. **Windows 10** (hier nicht vorhanden): Papierliste von „Microsoft Print To
   PDF“ (sind A0–A2 dabei? ältere Berichte nennen A3 als größtes Format);
   Einrichtung auf eigenem Datei-Port ohne/mit Adminrechten; verhält sich die
   Port-Datei gleich (gesperrt bis fertig, Umbenennen danach)? `just
   printer-e2e` dort laufen lassen: der Test prüft genau das (er erwartet A0;
   schlägt er nur dort fehl, ist die Papierliste kürzer).
8. **Zwei angemeldete Benutzer** mit laufendem Docura: Wer bekommt den
   Auftrag (§6)?
9. **Windows Protected Print Mode** auf einer Test-VM: Bleibt „Docura PDF“
   erhalten?

## 10. Offen

- Punkte 7–9 der Prüfliste (Windows 10, mehrere Benutzer, WPP).
- Filter nach dem Besitzer der Port-Datei für Rechner mit mehreren
  angemeldeten Benutzern (§6).
- Option (d) Print-Support-App als Weg für Windows 11 mit WPP und für freie
  Seitenformate: nur grob bewertet.
- Benchmark: der Word-Lauf auf der PostScript-Warteschlange schlug fehl
  (Word kannte die neu angelegte Warteschlange noch nicht) und wurde nicht
  wiederholt; die übrigen Dokumente decken Textdokumente ab.

## 11. Eigener PostScript→PDF-Konverter (`pdf_ps`) — Entwurf

Ziel: Der Teil, den Ghostscript heute erledigt (PostScript hinein, PDF
heraus), entsteht in reinem Rust, ohne Windows-APIs im Konverter, damit er
später unter Linux und macOS läuft.

### 11.1 Was der Interpreter können muss (gemessen)

Grundlage: 13 echte Spool-Dateien der Warteschlange „Microsoft PS Class
Driver“ (`scripts/ps-capture.ps1`: Text mit 1/6/16 Schriften, Schriftschnitte,
Symbol-, CJK-, kyrillische, hebräische, arabische Zeichen, Emoji, gedrehter
und verzerrter Text; Vektor mit Strichen, Kurven, Füllregeln, Clipping,
Verläufen, Schraffur, Kachelmuster, Transparenz; Fotos als Bitmap und JPEG,
1 Bit, indiziert, Alpha; Zeichnung mit 5 000 Linien; Großformat als Bild;
Word, Excel mit Diagramm, Word mit einer OpenType-CFF-Schrift) **und** die
PostScript-Vorlagen im Filter `MSxpsPS.dll` selbst (Zeichenketten der DLL; das
ist die vollständige Liste dessen, was dieser Treiber je schreibt).

Wichtigste Erkenntnis: Der Treiber ist ein v4-Treiber, **jede** Anwendung
geht über XPS und denselben Filter. Es gibt also genau einen Erzeuger mit
festem Prolog (9 Procsets, rund 150 Zeilen) und wenigen Bausteinen. Der Prolog
ist aber echtes PostScript (Prozeduren, Schleifen, `save`/`restore`, `cshow`,
`filter` mit Prozedur als Datenquelle, `makepattern`, `stopped`); ein
Mustererkenner reicht nicht, es braucht einen Interpreter.

| Bereich | Im Korpus gesehen | In den Vorlagen des Filters zusätzlich |
|---|---|---|
| Sprache | Level 3, Clean7Bit; Stapel-, Vergleichs-, Rechen-, Zeichenketten-, Feld- und Wörterbuch-Operatoren, `if/ifelse/for/repeat/loop/forall/exit/stopped/stop`, `bind`, `load`, `cvs/cvn/cvi/cvx`, `save/restore`, `findresource/defineresource` (CIDFont, CMap, ProcSet CIDInit), `setpagedevice`; ASCII85- und Hex-Zeichenketten; PJL-Hülle | `settransfer`, `setscreen`, `rectstroke`, `rotate`, `currentfile` mit `ASCII85Decode` und `readhexstring`, ProcSet `FontSetInit` |
| Schriften | **CID-Schriften mit TrueType-Umrissen** (CIDFontType 2 / FontType 42; `sfnts` ohne `glyf`, `loca`, `cmap`; Glyphen kommen nach Bedarf über `GlyphDirectory` nach, auch mitten im Dokument), zusammengesetzt mit Identity-CMap über `composefont`. **Type 1** für Schriften mit PostScript-Umrissen (OpenType/CFF wandelt der Filter in Type 1: verschlüsselte Charstrings, `lenIV 0`, Glyphen heißen `/1`, `/2` … und kommen nach Bedarf nach) | „CFF Font“ binär über `FontSetInit`, vertikale Schrift (`WMode 1`, `Metrics2`), eingebaute Druckerschriften mit Umkodierung (`nf`, `CS…enc`; die Klassen-PPD nennt keine, kommt also nicht vor) |
| Text | alles über die eine Prozedur `gg`: 2-Byte-Codes = Glyph-IDs der Originalschrift, je Glyphe Vorschub und Versatz, Fett-/Kursiv-Simulation (`charpath` + Kontur, Scherung), Rechts-nach-links | — |
| Bilder | `image` mit Wörterbuch (`ID`), Daten als Zeichenketten in einem Feld, gelesen über `{Prozedur} /DCTDecode filter` bzw. `/FlateDecode filter`; DeviceRGB 8 Bit | `LZWDecode`, Flate mit PNG-Prädiktor, DeviceGray/CMYK, `Indexed`, 1-Bit-Masken, **ImageType 3** (Bild mit Maske) |
| Farbe | `setrgbcolor`, `setgray`, `/DeviceRGB setcolorspace` | DeviceCMYK, `/Pattern setcolorspace` |
| Pfade | `moveto/lineto/curveto/closepath`, `fill/eofill/stroke`, `clip/eoclip`, `clipsave/cliprestore`, `rectclip`, Linienattribute, `concat` und Inverse | `rectfill`, `rectstroke` |
| Muster | — (Schraffur und Kachelpinsel kamen als Bilder an) | Kachelmuster (PatternType 1, `paintTile`) |
| Nicht vorhanden | Verläufe (`shfill`) und Transparenz: der Filter rechnet beides vorab in Bilder um. Type 3, Level-1-Bildoperatoren, binäre Token, `eexec` kommen nicht vor. | |
| Seiten | je Seite `<< /PageSize [w h] >> setpagedevice`, Querformat über die Matrix; **die PPD kennt nur Letter und A4** | `*CustomPageSize`, Duplex, Kopien, Papierfach, Spiegeln, N-up |

**Erste Version (Ziel dieses PRs):** alles aus der Spalte „Im Korpus
gesehen“, dazu aus den Vorlagen: `LZWDecode`, Prädiktor, Gray/CMYK/Indexed,
Masken und ImageType 3, Kachelmuster, `rectfill`/`rectstroke`, `rotate`, freie
Seitengrößen, Seiten verschiedener Größe in einem Auftrag, allgemeine
Type-42-Schriften (nicht CID) und Type 3 (als Vektor, ohne Einbettung). Der
Operatorsatz ist der von Level 2 für Steuerung, Stapel, Zahlen, Zeichenketten,
Felder, Wörterbücher, Grafikzustand, Pfade und Schriften, nicht nur das
Gesehene, damit kleine Abweichungen des Treibers (andere Windows-Version)
nicht sofort scheitern.

**Nicht in der ersten Version:** binäre CFF-Schriften über `FontSetInit` (der
Filter wandelt in der Voreinstellung nach Type 1), `eexec`-Schriften anderer
Erzeuger (pscript5, CUPS-Filter, Adobe-Treiber), `shfill`/Verläufe und
Funktionen, `CIEBased…`-Farbräume, Separation/DeviceN, Level-1-`image` mit
fünf Operanden und `colorimage`, Formulare (`execform`), binäre Token,
Datei-Operatoren außer `currentfile`, Geräteabfragen. Halbtonraster und
Transferfunktionen werden angenommen und ignoriert (für PDF ohne Bedeutung).
Trifft der Interpreter auf etwas nicht Unterstütztes, bricht er mit einer
klaren Meldung ab (Operator, Position) und der Auftrag geht an Ghostscript,
falls installiert und erlaubt.

### 11.2 Architektur

Neuer Crate `crates/pdf_ps` (abhängig von `lopdf`, `flate2`, `ttf-parser`;
keine Windows-APIs, kein `unsafe`):

- **Scanner:** Token-Leser nach PLRM (Zahlen mit Radix, Namen, `//name`,
  Zeichenketten `()`/`<>`/`<~~>`, Prozeduren; DSC-Kommentare für Titel;
  PJL-Hülle wird übersprungen).
- **Objekte und VM:** Objekte mit Attribut ausführbar/literal; Zeichenketten,
  Felder und Wörterbücher als geteilte Speicher; Operanden-, Wörterbuch- und
  Ausführungsstapel als explizite Stapel (keine Rust-Rekursion, also kein
  Stapelüberlauf bei tiefer Verschachtelung); `save`/`restore`.
- **Operatoren** in Gruppen: Stapel, Rechnen, Steuerung, Zeichenketten,
  Felder/Wörterbücher, Ressourcen, Grafikzustand, Pfad, Farbe, Schrift/Text,
  Bild, Gerät.
- **Grafikzustand → PDF-Inhaltsstrom:** CTM, Pfad, Clip, Farbe,
  Linienattribute und Schrift werden auf PDF-Operatoren abgebildet. Pfade
  stehen in Seitenkoordinaten (PDF-Punkte); Clipping über `q … W n … Q`
  entlang der `gsave`/`clipsave`-Struktur.
- **Schriften, eingebettet statt gerastert:** Type 42/CID → echte
  TrueType-Datei (Tabellen aus `sfnts`, `glyf` und `loca` aus
  `GlyphDirectory` neu gebaut) als `CIDFontType2` mit `Identity-H`; Type 1 →
  Type-1-Programm (`FontFile`); Type 3 → Pfade. Text bleibt Text (Position je
  Glyphe).
- **Bilder:** DCT-Daten unverändert als `/DCTDecode`-Strom (kein Neukodieren,
  kein Qualitätsverlust); Flate/LZW dekodiert und als Flate geschrieben;
  Masken als `ImageMask` bzw. `/Mask`.
- **Gerät:** `setpagedevice`/`showpage` → Seiten mit `MediaBox` in beliebiger
  Größe, je Seite verschieden.
- **Grenzen:** Obergrenzen für Ausführungsschritte, Laufzeit, Stapeltiefen,
  Speicher (Zeichenketten, Felder, Wörterbücher) und Seitenzahl;
  Überschreitung ist ein Fehler, kein Absturz und keine Endlosschleife.
- **Ausgabe** als `lopdf::Document`; danach die vorhandene Nachbearbeitung aus
  `pdf_pdfa` (`reduce`: Schriften verkleinern, Metadaten, Objektströme) und
  bei Bedarf `convert` nach PDF/A.

Schnittstelle: `pdf_ps::convert(&[u8], &Options) -> Result<Output, PsError>`.
`Options` trägt die Grenzen und eine Schriftquelle (Nachschlagen von
Schriftdateien nach Name, siehe 11.3); `Output` das PDF, Seitenzahl, Titel
und Warnungen.

### 11.3 Die bekannten Schwächen des heutigen Wegs

**Durchsuchbarer Text.** Der Befund aus §2 (c) („die Unicode-Zuordnung ist
schon verloren“) stimmt nur halb: Der PostScript-Strom enthält keinen
Unicode-Text und die eingebettete Schrift keine `cmap`-Tabelle, aber die
Codes sind die **Glyph-IDs der Originalschrift**, und der Treiber schreibt
deren Namen dazu (`%Creating CID Keyed Font: F0 => Arial`, bei Type 1
`FullName`/`FamilyName`). Vorgehen:

1. Schrift nach Name unter den installierten suchen, alle Schnitte der
   Familie. Die Suche liegt hinter einer Schnittstelle; der Konverter selbst
   fasst kein Betriebssystem an (unter Windows die System- und
   Benutzer-Schriftordner, wie schon in `pdf_pdfa::fonts::sysfonts`).
2. Den richtigen Schnitt **beweisen**, nicht raten: Die Glyphendaten aus
   `GlyphDirectory` müssen byteweise mit `glyf` der Kandidatendatei bei
   derselben Glyph-ID übereinstimmen.
3. `cmap` der Datei umkehren (Glyph-ID → Unicode) und als `ToUnicode`
   schreiben.
4. Ohne Treffer (Schrift nicht installiert, z. B. Druck eines PDFs mit
   eingebetteten Schriften aus einem Browser, oder der Auftrag kommt über
   eine Freigabe von einem anderen Rechner): Text bleibt sichtbar und
   korrekt, aber nicht durchsuchbar, wie heute mit Ghostscript. Das wird als
   Warnung gemeldet.

Für Type 1 (CFF-Schriften) gibt es keine Glyph-IDs, nur laufende Nummern;
dort müssten Umrisse verglichen werden (Type-1-Charstring gegen CFF-Glyphe
der Originaldatei). Das kommt nach den TrueType-Schriften und ist unsicherer.
Für andere Erzeuger (später): Glyphnamen nach Adobe Glyph List (`uniXXXX`,
`adieresis`) → `ToUnicode`; Type 42 mit `cmap` in `sfnts` → daraus.

**Papierformate.** Geprüft an der Treiberablage dieses Rechners:

- Die PPD des Klassentreibers (`prnms005.inf` → `MSxpsPS.ppd`) nennt genau
  `Letter` und `A4`, kein `*CustomPageSize`. Der Filter selbst könnte mehr
  (Vorlagen `/PageSize[%g %g]`, `*CustomPageSize Custom`).
- Eine Warteschlange kann keine eigene PPD mitbringen. Je Warteschlange liegt
  unter `spool/V4Dirs/<GUID>` eine Kopie der PPD; bei manchen Warteschlangen
  zusätzlich `pdc.xml` und `merged.ppd`: Der Klassentreiber mischt
  Fähigkeiten ein, die das **Gerät** über einen bidirektionalen Port
  (WSD/IPP) meldet. Ein lokaler Datei-Port meldet nichts. Die Kopie von Hand
  zu ändern (Adminrechte) ist nicht unterstützt und würde bei einer
  Treiberaktualisierung überschrieben; nicht ausprobiert.
- Eingebaute v3-PostScript-Modelle mit großen Formaten („MS Publisher
  Imagesetter“) gibt es in Windows 11 nicht mehr (`ntprint.inf` enthält nur
  noch die pscript-Kerndateien).

Folgerung: **Mit dem eingebauten PS-Klassentreiber bleibt es bei Letter und
A4**, gleich welcher Konverter dahinter steht. Unser Konverter selbst nimmt
jede Größe aus `setpagedevice` (getestet mit synthetischen Dateien bis A0 und
freien Maßen). Wege zu großen Formaten:

1. **Eigenes v4-Treiberpaket, abgeleitet vom Klassentreiber** (`RequiredClass`
   im Manifest; nur INF + Manifest + **unsere PPD** mit allen ISO-, ANSI- und
   Architekturformaten und `*CustomPageSize`; kein eigener Code, der Filter
   bleibt der von Microsoft). Braucht ein Code-Signing-Zertifikat für den
   Katalog und die Installation mit Adminrechten (hat der Installer). Aufwand
   etwa 2 Tage plus Zertifikat; Risiko: Microsofts Rückbau von Fremdtreibern
   (§2 e) und der Windows Protected Print Mode. Nicht gebaut und nicht
   getestet; dass der Filter die PPD-Einträge wie erwartet umsetzt, ist aus
   seinen Vorlagen geschlossen.
2. **Virtueller IPP-Drucker:** Docura nimmt Aufträge als lokaler
   IPP-Drucker an; Windows nutzt dann den „Microsoft IPP Class Driver“ und
   fragt die Formate vom Gerät ab. Zukunftssicher unter WPP und derselbe
   Mechanismus wie unter Linux/macOS (11.4), aber ein eigenes Projekt.
3. **Bis dahin:** der Druckweg „Microsoft Print To PDF“ aus PR #29 als
   wählbare Option für Großformate (11.5).

### 11.4 Linux und macOS (nur Entwurf)

Beide drucken über CUPS. Ein Drucker „Docura PDF“ wäre dort eine
CUPS-Warteschlange mit eigenem **Backend** (ein kleines Programm unter
`/usr/lib/cups/backend/`, das CUPS mit Auftragsnummer, Benutzer, **Titel**,
Kopien, Optionen und der Datei aufruft) und einer PPD, die als
Eingabeformate `application/pdf` (bevorzugt) und `application/postscript`
nennt und alle Formate samt freier Größe anbietet. Das Backend legt den
Auftrag in den Spool-Ordner des Benutzers, die App holt ihn ab wie unter
Windows.

- macOS und heutige Linux-Programme liefern **PDF** (die CUPS-Filterkette
  arbeitet auf PDF-Basis): Dann ist kein Konverter nötig, nur die
  Nachbearbeitung (`pdf_pdfa::reduce`); Text ist durchsuchbar, Formate frei.
- **PostScript** kommt nur noch von Programmen, die es selbst erzeugen
  (`lpr datei.ps`, ältere Qt/GTK/Java-Versionen, TeX `dvips`, CAD). Das ist
  bibliothekserzeugtes oder handgeschriebenes PostScript mit Type 1
  (`eexec`), Type 3, Level-1-Bildern, `shfill`: deutlich breiter als das, was
  der Windows-Treiber schreibt. Dafür wächst `pdf_ps` schrittweise, nach
  echten Spool-Dateien wie hier.
- Für den Konverter heißt das: keine Annahme über den Erzeuger im Kern
  (allgemeiner Interpreter; treiberspezifisch ist nur die Unicode-Suche über
  den Schriftnamen), Schriftsuche hinter einer Schnittstelle, Titel aus DSC
  oder vom Aufrufer, keine Pfad- oder Kodierungsannahmen.

Unter WPP wird Windows denselben Weg gehen (IPP, Punkt 2 in 11.3); die Arbeit
für CUPS und für einen IPP-Drucker unter Windows überschneidet sich.

### 11.5 Was aus dem Print-To-PDF-Weg von PR #29 wird

Vorschlag: **nicht entfernen, sondern als wählbare, nicht voreingestellte
Option behalten** („Microsoft Print To PDF – für Formate über A4“). Gründe:
(1) Der PS-Klassentreiber kann nur Letter/A4 (11.3); bis es ein eigenes
Treiberpaket oder den IPP-Drucker gibt, ist das der einzige Weg zu A3–A0
unter Windows. (2) Der Code ist fertig, getestet und klein; der Watcher
verarbeitet ohnehin beide Auftragsarten. (3) Der Owner hat ihn im Einsatz
(Testbuild 1.4.90); ein Update soll einen bewusst gewählten Drucker nicht
ungefragt zurückstellen. Voreinstellung für neue Installationen und für
Drucker aus 1.4.0 ist wieder der PostScript-Treiber; der Installer schaltet
das Windows-Feature nicht mehr von sich aus ein.

Unabhängig vom Weg bleiben: die Schriften-Verkleinerung für direkt
eingeschriebene Schrift-Wörterbücher (`hoist_inline`), die Korrektur der
doppelten PDFium-Initialisierung, der Dateiname aus dem Jobnamen, der
Installer ohne Ghostscript-Frage (sobald der eigene Konverter Voreinstellung
ist), das Benchmark-Skript und die Ende-zu-Ende-Tests.

Zum **Jobnamen**: Entgegen der Erwartung steht er bei diesem Treiber nicht in
den DSC-Kommentaren (`%%Title: MSxpsPS`, fest). Er kommt deshalb aus der
Warteschlange: Die App fragt beim Eintreffen des Auftrags den Dokumentnamen
beim Spooler ab. Bei anderen Erzeugern (CUPS, pscript5) nimmt der Konverter
`%%Title`.

### 11.6 Umstellung und Rückfall

- Einstellung „PostScript-Umwandlung“: `Integriert` oder `Ghostscript`.
  **Bis die Kriterien unten erfüllt sind, bleibt die ausgelieferte
  Voreinstellung wie in 1.4.0** (PS-Treiber + Ghostscript); der eigene
  Konverter ist wählbar.
- Mit „Integriert“: Schlägt die Umwandlung fehl (nicht unterstütztes
  PostScript, Grenze überschritten), geht derselbe Auftrag an Ghostscript,
  wenn es installiert und der Rückfall nicht abgeschaltet ist; sonst gibt es
  eine klare Fehlermeldung und die Spool-Datei bleibt liegen.
- Kriterien für den Wechsel der Voreinstellung: (1) Vergleichstest gegen
  Ghostscript bestanden (gerenderte Seiten innerhalb der Toleranz,
  Seitengrößen gleich) für das synthetische Korpus im Repo und das lokale
  Korpus echter Spool-Dateien; (2) Text der TrueType-Schriften installierter
  Familien extrahierbar und korrekt; (3) kein Absturz und keine
  Endlosschleife im Fehlerkorpus; (4) Zeit und Größe im Benchmark nicht
  schlechter als Ghostscript; (5) Ende-zu-Ende-Test über eine echte
  Testwarteschlange.

### 11.7 Aufwand und Risiko

Erwartung nach dem ersten Tag: Interpreter mit dem Operatorsatz aus 11.1,
Seiten, Pfade, Clipping, Farben, Bilder (DCT/Flate), TrueType-CID-Schriften
eingebettet mit `ToUnicode` aus der installierten Schrift; der Vergleichstest
gegen Ghostscript läuft automatisch; die 13 echten Spool-Dateien wandeln sich
ohne Fehler. Wahrscheinlich dann noch offen: Type 1 mit Unicode, ImageType 3
an echten Daten (kam im Korpus nicht vor, nur als Vorlage im Filter),
Feinschliff an der Fett-/Kursiv-Simulation.

Unsicher bzw. wo eine echte Datei noch scheitern kann:

- **Nur ein Erzeuger vermessen** (Windows 11 26H2). Andere Windows-Versionen
  schreiben möglicherweise einen etwas anderen Prolog; der allgemeine
  Operatorsatz fängt das wahrscheinlich, getestet ist es nicht.
- **Bausteine, die nur in den Vorlagen stehen** (maskierte Bilder,
  CMYK-JPEG, LZW, vertikale Schrift, CFF binär, Duplex/N-up): nach Vorlage
  und synthetisch getestet, nicht an echten Aufträgen.
- **Unicode ohne installierte Schrift:** sichtbar richtig, nicht
  durchsuchbar.
- **Komplexe Schrift** (Arabisch, indische Schriften, Emoji-Folgen): Die
  Glyphen stimmen; die Rückabbildung Glyphe → Unicode ist bei kontextuellen
  Formen und Ligaturen unvollständig.
- **`save`/`restore`:** Die erste Version nimmt den Grafikzustand zurück,
  nicht den Inhalt von Wörterbüchern und Feldern. Für den vermessenen Treiber
  ohne Bedeutung (nur Hilfsvariablen); Erzeuger, die sich auf das Vergessen
  verlassen, könnten abweichen.
- **Sehr große Aufträge:** Auftrag und Ausgabe liegen im Speicher (wie in der
  übrigen Kette); die Grenzen sind einstellbar.
- **Ein vollständiger PostScript-Interpreter ist das nicht** und wird es in
  diesem PR nicht: Beliebiges handgeschriebenes PostScript kann scheitern,
  dann mit Meldung und Rückfall statt mit falscher Seite.
