# Ghostscript ablösen — eigener PostScript→PDF-Konverter (Issue #2)

Stand: 29.11.2026. Gemessen und getestet unter Windows 11 Enterprise 26H2
(Build 26300); Ghostscript 10.07.0 ist lokal installiert, als Vergleich und
als zweiter Konverter.

## Kurzfassung

Nichts in Docura braucht Ghostscript mehr. Der virtuelle Drucker „Docura PDF“
bleibt, wie er in 1.4.0 war: Treiber **„Microsoft PS Class Driver“**, lokaler
Anschluss `docura-spool.ps`. Neu ist, was aus dem PostScript ein PDF macht:
der eigene Konverter **`pdf_ps`** (reines Rust, keine Windows-APIs, kein
`unsafe`). Ghostscript ist nur noch der zweite, wählbare Konverter und der
Rückfall für Aufträge, die `pdf_ps` nicht verarbeiten kann.

Gegenüber Ghostscript, gemessen an 13 echten Spool-Dateien:

- **Gleiches Bild:** alle Seiten stimmen mit der Ausgabe von Ghostscript
  überein (mit PDFium gerendert, innerhalb der Toleranz), gleiche Seitenzahl
  und Seitengrößen.
- **Durchsuchbarer Text:** Text in TrueType-Schriften, die auf dem Rechner
  installiert sind, lässt sich suchen und kopieren (Arial, Times New Roman,
  Calibri, Segoe UI, Aptos …). Mit Ghostscript liefert die Extraktion
  Zeichensalat.
- **Rund 3- bis 85-mal so schnell**, im Median 6-mal (2–180 ms statt 170–590 ms je Auftrag).
- **Gleich große oder kleinere Dateien** (±1 KB), mit einer Ausnahme:
  Ghostscript speichert verlustfrei gelieferte Fotos als JPEG neu, `pdf_ps`
  lässt sie verlustfrei (§6).
- **Dateiname aus dem Jobnamen** (`Rechnung 4711.pdf`), auch im
  PostScript-Weg: Der Name kommt aus der Druckwarteschlange.

Der Weg über „Microsoft Print To PDF“ aus dem ersten Stand dieses PRs (und
dem Testbuild 1.4.90) ist **vollständig entfernt**; ein Drucker, den ein
Testbuild so eingerichtet hat, wird vom Installer zurückgestellt (§5).

Was bleibt, wie es war: **Der Drucker bietet nur Letter und A4.** Das liegt
an der PPD des Klassentreibers, nicht am Konverter (`pdf_ps` nimmt jede
Seitengröße). Formate A3 bis A0 aus dem Drucker brauchen ein eigenes
Treiberpaket: Issue #31, eigene Arbeit.

## 1. Entscheidungen des Owners

1. Den Teil, den Ghostscript erledigt, bauen wir selbst: PostScript hinein,
   PDF heraus, reines Rust, keine Windows-APIs im Konverter (Linux und macOS
   sollen später folgen).
2. „Microsoft Print To PDF“ bleibt nicht, auch nicht als Option. Erhalten
   bleibt, was davon unabhängig ist: die Schriften-Verkleinerung für direkt
   eingeschriebene Schrift-Wörterbücher (`pdf_pdfa`, `hoist_inline`), die
   Korrektur der doppelten PDFium-Initialisierung, der Dateiname aus dem
   Jobnamen, das Benchmark-Skript, die Ende-zu-Ende-Tests.
3. Einziger Rückfall ist Ghostscript. Die Einstellungen bieten genau zwei
   Konverter: „Integriert“ und „Ghostscript“ (nur wählbar, wenn installiert).
   Schlägt die Umwandlung mit „Integriert“ fehl, geht der Auftrag an
   Ghostscript, falls installiert, sonst gibt es eine klare Fehlermeldung.
4. Ein Drucker „Docura PDF“ auf dem Treiber „Microsoft Print To PDF“ wird vom
   Installer zurück auf den PostScript-Treiber und den `.ps`-Anschluss
   gestellt, protokolliert in `printer-setup.log`; der `.pdf`-Anschluss wird
   entfernt.
5. Formate über A4: eigenes Treiberpaket, Issue #31.

Warum nicht „Microsoft Print To PDF“: Der Weg lieferte zwar durchsuchbaren
Text und Formate bis A0, war aber 1,1- bis 2,2-mal so langsam wie der alte
(die Zeit steckt in Microsofts Treiber), hängt an einem Windows-Feature und
ist auf Linux und macOS nicht übertragbar.

## 2. Wo Ghostscript steckte und was jetzt gilt

| # | Funktion | Bis 1.4.0 | Jetzt | Tests |
|---|---|---|---|---|
| 1 | Virtueller Drucker: Druckauftrag → PDF | PS-Treiber → `.ps` → Ghostscript. Ohne Ghostscript scheiterte jeder Auftrag. | PS-Treiber → `.ps` → `pdf_ps` (Standard) oder Ghostscript (wählbar; Rückfall bei Fehlern) | `pdf_ps` (40 Tests), `vprinter::tests` (9 Unit-Tests, 2 Ende-zu-Ende-Tests gegen den Spooler) |
| 2 | Drucker mit PDF/A-Standardstufe | `-dPDFA` im Ghostscript-Aufruf oder integrierter PDF/A-Konverter danach | integrierter PDF/A-Konverter nach der Umwandlung; `-dPDFA` nur, wenn Ghostscript beide Rollen hat | `jobs_are_converted_by_the_builtin_converter`, `e2e_print_to_a_test_queue` |
| 3 | PDF/A-Export, Stapelkonvertierung | integriert (Standard) oder Ghostscript | unverändert; ein gespeichertes „Ghostscript“ zählt nur, solange es installiert ist | `pdfa::tests`, `pdf_pdfa` |
| 4 | Erkennung von Ghostscript | Status, Warnung „wird benötigt“ | Hinweis neben den Auswahlen, mit Download-Link; kein Fehler | `vpview.test.mjs` |
| 5 | Einstellungen | `pdfa_engine` | neu `vprinter_converter` (`builtin` Standard, `ghostscript`) | `converter_setting` |
| 6 | Installer | fragte nach Ghostscript | Frage entfällt; `printer-setup.ps1` richtet den Drucker ein, repariert und migriert | `installer_printer_setup_matches_app`, `e2e_setup_script_installs_repairs_and_migrates` |
| 7 | Entwicklerwerkzeuge | `pdfa_bench` | zusätzlich `scripts/printer-bench.ps1`, `scripts/ps-capture.ps1`, Beispiele `ps2pdf`, `pdftext` | — |

