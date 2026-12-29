# Docura PDF

A native Windows PDF reader, editor, and print-to-PDF replacement, built in Rust
+ Tauri 2. Targets parity with PDF24, Foxit Reader, and Adobe Acrobat for the
everyday workflows: open, read, organise, annotate, fill forms, sign, protect,
redact, OCR, and convert. Linux-ready: the core is OS-agnostic and ships behind
traits so the same binary plan applies once the Linux PDFium binary is in place.

> The application is branded **Docura PDF** (`com.docura.pdf`). The repository,
> crates, and internal keys stay named `rustpdf` for historical reasons.

Current status: **v1.22.0** — milestones v0.1 through v1.0 (Reader, Navigation,
Organise, Export & Virtual printer, Annotation, Forms, Fill & Sign, Security &
Redaction, Export & Conversion, OCR) are shipped; v1.1 "Performance & Polish"
is largely done (simplified UI, render pool, caches, tray, accessibility —
open: progressive rendering, MSI installer, auto-update, crash reporting). The
full inventory lives in [`docs/roadmap.md`](docs/roadmap.md).

## What's in the box today

- **Simple, task-oriented UI.** Seven ribbon tabs — Start, Kommentieren,
  Seiten, Bearbeiten, Ausfüllen & Signieren, Konvertieren, Schützen — with
  captioned groups; a status bar for messages, page navigation and zoom; a
  welcome screen with "Open PDF", recent files and quick conversions. Save
  (Ctrl+S) / Save as with an unsaved-changes prompt before closing or opening
  another file; a badge next to the document name shows saved / not saved /
  saving / save failed, and a short message confirms each save.
- **Reader.** Open via dialog, drop, recent files, file association, or the
  virtual printer. Continuous scroll, single page, two-page spread,
  fit-width/fit-page, rotate (per page / whole document), dark/invert mode,
  fullscreen, presentation mode. Configurable default zoom and render-cache
  budget in Settings; changes there take effect with "Save", closing
  without saving discards them.
- **Print.** Own dialog with printer, page selection, color or black and
  white, two-sided, orientation, size and copies; the printer driver's own
  settings (paper, tray, quality) are one click away.
- **Navigation.** Thumbnail strip, outline / bookmarks, attachments panel,
  history back/forward via internal links, external link opener, page box in
  the status bar (Ctrl+G), Ctrl+F find (current page + whole document with hit
  markers), text selection and copy.
- **Organise.** Page grid with multi-select: delete, extract, rotate
  (persistent), reorder (drag), insert from another PDF, merge multiple PDFs,
  split every N pages or by page ranges, undo/redo across all organise
  operations. Watermark (text + image), header/footer + page
  numbers.
- **Annotate.** Highlight, underline, strikeout, squiggly, sticky notes, free-hand ink,
  shapes (rect / circle / line / arrow), stamps (image), free text. Comment
  panel with thread + filters. XFDF import/export. Print/no-print flag per
  annotation.
- **Forms.** AcroForm field detection and inline rendering. Text, checkbox,
  radio, combobox, listbox fill. Required-field validation. Form reset. Save
  filled. Formats, validation and calculations of a form run (its
  JavaScript, in a sandbox without access to files, network or the app;
  asked once per document, setting "Form scripts").
