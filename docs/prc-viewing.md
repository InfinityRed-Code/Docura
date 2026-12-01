# PRC-Modelle in 3D-PDFs interaktiv anzeigen (Issue #23)

Stand: 2026-11-29, Basis `main` nach v1.4.0. Folgeauftrag zu #1 / PR #22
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
| Selbst erzeugt mit Asymptote (`.asy`-Quellen von uns) | Dreiecksnetze mit Farben, Baugruppe mit mehreren Teilen, Flächen als reine exakte Geometrie (für „Poster + Hinweis“) | ja, klein, mit Quelle |
| Selbst erzeugt mit dem Writer von `prc` (Tests) | gezielte Fälle: Fächer/Streifen, Stile je Fläche, Instanzen, kaputte Indizes | ja |
| `ralovich/prc-db`: 617 PRC-Streams aus öffentlich auffindbaren 3D-PDFs (PDF3D-, Tetra4D-, PROSTEP-, SimLab-Beispiele, wissenschaftliche Beilagen) | echte CAD-Exporte, alle Tessellierungsarten | **nein** (ohne Lizenzangabe); lokal unter `%LOCALAPPDATA%\docura-prc-samples\prc-db`, Tests laufen dagegen, wenn `DOCURA_PRC_SAMPLES` gesetzt ist |
| Beispiel-PDFs der PDF Association / von Tech Soft 3D (öffentliche Downloads) | komplette 3D-PDFs für den Vergleich mit Acrobat | nein, nur lokal |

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

## 2. Stand der Umsetzung (2026-12-01)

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

Zwei Varianten zur Wahl des Owners:

- **A**: Besteht ein komprimiertes Netz eines Modells die Prüfung nicht,
  bleibt das ganze Modell bei Poster + Hinweis.
- **B**: Das Modell wird ohne die nicht bestandenen Körper angezeigt; ein
  Hinweis nennt, wie viele Körper fehlen. Besteht kein Körper, bleibt es
  bei Poster + Hinweis.

| | Dateien | A interaktiv | B interaktiv |
|---|---|---|---|
| mit komprimierter Tessellierung | 166 | 5 | 63 (5 vollständig, 58 mit fehlenden Körpern; Median 47 % der Körper fehlen) |
| alle Beispiel-Streams | 617 | 409 | 467 |

Die übrigen Dateien der 617: 43 nur exakte CAD-Geometrie, 4 leer (immer
Poster + Hinweis).