Nicht betroffen (geprüft): Drucken aus Docura (PDFium → GDI), OCR
(Tesseract), Office → PDF (LibreOffice), Komprimieren, Vorschaubilder.

## 3. Der Konverter `pdf_ps`

### 3.1 Was er können muss (gemessen)

Grundlage: 13 echte Spool-Dateien der Warteschlange „Microsoft PS Class
Driver“ (`scripts/ps-capture.ps1`: Text mit 1/6/16 Schriften, Schriftschnitte,
Symbol-, CJK-, kyrillische, hebräische, arabische Zeichen, Emoji, gedrehter
und verzerrter Text; Vektor mit Strichen, Kurven, Füllregeln, Clipping,
Verläufen, Schraffur, Kachelmuster, Transparenz; Fotos als Bitmap und JPEG,
1 Bit, indiziert, Alpha; Zeichnung mit 5 000 Linien; Großformat als Bild;
Word, Excel mit Diagramm, Word mit einer OpenType-CFF-Schrift) **und** die
PostScript-Vorlagen im Filter `MSxpsPS.dll` selbst (Zeichenketten der DLL: die
vollständige Liste dessen, was dieser Treiber je schreibt).

Der Treiber ist ein v4-Treiber: **Jede** Anwendung geht über XPS und denselben
Filter. Es gibt also genau einen Erzeuger mit festem Prolog (9 Procsets, rund
150 Zeilen) und wenigen Bausteinen. Der Prolog ist aber echtes PostScript
(Prozeduren, Schleifen, `save`/`restore`, `cshow`, `filter` mit Prozedur als
Datenquelle, `makepattern`, `stopped`); ein Mustererkenner reicht nicht, es
braucht einen Interpreter.

| Bereich | Im Korpus gesehen | In den Vorlagen des Filters zusätzlich |
|---|---|---|
| Sprache | Level 3, Clean7Bit; Stapel-, Vergleichs-, Rechen-, Zeichenketten-, Feld- und Wörterbuch-Operatoren, `if/ifelse/for/repeat/loop/forall/exit/stopped/stop`, `bind`, `load`, `cvs/cvn/cvi/cvx`, `save/restore`, `findresource/defineresource` (CIDFont, CMap, ProcSet CIDInit), `setpagedevice`; ASCII85- und Hex-Zeichenketten; PJL-Hülle | `settransfer`, `setscreen`, `rectstroke`, `rotate`, `currentfile` mit `ASCII85Decode` und `readhexstring`, ProcSet `FontSetInit` |
| Schriften | **CID-Schriften mit TrueType-Umrissen** (CIDFontType 2 / FontType 42; `sfnts` ohne `glyf`, `loca`, `cmap`; Glyphen kommen nach Bedarf über `GlyphDirectory` nach, auch mitten im Dokument), zusammengesetzt mit Identity-CMap über `composefont`. **Type 1** für Schriften mit PostScript-Umrissen (OpenType/CFF wandelt der Filter in Type 1: verschlüsselte Charstrings, `lenIV 0`, Glyphen heißen `/1`, `/2` …) | „CFF Font“ binär über `FontSetInit`, vertikale Schrift (`WMode 1`), eingebaute Druckerschriften mit Umkodierung (die Klassen-PPD nennt keine, kommt also nicht vor) |
| Text | alles über die eine Prozedur `gg`: 2-Byte-Codes = Glyph-IDs der Originalschrift, je Glyphe Vorschub und Versatz, Fett-/Kursiv-Simulation (`charpath` + Kontur, Scherung), Rechts-nach-links | — |
| Bilder | `image` mit Wörterbuch, Daten als Zeichenketten in einem Feld, gelesen über `{Prozedur} /DCTDecode filter` bzw. `/FlateDecode filter`; DeviceRGB 8 Bit | `LZWDecode`, Flate mit PNG-Prädiktor, DeviceGray/CMYK, `Indexed`, 1-Bit-Masken, **ImageType 3** (Bild mit Maske) |
| Farbe | `setrgbcolor`, `setgray`, `/DeviceRGB setcolorspace` | DeviceCMYK, `/Pattern setcolorspace` |
| Pfade | `moveto/lineto/curveto/closepath`, `fill/eofill/stroke`, `clip/eoclip`, `clipsave/cliprestore`, `rectclip`, Linienattribute, `concat` und Inverse | `rectfill`, `rectstroke` |
| Muster | — (Schraffur und Kachelpinsel kamen als Bilder an) | Kachelmuster (PatternType 1) |
| Nicht vorhanden | Verläufe (`shfill`) und Transparenz: Der Filter rechnet beides vorab in Bilder um. Type 3, binäre Token, `eexec` kommen nicht vor. | |
| Seiten | je Seite `<< /PageSize [w h] >> setpagedevice`, Querformat über die Matrix; **die PPD kennt nur Letter und A4** | `*CustomPageSize`, Duplex, Kopien, Papierfach, N-up |

