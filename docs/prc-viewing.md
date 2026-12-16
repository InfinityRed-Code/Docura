# PRC-Modelle in 3D-PDFs interaktiv anzeigen (Issue #23)

Stand: 2026-12-16 (Abschnitte 3 und 4; Abschnitte 1 und 2: 2026-12-03, Basis `main` nach PR #29). Abschnitt 1 ist die
Machbarkeitsanalyse vom 2026-11-29, Abschnitt 2 der umgesetzte Stand (PR #32,
Teil von #23). Folgeauftrag zu #1 / PR #22
(U3D anzeigen, Modelle einfügen). Vorentscheidungen des Owners: **nur lesen
und anzeigen**; eingefügte Modelle bleiben U3D. Hintergrund zu 3D in PDF und
zur U3D-Pipeline: [`3d-pdf-plan.md`](3d-pdf-plan.md).

## 1. Machbarkeit (Meilenstein 1)

### 1.1 Ergebnis in Kürze

- PRC lesen ist mit frei verfügbaren Quellen machbar. Die Lage ist besser
  als in der Analyse zu #1 angenommen: Es gibt inzwischen einen
  **PRC-Parser in Rust unter MIT-Lizenz** (`prc`, github.com/ralovich/prc-rs,
  aktiv gepflegt), der die komplette Dateistruktur liest. In unserem
  Vorversuch hat er **617 von 617** echten PRC-Streams aus 3D-PDFs fehlerfrei
  geparst (Globals, Baum, Tessellierung; PRC-Versionen 7094 bis 23306).
- Was dem Parser fehlt und wir selbst bauen: die **Dekompression der
  „hochkomprimierten“ Tessellierung** (`PRC_TYPE_TESS_3D_Compressed`), die
  Umsetzung in das Szenenmodell des Viewers (Produktstruktur → Modellbaum,
  Instanzen, Transformationen, Farben/Materialien) und die Absicherung gegen
  beschädigte Dateien.
- Von den 617 Beispiel-Streams haben 419 (68 %) eine normale Tessellierung,
  166 (27 %) eine hochkomprimierte, 41 (7 %) **gar kein Dreiecksnetz**
  (nur exakte CAD-Geometrie oder leer; darunter alle Asymptote-Dateien mit
  Flächen). Die letzte Gruppe bleibt bei Poster + Hinweis.

### 1.2 Quellen und Lizenzen

Nicht benutzt: die kostenpflichtige ISO 14739-1:2014 und geleaktes Material.

| Quelle | Inhalt | Lizenz / Status | Verwendung |
|---|---|---|---|
| ISO/TC171/SC2 N570 „PRC WD“ (2009), Arbeitsentwurf der späteren ISO 14739-1; von Tech Soft 3D (Urheber des Formats) öffentlich in der HOOPS-Exchange-Dokumentation bereitgestellt | Dateistruktur, Bitstream, alle Entitäten, Beschreibung der komprimierten Tessellierung, Pseudocode im Anhang | frei abrufbar, kein Code | Grundlage für den eigenen Dekompressor und die Szenen-Umsetzung |
| Adobe „PRC Format Specification“ (Acrobat-9-SDK, Version 8137), im Web-Archiv | derselbe Inhalt in der Adobe-Fassung | frei abrufbar | Gegencheck |
| US-Patent 8,207,965 (Adobe, „Rewritable compression of triangulated data“) | ausführliche Beschreibung des Kompressionsverfahrens | öffentliche Patentschrift; laut Google Patents „Expired – Fee Related“ (keine Rechtsauskunft) | Verständnis des Verfahrens |
| `prc` 0.3.0 (Kristóf Ralovich), github.com/ralovich/prc-rs | Rust-Parser: Datei-Header, zlib-Sektionen, Schema-Auswertung für neuere Versionen, Huffman-Arrays, komplette Entitäten laut ISO 2014 inkl. Errata (deklarativ in `prc.json`, Code generiert) | **MIT** | wird als Parser eingebunden (siehe 1.4) |
| pdf-association/pdf-issues (Errata zu ISO 14739) | bekannte Fehler der Norm | öffentlich | über `prc` bereits berücksichtigt |
| Asymptote `prc/` (oPRCFile, Writer) | PRC-Writer in C++ | LGPL-3 | **kein Code übernommen**; das Programm dient nur als Werkzeug, um eigene Testdateien zu erzeugen |
| nanoPRC | Parser/Viewer | AGPL-3.0 | nicht benutzt, nicht gelesen |
| HOOPS Exchange / Teigha PRC | kommerzielle SDKs | proprietär | nicht benutzt |

### 1.3 Was für die Anzeige gebraucht wird

| Teil | Befund | Weg |
|---|---|---|
| Dateistruktur | Unkomprimierter Header mit Liste der „File Structures“ und Offsets; je File Structure fünf Sektionen (Globals, Tree, Tessellation, Geometry, Extra Geometry) plus „Model File“ | `prc` |
| Kompression der Sektionen | jede Sektion ein eigener zlib-Strom; darin ein Bitstream ohne Längenfelder (ein unbekanntes Feld macht den Rest der Sektion unlesbar) | `prc`; die Geometrie-Sektionen (exakte B-Rep) werden **nicht** geparst |
| Produktstruktur / Modellbaum | Product Occurrences (Kinder, Prototyp, externe Referenz in andere File Structures), Part Definitions, Representation Items (BrepModel, PolyBrepModel, PolyWire, Set …), Namen, Transformationen (kartesisch oder 4×4), Einheit | eigene Umsetzung auf den Baum des Viewers; Instanzen pro Pfad |
| Tessellierung normal (`TESS_3D`) | Koordinaten, Normalen, Indexfeld; je Fläche Dreiecke, Fächer, Streifen, jeweils mit einer oder mit Normalen je Ecke, optional texturiert; Stil je Fläche; Eckenfarben | eigene Umsetzung |
| Tessellierung hochkomprimiert (`TESS_3D_Compressed`) | Punkte als ganzzahlige Vorhersagefehler in lokalen Koordinatensystemen entlang einer Netz-Durchquerung, Nachbarschafts-Flags, Punkt-Referenzen, Flächenindex je Dreieck, Huffman-kodierte Felder | Huffman/Felder: `prc`; **Rekonstruktion der Punkte und Dreiecke: eigene Implementierung** nach WD/Patent. Normalen werden nicht dekodiert, sondern aus der Geometrie berechnet (Knickwinkel). Risikoteil, s. 1.6 |
| Farben / Materialien | Globals: RGB-Farben, Materialien (ambient/diffus/emissiv/spekular, Alpha), Stile (Farbe oder Material, Transparenz); Vererbung über Baum, Part, Item, Fläche | eigene Umsetzung; Texturen zunächst nicht |
| Sichtbarkeit | Verhaltens-Bits (versteckt/entfernt, Vererbung) an Knoten und Items | eigene Umsetzung |
| Ansichten | In PDFs stehen die Ansichten in `/VA` mit `/C2W` (wie bei U3D) — das funktioniert schon. PRC-interne Ansichten (`MKP_View`, Kamera in den Scene Display Parameters) werden als Kameras angeboten, wenn die Datei keine `/VA` hat | vorhandene View-Logik; PRC-Kameras soweit billig |
| Drahtgeometrie (`TESS_3D_Wire`) | Kanten und Linienzüge (122 Streams) | als Linien anzeigen, wenn der Aufwand klein bleibt; sonst Hinweis |
| PMI / Markups (`TESS_Markup`) | Maße, Texte als eigene Tessellierung mit Schrift-Glyphen | **nicht** in diesem Umfang (39 Streams) |

### 1.4 Entscheidung: `prc` einbinden statt alles selbst schreiben

Der Baum-Bitstream hat keine Längenfelder; ein Leser muss jede Entität
(auch PMI, Filter, Szenenparameter) bitgenau kennen, in allen Versionen.
Dieses Wissen steckt bei `prc` in einer deklarativen Beschreibung mit den
Errata der Norm, an 617 echten Dateien belegt. Ein eigener Leser nur aus dem
Entwurf von 2009 wäre der riskanteste Teil des Auftrags gewesen.

`prc` gibt seine Typen aber nicht öffentlich frei (Module privat, gedacht ist
JSON als Ausgabe; JSON wäre bei 50-MB-Modellen zu langsam und zu groß).
Deshalb liegt der Crate als **angepasste Kopie** unter `vendor/prc` (MIT,
Lizenztext und Änderungsliste liegen bei): Module öffentlich, C-API und
Werkzeuge entfernt, keine Testdaten. Änderungen bleiben klein, damit sich
neue Versionen übernehmen lassen.

Absicherung, weil der Fremdcode ungeprüfte Eingaben liest: Aufruf mit
`catch_unwind` (ein `panic` wird zur Fehlermeldung), Größen- und
Elementgrenzen, Geometrie-Sektionen abgeschaltet, eigener Thread mit
großem Stack, Fuzz-Test mit abgeschnittenen und verfälschten Dateien.

### 1.5 Beispieldateien

| Herkunft | Inhalt | Im Repository? |
|---|---|---|
| `ralovich/prc-db`: 617 PRC-Streams aus öffentlich auffindbaren 3D-PDFs (PDF3D-, Tetra4D-, PROSTEP-, SimLab-Beispiele, wissenschaftliche Beilagen) | echte CAD-Exporte, alle Tessellierungsarten | **nein** (ohne Lizenzangabe); lokal unter `%LOCALAPPDATA%\docura-prc-samples\prc-db\prcs`, Tests laufen dagegen, wenn `DOCURA_PRC_SAMPLES` gesetzt ist |
| Test-PDFs aus diesen Streams: `cargo run -p pdf_mutate --example make_3d_samples -- <out> <datei.prc>…` packt jeden Stream unverändert in eine 3D-Annotation (ohne Ansichten, Aktivierung beim Öffnen der Seite, schlichtes Poster) | Gegenprüfung in der App und in Acrobat | nein, nur lokal (Inhalt wie oben ohne Lizenz) |

Geplant waren außerdem eigene kleine PRC-Dateien im Repository (mit
Asymptote oder dem Writer von `prc`). Darauf wurde verzichtet: Asymptote ist
nicht installiert, `prc` schreibt keine vollständigen Dateien, und ein
eigener Writer gehört nicht zum Auftrag (nur lesen). Die Tests ohne Korpus
prüfen deshalb nur Fehlerfälle (kein PRC, zufällige Daten); die
Referenzzahlen laufen mit `DOCURA_PRC_SAMPLES` gegen den lokalen Korpus.

### 1.6 Plan

1. `vendor/prc` einrichten; `pdf_3d::prc`: Parser-Aufruf mit Absicherung,
   Umsetzung Produktstruktur → Knoten/Instanzen, `TESS_3D` → Geometrie,
   Stile → Materialien. Der Viewer bekommt dasselbe gepackte Szenenformat
   wie bei U3D; Modellbaum, Ansichten, Orbit/Zoom, Render-Modi und Schnitt
   brauchen dann keine PRC-Sonderfälle.
2. Dekompressor für `TESS_3D_Compressed`; Prüfung an den 166 lokalen
   Streams (Netz geschlossen/plausibel, Maße passen zur Bounding-Box) und
   im Bildvergleich mit Acrobat.
3. Tauri-Command und UI: PRC wie U3D aktivieren; bei Fehlern Poster +
   Hinweis mit Grund („nur exakte CAD-Geometrie ohne Dreiecksnetz“,
   „Datei beschädigt“, „nicht unterstützte Tessellierung“).
4. Tests: Unit-Tests, Beispiel-Dateien mit Referenzzahlen, Fuzz-Test,
   U3D- und 2D-Regression.
5. Gegenprüfung in der App und in Acrobat, Screenshots, PR.

### 1.7 Was nicht abgedeckt wird

- Dateien **nur mit exakter Geometrie** (B-Rep/NURBS ohne Tessellierung):
  Poster + Hinweis. Ein eigener Tessellierer für NURBS-B-Rep ist ein
  eigenes, großes Vorhaben.
- **PMI/Markups** (Maße, Beschriftungen im 3D-Raum), Texturen, Linienstile,
  Animation, JavaScript.
- PRC **schreiben** (Vorentscheidung).
- Normalen der komprimierten Tessellierung werden berechnet statt
  dekodiert (leichte Abweichungen bei der Schattierung möglich).

### 1.8 Risiken

- Die Beschreibung der komprimierten Tessellierung ist lückenhaft (Formeln
  im Entwurf teils unleserlich). Falls einzelne Varianten nicht sauber
  dekodieren, bleiben diese Teile aus und der Viewer nennt sie; hat ein
  Modell gar kein lesbares Netz, bleibt es bei Poster + Hinweis.
- `prc` ist jung (Version 0.3, ein Autor). Gemildert durch die Kopie im
  Repository, die Absicherung oben und die Tests an 617 Dateien.
- Patent US 8,207,965 betrifft die Kompression; laut Google Patents wegen
  nicht gezahlter Gebühren erloschen. Bitte bei Bedarf selbst prüfen; der
  Dekompressor ist ein abgegrenztes Modul und ließe sich abschalten.

## 2. Stand der Umsetzung (2026-12-03)

### 2.1 Normale Tessellierung

Produktstruktur (Baugruppen, Teile, Körper, Instanzen), Transformationen,
Sichtbarkeit, Farben/Materialien und `PRC_TYPE_TESS_3D` (Dreiecke, Fächer,
Streifen, Normalen oder berechnete Normalen) werden gelesen und in dasselbe
Szenenformat wie U3D umgesetzt. Von den 617 lokalen Beispiel-Streams haben
404 nur normale Tessellierung; alle 404 werden zu Szenen.

### 2.2 Hochkomprimierte Tessellierung

Gesichert (an allen 166 Dateien mit komprimierter Tessellierung geprüft):

- Aufbau des Normalen-Bitfelds: je Dreieck die Ecken in der Reihenfolge
  älterer Kantenpunkt, neuerer Kantenpunkt, dritter Punkt; Bit „mehrere
  Normalen“ beim ersten Auftreten; Referenzindex mit
  `GetNumberOfBitsUsedToStoreUnsignedInteger(n − 1)` Bits (aus dem Anhang
  des Entwurfs); ebene Flächen speichern nur eine Normale. Bei 98,7 % der
  Netze mit Normalen geht das Bitfeld bis aufs letzte Bit auf.
- Durchlauf: links/rechts bezogen auf den Umlaufsinn der Quell-Dreiecke,
  der von Dreieck zu Dreieck weitergegeben wird; das lokale
  Koordinatensystem für neue Punkte (X vom neueren zum älteren Kantenpunkt,
  Y zum dritten Punkt des Vorgängers hin).
- Offene Stellen (erstes Dreieck eines Stücks, Dreiecke ohne Fläche, die
  Tessellierer mit beliebigem Umlaufsinn einfügen) werden durch Probe-
  Dekodieren beider Varianten entschieden.

Nicht gelöst: Der Writer baut jeden Punkt aus den vorherigen auf. In
Ketten langer, schmaler Dreiecke (typisch für CAD-Flächen) wächst ein
winziger Rechenunterschied von Schritt zu Schritt um etwa das Hundertfache.
Der Entwurf verlangt bitgenaue IEEE-Double-Arithmetik, gibt aber die genaue
Reihenfolge der Rechenschritte des Adobe-Writers nicht vollständig an; erste
Varianten-Tests fanden keine exakte Übereinstimmung. Ergebnis: Viele Netze
werden exakt dekodiert, andere sind in Teilen „zerrissen“ (einzelne Punkte
weit verschoben).

### 2.3 Selbstprüfung

Ein komprimiertes Netz wird nur angezeigt, wenn es gegen die Angaben der
Datei selbst geprüft werden kann und die Prüfung besteht
(`pdf_3d::prc::compressed::verify`):

- es speichert Normalen (Netze mit `must_recalculate_normals` lassen sich
  nicht prüfen und gelten als nicht bestanden),
- das Normalen-Bitfeld geht genau auf, keine Punkt- oder
  Normalenreferenz passt nicht zum Dreieck,
- der Umlaufsinn der gespeicherten Normalen stimmt mit dem
  wiederaufgebauten Netz überein (Ausnahmen höchstens 0,5 %),
- höchstens ein auf den Vorgänger zurückgeklapptes Dreieck je 1000,
- jede ebene Fläche liegt in einer Schicht von ±5 Toleranzen,
- keine Kante mit mehr als zwei Dreiecken.

Ergebnis an den 166 Dateien (34 859 komprimierte Netze, 44,3 Mio.
Dreiecke): 23 196 Netze bestehen. Gründe für Nicht-Bestehen: keine
gespeicherten Normalen 8 882, ebene Fläche nicht eben 1 293, zurückgeklappte
Dreiecke 808, Bitfeld geht nicht auf 589, Umlaufsinn 51, Referenzen 31,
Dekodierfehler 9. Unabhängige Gegenprobe: Von den 21 799 bestandenen
Netzen mit ebenen Flächen weichen 59 um mehr als 2 (höchstens 5)
Toleranzen von der Ebene ab, keines mehr.

### 2.4 Wie viele Modelle interaktiv werden

**Entscheidung des Owners: Variante A.** Ein Modell wird ganz oder gar
nicht angezeigt. Besteht ein komprimiertes Netz eines Modells die Prüfung
nicht, bleibt das ganze Modell bei Poster + Hinweis mit Grund; es gibt keine
Teilmodelle.

Zum Vergleich gemessen wurde auch Variante **B** (Modell ohne die nicht
bestandenen Körper, Hinweis „n Körper werden nicht angezeigt“). Der Weg
dafür bleibt im Code, weil er nichts kostet (eine Bedingung in
`pdf_3d::prc::scene`, `LoadOptions { partial }`, Konstante
`PRC_PARTIAL = false` in `apps/desktop-tauri/src-tauri/src/threed.rs`,
Entwicklerwerkzeug `prc_stats --partial`); ausgeliefert wird A.

| lokale Beispiel-Streams | Dateien | **A interaktiv (ausgeliefert)** | B interaktiv (nur gemessen) |
|---|---|---|---|
| nur normale Tessellierung | 404 | 404 | 404 |
| mit komprimierter Tessellierung | 166 | 5 | 63 (5 vollständig, 58 mit fehlenden Körpern; Median 47 % der Körper fehlen) |
| nur exakte CAD-Geometrie | 43 | 0 | 0 |
| leer | 4 | 0 | 0 |
| **alle** | **617** | **409** | 467 |

Nachgemessen am 2026-12-03 nach dem Merge von `main` mit
`cargo run --release -p pdf_3d --example prc_stats -- <korpus>`: 409 `ok`,
161 `compressed-unverified`, 43 `exact-geometry-only`, 4 `empty`.

Die fünf komprimierten Modelle, die vollständig bestehen:
`a3drtemplate_01.stream-26` (Würfel, 12 Dreiecke) und vier Streams aus
`davidgbarnes-submitted-version` (10 bis 10 958 Dreiecke, teils gemischt mit
normaler Tessellierung).

### 2.5 Anzeige in der App

- PRC wird wie U3D behandelt: Badge „3D“, Aktivierung per Klick oder beim
  Öffnen der Seite (`/3DA /A /PO`, `/PV`), derselbe Viewer mit Modellbaum,
  Ansichten aus `/VA`, Render-Modi, Beleuchtung, Projektion, Schnitt,
  Vollbild und „3D-Daten speichern…“. Ohne `/VA` gilt die Standardkamera
  des Viewers („Modellansicht“); PRC-interne Ansichten werden nicht gelesen.
- Kann ein PRC-Modell nicht angezeigt werden, liefert `load_3d_scene` den
  Fehler `prc-unavailable:<code>:<details>`. Das Poster bleibt, das Badge
  heißt „3D · PRC“, Tooltip, Statuszeile und der Hinweis beim Klick nennen
  den Grund und bieten „3D-Daten speichern…“ an:

| Code | Deutsch | Englisch |
|---|---|---|
| `compressed-unverified` | seine hochkomprimierte Geometrie ließ sich nicht zuverlässig dekodieren | its highly compressed geometry could not be decoded reliably |
| `exact-geometry-only` | es enthält nur exakte CAD-Geometrie, kein Dreiecksnetz | it contains only exact CAD geometry, no triangle mesh |
| `empty` | das Modell enthält keine Flächen | the model contains no surfaces |
| `damaged` | die Daten sind beschädigt | the data is damaged |
| `too-large` | das Modell ist zu groß | the model is too large |
| `not-prc` | die Daten sind kein PRC-Modell | the data is not a PRC model |

  Satz drumherum (de): „Dieses PRC-3D-Modell kann nicht interaktiv angezeigt
  werden: {Grund}. Das Vorschaubild bleibt sichtbar; die 3D-Daten lassen
  sich speichern und in einem CAD-Viewer öffnen.“
- Namen im Modellbaum: PRC-Writer speichern UTF-8, der Parser liefert ein
  Zeichen je Byte. `scene::utf8_name` setzt gültiges UTF-8 wieder zusammen
  („Volumenkörper1“ statt „VolumenkÃ¶rper1“, gefunden bei der Gegenprüfung);
  anderes (z. B. Latin-1) bleibt, wie gelesen.

### 2.6 Gegenprüfung

In der Entwickler-App (per CDP gesteuert, Screenshots unter
`C:\Users\localadmin\Documents\rustpdf-evidence\issue-23\docura\`) mit Test-PDFs
aus `make_3d_samples`:

| Fall | Datei | Ergebnis |
|---|---|---|
| normale Tessellierung | `KA1686-3D.stream-77` | angezeigt, 7 572 Dreiecke; Modellbaum: Baugruppe mit Unterbaugruppe und 5 Teilen mit je einem Körper; Standardkamera |
| komprimiert, besteht | `davidgbarnes-submitted-version.stream-90`, `a3drtemplate_01.stream-26` | angezeigt, 10 958 bzw. 12 Dreiecke, keine zerrissene Geometrie |
| komprimiert, besteht nicht | `3D-PDF-Sample-Gear-Box.stream-48` | Poster + Hinweis, Grund auf Deutsch und Englisch |
| nur exakte Geometrie | `301-105-pro-i` | Poster + Hinweis, Grund auf Deutsch und Englisch |
| U3D (Regression) | `orientation.pdf`, `building.pdf` (eigene Testdateien) | unverändert angezeigt (48 bzw. 7 680 Dreiecke) |

In Adobe Acrobat Reader 26.003 (64-bit), 2026-12-04, mit denselben Test-PDFs
zu einer Datei zusammengefügt (Screenshots unter `…\issue-23\acrobat\`; 3D
wurde nur für die Prüfung eingeschaltet):

| Fall | Acrobat | Docura |
|---|---|---|
| normale Tessellierung (`KA1686-3D.stream-77`) | dieselben Teile im Modellbaum (`813100.iam` → `69134113:1`, `Deckel_PC_IAS A14 mit Kabel:1` → `70502710:1`, `Kabel_d6,4:1`, `VST_PC_5.9:1`, `LED_D3_gelb:1`), dazu ein Knoten „Produktansicht“; dieselbe Kamera; Modell schwarz | dieselben Teile, unter jedem sein Körper; dieselbe Kamera; beleuchtet |
| komprimiert, besteht (`davidgbarnes-…stream-90`) | dieselbe Geometrie und Kamera, dazu gelbe Achsenbeschriftung | dieselbe Geometrie, ohne Beschriftung |
| komprimiert, besteht (`a3drtemplate_01.stream-26`) | Würfel mit Textur | Würfel ohne Textur |
| komprimiert, besteht nicht (`3D-PDF-Sample-Gear-Box.stream-48`) | angezeigt | Poster + Hinweis (Variante A) |
| nur exakte Geometrie (`301-105-pro-i`) | angezeigt (Acrobat tesselliert die exakte Geometrie selbst) | Poster + Hinweis |
| U3D (`orientation.pdf`) | gleiches Bild, sieben Ansichten | gleiches Bild, sieben Ansichten |

Die Unterschiede sind bekannt und gewollt: Ohne `/VA` zeigt Acrobat ein
Modell unbeleuchtet (schwarz), Docura beleuchtet es (wie bei U3D, siehe
CHANGELOG 1.4.0); Drahtgeometrie/Markups und Texturen liest Docura nicht
(2.8); die zwei letzten PRC-Fälle bleiben nach Variante A bei Poster +
Hinweis.

### 2.7 Tests

- `cargo test --workspace` (2026-12-04, nach dem Merge von `main` mit Release 1.5.0):
  alle Tests grün bis auf einen sporadischen Absturz von
  `pdf_ps --test synthetic` (0xc0000409 bzw. Segfault in etwa jedem
  dritten bis sechsten Lauf). Er tritt genauso auf `main` auf (gleiches
  Testprogramm, gleicher Build-Hash) und hat mit PRC nichts zu tun.
- `crates/pdf_3d`: Unit-Tests für Bitbreiten, Koordinatensystem, berechnete
  Normalen, Aufteilung nach Stil und UTF-8-Namen; `tests/prc_samples.rs`:
  beschädigte/zufällige Eingaben ohne Panik; mit `DOCURA_PRC_SAMPLES`
  Referenzzahlen ausgewählter Dateien (Dreiecke/Instanzen bzw.
  Fehlercode), Variante B, abgeschnittene und verfälschte Dateien; zusätzlich mit `DOCURA_PRC_SAMPLES_ALL` alle 617
  (mindestens 400 laden, keine Panik).
- UI: `tsc --noEmit`, `pnpm test` (36), `pnpm test:browser` (20, 3D-Viewer
  gegen Acrobat-Referenzbilder, U3D) grün.

### 2.8 Was offen bleibt (Issue #23 bleibt offen)

- Der Rest der hochkomprimierten Tessellierung: 161 der 166 Dateien bleiben
  bei Poster + Hinweis, solange ihre Netze die Prüfung nicht bestehen
  (Ursache in 2.2). Keine weitere Dekodierer-Forschung in diesem PR.
- Nur exakte CAD-Geometrie (B-Rep/NURBS) bräuchte einen eigenen
  Tessellierer.
- Nicht gelesen: PRC-interne Ansichten und Kameras, Drahtgeometrie
  (`TESS_3D_Wire`), PMI/Markups, Texturen (Warnung „textures are not
  shown“), Linienstile, Animation.
- PRC schreiben ist nicht vorgesehen.

## 3. Zweiter Schritt (2026-12-16, Teil von #23)

Ziel: mehr hochkomprimierte Netze zuverlässig dekodieren und die
Selbstprüfung auf eine belastbare Grundlage stellen. Der Beispielkorpus ist
inzwischen größer (640 Streams, davon 166 mit komprimierter Tessellierung;
`git clone --depth 1 https://github.com/ralovich/prc-db` nach
`%LOCALAPPDATA%\docura-prc-samples\prc-db`).

### 3.1 Eine Referenz: dasselbe Modell normal und komprimiert

Im Korpus liegt ein Modell zweimal: `3D_PDF_PROSTEP-Auto_Carburetor.stream-78`
(normale Tessellierung, 51 Netze) und `3D-PDF-Sample-Carburetor.stream-48`
(dieselben 51 Netze hochkomprimiert, gleiche Punktzahlen). Damit lässt sich
der Dekodierer erstmals an echter Geometrie messen statt an Indizien: Ein
richtig dekodierter Punkt liegt höchstens eine Toleranz neben einem Punkt des
Originals (`cargo run --release -p pdf_3d --example prc_compare -- <normal>
<komprimiert> -v`). Alle Zahlen dieses Abschnitts stammen aus diesem
Vergleich.

### 3.2 Zwei Fehlerursachen, nicht eine

Abschnitt 2.2 hat die zerrissenen Netze allein der Rechengenauigkeit
zugeschrieben. Tatsächlich waren es zwei Ursachen:

1. **Falsch abgebogen.** Der Writer geht „links vor rechts“, und links und
   rechts richten sich nach der Normale des Dreiecks (Entwurf 7.8.9.1). Der
   Dekodierer hatte stattdessen den Umlaufsinn von Dreieck zu Dreieck
   weitergereicht; wo die Quelle nicht einheitlich orientiert ist, bog er
   falsch ab, und von dort an stand alles am falschen Ort. Das Bit
   „reversed“ einer gespeicherten Normale sagt genau das Gesuchte: ob das
   Dreieck (älterer Kantenpunkt, neuerer Kantenpunkt, dritter Punkt) gegen
   seine Normale läuft. Der Dekodierer folgt jetzt diesem Bit. Manche Writer
   winden alle Dreiecke gegen die Normalen; beide Lesarten werden je Netz
   probiert.
2. **Rechengenauigkeit.** Wo ein Punkt über die Kante eines flachen Dreiecks
   gesetzt wird, wächst ein Unterschied im letzten Bit von Schritt zu
   Schritt, gemessen um bis zu 16 Größenordnungen in 60 Punkten (eine Störung
   von 1e-13 wird zu einer halben Toleranz). Solche Netze stimmen nur mit der
   Arithmetik des Writers Bit für Bit. Die Länge eines Vektors nimmt der
   Writer nicht mit `sqrt`, sondern mit einer eigenen Newton-Iteration auf
   der einfach genau gerundeten Quadratsumme (Anhang des Entwurfs, dort
   verstümmelt abgedruckt); sie weicht bei jedem vierten Vektor im letzten
   Bit von `sqrt` ab und ist jetzt nachgebaut. Für die Summe, die den Punkt
   zusammensetzt, legt der Text die Reihenfolge nicht fest.

Durchprobiert und **ohne Treffer** (jeweils gegen die Referenz, 12 von 51
Netzen bleiben falsch): 2160 Kombinationen aus Länge (Newton, `sqrt` der
gerundeten Summe, `sqrt`), Normierung (Division, Kehrwert), Ursprung der
Kante (vier Formen), zehn Reihenfolgen der Summe, Ort der Toleranz und Basis
der Z-Achse; dieselben mit einer Arbeitskopie der Punkte in einfacher
Genauigkeit (relativ und absolut; damit wird das Ergebnis zwar unabhängig
von der Reihenfolge, aber ein Netz mehr falsch); und ein Software-Modell der
x87-Arithmetik mit 64-Bit-Mantisse in vier Spielarten (die Writer waren
32-Bit-Programme, der Entwurf verlangt „64 bits precision“ und sein
Beispielcode vergleicht mit `(double)`-Casts). Belegt ist nur: Die Punkte
entstehen aus den zurückgeschriebenen Näherungen, nicht aus den
Originalpunkten, und die Rechnung ist auf besser als 1e-13 genau doppelt.

Dazu kommt ein dritter, kleiner Fall: Dreiecke, die niedriger sind als etwa
zwei Toleranzen. Durch das Runden der Punkte können sie umklappen; dann sagt
ihr Bit nichts über den Umlaufsinn, den der Writer gesehen hat. Sie gelten
jetzt wie Dreiecke ohne Fläche als offen und werden in beiden Richtungen
probiert.

### 3.3 Gespeicherte Normalen

Die Normalen werden jetzt dekodiert, soweit der Durchlauf sie braucht. Der
Aufbau (im Entwurf ohne Formel für die Winkel) wurde an Beispieldateien
bestimmt: X entlang einer Kante an der Ecke, die einem rechten Winkel am
nächsten kommt (zweiter minus erster Punkt, dritter minus zweiter, erster
minus dritter), Z die Normale des Dreiecks, bei „reversed“ umgedreht,
Y = Z × X; der erste Winkel ist der Azimut ab X, der zweite die Höhe über der
Dreiecksebene (eine ebene Fläche speichert 0 und „alle Bits gesetzt“);
„x reversed“ und „y reversed“ wählen den Quadranten. Der Parser liefert die
Winkel vorzeichenerweitert aus ihrer Bitbreite (−1 statt 1023).

Nutzen: Ein Dreieck, das keine eigene Normale speichert, sondern Normalen
seiner Nachbarn wiederverwendet, muss zu diesen Normalen passen. In der
Referenz widerspricht bei den 38 richtig dekodierten Netzen **kein einziges**
Dreieck seinen Normalen; bei den falsch dekodierten sind es 4 bis 1569.

### 3.4 Neue Selbstprüfung

Die Prüfung aus 2.3 (Umlaufsinn, zurückgeklappte Dreiecke, Kanten) hat
richtige Netze abgelehnt (echte Netze haben Falten und uneinheitliche
Normalen) und mindestens ein falsches durchgelassen. Jetzt gilt ein Netz als
verlässlich, wenn alles zutrifft:

- Normalen-Bitfeld und Winkel gehen genau auf, keine Referenz passt nicht;
- kein Dreieck widerspricht den Normalen, die es wiederverwendet;
- kein Abbieger wurde ohne Beleg entschieden (beide Lesarten gleich gut);
- ebene Flächen sind eben (nur bei Netzen aus Flächen; andere markieren
  alles als eben);
- **die Punkte hängen nicht von den letzten Bits ab:** Das Netz wird mit vier
  Rundungsreihenfolgen dekodiert; kein Punkt darf sich um mehr als eine
  Vierteltoleranz bewegen. Ein solches Netz stimmt unabhängig davon, wie der
  Writer gerundet hat;
- Netze ohne gespeicherte Normalen (`must_recalculate_normals`; die Datei
  gibt dort den Umlaufsinn je Dreieck an) werden jetzt angenommen, wenn sie
  stabil sind und an keinem zu niedrigen Dreieck abbiegen. Für sie gibt es
  keine Referenz; die Regel ist deshalb die strengste, die nichts raten muss.

Gegen die Referenz: 37 von 51 Netzen bestehen, alle 37 sind richtig; alle 12
falsch dekodierten werden abgelehnt; 2 richtige werden vorsichtshalber
abgelehnt. Test `checked_compressed_meshes_match_the_plain_copy_of_the_model`.

### 3.5 Ergebnis

| | vorher (2.4) | jetzt |
|---|---|---|
| komprimierte Netze, die bestehen | 23 196 von 34 859 (67 %) | 31 479 von 34 859 (90 %) |
| Dateien mit komprimierter Tessellierung, vollständig | 5 von 166 | 25 von 166 |
| alle Beispiel-Streams interaktiv (Variante A) | 432 von 640 | 452 von 640 |
| zum Vergleich Variante B (nur gemessen) | – | 550 von 640, davon 98 mit fehlenden Körpern |

Gründe für Nicht-Bestehen jetzt: hängt von den letzten Bits ab 898,
widerspricht den Normalen 902, Normalendaten gehen nicht auf 538, Netz ohne
Normalen biegt an zu niedrigem Dreieck ab 534, Abbieger ohne Beleg 365,
ebene Fläche nicht eben 72, Referenzen 62, Dekodierfehler 9. Kein Modell, das
vorher angezeigt wurde, fehlt jetzt.

Neu interaktiv sind unter anderem `sheldonian-theater-PDF3D` (2160
Dreiecke), drei `Fronema`-Baugruppen (bis 121 565), fünf Panorama-Kugeln, ein
Geländemodell (296 227) und fünf Modelle einer Abschlussarbeit mit bis zu
11,3 Mio. Dreiecken.

Laufzeit: Die Prüfung dekodiert ein Netz bis zu fünfmal. Alle 640 Streams
laden in 15 s statt 10,5 s (sechs Threads); die langsamste Datei
(`FIGURR S1`, 6,2 Mio. Dreiecke komprimiert) braucht 8,4 s.

### 3.6 Was weiter offen bleibt

- Die Arithmetik des Writers Bit für Bit (3.2). Wer sie findet, bekommt die
  898 instabilen Netze und einen Teil der 902 dazu; das Werkzeug
  `prc_compare` zeigt es sofort (0 statt 12 falsche Netze).
- Ketten zu niedriger Dreiecke, in denen die Probe-Dekodierung zweimal
  hintereinander entscheiden muss (verschachtelte Suche fehlt).
- Wie in 2.8: nur exakte CAD-Geometrie, PRC-interne Ansichten,
  Drahtgeometrie, PMI, Texturen. Die dekodierten Normalen werden noch nicht
  zum Schattieren benutzt (weiter aus der Geometrie berechnet).
- Variante A (ganz oder gar nicht) bleibt; mit der neuen Prüfung wären es
  mit Variante B 98 Modelle mehr.

## 4. Dritter Schritt: bitgenau nach den Errata (2026-12-16, Teil von #23)

Abschnitt 3 endete mit einer Selbstprüfung, die instabile Netze erkennt und
weglässt, und mit der offenen Frage nach der Arithmetik des Writers. Die
Antwort steht in öffentlichen Quellen, die bei den ersten beiden Schritten
übersehen wurden.

### 4.1 Quelle

Die PDF Association sammelt Korrekturen zu ISO 14739-1 in ihrem öffentlichen
Issue-Tracker (`pdf-association/pdf-issues`). Für die hochkomprimierte
Tessellierung sind das vor allem:

| Issue | Inhalt |
|---|---|
| #727 | Sammel-Issue; enthält die „Decompression Implementation Outline“ (Pseudocode in 13 Abschnitten, Stand 3. Dezember 2026), Push-Reihenfolge, Neustart-Fälle, `edge_status_array` mit T oder 3T Einträgen |
| #773 | Orientierung von Y und Z im Koordinatensystem des neuen Punkts |
| #869 | Länge ist die Iteration `PrcPt::Length`, Form der Sinus-/Kosinus-Reihe |
| #870 | Bitbreite einer Normalen-Referenz |

Laut #869 liefern drei unabhängige Leser (nanoPRC, eine Neuimplementierung
der Outline, der Leser von Datalogics) auf 71 Dateien aus `prc-db`
bitgleiche Ergebnisse. `compressed.rs` ist nach diesen Texten neu
geschrieben; Code aus anderen Implementierungen ist nicht übernommen (die
AGPL-Bibliothek nanoPRC wurde weiterhin nicht gelesen).

### 4.2 Was vorher falsch war

1. **Relative statt absolute Punkte.** Der Dekodierer hat alle Punkte relativ
   zum Ursprung des Netzes gerechnet und den Ursprung am Ende addiert. Der
   Writer rechnet absolut: Der erste Punkt eines Stücks ist Ursprung plus
   Versatz. Mathematisch dasselbe, im letzten Bit nicht – und über flache
   Dreiecke wächst genau dieser Unterschied (3.2). Das allein hat in der
   Referenz 8 der 12 falschen Netze richtig gemacht; die 2160 durchprobierten
   Rechenvarianten aus 3.2 lagen alle daneben, weil sie alle relativ
   gerechnet haben.
2. **Orientierung aus dem Bit statt aus der Normale.** Ob ein Dreieck
   „reversed“ ist (und damit, welche Kante die rechte ist), ist das
   Vorzeichen von `((P2 − (P0+P1)/2) × (P1 − P0)) · N` mit der für seine
   erste Ecke dekodierten Normale N, bei ebenen Flächen der Flächennormale.
   Das Bit `triangle_normal_reversed` gehört nur zum Koordinatensystem der
   Normale. Damit entfallen das Weiterreichen des Umlaufsinns, das
   Probieren beider Lesarten und die Sonderbehandlung niedriger Dreiecke.
3. **Normalen genau.** Sinus und Kosinus als vierteilige Reihe, jede Potenz
   durch wiederholtes Multiplizieren, Summen von links nach rechts (nicht
   Horner, nicht die Bibliotheksfunktionen); Normierung überall mit
   `PrcPt::Length`; eine Referenz auf eine von n Normalen eines Punkts zählt
   von der letzten zurück.
4. **Gescheiterte Normierung.** `Unitize` lässt einen Vektor ohne Länge
   unverändert (nicht null); `MakeOrthoRep` arbeitet auf einer eigenen,
   nochmals normierten Kopie von X, und Y wird danach aus dem ursprünglichen
   X berechnet. Erst damit dekodierten die letzten 116 Netze.

Die Regeln, die schon stimmten: die Achsen (X vom neueren zum älteren
Kantenpunkt, Y zum dritten Punkt hin), die Länge als Newton-Iteration, die
Summe `((O + x·X) + y·Y) + z·Z`, rechts vor links auf den Stapel, die
Bitbreite der Referenz, die Winkel als Azimut und Höhe.

### 4.3 Prüfung und Ergebnis

Ein Netz wird angezeigt, wenn der Dekodierer jedes gespeicherte Feld genau
aufbraucht: Punkte, Referenz-Marken, Referenzen, Normalen-Bits und Winkel.
Die fünf Felder werden im Gleichschritt gelesen; nach einem falschen
Abbieger laufen sie auseinander. Die Prüfung gegen Rundungsvarianten aus 3.4
und alle Heuristiken sind entfernt.

| | 1.11 (Abschnitt 3) | jetzt |
|---|---|---|
| Referenzmodell: Netze richtig | 37 angezeigt, 12 falsch und zurückgehalten | **51 von 51**, alle 65 354 Punkte innerhalb der Toleranz |
| komprimierte Netze im Korpus | 31 479 von 34 859 | **34 859 von 34 859** |
| Dateien mit komprimierter Tessellierung, vollständig | 25 von 166 | **166 von 166** |
| Beispiel-Streams interaktiv | 452 von 640 | **593 von 640** |
| alle 640 laden (sechs Threads) | 15 s | 14,6 s |

Die übrigen 47 Streams haben kein Dreiecksnetz: 43 nur exakte CAD-Geometrie,
4 leer. Die gespeicherten Normalen werden jetzt auch angezeigt (vorher aus
dem Knickwinkel berechnet). Ein in #727 genannter Prüfwert stimmt: die
Normale von Dreieck 46 im ersten Netz von `smallBMS-(3D-pdf).stream-13` ist
(1,000, 0,00007, −0,00033).

Tests: `compressed_meshes_match_the_plain_copy_of_the_model` (alle 51 Netze
der Referenz Punkt für Punkt), Referenzzahlen für vorher nicht dekodierbare
Modelle (`3D-PDF-Sample-Gear-Box`: 182 750 Dreiecke), Unit-Tests für Länge,
Reihe, Normalen-System und Punkt über der Kante.

### 4.4 Was offen bleibt

- Modelle nur mit exakter CAD-Geometrie (43 im Korpus): bräuchten einen
  Tessellierer für B-Rep/NURBS.
- PRC-interne Ansichten, Drahtgeometrie, PMI/Markups, Texturen.
- Nicht in der App und nicht gegen Acrobat verglichen (nur mit dem
  Software-Renderer `scene_png` angesehen).