- **Form design (beta).** The "Form design" tab, marked "Beta", turns the page into a designer: draw text
  fields, check boxes, radio groups, drop-downs, list boxes, buttons and
  signature fields; select, move, resize, duplicate and delete them; set
  name, tooltip, default and current value, lock (read-only), required,
  visibility, options, font, colors and border in a side panel. The fields
  are plain AcroForm fields with their own appearances and work in other
  viewers. Arrange them: select with a frame, align, same size, equal gaps,
  guide lines and an optional grid while moving, copy and paste, copies on
  every page. Tab order per page: by rows, by columns, or set by hand
  (arrows, or click the fields in turn). Format (number, currency, percent,
  date, time, mask), validation (range) and calculation (sum, product,
  average, minimum, maximum, a formula with field names, or a script of
  your own) per field, with the order of calculations. Rules without programming: when a field
  is ticked, filled in, equal to, above or below a value (several
  conditions with and/or), other fields are shown, hidden, locked, made
  required or get a value, and the opposite otherwise; they are stored as
  a form script, so other viewers with form scripts follow them too.
  Buttons with an action: reset the form or chosen fields, go to a page,
  print, open a web address (after asking), or run a script. Tab key per
  field: Tab passes the field by, or goes on to a chosen field, always or
  depending on the field's value (followed by Docura; other viewers have
  no such setting). "Find fields" suggests fields for the boxes, lines and
  squares drawn on a page, named after the text next to them; "Check"
  lists what is wrong with a form (fields off the page or on top of each
  other, calculations, rules, jumps and buttons that name missing fields,
  scripts that do not parse, missing tooltips). In a tagged PDF a new
  field gets its `/Form` structure element, so screen readers find it.
- **Fill & Sign.** Draw / type / import a signature, place date / check / cross
  stamps and free text by click. Cryptographic digital signatures (PKCS#7/CMS,
  PAdES-B-B) from a PKCS#12 file or the Windows keystore (CNG), RFC 3161
  timestamping to PAdES-B-T, and signature verification (ByteRange digest, CMS,
  signer CN, coverage) — all via the pure-RustCrypto `pdf_sign` crate.
- **Security & redaction.** Open password-protected PDFs (user + owner),
  protect with AES-256, set permissions. True redaction (content removed, not
  just covered), pattern redaction (email / phone / custom regex), metadata
  sanitize, and a hidden-content scanner (layers, comments, invisible text).
- **Export & convert.** PDF → PNG/JPG, plain text, HTML, Word (.docx,
  flow-reconstructed), Excel (.xlsx, table heuristic); images → PDF; Office
  files → PDF via headless LibreOffice.
- **PDF/A without Ghostscript.** Save as PDF/A at every level (1a, 1b, 2a,
  2b, 2u, 3a, 3b, 3u, 4, 4e, 4f) with the built-in converter `pdf_pdfa`,
  batch convert from a tray. Fonts are embedded, forms stay fillable, levels
  a are tagged automatically. Files get smaller, on ordinary documents
  by about 46 % (PDF/A-2 and later; `mise run pdfa-size` measures it
  against the input and against Ghostscript): unused font data and private
  application data are dropped, Type 1 fonts are stored as CFF, photographs
  and screenshots are stored as JPEG with a measured lower bound on quality
  (SSIM 0.98 for photographs, 0.995 for screenshots; "Keep images lossless"
  in the settings switches that off). Every level is validated with veraPDF
  (`mise run pdfa-check`). Plan and details: `docs/pdfa-rewrite.md`.
- **OCR.** Tesseract-CLI OCR (parallelised across pages) with an invisible text
  layer over the image, UI-driven language packs (`tessdata_fast`), image
  preprocessing (deskew / despeckle / contrast), batch OCR, and an auto-detect
  banner for text-less scans.