**Umfang der ersten Version:** alles aus beiden Spalten außer binärem CFF und
vertikaler Schrift, dazu allgemeine Type-42-Schriften (nicht CID), Type 3 (als
Vektor), die Bildoperatoren von Level 1 (`image` mit fünf Operanden,
`imagemask`, `colorimage` mit einer Datenquelle), ImageType 4, freie
Seitengrößen, Seiten verschiedener Größe in einem Auftrag. Der Operatorsatz
ist der von Level 2 für Steuerung, Stapel, Zahlen, Zeichenketten, Felder,
Wörterbücher, Grafikzustand, Pfade und Schriften, nicht nur das Gesehene,
damit kleine Abweichungen des Treibers (andere Windows-Version) nicht sofort
scheitern.

**Nicht unterstützt** (führt zu einer klaren Meldung und zum Rückfall):
binäre CFF-Schriften über `FontSetInit`, `eexec`-Schriften anderer Erzeuger,
`shfill`/Verläufe und Funktionen, `CIEBased…`-Farbräume, Separation/DeviceN,
`execform`, binäre Token, Datei-Operatoren außer `currentfile`, vertikale
Schrift, Bilder mit einer Datenquelle je Farbkomponente oder 12 Bit je
Komponente, `strokepath`/`pathforall`, `kshow`/`glyphshow`, Druckerschriften
(`findfont` einer nicht im Auftrag definierten Schrift). Halbtonraster und
Transferfunktionen werden angenommen und ignoriert (für PDF ohne Bedeutung).

### 3.2 Aufbau (`crates/pdf_ps`, abhängig von `lopdf`, `flate2`, `ttf-parser`)

- `scan.rs`: Token-Leser nach PLRM (Zahlen mit Radix, Namen, `//name`,
  Zeichenketten `()`/`<>`/`<~~>`, Prozeduren; das Leerzeichen nach einem Token
  wird verbraucht, damit Daten für `currentfile` in der nächsten Zeile
  beginnen können).
- `obj.rs`, `interp.rs`: Objekte mit Attribut ausführbar/literal;
  Zeichenketten, Felder und Wörterbücher als geteilte Speicher; Operanden-,
  Wörterbuch- und Ausführungsstapel als explizite Stapel (keine
  Rust-Rekursion für PostScript-Verschachtelung, also kein Stapelüberlauf).
- `ops.rs`: Stapel, Rechnen, Steuerung, Zeichenketten, Felder, Wörterbücher,
  Ressourcen, Dateien und Filter. `file.rs`: Dekoder für ASCII85, Hex, Flate,
  LZW, RunLength, PNG-/TIFF-Prädiktor; DCT wird nur abgegrenzt, nicht
  dekodiert.
- `gfx.rs`: Grafikzustand → PDF-Inhaltsstrom. Pfade stehen in
  Seitenkoordinaten. PostScript kann den Clip wieder vergrößern (`grestore`,
  `cliprestore`, `initclip`), PDF nur über `q … Q`: Es bleibt höchstens ein
  `q` offen; ist der gewünschte Clip keine Verfeinerung des geschriebenen,
  wird die Ebene geschlossen und der Clip neu geschrieben.
- `text.rs`: Schriften und Text. Text bleibt Text (eine Glyphe im Programm
  ist eine Glyphe einer eingebetteten Schrift im PDF, Position je Glyphe über
  `TJ`); Kontur + Füllung derselben Glyphen (simuliertes Fett) wird ein
  Textobjekt mit Rendermodus 2, damit der Text nicht doppelt in der
  Extraktion steht.
- `ttf.rs`, `out.rs`: Type 42/CID → TrueType-Datei (Tabellen aus `sfnts`,
  `glyf` und `loca` aus `GlyphDirectory` neu gebaut, nur was ein PDF-Betrachter
  braucht, bis zur letzten gelieferten Glyphe) als `CIDFontType2` mit
  `Identity-H`; Type 1 → Type-1-Programm (`FontFile`); Type 3 → Pfade.
- `image.rs`: JPEG-Daten unverändert als `/DCTDecode`-Strom (kein
  Neukodieren, kein Qualitätsverlust); alles andere dekodiert und verlustfrei
  als Flate geschrieben, mit PNG-Prädiktor, wo er an einem Streifen des Bildes
  mindestens 5 % spart; Masken als `ImageMask` bzw. `/Mask`. Gleiche Bilder
  werden einmal geschrieben (Kacheln).
- Seiten: `setpagedevice`/`showpage` → `MediaBox` in beliebiger Größe, je
  Seite verschieden. Wie Ghostscript bekommt eine Seite, deren Text
  überwiegend um 90° gedreht steht, `/Rotate`, damit Querformat quer
  angezeigt wird (der Treiber liefert ein Hochformatblatt mit gedrehtem
  Inhalt).
- `fontsrc.rs`: Schnittstelle `FontSource` und `DirFonts` (Schriftordner,
  rekursiv; gelesen werden nur die Namenstabellen, einmal je Prozess).

Schnittstelle: `pdf_ps::convert(&[u8], &Options) -> Result<Output, PsError>`.
`Options`: Grenzen, Schriftquelle, Titel. `Output`: PDF, Seitenzahl, Titel
aus `%%Title`, Hinweise. Fehlerarten: `Unsupported`, `Limit`, `Program`
(PostScript-Fehler mit Operator), `NoPages`, `Output`, `Internal`.

**Eine Abkürzung, die man kennen muss:** Die Prolog-Prozedur `fill16Incr`
füllt je Schrift die Identitäts-CIDMap, 65 536 Einträge mit rund 20 Operatoren
je Eintrag; das waren 95 % aller Interpreterschritte eines Textauftrags (2,8 s
statt 0,1 s). Eine Prozedur dieses Namens mit **genau** diesem Rumpf wird
durch einen Operator ersetzt, der dasselbe tut (Test: beide liefern dieselben
Bytes); jede andere wird normal interpretiert.

### 3.3 Durchsuchbarer Text

Der PostScript-Strom enthält keinen Unicode-Text und die eingebettete Schrift
keine `cmap`-Tabelle, aber die Codes sind die **Glyph-IDs der
Originalschrift**, und der Treiber schreibt deren Namen dazu
(`%Creating CID Keyed Font: F0 => Arial`).

