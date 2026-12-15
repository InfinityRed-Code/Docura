# Eigenes Druckertreiberpaket „Docura PDF Driver“ (Issue #31)

Stand: 05.12.2026, **eingeschaltet**. Der Test mit Adminrechten und der
Word/Excel-Test sind gelaufen (Ergebnisse unten): Das Paket installiert
still mit dem Certum-Zertifikat (Vertrauensweg **A**), alle benannten
Formate bis A0 kommen exakt an, auch aus Word und Excel. Freie Formate nur
über den XPS-Weg; aus Word kommen sie als Letter (Folge-Issue #50).

## Problem

„Docura PDF“ nutzt den „Microsoft PS Class Driver“ (`prnms005.inf`, Datei
`MSxpsPS.ppd`). Dessen PPD nennt nur Letter und A4 und kein
`*CustomPageSize`. Programme bieten deshalb nichts Größeres an; A3 bis A0
landen auf Letter/A4 und werden abgeschnitten. Gemessen an einer
Testwarteschlange mit dem Klassentreiber: GDI-Papierliste `Letter`, `A4`;
XPS-PrintCapabilities `NorthAmericaLetter`, `ISOA4`, Farbe nur `Monochrome`;
ein freies Format (500 × 300 mm) kommt als Letter an. `pdf_ps` selbst nimmt
jede Seitengröße.

## Das Paket (`apps/desktop-tauri/src-tauri/printer-driver/`)

v4-Treiberpaket **ohne eigenen Code**:

| Datei | Inhalt |
|---|---|
| `docurapdf.inf` | `ClassVer=4.0`, Modell „Docura PDF Driver“, nur `NTamd64`, `DriverVer` 1.0.0.0 |
| `DocuraPDF-manifest.ini` | `DataFile=DocuraPDF.ppd`, `RequiredClass="Microsoft PS Class Driver",{C584A7AD-…}`, eigene `PrinterDriverID` |
| `DocuraPDF.ppd` | aus `MSxpsPS.ppd` abgeleitet (erzeugt von `scripts/gen-printer-ppd.py`) |
| `docurapdf.cat` | wird gebaut, nicht eingecheckt |

`RequiredClass` holt Microsofts XPS→PostScript-Filter (`MSxpsPS.dll`) samt
Pipeline-Konfiguration aus dem Klassentreiber; die Aufträge sehen aus wie
bisher, nur mit anderer `/PageSize`.

Die PPD bietet 29 Formate: ISO A0–A6, ISO B1–B5, JIS B4/B5, Letter, Legal,
Executive, Statement, Tabloid/Ledger, ANSI C–E, Arch A–E und E1, dazu
**freie Formate** von 1 × 1 bis 200 × 200 Zoll (`*CustomPageSize`,
`*ParamCustomPageSize`, `*MaxMediaWidth/Height 14400`), **keinen
unbedruckbaren Rand** (`ImageableArea` = ganze Seite, `*HWMargins 0 0 0 0`;
bisher 0,5″) und **Farbe** (`*ColorDevice: True`; der Klassentreiber meldet
Programmen einen Schwarzweißdrucker). Die Einträge für Auflösung,
Ausrichtung, Medientyp und N-up sind die des Klassentreibers.

Dass Microsofts Filter die Formate und die freie Größe umsetzt, ist aus
seinen Vorlagen und Strings geschlossen (`MSxpsPS.dll` kennt
`*CustomPageSize`, `*ParamCustomPageSize`, `*HWMargins`, `PSCustomMediaSize`;
`PrintConfig.dll` ebenso, samt `MaxMediaWidth`), **nicht gemessen**.

## Bauen und signieren (`scripts/build-printer-driver.ps1`, `mise run printer-driver`)

Kopiert die drei Dateien nach `target/printer-driver`, erstellt den Katalog
mit `makecat.exe` aus dem Windows SDK (SHA-256-Hashes, Katalogversion 2,
OS-Attribut 10.0 wie Inf2Cat; **das WDK wird nicht gebraucht**) und
signiert ihn, wenn `DOCURA_SIGN_THUMBPRINT` gesetzt ist: `signtool`, SHA-256,
RFC-3161-Zeitstempel `DOCURA_SIGN_TIMESTAMP_URL` (Standard
`http://time.certum.pl`), dieselben Prüfungen wie `scripts/sign-windows.ps1`
(Zertifikat im Speicher, Schlüssel erreichbar, Codesignatur-EKU, nicht
abgelaufen, Abbruch nach 3 Minuten bei Login-/PIN-Abfrage). Danach wird
jede Datei gegen den signierten Katalog geprüft. Der Thumbprint muss in
`$TrustedSigners` von `printer-setup.ps1` stehen, sonst bricht der Build
ab. Ohne Variable bleibt der Katalog unsigniert (Entwicklung); der Setup
nimmt dann den Klassentreiber.

Am 04.12.2026 mit dem Certum-Zertifikat geprüft: Katalog signiert ohne
Abfrage, Kette bis „Certum Trusted Network CA“, Zeitstempel vorhanden,
alle Dateien gegen den Katalog gültig.

## Signatur und Vertrauen: was Windows verlangt

Quellen: Microsoft Learn „PnP device installation signing requirements“,
„Trusted Publishers certificate store“, „Signature categories and driver
installation“, „V4 driver INF/manifest“, „End of servicing plan for
third-party printer drivers“, „Windows protected print mode“.

1. **Standard-Codesignaturzertifikat genügt** (x64, Windows 10/11): Ein
   Treiberpaket gilt als signiert, wenn der Katalog von WHQL **oder** mit
   einem kommerziellen Release-Zertifikat signiert ist. Kein EV, kein
   WHQL/Attestation nötig, weil das Paket nur Benutzermodus-Dateien enthält
   (Druckertreiber laufen im Benutzermodus; die Kernel-Regeln ab 1607 gelten
   nicht). **Ausnahmen:** ARM64 und Windows 10/11 im S-Modus nehmen nur
   WHQL-signierte Kataloge an (dort bleibt der Klassentreiber).
2. **Vertrauen:** Ist der Herausgeber unbekannt, fragt Windows einen
   **Administrator interaktiv** („Möchten Sie diese Gerätesoftware
   installieren?“, Häkchen „Software von … immer vertrauen“). **Ohne Dialog**
   (Standardbenutzer, nicht-interaktiv) wird das Paket **still abgelehnt**.
   **Still installiert** wird nur, wenn das Signaturzertifikat im
   Zertifikatspeicher **„Vertrauenswürdige Herausgeber“ des Computers**
   (`LocalMachine\TrustedPublisher`) liegt. Das „immer vertrauen“-Häkchen
   trägt genau dort ein.
3. **Secure Boot, Speicherintegrität (HVCI):** betreffen Kernel-Treiber; das
   Paket enthält keinen Code, Microsofts Filter ist von Microsoft signiert.
   Hier ist HVCI an; ohne Einfluss erwartet, nicht gemessen.
4. **Windows Protected Print Mode (WPP):** lädt keine Fremdtreiber, entfernt
   beim Einschalten Drucker mit Fremdtreibern samt Paket. Ein Drucker auf
   unserem Paket wäre dann weg; ob der Klassentreiber-Drucker unter WPP
   bleibt, sagt Microsoft nicht. WPP ist aus und nicht Standard; Microsoft
   nennt kein Datum.
5. **Abkündigung von Fremdtreibern:** betrifft Windows Update: seit
   15.01.2026 keine neuen Treiber über WU (Windows 11+, Server 2025+), ab
   01.07.2026 bevorzugt Windows den IPP-Klassentreiber, ab 01.07.2027 keine
   Nicht-Sicherheitsupdates über WU. Installationspakete der Hersteller
   bleiben erlaubt („Windows will continue to allow vendor-supplied printer
   drivers to be installed via separate installation packages“). Langfristig
   (WPP als Standard) ist ein virtueller IPP-Drucker oder ein „Print Support
   App“-Drucker (`Microsoft Virtual Print Class Driver`, auf diesem Rechner
   vorhanden) der zukunftssichere Weg.

### Optionen für die Installation

| Option | Ablauf | Folgen |
|---|---|---|
| A (empfohlen, umgesetzt als `-Trust TrustedPublisher`) | Setup (läuft als Admin) trägt das Signaturzertifikat in `LocalMachine\TrustedPublisher` ein, importiert still | kein Dialog, auch `/S` hängt nicht; das Zertifikat gilt auf dem Rechner als vertrauenswürdiger Herausgeber: Treiberpakete, mit ihm signierte PowerShell-Skripte (AllSigned) und Office-Makros (bei „nur signierte“) laufen ohne Rückfrage. Wird der Signierschlüssel missbraucht (SimplySign-Konto), wirkt das auf allen Docura-Rechnern. Microsoft empfiehlt das Verfahren nur für interne Systeme. Das Setup entfernt das Zertifikat beim Deinstallieren wieder. Gängige Praxis: auf diesem Rechner liegen so gotomaxx (PDFMAILER, ebenfalls ein PDF-Drucker), Nmap/Npcap und Datto |
| B | einmaliger Windows-Sicherheitsdialog im interaktiven Setup; bei `/S` Rückfall auf den Klassentreiber | kein Eingriff in den Zertifikatspeicher, außer der Benutzer setzt „immer vertrauen“; zusätzlicher, ungewohnter Dialog; Firmenverteilungen (still) bekommen nur Letter/A4 (außer das Zertifikat kommt per Gruppenrichtlinie) |
| C | Microsoft-Signatur (Attestation/WHQL über Partner Center) | braucht EV-Zertifikat; für neue Druckertreiber signiert Microsoft seit 15.01.2026 nur noch im Einzelfall |

**Entschieden (05.12.2026): Option A.**

## Setup (`nsis/printer-setup.ps1`), Installer, App

- `-DriverPackage <Ordner>`: Signatur des Katalogs prüfen (gültig,
  Signierer in `$TrustedSigners`), mit `-Trust TrustedPublisher`
  (Standard) Signierer eintragen und in `trusted-publisher.txt` vermerken,
  Paket **ohne jeden Dialog** in den Treiberspeicher
  (`SetupSetNonInteractiveMode` + `SetupCopyOEMInf`, kein `pnputil
  /add-driver`, das fragen könnte), `Add-PrinterDriver`. Geht etwas schief,
  kommt der Drucker auf den Klassentreiber und das Protokoll schreibt
  `NOTE: 'Docura PDF Driver' could not be installed: <Grund>. The printer
  uses 'Microsoft PS Class Driver' instead, which offers only Letter and A4`.
  Ein Drucker auf dem Klassentreiber wird umgestellt (`Migration: …`, Update
  von 1.6). Jede Ausführung endet mit `Result: printer '…' uses '…'`.
- Deinstallation: Drucker, Anschlüsse, dann Treiber, Paket(e) aus dem
  Treiberspeicher und das vermerkte Zertifikat, sobald kein Drucker den
  Treiber mehr nutzt.
- Schalter: `DOCURA_PRINTER_DRIVER_PACKAGE` in `nsis/hooks.nsi` (Installer
  liefert `target\printer-driver` nach `$INSTDIR\printer-driver` und ruft
  das Skript mit `-DriverPackage`) und `vprinter::DRIVER_PACKAGE` (App:
  „Drucker reparieren“ mit Paket; Einstellungen zeigen den Treiber und bei
  Klassentreiber den Hinweis samt erneutem Versuch). Beide an (`1`/`true`, seit 05.12.2026); ein
  Test hält sie gleich.
- Beide Treiber gelten in der App als „eingerichtet“.

## Tests (ohne Adminrechte, alle grün)

- `cargo test -p desktop-tauri --test printer_driver` (9): INF nach den
  v4-Regeln und mit genau unseren Dateien, Manifest, PPD-Syntax (ASCII,
  CRLF, Zeilenlängen, UI-Gruppen, Defaults), alle 29 Formate auf 1 pt genau
  ohne Rand, freie Formate, Thumbprint-Liste; **jede PPD-Größe und der
  `*CustomPageSize`-Code** durch `pdf_ps` → `MediaBox` stimmt.
- `cargo test -p desktop-tauri --lib vprinter`: Namen und Schalter in
  Skript, Installer und App gleich; Druckerstatus mit beiden Treibern;
  Argumente mit `-DriverPackage`.
- `DOCURA_PRINTER_E2E=1 … e2e_setup_script_installs_repairs_and_migrates`:
  zusätzlich mit unsigniertem Paket → Klassentreiber, Protokoll nennt den
  Grund, Exit 0. Rückfälle zusätzlich von Hand geprüft: signiert, aber
  ohne Rechte für den Zertifikatspeicher; `-Trust None` → Import
  „Zugriff verweigert“, ohne Dialog und ohne UAC.
- UI: `vpview.test.mjs` (Treiberzeile, Hinweis, Texte DE/EN), `tsc`.

## Test mit Adminrechten (`scripts/printer-driver-admin-test.ps1`)

Vorbereitung ohne Rechte: `mise run printer-driver` mit `DOCURA_SIGN_THUMBPRINT`
(Paket 1.0.0.0), dasselbe mit erhöhter `DriverVer` nach
`target\printer-driver-1001` und ohne Thumbprint nach
`target\printer-driver-unsigned`. Das Skript läuft nach einer UAC-Abfrage
(Aufruf im Kopf des Skripts), kopiert alle Eingaben in einen Ordner nur für
Administratoren und prüft ihre SHA-256 gegen `-Hashes`. Es arbeitet auf der
Warteschlange „Docura Admin Test“ (eigener BaseDir, „Docura PDF“ bleibt
unberührt), druckt mit `testdata/print-sizes.ps1` und räumt am Ende alles
weg, auch nach einem Fehler. Ausgabe: `result.json`, `admin-test.log`,
`print-capabilities.xml`, `jobs\*.ps` (Umwandlung danach ohne Rechte mit
`cargo run -p pdf_ps --example ps2pdf`).

Ergebnisse 05.12.2026 (Windows 11 26300, x64, HVCI an; fünf Läufe, Belege
in `Documents\rustpdf-evidence\issue-31\admin-test-2026-12-05*`):

| Frage | Ergebnis |
|---|---|
| Unsigniertes Paket, nicht-interaktiv | abgelehnt, `0x800B0100` (keine Signatur) |
| Signiert, Herausgeber nicht vertraut, nicht-interaktiv | abgelehnt, `0xE0000242`, kein Dialog |
| Signiert, Zertifikat in `TrustedPublisher` | **still angenommen** (`oemNN.inf`), 1 s |
| `RequiredClass` (Variante A) | funktioniert: v4-Treiber mit `PrintConfig.dll`, unserer PPD, `MSxpsPS.dll`, `MSxpsPS-pipelineconfig.xml` aus dem Klassentreiber. B/C nicht nötig |
| GDI-Papierliste | alle 29 Formate („A0 841 x 1189 mm“ usw.) und „Benutzerdefinierte Seitengröße für PostScript“; zusätzlich die Windows-Standardformate (A2–A6, Letter …) mit ihren DMPAPER-Nummern |
| XPS-PrintCapabilities | alle 29 Formate (`ns0000:A0` …, Namensraum MSxpsPS), `psk:PSCustomMediaSize` 1–200″, Farbe `Monochrome`/`Color`, bedruckbarer Bereich ab 0,0 |
| Rand / Farbe in GDI | `HardMargin 0,0`, `Color True` |
| A0, A1, A2, A3, A4, Arch D, ANSI E (GDI) | **exakt** (`/PageSize` und `MediaBox` auf 1 pt); auch wenn das Programm die Größe nur als Maße schickt, rastet der Treiber auf das passende Format ein |
| A3 quer (GDI) | Seite A3 hoch + `-90 rotate`, `pdf_ps` setzt `/Rotate 90`: korrekt quer |
| A0 per XPS-Ticket mit `ns0000:A0` | exakt |
| Freie Größe per GDI (`DMPAPER_USER` oder Form 32767 mit Maßen) | **kommt als Letter** (wie beim Klassentreiber) |
| Freie Größe per XPS, Ticket nur mit Maßen | kommt als A4 |
| Freie Größe per XPS, Ticket `psk:PSCustomMediaSize` | `*CustomPageSize`-Code, `pdf_ps` übernimmt ihn. Der Filter gibt die Maße immer **kurze Kante zuerst** und den Parameter Orientation unverändert weiter; der Inhalt wird nicht gedreht. 300 × 500 mm exakt; 500 × 300 mm (Seite quer ohne Querformat-Angabe) wird eine Hochformatseite 300 × 500, Inhalt beschnitten |
| Setup: Klassentreiber → Paket | Migration wie geplant, Protokoll `Migration: …` |
| Setup: Wiederholung | nichts geändert |
| Setup: Update 1.0.0.0 → 1.0.0.1 | neues Paket importiert, Treiber zeigt auf das neue; das alte bleibt bis zur Deinstallation im Treiberspeicher („wird von Geräten verwendet“), der Setup versucht es und protokolliert es |
| Setup: Deinstallation | Drucker, Anschluss, Treiber, beide Pakete und Zertifikat weg |

### Word und Excel (05.12.2026)

`printer-driver-admin-test.ps1 -Only Install` legt die Warteschlange
„Docura Kept Test“ mit dem Paket an und lässt sie stehen, dann ohne Rechte
`testdata/print-office.ps1` (Word/Excel per COM), danach `-Only Uninstall`.
Belege in `Documents\rustpdf-evidence\issue-31\word-test-2026-12-05`.

| Programm, Seite | Ergebnis |
|---|---|
| Word A3, A4 | exakt |
| Word A3 quer | exakt, quer (`/Rotate 90`) |
| Word freie Größen 300 × 500, 500 × 300, 400 × 550, 123 × 456 mm (Papier „Benutzerdefiniert“) | **Letter** |
| Excel A3, A0 (Papier 258), ANSI E (280) | exakt |

Text in allen PDFs durchsuchbar. Word lässt höchstens 55,87 cm (22″) zu;
A1/A0 gehen aus Word ohnehin nicht, aus Excel schon.

**Freie Größen über GDI gehen mit diesem Ansatz nicht.** `PrintConfig.dll`
übersetzt `DMPAPER_USER` (und die öffentlichen Maße bei Form 32767) nicht
in `PSCustomMediaSize`, sondern nimmt das Standardformat Letter. Eine
PostScript-Sondergröße entsteht nur über ein PrintTicket (XPS-Programme,
Treiberdialog). Genauso verhält sich „Microsoft Print to PDF“ (feste Liste).
Abhilfe wäre ein eigener Treiber (Rendering in eigenem Code) oder ein
IPP-/Print-Support-App-Drucker; beides ist ein eigenes Vorhaben.

Nebenbefund: Ein Prozess, der die Warteschlange per `System.Printing`
öffnet und nicht freigibt, verhindert das Löschen (Drucker bleibt „wird
gelöscht“, Anschluss „wird verwendet“), bis der Prozess endet. Die
Testskripte geben die Handles frei.

## Offen

1. Windows 10, Verhalten unter WPP.
2. Freie Seitengrößen: umgesetzt mit Paket 2.0 (GPD statt PPD, XPS statt
   PostScript) und dem Konverter `pdf_xps`, siehe `docs/free-page-sizes.md`
   (#50). Die Abschnitte oben über PPD und `RequiredClass` beschreiben das
   Paket bis 1.8.

## Update auf dem Entwicklungsrechner (05.12.2026)

Signierter Setup (`mise run build` mit `DOCURA_SIGN_THUMBPRINT`,
`mise run verify-signature` grün) mit `/S` über die installierte 1.7.1: 10 s,
Exit 0, ohne Dialog. Das Protokoll zeigt Zertifikat eingetragen, Paket als
`oem38.inf`, `Migration: printer 'Docura PDF' is on 'Microsoft PS Class
Driver' …`, `Result: printer 'Docura PDF' uses 'Docura PDF Driver'`. Das
installierte `uninstall.exe` ist signiert mit Zeitstempel (7-Zip 25 entpackt
es nicht mehr aus dem Setup; `verify-signature.ps1` nimmt dann den Eintrag
in `target\sign-windows.log`). Die Deinstallation hat der Admin-Test
abgedeckt (Treiber, Pakete, Zertifikat weg).

## Performance

Vorgabe: der Druckweg ist mindestens so schnell wie Ghostscript.
`mise run printer-bench`, Ghostscript 10.07.1, 5 Läufe:

- 33 Aufträge der Tests (alle Formate bis A0, freie Größen, Word, Excel,
  eine Seite, wenig Inhalt): eingebaut 1–8 ms je Auftrag (erster Auftrag
  eines Prozesses 23–32 ms, mit dem Einlesen der Schriften), Ghostscript
  154–174 ms; PDFs gleich groß oder kleiner.
- Schwerer Inhalt (5 Seiten mit Foto-Bitmap, Verlauf, Transparenz, 400
  Linien, Fließtext), über das installierte Paket gedruckt:

  | Auftrag | PS | Ghostscript | eingebaut | PDF GS / eingebaut |
  |---|---|---|---|---|
  | A4 | 2,9 MB | 1223 ms | 183 ms | 474 / 411 KB |
  | A3 quer | 5,2 MB | 2158 ms | 318 ms | 823 / 698 KB |
  | A0 | 3,5 MB | 4257 ms | 697 ms | 534 / 456 KB |

  Große Seiten kosten beide Konverter mehr (der Filter rastert Verlauf und
  Transparenz in Seitengröße); der eingebaute bleibt rund sechsmal
  schneller.

## Bekannte Punkte

- Nur x64; ARM64 und S-Modus behalten Letter/A4.
- Unter WPP verschwindet ein Drucker mit unserem Paket.
- Rand 0 und Farbe ändern das Verhalten gegenüber 1.6 (bewusst).
- Zertifikatserneuerung (gültig bis 07.03.2028): neuen Thumbprint in
  `$TrustedSigners` eintragen, sonst lehnt der Setup das Paket ab und der
  Build bricht ab.
- `DriverVer` bei jeder Änderung einer Paketdatei erhöhen.