- **Print to PDF, without Ghostscript.** The Windows virtual printer "Docura
  PDF" delivers every print job as PostScript, and Docura converts it to PDF
  with its own converter (`pdf_ps`, pure Rust): text stays searchable where
  the font is installed on the computer, photographs keep their quality,
  and nothing else has to be installed. The file is named after the print
  job and opens right away, as PDF/A when a default level is set.
  Ghostscript, if installed, can be chosen as converter instead and takes
  over jobs the built-in one cannot process. The printer has a driver of
  its own ("Docura PDF Driver", #31, #50) with every ISO, ANSI and
  architectural paper size up to A0 and free page sizes up to 3.27 m (a
  custom page size in Word comes out exactly), no margins, in colour. The
  driver has no code of its own: it hands each job over as XPS, and Docura
  converts it (`pdf_xps`, pure Rust, far faster than Ghostscript). Where
  Windows does not accept the driver (ARM64, S mode) the printer keeps
  Letter and A4 (PostScript, as before). Optional
  system-tray / autostart mode keeps the spool watcher running in the
  background without an open window. Scope, comparison with Ghostscript and
  limits: `docs/replace-ghostscript.md`.
- **3D PDFs.** 3D annotations with a U3D model (as written by Tekla, Allplan,
  MeshLab, LaTeX media9 and others) open in the page as an interactive view:
  orbit / pan / zoom, the file's saved views, render modes, lighting schemes,
  model tree with visibility, a section plane, fullscreen. Files without a
  poster get a rendered preview. Insert a 3D model from glTF/GLB, OBJ (+MTL),
  STL, PLY or 3MF: it is written as U3D with seven preset views and a poster.
  PRC models (the format CAD exporters write) open in the same view, also
  with highly compressed geometry; a model that holds only exact CAD
  geometry and no triangle mesh keeps its poster, with a hint, and its 3D
  data can be saved.
- **Zoom as elsewhere.** 100 % is 96 dpi, as in Acrobat, PDF24 and the
  browsers; a document opens at "Automatic" (page width, at most 125 %).
  The default can be changed in the settings.
- **Ribbon out of the way.** Only the row of tabs is shown; the functions
  of a tab open while the pointer rests on it, and those of another tab
  when the pointer moves there. Ctrl+F1 pins the ribbon.
- **Sharp pages.** Pages are rendered in screen pixels (display scaling
  included) and reach the window without loss where it matters: text and
  drawings as PNG, photographs as JPEG. With ClearType switched on in
  Windows, text is anti-aliased per colour stripe as in Acrobat. Small
  text is strengthened, as hinting does it elsewhere: the stems come out
  dark instead of as two columns of grey.
- **Performance.** Bounded, viewport-prioritised render pool (pages encode while
  the next rasterises; no UI freeze on large pages), byte-budgeted LRU page
  cache keyed by zoom, lazy thumbnails, eviction of far-from-viewport slots.

See `docs/roadmap.md` for the full feature inventory and what's still open
(PDF → PowerPoint, and the v1.1 performance/polish
items).

## Layout

```
apps/desktop-tauri/
  src-tauri/         # Rust backend, Tauri commands, virtual printer service
  ui/                # TypeScript frontend (modular under src/)

crates/
  pdf_types          # Shared leaf types (DocumentId, PageSize, ...)
  pdf_core           # Domain traits, viewer orchestration (UI/OS-free)
  pdf_pdfium         # PdfEngine impl via pdfium-render
  pdf_services       # Platform service traits (dialog, fs, opener, settings)
  pdf_cache          # Byte-budgeted LRU render cache
  pdf_mutate         # Document mutation via lopdf (organise, watermark,
                     # annotations, forms, XFDF, encryption, redaction, OCR layer)
  pdf_sign           # PAdES digital signatures (pure RustCrypto)
  pdf_export         # PDF → Word/Excel/text/HTML export
  pdf_3d             # U3D (ECMA-363) decoder and writer for 3D annotations
  pdf_pdfa           # PDF → PDF/A (parts 1–4, all levels) without Ghostscript
  pdf_ps             # PostScript → PDF for print jobs, without Ghostscript

vendor/pdfium/       # Bundled PDFium binaries (per-target)
docs/                # Architecture and roadmap
```

UI is split into cohesive modules under `apps/desktop-tauri/ui/src/`
(`types`, `state`, `dom`, `template`, `viewer`, `doc`, `edit`, `annot`,
`chrome`, `sign`, `protect`, `export`, `ocr`, `threed*`, `i18n`, `main`). State is a single
shared object; cross-module hooks go through a small callback registry to keep
the import graph acyclic. The interface is localized (German default + English; rules and glossary in `docs/i18n-glossary.md`), and so is the installer.

## Architecture rules

1. `pdf_core` has no UI or OS dependencies — it talks to engines and services
   via traits in `pdf_core` / `pdf_services`.
2. Filesystem, dialogs, printer, cert-store, and settings live behind traits
   in `pdf_services`. Implementations are in the Tauri crate.
3. Document mutation (delete pages, watermark, annotations, form fill,
   encryption, redaction, OCR layer, ...) goes through `pdf_mutate` on top of
   `lopdf`. PDFium is render + text + forms only.
4. Anything > 16 ms runs in `spawn_blocking` or a dedicated worker. The UI
   thread never blocks on PDFium.
5. PDFium ships beside the executable. The app loads `vendor/pdfium/<target>/`
   in dev and the bundled resource in release.

Full detail in [`docs/architecture.md`](docs/architecture.md).

## Prerequisites

- [mise](https://mise.jdx.dev): pins Rust, Node.js and pnpm (`mise.toml`;
  `mise install`) and runs the dev tasks (`mise tasks` lists them,
  `mise run <task>`). Rust is also pinned in `rust-toolchain.toml` for plain
  rustup and CI; keep both in step.
- Git
- Windows: MSVC C++ Build Tools + Windows SDK + WebView2 runtime
- Linux (Fedora): everything lives in the toolbox `docura`, the host needs
  nothing but toolbox. `scripts/linux/toolbox-setup.sh` creates it and
  installs the packages from `scripts/linux/packages.txt`, mise and the pinned
  tools. PDFium: `libpdfium.so` of the same build as the Windows DLL in
  `vendor/pdfium/linux/x64/` (see `scripts/fetch-pdfium.md`).
- Ghostscript (optional — nothing needs it. It is a second converter for the
  virtual printer and the PDF/A export, offered in the settings while it is
  installed, and the reference of the comparison tests in `crates/pdf_ps`).
- veraPDF (optional — PDF/A conformance tests). `mise run pdfa-check` stages it
  with a portable Java runtime into `vendor/verapdf`.
- Tesseract (OCR). The Windows installer bundles it (UB-Mannheim build with
  `deu` + `eng`); `mise run tesseract` stages it into `vendor/tesseract` and needs
  7-Zip. At runtime the app prefers the bundled copy (debug builds: the staged
  one), then the `TESSERACT` env var, PATH, or a standard install.
- LibreOffice (optional — Office → PDF conversion via `soffice --headless`).

## Build

Workspace typecheck:

```
cargo check --workspace
```

UI typecheck:

```
cd apps/desktop-tauri/ui
pnpm install
pnpm exec tsc --noEmit
```

Run the dev app (Tauri shell + Vite dev server with HMR):

```
cd apps/desktop-tauri
./ui/node_modules/.bin/tauri dev
```

The Tauri CLI must be invoked from `apps/desktop-tauri/` (not `ui/`); it only
looks in subfolders of cwd for `tauri.conf.json`. Incremental rebuilds are
≈10 s; cold builds ≈1–2 min.

Release bundle (Windows: NSIS installer; Linux: AppImage, deb and rpm in
`target/release/bundle/`, unsigned, settings in
`src-tauri/tauri.linux.conf.json`):

```
mise run build
```

On Linux, inside the toolbox:

```
scripts/linux/toolbox-setup.sh      # once, on the host
toolbox enter docura
mise run setup && mise run build
```

The Windows-only parts (virtual printer, printer driver, bundled Tesseract,
code signing) are not in the Linux packages; OCR uses a system Tesseract
there.

or by hand:

```
powershell -ExecutionPolicy Bypass -File scripts/fetch-tesseract.ps1
cd apps/desktop-tauri
./ui/node_modules/.bin/tauri build
```

This build is unsigned, which is fine for development and CI. Release
builds are signed, see "Code signing" below.

The installer installs per machine (`C:\Program Files\Docura PDF`) and asks
for administrator rights. It ships `pdfium.dll` as a bundle resource and
Tesseract in `<install dir>\tesseract` (the build stops if
`vendor/tesseract` is not staged), and registers the "Docura PDF" virtual
printer via `nsis/printer-setup.ps1` (log:
`%ProgramData%\DocuraPDF\printer-setup.log`; a failure is shown, not
swallowed). An older per-user installation is removed first, app data is
kept. Hooks: `apps/desktop-tauri/src-tauri/nsis/hooks.nsi`.

### Updates

There is one setup per release for new installations and updates alike.
Run over an installed copy it updates it in place, no uninstall needed: the
welcome page says which version is updated to which, the program files and
the Tesseract folder are replaced, and the install directory, settings and
saved signatures (`%APPDATA%\com.docura.pdf`), shortcuts, autostart and the
virtual printer stay (the printer step only checks and repairs it). A running
Docura PDF is closed after asking. The same version installs again in place
(repair); an older version (downgrade) asks before it replaces a newer one.
The "Docura PDF" printer moves from "Microsoft PS Class Driver" to the
signed driver package "Docura PDF Driver" (all sizes up to A0 and free
sizes, #31, #50; an update from 1.8 replaces its PostScript package in
place and removes the paper forms it duplicated): the
setup adds the signing certificate to the computer's "Trusted Publishers"
store so that Windows installs the package without a prompt, also with
`/S`, and removes it again on uninstall (`docs/printer-driver.md`). If
Windows does not accept the package, the printer stays on the class driver
and the log says why. A
printer that a test build 1.4.90 switched to "Microsoft Print To PDF" is
moved back by the setup, which notes that in
`%ProgramData%\DocuraPDF\printer-setup.log`. The installer no longer asks
for Ghostscript.

Unattended: `"Docura PDF_<version>_x64-setup.exe" /S` updates or installs
without any dialog and closes a running app without asking; add `/R` to start
the app afterwards. Exit code 0 means success.

The app looks for a newer release at startup, at most once a day
(`src-tauri/src/update.rs`, GitHub `releases/latest`), and on "Check for
updates" in Settings → Updates, where the startup check can also be turned
off. A newer version shows a hint whose "Download" opens the release's setup
asset (`*_x64-setup.exe`, else the release page) in the browser, so every
release needs that asset and a `v<version>` tag. Debug builds accept
`DOCURA_FAKE_VERSION=1.3.0` (pretend an older app) and `DOCURA_UPDATE_URL`
(another endpoint) to try it in `tauri dev`; release builds ignore both.

Coming from 1.3.0 or older (installed per user): the first per-machine setup
looks like a new installation (directory page), removes the per-user copy
and keeps its app data and autostart; later updates are in place.
Coming from 1.3.1: it has no update hint yet, so 1.3.2 is installed once by
hand; its setup updates 1.3.1 in place.

The in-place update lives in `nsis/installer.nsi`, a copy of the Tauri CLI's
NSIS template (`bundle.windows.nsis.template`): the stock template shows an
"Already Installed" page that preselects "Uninstall before installing" for
every newer version. Its changes are marked `Docura:`; after bumping
`@tauri-apps/cli`, re-apply them to the new upstream template (a test fails
until the version line matches `ui/pnpm-lock.yaml`).

### Publishing a release

Every GitHub release whose installer ships the Tesseract bundle must also
carry its source archive: the installed `tesseract\THIRD-PARTY-NOTICES.txt`
promises it there (GPL/LGPL source offer for JBIG-KIT and GNU libiconv,
plus Tesseract, Leptonica, LibTIFF and the other libraries). It is not part
of the installer.

1. Bump the version in `Cargo.toml` (workspace) and
   `apps/desktop-tauri/src-tauri/tauri.conf.json` together (a test checks
   it): the setup compares it with the installed version to tell an update
   from a repair or a downgrade.
2. Move the `[Unreleased]` notes in `CHANGELOG.md` under the new version.
3. Build, sign and publish the one setup (new installations and updates)
   with the source archive. Log in to SimplySign Desktop first (see "Code
   signing" below):

   ```
   $env:DOCURA_SIGN_THUMBPRINT = '<thumbprint>'   # see "Code signing"
   mise run release      # = build + verify-signature + tesseract-sources
   gh release create v<version> -R InfinityRed-Code/rustpdf \
     "target/release/bundle/nsis/Docura PDF_<version>_x64-setup.exe" \
     dist/docura-pdf-tesseract-sources-5.4.0.20240606.zip
   ```

   The release notes are that changelog section plus:

   > ### Install
   > Download `Docura.PDF_<version>_x64-setup.exe` below and run it
   > (Windows 10/11, x64). It installs for all users and asks for
   > administrator rights. An installed version is updated in place, there
   > is no need to uninstall it first; settings and signatures are kept.
   > The setup is digitally signed (publisher: Lukas Bastian).

For an existing release: `gh release upload v<version>
dist/docura-pdf-tesseract-sources-5.4.0.20240606.zip`. The archive only
changes with the Tesseract bundle, so the same file is attached again for
each release. `scripts/fetch-tesseract-sources.ps1` builds it
(~75 MB, every input pinned by SHA-256; `README.txt` and `SHA256SUMS.txt`
inside). When bumping Tesseract, update `fetch-tesseract.ps1`,
`fetch-tesseract-sources.ps1`, `tesseract-THIRD-PARTY-NOTICES.txt` and
`tesseract-licenses/` together; `fetch-tesseract.ps1` refuses to stage if
the versions disagree. The offer requires the archive to stay downloadable
for at least three years after the last release that ships the bundle.

### Code signing

Release setups are signed with Authenticode, so Windows (SmartScreen, the
UAC prompt, file properties) names "Lukas Bastian" as the publisher. The
certificate is a standard code-signing certificate from Certum
(`CN=Lukas Bastian, O=Lukas Bastian, L=Fischbach bei Dahn,
S=Rheinland-Pfalz, C=DE`, issued by `Certum Code Signing 2021 CA`). Its
private key stays in Certum's cloud and is only usable while the owner is
logged in to SimplySign Desktop; it is never exported, and no PIN or token
belongs in this repository, in scripts or in environment variables.

Signed are Docura's own binaries: the app (`desktop-tauri.exe`), the
uninstaller (`uninstall.exe`), the setup and the catalog of the printer
driver package (`docurapdf.cat`, `mise run printer-driver`), with SHA-256 and an
RFC 3161 timestamp, so the signatures stay valid after the certificate expires.
Third-party files (`pdfium.dll`, Tesseract, the NSIS plugins) ship as they
are.

1. Log in to SimplySign Desktop (phone token). While it is logged in, the
   certificate is in `Cert:\CurrentUser\My`.
2. Set its thumbprint (public, not a secret):

   ```
   $env:DOCURA_SIGN_THUMBPRINT = (Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
     Where-Object Subject -like 'CN=Lukas Bastian,*').Thumbprint
   ```

   Optional: `DOCURA_SIGN_TIMESTAMP_URL` (default `http://time.certum.pl`),
   `TAURI_WINDOWS_SIGNTOOL_PATH` (default: `signtool.exe` of the newest
   Windows SDK).
3. `mise run release`. With the variable set, `mise run build` passes
   `--config src-tauri/tauri.signing.conf.json` to `tauri build` (by hand:
   `./ui/node_modules/.bin/tauri build --config src-tauri/tauri.signing.conf.json`
   in `apps/desktop-tauri`). Tauri then calls `scripts/sign-windows.ps1`
   for every file it wants signed; the script signs only the three files
   above and skips DLLs (Tauri also offers `pdfium.dll` and the NSIS
   plugins). Without the variable, `mise run build` builds unsigned exactly as
   before, so other machines and CI need nothing.
4. `mise run release` then runs `mise run verify-signature`
   (`scripts/verify-signature.ps1`), which fails unless the setup and the
   app and uninstaller inside it carry a valid, timestamped signature of
   that certificate, the printer driver catalog is signed by it and listed
   in `printer-setup.ps1`, and no third-party file does.

`scripts/sign-windows.ps1` appends each decision (signed, skipped,
failed) to `target/sign-windows.log`. Tauri reports a failing signing
step only as "failed to run powershell.exe" (the script's own message
appears with `tauri build --verbose`), so look there first. If SimplySign
is logged out, the log says "certificate ... not found in
Cert:\CurrentUser\My"; if `signtool` waits for a login or PIN prompt, it
is stopped after three minutes. Log in again and rebuild.

To check a setup (or the installed `desktop-tauri.exe` / `uninstall.exe`):

```
signtool verify /pa /v "Docura.PDF_<version>_x64-setup.exe"
Get-AuthenticodeSignature "Docura.PDF_<version>_x64-setup.exe" |
  Format-List Status, SignerCertificate, TimeStamperCertificate
```

Expected: `Successfully verified` / status `Valid`, signer
`CN=Lukas Bastian, ...`, and a timestamp by Certum. In Explorer: file
properties, tab "Digital Signatures".

## Versioning

See [`CHANGELOG.md`](CHANGELOG.md). The workspace version, the Tauri bundle
version, and the latest git tag track each other.

## Licensing

Docura PDF is licensed under the [Apache License 2.0 with the Commons Clause
License Condition v1.0](LICENSE).

- **Use, change and share it freely.** Private individuals and companies
  alike may use, modify and redistribute the software at no cost, under the
  terms of the Apache License 2.0.
- **Do not sell it.** The Commons Clause withholds the right to "Sell" the
  software: you may not offer third parties, for a fee or other
  consideration, a product or service whose value derives entirely or
  substantially from the functionality of Docura PDF. That includes paid
  hosting and paid consulting or support services for it. For anything like
  that you need a separate agreement with the licensor.

  > **Licensing contact:** _TODO — add contact._

Note on terminology: because of the Commons Clause the license does **not**
meet the Open Source Definition. Describe the project as *source-available*,
not *open source*.

Versions up to and including 1.8.0 were released under the PolyForm
Noncommercial License 1.0.0 and keep that license.

### Third-party licenses

Bundled and dependency components keep their own permissive licenses, which are
compatible with the above: PDFium is Apache-2.0 / BSD-3-Clause; lopdf,
pdfium-render, image, lru and the other workspace crates are MIT / Apache-2.0.
These permissive upstream licenses impose no restriction on the project's own
license.

The 3D support uses three.js (MIT, with the bundled fflate, MIT) for the view
and the model import, and its progressive mesh decoder
(`crates/pdf_3d/src/u3d/clod.rs`) is a Rust port of the decoder in Intel's
Universal 3D Sample Software (Apache-2.0). PRC models are read with a
modified copy of the `prc` parser by Kristóf Ralovich (MIT, `vendor/prc`).
Notices and license texts are in
[`crates/pdf_3d/licenses/`](crates/pdf_3d/licenses/README.md) and ship with
the installer under `licenses/3d/`.

The Windows installer also ships Tesseract OCR in `<install dir>\tesseract`
as a separate program the app only starts; it is not covered by the
Docura PDF license above. The folder holds the unmodified
UB-Mannheim build with the DLLs it loads, mostly permissively licensed;
`libjbig-0.dll` is GPL-2.0-or-later and `libiconv-2.dll` LGPL-2.1-or-later,
so Tesseract as a whole is distributed under GPL-3.0-or-later. Full license
texts ship in `tesseract\licenses\` (from `scripts/tesseract-licenses/`),
`tesseract\THIRD-PARTY-NOTICES.txt` (from
`scripts/tesseract-THIRD-PARTY-NOTICES.txt`) maps every file to its license
and points to the source archive on the GitHub release (see "Publishing a
release").