1. Schrift nach Name suchen, alle Schnitte der Familie (`FontSource`; unter
   Windows die System- und Benutzer-Schriftordner und der Ordner, in den
   Office seine Cloud-Schriften lädt, z. B. Aptos).
2. Den richtigen Schnitt **beweisen**, nicht raten: Einheiten je Geviert und
   Glyphenzahl müssen stimmen, und jede gelieferte Glyphe muss byteweise die
   Glyphe mit derselben Nummer in der Datei sein.
3. Text je Glyphe aus der Datei (`ttf::text_by_glyph`) und als `ToUnicode`
   schreiben:
   - aus der `cmap` (Glyph-ID → Zeichen; bei mehreren Zeichen je Glyphe das
     gewöhnlichste);
   - für Glyphen, die nur die Satzsteuerung erzeugt, aus den
     `GSUB`-Ersetzungen, die zu ihnen führen (`ttf::gsub_rules`): eine
     Ligatur bekommt die Buchstaben, aus denen sie entsteht (Calibri setzt
     „ti“ als eine Glyphe, Times „Th“, viele Schriften „fi“, „ffl“), eine
     Alternative (kontextuell, stilistisch, Kapitälchen, Mediävalziffern)
     den Text ihrer Grundglyphe. Alle Nachschlagetabellen zählen, nicht nur
     bestimmte Features: Kontext-Lookups verweisen auf andere Lookups der
     Liste, die Liste deckt also alles ab, was die Satzsteuerung erzeugen
     kann. Mehrere Runden, damit z. B. eine Ligatur aus Alternativen Text
     bekommt;
   - sonst aus dem Glyphnamen der `post`-Tabelle (`f_i`, `one.osf`);
   - ein Ligaturzeichen aus der `cmap` („ﬁ“, U+FB01) wird zu seinen
     Buchstaben („fi“), damit die Suche nach „fi“ es findet.
   Ligaturen stehen damit als mehrere Zeichen in `ToUnicode` (`<019F>
   <00740069>`).
4. Ohne Treffer bleibt der Text sichtbar und korrekt, aber nicht
   durchsuchbar, wie bisher mit Ghostscript; `Output.warnings` nennt die
   Schriften.

Gemessen an 17 echten Spool-Dateien (13 aus §3.1, dazu zwei Word-Dokumente
mit Ligaturwörtern in Calibri, Cambria, Aptos, Segoe UI, Times New Roman,
Arial, Candara, Constantia, Corbel und Georgia, einmal mit Words
Standardeinstellung, einmal mit allen Ligaturen, Mediävalziffern,
kontextuellen Alternativen und Stilsatz 1, und zwei Drucke aus Acrobat):
**2 209 benutzte Glyphen installierter Schriften, 0 ohne Text** (vorher 83,
darunter Calibris „ti“). Der Korpustest schlägt fehl, sobald eine benutzte
Glyphe einer gefundenen Schrift keinen Text hat.

Zusammengesetzte Akzente: Word druckt in Cambria „ö“ als „o“ und ein
kombinierendes Trema (U+0308). Der Text ist dann „o\u0308“, gleichwertiges
Unicode (NFD), aber eine Suche nach „ö“ vergleicht Zeichen. Docuras Suche
setzt solche Paare deshalb zusammen und normalisiert den Suchbegriff (NFC);
beim Kopieren in andere Programme kommt die zerlegte Form an, die dort
meist als „ö“ erscheint.

Nicht durchsuchbar:

- **Type 1** (so kommen OpenType-CFF-Schriften an, meist `.otf`): keine
  Glyph-IDs, nur laufende Nummern.
- **Schriften, die nicht installiert sind** (Auftrag von einem anderen
  Rechner über eine Freigabe, Druck eines PDFs mit eingebetteten
  Schriften, die es hier nicht gibt).
- **Aus Acrobat gedruckte PDFs**, auch mit installierten Schriften. Acrobat
  installiert die eingebetteten Schriften als temporäre Schriften
  (`Z@RA5D8.tmp`, „no english name“) und baut sie dabei um: eigene
  TrueType-Schriften mit 1000 statt 2048 Einheiten je Geviert, neu
  nummerierte Glyphen, gerundete Koordinaten. Text aus Word-PDFs gibt
  Acrobat zum größten Teil gar nicht als Schrift aus, sondern als
  Umrisspfade (gemessen: 1 595 gefüllte Pfade, 12 einzelne Glyphen). Eine
  Zuordnung über die Glyphdaten (Byte für Byte, wie oben) findet deshalb
  nichts (0 von 58 Glyphen, auch ohne Hinting-Instruktionen verglichen);
  sie bräuchte einen maßstabsunabhängigen Vergleich der Umrisse über alle
  installierten Schriften. Das ist nicht billig und hilft beim häufigsten
  Fall (Pfade) nicht: nicht umgesetzt. Abhilfe für Anwender: das PDF direkt
  in Docura öffnen statt es auf „Docura PDF“ zu drucken.

### 3.4 Robustheit

Grenzen (`Limits`, einstellbar): Ausführungsschritte, Laufzeit (300 s),
Operanden-, Ausführungs- und Wörterbuchstapel, `gsave`-Tiefe, verschachtelte
Prozeduraufrufe aus Operatoren, erzeugte Daten (2 GiB bzw. das 16-Fache des
Auftrags), Seiten, Schriften/Bilder/Muster. Eine Überschreitung ist ein
Fehler, kein Absturz und keine Endlosschleife. `convert` fängt außerdem jede
Panik ab (`PsError::Internal`), damit ein einzelner Auftrag nicht den
Hintergrunddienst der App beendet.

Fehlerkorpus (`tests/robust.rs`): Endlosschleifen und endlose Rekursion in
allen Formen (auch aus Muster-Prozeduren), überlaufende Stapel, Programmfehler
mit dem auslösenden Operator, nicht unterstützte Funktionen, Aufträge ohne
Seite, absurde Größen (Bilder mit 10¹² Bytes, Zeichenketten mit 2 GiB),
Filter mit kaputten Daten, **abgeschnittene** Aufträge (jeder Auftrag des
Korpus an 150 Stellen), **beschädigte** Aufträge (840 Varianten mit
geänderten, entfernten, verdoppelten, vertauschten Bytes und eingestreuten
Operatoren, feste Zufallsfolge) und Zufallsbytes. Ergebnis: keine Panik, kein
Hänger.

## 4. Die App (`vprinter.rs`, `jobnames.rs`)

- **Abholen:** Der Spooler hält die Anschlussdatei geöffnet, solange er einen
  Auftrag schreibt, und teilt sie nicht zum Löschen: Umbenennen schlägt fehl,
  bis der Auftrag vollständig ist, und gelingt direkt danach. Der Watcher
  versucht alle 20 ms, `docura-spool.ps` in eine eigene Auftragsdatei
  umzubenennen (`claim_job`), und übergibt sie einem Arbeitsthread. Das
  ersetzt das Verfahren von 1.4.0 (750 ms Ruhe + 400 ms Größenvergleich), bei
  dem von mehreren gleichzeitig abgeschickten Aufträgen nur der letzte
  überlebte: Der Spooler schreibt den nächsten Auftrag etwa 90–170 ms nach dem
  vorigen in dieselbe Datei.
- **Jobname:** Der Treiber schreibt ihn nicht ins PostScript
  (`%%Title: MSxpsPS`, immer). Ein Thread lauscht deshalb an der
  Warteschlange des Druckers (`FindFirstPrinterChangeNotification`,
  `EnumJobsW`) und merkt sich den Dokumentnamen jedes neuen Auftrags (der
  Spooler setzt ihn kurz nach dem Anlegen; der Name wird nachgezogen). Die
  Aufträge einer Warteschlange werden der Reihe nach gedruckt: Der älteste
  noch nicht vergebene Name gehört zur nächsten Datei. Läuft die App beim
  Drucken nicht, gibt es keinen Namen und die Datei heißt nach der Zeit.
  (Das ist Windows-Code in der App, nicht im Konverter.)
- **Umwandeln** (`convert_job`): „Integriert“ → `pdf_ps`; schlägt das fehl,
  Ghostscript, falls installiert (protokolliert mit dem Grund), sonst die
  Meldung „Der integrierte Konverter konnte diesen Druckauftrag nicht
  verarbeiten (…). Ghostscript, der andere Konverter, ist nicht installiert.“
  „Ghostscript“ gewählt und installiert → Ghostscript; gewählt, aber nicht
  mehr installiert → `pdf_ps`.
- **Nachbearbeitung:** `pdf_pdfa::reduce` setzt `Producer`, `Creator` und den
  Titel: der Jobname ohne das Präfix der Anwendung wie „Microsoft Word - “
  und ohne die Endung des Dokuments („Rechnung 4711“, nicht
  „Rechnung 4711.docx“); ohne Jobnamen der `%%Title` des Auftrags, außer dem
  Platzhalter `MSxpsPS` des Treibers; sonst der Dateiname
  („Docura PDF 2026-12-02 15.14.45“);
  danach bei eingestellter Standardstufe PDF/A mit dem integrierten
  PDF/A-Konverter (schlägt er fehl, wird das normale PDF geliefert).
- **Dateiname** aus dem Titel: in Windows unzulässige Zeichen werden zu `_`,
  Dokumentendungen entfallen, Gerätenamen bekommen ein `_` davor, höchstens
  120 Zeichen; existiert die Datei, folgt ` (2)`, ` (3)` …; ohne brauchbaren
  Jobnamen `Docura PDF 2026-11-29 08.05.09.pdf`.
- Abgebrochene Aufträge (leere Datei) werden still entfernt, nicht
  umwandelbare als `failed-job-….ps` im Spool-Ordner aufbewahrt und gemeldet:
  Das Backend schickt den Grund als Code (nicht lesbar, integriert ohne
  Ghostscript, beide gescheitert, Ghostscript gescheitert, nicht gespeichert)
  und den Pfad der aufbewahrten Datei, die technische Ursache steht im Log.
  Die Oberfläche formuliert die Meldung auf Deutsch oder Englisch und zeigt
  sie vollständig in einem Dialog; die Statuszeile sagt nur, dass ein
  Auftrag nicht umgewandelt werden konnte.
- **Einstellungen › Virtueller Drucker › PostScript-Umwandlung:**
  „Integriert“ oder „Ghostscript“ (gesperrt, solange Ghostscript fehlt).
  Steht ein Drucker nicht auf unserem Treiber und Anschluss, heißt der Knopf
  „Drucker reparieren“.

## 5. Druckereinrichtung und Migration (`nsis/printer-setup.ps1`)

Ein Skript für Installer und App, ohne Modus: Es registriert den
Klassentreiber, legt den Anschluss `%ProgramData%\DocuraPDF\spool\docura-spool.ps`
und den Drucker an. Es ist idempotent und entfernt nie einen Drucker. Ein
vorhandener Drucker mit anderem Treiber oder Anschluss wird umgestellt
(Treiber, dann Anschluss).

**Migration der Testbuilds 1.4.90:** Steht „Docura PDF“ auf „Microsoft Print
To PDF“, schreibt das Skript
`Migration: printer 'Docura PDF' is on 'Microsoft Print To PDF' (test build 1.4.90); moving it back to 'Microsoft PS Class Driver' and '…\docura-spool.ps'`
ins Protokoll, stellt Treiber und Anschluss um, entfernt den Anschluss
`docura-spool.pdf` und die Datei `route.txt`. Ein dort liegender, nicht
abgeholter Auftrag wird nicht gelöscht. Das Skript schaltet keine
Windows-Features mehr ein (kein DISM), und der Installer kennt nur noch die
Ergebnisse „eingerichtet“ und „fehlgeschlagen“.

Getestet an einer Testwarteschlange (`e2e_setup_script_installs_repairs_and_migrates`):
Neuinstallation, Wiederholung, Drucker im Zustand eines Testbuilds →
Migration mit Protokoll, Druck auf den migrierten Drucker kommt als
PostScript an, erneuter Lauf findet nichts mehr zu tun, Drucker auf fremdem
Anschluss wird repariert, Deinstallation ohne Reste.

## 6. Vergleich mit Ghostscript

### Bild, Seiten, Text

`crates/pdf_ps/tests`: Jeder Auftrag wird mit `pdf_ps` und mit Ghostscript
(`-sDEVICE=pdfwrite`, wie die App) umgewandelt. Geprüft werden Seitenzahl,
Seitengrößen (±0,5 pt) und die mit PDFium gerenderten Seiten (längere Seite
1 400 px, Grauwerte über 4×4-Zellen gemittelt, weil Konverter Glyphenränder
und Linienenden um Bruchteile eines Pixels verschieden setzen): mittlere
Abweichung ≤ 1,5 von 255 **und** höchstens 0,4 % deutlich verschiedene Zellen.

- **Synthetisches Korpus (im Repo)**, 8 Aufträge: Pfade/Linienattribute/Farben,
  Clipping, Kachelmuster, 7 Seitengrößen in einem Auftrag (A4, A3, A0,
  300,5 × 200,25 pt, Querformat), 70 Sprachprüfungen (jede malt bei falschem
  Ergebnis einen schwarzen Balken), Type 3 mit allen `show`-Varianten,
  18 Bilder (Hex/ASCII85, Prozedur/Zeichenkette/Datei, 1/2/8/16 Bit,
  Gray/RGB/CMYK/Indexed, Masken, ImageType 3 und 4, LZW, Flate mit Prädiktor,
  JPEG, Level-1-Operatoren, gedreht), TrueType als Type 42 und als
  CID-Schrift nach Art des Treibers (eigene Testschrift aus geometrischen
  Formen). Größte Abweichung: Mittel 0,09, 0,05 % der Zellen.
- **Echte Spool-Dateien (lokal, nicht im Repo:** `DOCURA_PS_CORPUS`**)**,
  13 Aufträge: alle bestehen; Mittel 0,00–0,50, 0 % deutlich verschiedene
  Zellen. Erwarteter Text (`name.expect.txt` neben der Datei) wird in 18 von
  18 Fällen gefunden, darunter „Größe Übermut € ‰ „Zitat““ in Arial, Times
  New Roman, Courier New, Calibri und Aptos.

Der Vergleich hat drei Fehler des Konverters aufgedeckt, die behoben sind
(Type-1-Schrift ohne sichtbare Glyphen, fehlende Seitendrehung, Scanner), und
zwei Fehler in den Testaufträgen selbst.

### Zeit und Größe

`mise run printer-bench -- -Corpus <Ordner>` (`scripts/printer-bench.ps1`): dieselben
13 Spool-Dateien, 5 Läufe, Median. Ghostscript als eigener Prozess je Auftrag
(wie in der App); `pdf_ps` im Prozess: „erste“ = erste Umwandlung eines
frischen Prozesses (liest einmal die Schriftordner), „weitere“ = Median der
folgenden. „geliefert“ = nach der Nachbearbeitung der App.

| Auftrag | PS | Seiten | Ghostscript | `pdf_ps` erste | `pdf_ps` weitere | GS geliefert | `pdf_ps` geliefert |
|---|---:|---:|---:|---:|---:|---:|---:|
| Zeichnung, 5 000 Linien | 194 KB | 1 | 191 ms | 34 ms | 15 ms | 40 KB | 41 KB |
| 16 Schriften (CJK, Emoji …) | 9 833 KB | 1 | 435 ms | 146 ms | 124 ms | 225 KB | 224 KB |
| Schrift ohne Unicode | 57 KB | 1 | 202 ms | 42 ms | 21 ms | 35 KB | 29 KB |
| Bilder | 523 KB | 1 | 344 ms | 144 ms | 118 ms | 293 KB | **388 KB** |
| Letter quer | 47 KB | 1 | 171 ms | 26 ms | 5 ms | 16 KB | 14 KB |
| Excel mit Diagramm | 116 KB | 1 | 221 ms | 36 ms | 16 ms | 18 KB | 19 KB |
| Word, 4 Seiten | 186 KB | 4 | 347 ms | 94 ms | 70 ms | 29 KB | 27 KB |
| Word mit CFF-Schrift | 20 KB | 1 | 171 ms | 3 ms | 2 ms | 6 KB | 7 KB |
| Großformat als Bild | 815 KB | 1 | 554 ms | 178 ms | 182 ms | 651 KB | 628 KB |
| Testseite, 3 Seiten | 711 KB | 3 | 426 ms | 95 ms | 68 ms | 136 KB | 115 KB |
| Text, 1 Seite, 1 Schrift | 99 KB | 1 | 270 ms | 58 ms | 38 ms | 23 KB | 22 KB |
| Text, 3 Seiten, 6 Schriften | 817 KB | 3 | 590 ms | 153 ms | 129 ms | 108 KB | 104 KB |
| Vektor | 113 KB | 1 | 255 ms | 46 ms | 48 ms | 61 KB | 54 KB |

- **Zeit:** `pdf_ps` braucht in jedem Fall weniger: rund ein Drittel bis ein
  Achtzigstel der Zeit von Ghostscript, im Median ein Sechstel. (Die Zeit, bis die Spool-Datei da ist, ist für beide gleich und
  nicht enthalten.)
- **Größe:** gleich oder kleiner, drei Aufträge sind 1 KB größer. **Ausnahme
  „Bilder“ (+32 %):** Der Treiber liefert dort ein Foto verlustfrei (Flate);
  Ghostscript speichert es als JPEG neu (47 KB statt 154 KB, verlustbehaftet),
  `pdf_ps` lässt es verlustfrei. Alle anderen Bilder dieses Auftrags sind bei
  `pdf_ps` gleich groß oder kleiner. Fotos, die als JPEG ankommen, gehen bei
  beiden unverändert durch.

## 7. Umstellkriterien und ihr Stand

| # | Kriterium | Stand |
|---|---|---|
| 1 | Vergleichstest gegen Ghostscript bestanden (gerenderte Seiten innerhalb der Toleranz, Seitengrößen gleich), synthetisches und lokales echtes Korpus | erfüllt: 8/8 und 13/13 |
| 2 | Text der TrueType-Schriften installierter Familien extrahierbar und korrekt | erfüllt: synthetisch (Testschrift), echtes Korpus 18/18 erwartete Textstellen, Ende-zu-Ende-Test über die Testwarteschlange |
| 3 | Kein Absturz, keine Endlosschleife im Fehlerkorpus | erfüllt (§3.4) |
| 4 | Zeit und Größe im Benchmark nicht schlechter als Ghostscript | Zeit erfüllt. Größe erfüllt bis auf 1 KB bei drei Aufträgen und bis auf verlustfrei gelieferte Fotos, die Ghostscript verlustbehaftet neu speichert (§6): bewusst nicht nachgebaut |
| 5 | Ende-zu-Ende-Test über eine echte Testwarteschlange | erfüllt: `e2e_print_to_a_test_queue` (Druck, Jobname aus der Warteschlange, drei gleichzeitige Aufträge, durchsuchbarer Text, PDF/A, Gegenprobe mit Ghostscript) |

Die ausgelieferte Voreinstellung ist damit **„Integriert“**
(`vprinter::DEFAULT_CONVERTER`). Zu Punkt 4 entscheidet der Owner, ob die
Ausnahme so bleibt; die Alternative wäre, verlustfrei gelieferte Fotos wie
Ghostscript als JPEG zu speichern (kleiner, aber nicht mehr verlustfrei).

## 8. Was anders ist als mit Ghostscript, und Grenzen

1. **Nur Letter und A4 aus dem Drucker**, wie bisher: Die PPD des
   Klassentreibers (`prnms005.inf` → `MSxpsPS.ppd`) nennt genau diese zwei
   Formate und kein `*CustomPageSize`; eine Warteschlange kann keine eigene
   PPD mitbringen. Größere Seiten kommen verkleinert oder abgeschnitten an,
   je nach Programm: Word legt eine A3-Seite ohne Skalierung mittig auf
   **Letter** (nicht A4), abgeschnitten wird links/oben **und**
   rechts/unten; Ghostscript liefert aus demselben Auftrag dasselbe. Abhilfe: eigenes v4-Treiberpaket mit unserer PPD
   (Issue #31; braucht ein Code-Signing-Zertifikat) oder später ein
   virtueller IPP-Drucker.
2. **Unbedruckbarer Rand** von 0,5″ des Treibers: unverändert.
3. **Verlustfrei gelieferte Fotos** bleiben verlustfrei und sind dadurch
   größer als bei Ghostscript (§6).
4. **Text in Type-1-Schriften** (so kommen OpenType-CFF-Schriften an), in
   nicht installierten Schriften und in aus Acrobat gedruckten PDFs ist
   nicht durchsuchbar (§3.3); mit Ghostscript war gar kein Text
   durchsuchbar.
5. **Nicht unterstütztes PostScript** (§3.1) gibt es bei diesem Treiber nach
   seinen Vorlagen nicht in der Standardkonfiguration, bei anderen Erzeugern
   schon: Dann greift Ghostscript, falls installiert, sonst kommt die
   Fehlermeldung und die Spool-Datei bleibt liegen.
6. **Abweichungen des Interpreters vom Standard**, für den vermessenen
   Treiber ohne Bedeutung: Nach einem Fehler liegen die Operanden des
   Operators nicht wieder auf dem Stapel; `restore` nimmt den Grafikzustand
   zurück, nicht den Inhalt von Wörterbüchern und Feldern; ein Fehler ohne
   `stopped` ruft nicht `errordict`, sondern beendet die Umwandlung.
7. **Nur ein Erzeuger vermessen** (Windows 11 26H2). Andere Windows-Versionen
   schreiben möglicherweise einen etwas anderen Prolog; der allgemeine
   Operatorsatz fängt das wahrscheinlich, getestet ist es nicht. Bausteine,
   die nur in den Vorlagen des Filters stehen (maskierte Bilder, CMYK, LZW,
   Kachelmuster), sind synthetisch gegen Ghostscript getestet, nicht an
   echten Aufträgen.
8. **Sehr große Aufträge** liegen samt Ausgabe im Speicher (wie in der
   übrigen Kette).
9. **Dateinamen** der Druckausgabe: Jobname statt `printed-<Zahl>.pdf`. Wer
   per Skript auf `printed-*.pdf` wartet, muss das anpassen.
10. **Mehrere angemeldete Benutzer** mit laufendem Docura: Den Auftrag
    bekommt, wer zuerst umbenennt, und der Jobname kann beim anderen landen;
    unverändert bzw. neu, nicht getestet.

## 9. Linux und macOS (nur Entwurf)

Beide drucken über CUPS. Ein Drucker „Docura PDF“ wäre dort eine
CUPS-Warteschlange mit eigenem **Backend** (ein kleines Programm, das CUPS
mit Auftragsnummer, Benutzer, **Titel**, Kopien, Optionen und der Datei
aufruft) und einer PPD, die als Eingabeformate `application/pdf` (bevorzugt)
und `application/postscript` nennt und alle Formate samt freier Größe
anbietet. Das Backend legt den Auftrag in den Spool-Ordner des Benutzers, die
App holt ihn ab wie unter Windows.

- macOS und heutige Linux-Programme liefern **PDF**: Dann ist kein Konverter
  nötig, nur die Nachbearbeitung.
- **PostScript** kommt nur noch von Programmen, die es selbst erzeugen
  (`lpr datei.ps`, ältere Qt/GTK/Java-Versionen, `dvips`, CAD): Type 1 mit
  `eexec`, Level-1-Bilder, `shfill`. Dafür wächst `pdf_ps` schrittweise, nach
  echten Spool-Dateien wie hier.
- Im Konverter steckt deshalb keine Annahme über den Erzeuger (allgemeiner
  Interpreter; treiberspezifisch sind nur die Schriftsuche über den Namen im
  Kommentar und die Abkürzung für `fill16Incr`), die Schriftsuche liegt
  hinter einer Schnittstelle, der Titel kommt aus DSC oder vom Aufrufer.

Unter dem „Windows Protected Print Mode“ wird Windows denselben Weg gehen
(IPP); die Arbeit für CUPS und für einen IPP-Drucker unter Windows
überschneidet sich.

## 10. Tests

- `cargo test -p pdf_ps` (44 Tests): 23 Unit-Tests (Scanner, Filter,
  Schriftdateien, Kodierungen, `fill16Incr`, PNG-Prädiktor, eexec, ToUnicode,
  GSUB-Rückabbildung an einer gebauten Tabelle mit Ligatur, Single 1/2,
  Extension, Alternate und Multiple), `synthetic` (10: Umwandlung, Vergleich
  mit Ghostscript, Seitengrößen, Sprachprüfungen, Textextraktion, Ligatur-
  und Alternativglyphe nur über `GSUB`, jede benutzte Glyphe einer
  gefundenen Schrift hat Text, Hinweis ohne Originalschrift, keine
  Verwechslung bei gleichem Namen, Bilder nur einmal), `robust` (10),
  `real_corpus` (1, lokal: Vergleich mit Ghostscript, erwarteter Text,
  Text für jede benutzte Glyphe). Ohne Ghostscript entfällt nur der
  Vergleich.
- `cargo test -p desktop-tauri --lib vprinter jobnames`: Abgleich
  Skript/Installer/App, Abholen (belegt/frei/nächster Auftrag), Umwandlung mit
  beiden Konvertern und Rückfall (auch „Ghostscript gewählt, aber nicht
  installiert“ und „beide scheitern“), PDF/A, Ablage mit
  Zähler/Zeitname/Fehlerfällen, Dateinamen, Druckerstatus und Reparatur,
  Einstellung, Reihenfolge und Nachziehen der Jobnamen.
- **Ende-zu-Ende gegen den echten Spooler** (`mise run printer-e2e`; legen
  Testwarteschlangen an und entfernen sie, ohne Adminrechte, drucken ohne
  Fenster über GDI+, stellen den Standarddrucker nach jedem Druck wieder her;
  laufen nur mit `DOCURA_PRINTER_E2E=1`): `e2e_print_to_a_test_queue`,
  `e2e_setup_script_installs_repairs_and_migrates`.
- UI: `tsc --noEmit`, `pnpm test` (`vpview.test.mjs` prüft auch, dass
  nichts vom Print-To-PDF-Weg in der Oberfläche übrig ist und dass jeder
  Fehlergrund des Backends einen deutschen und englischen Text hat).
- `cargo test -p pdf_pdfium`: Suche setzt Buchstabe und kombinierendes
  Zeichen zusammen.

## 11. Manuelle Prüfliste (braucht den Owner an der UAC-Abfrage)

Nicht automatisiert, weil es Adminrechte, den echten Drucker oder einen
anderen Rechner braucht:

1. **Update des Testbuilds 1.4.90 mit dem neuen Installer** auf diesem
   Rechner: „Docura PDF“ existiert danach weiter, Treiber „Microsoft PS Class
   Driver“, Anschluss `docura-spool.ps`, Anschluss `docura-spool.pdf`
   entfernt; `%ProgramData%\DocuraPDF\printer-setup.log` enthält die Zeile
   „Migration: …“. War „Docura PDF“ Standarddrucker, ist er es noch.
2. Aus Word, Excel und einem Browser drucken: Das PDF öffnet sich, heißt wie
   der Auftrag, Text ist durchsuchbar.
3. **Einstellungen › Virtueller Drucker:** „Ghostscript“ wählen (ist hier
   installiert), drucken, zurück auf „Integriert“.
4. Ohne Update: In der App meldet der Abschnitt „… ist installiert, aber
   nicht für Docura PDF eingerichtet“ und bietet „Drucker reparieren“ (UAC).
5. **Deinstallation:** Drucker und Anschlüsse sind weg.
6. **Stille Installation** `…-setup.exe /S`: läuft ohne Dialog durch.
7. **Rechner ohne Ghostscript:** Neuinstallation, drucken, PDF/A-Export; in
   den Einstellungen ist „Ghostscript“ gesperrt und der Hinweis steht
   daneben.
8. **Windows 10 und ältere Windows-11-Stände** (hier nicht vorhanden): ein
   paar Aufträge mit `scripts\ps-capture.ps1` erfassen und
   `DOCURA_PS_CORPUS=… cargo test -p pdf_ps --test real_corpus` laufen
   lassen: Schreibt der Treiber dort denselben Prolog?

## 12. Offen

- Issue #31: Treiberpaket für Formate über A4.
- Unicode für Type-1-Schriften (Umrissvergleich mit der CFF-Originaldatei).
- Aus Acrobat gedruckte PDFs (§3.3): Zuordnung umgebauter Schriften über
  einen maßstabsunabhängigen Umrissvergleich; Text als Pfade bleibt
  ohnehin ohne Text.
- Verläufe (`shfill`), `eexec`-Schriften, binäres CFF: für andere Erzeuger
  (Linux/macOS), nach echten Spool-Dateien.
- Rechner mit mehreren angemeldeten Benutzern (§8 Punkt 10).
- Punkt 8 der Prüfliste.
