# Changelog

All notable changes to rustpdf. Format roughly follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); the project follows
SemVer pre-1.0 (breaking changes allowed in any 0.x release).

Versions are reconstructed from the milestone breakdown in
`docs/roadmap.md` and the per-tag commits in `git log`; commit messages prior
to 0.6.2 only carried the version number, so the entries below summarise the
scope each tag landed.

## [Unreleased]

## [1.22.0] — 2026-12-29

A print dialog with the choices one expects.

### Added
- **Choose what and how to print.** Printing now opens Docura's own
  dialog: printer, pages (all, the current one, or a list such as
  "1-3, 5, 8-"), color or black and white, two-sided, orientation, size
  (fit to paper, reduce oversized pages only, actual size), copies and
  collating. "Properties…" opens the settings of the printer driver for
  paper size, tray and quality. Before, the Windows dialog was shown with
  its page range switched off.
- Black and white also works on printers whose driver ignores that
  setting: the pages are sent in shades of gray.

### Changed
- The paper turns with each page: landscape pages are printed on
  landscape paper instead of small on a portrait sheet.
- A job in the print queue has the name of the document, not "rustpdf".
- When printing fails halfway, the job is withdrawn instead of being
  printed in part; canceling the file name question of a PDF printer is
  no longer reported as an error.

## [1.21.0] — 2026-12-22

Zoom and ribbon as one knows them from elsewhere (#94).

### Changed
- **100 % is 96 dpi.** A point is one and a third pixel at 100 %, as in
  Acrobat, PDF24 and the browsers; before, 100 % was 72 dpi and a page
  a quarter smaller than anywhere else at the same number. Zoom steps and
  the zoom list are in these per cent, from 10 % to 800 %.
- **Documents open at "Automatic":** the page as wide as the window, but
  not enlarged beyond 125 %. Before, a document opened with the whole page
  in view, which on most screens meant small, soft text. "Automatic" is
  also in the zoom list, and the default zoom of the settings offers it
  next to "Fit page", "Fit width" and "100 %"; a default chosen earlier
  stays.
- **The ribbon is collapsed by default.** Only the row of tabs takes
  space; the functions of a tab open while the pointer rests on it.
  Pinning (the chevron, Ctrl+F1) is remembered as before.

### Added
- **Other tabs open on hover.** With the ribbon collapsed, moving the
  pointer to another tab shows that tab's functions. This is a preview:
  the window does not change its mode (page grid, form designer …) until
  a function of that tab is used or the tab is clicked.

## [1.20.3] — 2026-12-22

Stronger text in the page view (#92).

### Fixed
- **Text paler than in Acrobat at the same size (#92).** PDFium draws
  glyphs unhinted: the stem of a small letter falls between two pixel
  columns and comes out as two columns of grey, where Acrobat fits it to
  the pixel grid and shows one column of black. The page view now
  strengthens text: the page is rendered a second time with text not
  anti-aliased, which tells where the text is and on which side of each
  outline a pixel lies, and the smooth rendering is moved towards it
  (darker inside the glyph, a steeper edge outside). On the form used for
  the comparison the text carries about as much ink as in Acrobat.
  Dark text on light ground and light text on dark; images, lines and
  fills stay exactly as rendered. Up to 250 % in screen pixels (beyond
  that a stem is pixels wide), for the page view only: exports, prints
  and thumbnails are unchanged. Rendering a page for the screen takes
  about twice as long for it (a text page at 150 %: 5 ms → 12 ms).

## [1.20.2] — 2026-12-22

Sharper text in the page view (#90).

### Fixed
- **Blurred text, most of all at small zoom (#90).** Three causes, all in
  how a rendered page reached the window:
  - Pages were sent as JPEG (quality 82, colour at half resolution), which
    softens exactly the edges small text consists of. Text and drawings
    now go out as PNG, every pixel as rendered; that is also quicker to
    encode. Photographs and scans stay JPEG, at a higher quality and with
    the colour at full resolution.
  - The display scaling of Windows was ignored: at 125 % or 150 % the page
    had fewer pixels than the screen shows and the web view stretched it.
    Pages and the sharp window at deep zoom are now rendered in screen
    pixels and laid out pixel for pixel; they are rendered again when the
    window moves to a screen with another scaling.
  - Text was anti-aliased in grey only. Where Windows uses ClearType, the
    page view now anti-aliases text per colour stripe of the screen, as
    Acrobat and the browsers do. Not in the dark page mode (its colour
    filter would turn the fringes the wrong way round), not where a page
    bitmap is shown enlarged, and never in exports, prints or thumbnails.
- The sharp window at deep zoom was refused beyond a zoom of 1600 %
  counted in screen pixels; the limit is 4000 % now (view zoom 1000 % on
  a screen scaled up to 400 %).

## [1.20.1] — 2026-12-20

Maintenance release; nothing changes for users.

### Changed
- The code passes `cargo clippy --workspace --all-targets -- -D warnings`
  (`mise run lint`) with the current toolchain again: about 100 lint
  findings in eight crates fixed or, for a few structural ones (long
  argument lists, complex types), allowed at the place they occur. No
  change in behaviour.
- Four dependencies that no code used are gone from the manifests
  (`anyhow` in `pdf_mutate` and `pdf_services`, `tracing` in `pdf_core`,
  `pdf_services` in the app).

## [1.20.0] — 2026-12-20

Smaller PDF/A files (#87).

### Added
- **Size comparison on ordinary documents** (`mise run pdfa-size`):
  `scripts/pdfa-size-corpus.ps1` builds 18 everyday PDFs (Word, Excel,
  PowerPoint, Edge, scans, manuals), `pdfa_bench` converts them to every
  level with the built-in converter and Ghostscript and writes
  `sizes.md`: output against input and built-in against Ghostscript, in
  percent, per level and per file. New helper examples `pdf_breakdown`
  (bytes per kind of stream) and `pdf_render_diff` (page-by-page
  comparison of two PDFs).

### Changed
- **PDF/A export writes smaller files.** On the 18 documents of the new
  comparison the output is 46 % smaller than the input at PDF/A-2, 3 and 4
  (before: 40 %) and 34 % smaller at PDF/A-1b (before: 22 %); in total 18 %
  (14 % at 1b) smaller than what Ghostscript writes. What changed:
  - Type 1 fonts (LaTeX documents) are stored as CFF, about a quarter of
    the size, with the same glyphs, widths, hints and encoding. Every
    converted font is checked glyph by glyph; fonts that cannot be
    converted with certainty stay as they are.
  - Screenshots and rendered figures may be stored as JPEG, within far
    tighter bounds than photographs (quality 85 and up, SSIM at least
    0.995, PSNR at least 40 dB) and only when that saves 30 % or more.
    Photographs get two coarser steps that are used when they pass the
    unchanged bounds.
  - PDF/A-1: pages whose only "transparency" is an invisible outline
    (opacity 0, as Excel, Word and PowerPoint write around shapes and
    charts) are no longer turned into an image. An Excel chart went from
    1.3 MiB to 34 KiB.
  - Pages that still have to be rendered for PDF/A-1 follow "Keep images
    lossless": they are stored without loss, and as JPEG only by default
    and only when that is clearly smaller. Before, they were always JPEG.
  - The cross-reference stream is compressed.
- The note after a conversion and the hint under "Keep images lossless"
  speak of images instead of photographs.

## [1.19.0] — 2026-12-18

Form designer, part 5b: fields in tagged PDFs (#74).

### Added
- **Accessible forms (#74)**: in a tagged PDF (one with a structure tree
  for screen readers), a field made in "Form design" now takes part in
  that tree: it gets a `/Form` structure element that points at the
  field (`/OBJR`), below the document element, and the matching entries
  (`/StructParent`, parent tree). Deleting the field removes them again.
  The field's tooltip is what a screen reader reads as its name; "Check"
  lists fields without one. Documents without tags are left as they are.
- Known limits: the new elements are added at the end of the document
  element, not at the field's place in the reading order; fields that
  were in the file before are not tagged afterwards.

## [1.18.0] — 2026-12-18

Form designer, part 5a: find fields and check the form (#74).

### Added
- **Find fields (#74)**: "Form design" → "Find fields" looks at the
  current page for what somebody drew to be filled in, and suggests
  fields: boxes and lines become text fields (tall boxes with several
  lines), small squares become check boxes, a ruled table gives a field
  per cell. A suggestion is named after the text next to it ("Name:",
  the label right of a square, the caption under a signature line) and
  gets that text as tooltip. A click on a green frame makes the field,
  "Take all" makes all of them; the fields come without border and
  background, because the page already draws them. Places that already
  have a field are not suggested. Only what the page itself draws as
  lines and rectangles is seen: not scans, not content inside form
  XObjects.
- **Check (#74)**: "Form design" → "Check" lists what is wrong with the
  form and what will surprise whoever fills it in: fields that reach
  beyond the page or lie on top of each other; calculations, rules, Tab
  jumps and reset buttons that name a field that is gone; calculations
  that read themselves or each other in a circle; scripts that do not
  parse; a button's page that does not exist; required fields that are
  locked and empty; lists without entries; radio groups with one option
  or with equal values; buttons without action; fields without tooltip
  (screen readers read it as the field's name). A click on a line selects
  the fields.

### Changed
- The "Form design" ribbon shows "Tab order", "Find fields" and "Check"
  as three small buttons in a group "Tools".

## [1.17.0] — 2026-12-18

Form designer, part 4b: button actions and the Tab key (#74).

### Added
- **Buttons do something (#74)**: in "Form design", a button gets an
  action: reset the whole form or chosen fields, go to a page (a given
  one, first, previous, next, last), print, open a web address, or run a
  script. They are written as the standard PDF actions, so other viewers
  run them too. When a form is filled in, buttons can be clicked and
  reached with Tab (Enter or Space presses them); this also holds for
  buttons of forms from other programs. Docura asks before it opens an
  address from a form. A button's script runs in the same sandbox as the
  other form scripts and may show a message (`app.alert`).
- **Tab key per field (#74)**: "Tab passes this field by" (it can still
  be clicked into), and "then on to" a chosen field, always or when the
  field is ticked, empty, or holds a given value. Docura follows this
  when the form is filled in. PDF has no place for it: it is stored in an
  entry of Docura's own (`/DocuraTab`), and other viewers keep the plain
  tab order.
- Jumps and reset buttons follow a renamed field.

### Changed
- When a form is filled in, Tab and Shift+Tab now walk the fields in the
  form's tab order (by rows, by columns, or as set by hand) and wrap
  around at the ends; until now Tab followed the order in which the
  fields were stored on the page.

### Fixed
- After a value was typed into a field, that field lost what the form
  designer had set for it until the form was read again; a field that was
  set to hidden could show up in fill mode.

## [1.16.0] — 2026-12-18

Form designer, part 4a: rules (#74).

### Added
- **Rules (#74)**: in "Form design", a field or several selected fields get
  rules without programming. *When* another field is ticked, filled in,
  empty, equal to a value, contains a text, or is above or below a number
  (several conditions, all or one of them), *then* the fields are shown,
  hidden, locked, unlocked, made required or optional, get a value or lose
  it; *otherwise* the opposite happens. A field can be emptied when it is
  hidden. Rules follow a renamed field.
- Rules are stored in the PDF as the calculation script of a hidden text
  field (`docura_rules`, last in the order of calculations), so viewers
  that run form scripts follow them as well. Docura does not list that
  field.
- Form scripts, also those of forms from other programs, can now show,
  hide, lock and unlock fields and make them required (`display`,
  `hidden`, `readonly`, `required`); until now only values and formats
  took effect.

### Changed
- A required field that is hidden no longer counts as missing when the
  form is checked.

## [1.15.1] — 2026-12-17

### Changed
- The "Form design" tab carries a "Beta" tag: the form designer is still
  being built (#74, parts 4 and 5 are open).

## [1.15.0] — 2026-12-17

Form designer, part 3: formats, validation and calculations (#74).

For users, in short:
- **Forms calculate (#74)**: fill in a form with sums, formulas, number or
  date formats and value checks, and Docura does what the form says: totals
  update, an amount shows as "79,96 €", a value outside its range is
  refused with a message. This works for forms from other programs as well.
  Until now such forms were shown as they were saved.
- **Build that yourself (#74)**: in "Form design", a text field has three
  new sections. *Format*: number (decimals, separators, currency), percent,
  date, time, or a mask such as 99999. *Validation*: a number between two
  bounds. *Calculation*: the sum, product, average, smallest or largest of
  fields you tick, or a formula with field names such as
  `menge * preis * (1 + mwst / 100)`. Calculated fields are locked, the
  order of the calculations can be set or worked out from what reads what.
  A script of your own is possible in each section.
- **You decide whether scripts run**: a form's scripts run shut off from
  your files, the network and the app. Docura asks once per document;
  Settings → "Form scripts" changes that to always or never. Forms you
  build yourself run without asking.

### Added
- **Script engine `pdf_formjs` (#74).** The JavaScript of form fields runs
  in an embedded interpreter (`boa`) with no host functions: no file
  system, no network, no process. Loops and recursion are bounded, so a
  script that never ends is stopped. Provided is the part of the Acrobat
  forms API that forms use: `this.getField()` and the field object
  (`value`, `valueAsString`, `readonly`, `required`, `display`,
  `getArray()`, items of a choice), `event` (`value`, `rc`, `target`,
  `willCommit`), `util.printd/printf/scand`, `app.alert`,
  `console.println`, and the `AF…` functions: `AFNumber_Format/Keystroke`,
  `AFPercent_Format/Keystroke`, `AFDate_Format(Ex)/Keystroke(Ex)`,
  `AFTime_Format(Ex)/Keystroke(Ex)`, `AFSpecial_Format/Keystroke(Ex)`,
  `AFRange_Validate`, `AFSimple_Calculate`, `AFMakeNumber`.
- **Filling in runs the form's scripts.** A committed value goes through
  the field's keystroke and validate scripts (either may refuse it), then
  every calculation runs in the form's order (`/AcroForm /CO`), then the
  changed fields with a format are drawn formatted (the value itself stays
  plain). "Reset" recalculates. Messages of the standard checks are shown
  in the language of the interface.
- **Format, validation and calculation in the form designer (#74)**,
  written as the calls Acrobat writes (`AFNumber_Format`,
  `AFDate_FormatEx`, `AFRange_Validate`, `AFSimple_Calculate`, the
  simplified field notation of a formula) and read back from them; other
  scripts show as "own script" and can be edited as text. Renaming a field
  updates the calculations that read it. `FieldDesign` carries the four
  scripts and the field's place in the order of calculations; command
  `set_form_calc_order`.
- **Setting "Form scripts"**: ask for each document (default), always,
  never.

Not yet part of this (planned in #74): scripts of buttons and of the
document (actions), show/hide rules (a script that hides a field is run,
but the change is not applied), a custom message for a range check, a
script console. The engine has no memory limit. Month and day names in
dates are English. Not compared with Adobe Acrobat yet.

## [1.14.0] — 2026-12-17

Form designer, part 2: arranging fields and the tab order (#74).

For users, in short:
- **Arrange fields (#74)**: drag a frame over fields to select them (Ctrl+A
  takes all), then align them, give them the same width or height, or make
  the gaps equal. While a field is moved it catches on the edges and
  middles of other fields and of the page (a line shows where) and, if
  switched on, on a 2.5 mm grid; Alt moves freely. Ctrl+C / Ctrl+V copies
  fields, also to another page or document; "On all pages" puts a copy on
  every other page.
- **Tab order (#74)**: "Tab order" numbers the fields on the page. Let the
  page order them by rows or by columns, move a field with the arrows, or
  click the fields in the order you want.
- **Tab and "Next field" follow the order stored in the form.** Until now
  Docura always went top to bottom; it now goes as the form says (rows,
  columns, or the order the fields are stored in), as other PDF programs do.

### Added
- **Arranging in the form designer (#74).** Rubber-band selection (Shift or
  Ctrl adds), Ctrl+A; six alignments, same width, same height, equal gaps
  horizontally and vertically (per page, in one undo step); guide lines to
  the edges and middles of the other fields and the page and an optional
  grid while moving; copy and paste with names of their own (a radio
  button stays in its group), "On all pages".
- **Tab order view (#74).** Numbered marks on the fields and a list per
  page with the order mode: row by row (`/Tabs /R`), column by column
  (`/Tabs /C`), or as arranged (no `/Tabs`, the order of `/Annots`),
  changed with arrows or by clicking the fields in turn. The widgets are
  reordered in `/Annots` in every mode, so a program that ignores `/Tabs`
  walks the same way; other annotations keep their positions. Commands
  `set_form_tab_order` and `add_form_fields`.

### Changed
- **Filling in walks the fields in the form's tab order** (`/Tabs` rows or
  columns, else the order of the page's annotations) instead of always top
  to bottom.

Not yet part of the designer (planned in #74): rulers, grid and guides
while resizing or drawing, the same field on several pages under one name,
fields skipped by Tab and jumps, formats, validation and calculations,
show/hide rules, actions, automatic field detection. Not compared with
Adobe Acrobat yet.

## [1.13.0] — 2026-12-17

Form designer, part 1: create and edit form fields (#74).

For users, in short:
- **Build forms yourself (#74)**: the new "Form design" tab. Choose
  a field type and drag it onto the page (or click for the usual size):
  text field, check box, radio button, drop-down, list box, button,
  signature field. Click a field to move it, resize it with the handles,
  and change it in the panel on the right: name, tooltip, value and default
  value, locked, required, visible or hidden, entries of a list, font,
  colors, border, exact position. Del deletes, Ctrl+D duplicates, the arrow
  keys nudge, everything can be undone. Select a field and just type to
  fill it in.
- **Forms with dots in field names can be filled in** (e.g.
  `customer.name`); such fields were shown but did not take a value.

### Added
- **Form designer, part 1 (#74).** A ribbon tab of its own, "Form design",
  is the design mode (on while the tab is open): it replaces the fill-in
  overlays with one box per field (name, markers for locked, required and
  hidden). New fields are drawn or placed by click; a selection (Shift adds)
  is moved by dragging or with the arrow keys, a single field is resized
  with eight handles, always inside the page and at every view rotation.
  While a field is dragged, its picture moves along and the old place is
  covered; the name sits on top of the frame, not over the field's content.
  Typing with one field selected fills it in on the page (text field,
  editable drop-down; the label of a button): the first character replaces
  the content, a second click, Enter or F2 keeps it; Enter commits, Escape
  gives up. Space sets a selected check box or radio button.
  The entries of a drop-down or list are edited as a list: one line per
  entry with the text shown, "+" or Enter adds one, each can be renamed,
  moved up or removed; the value stored in the PDF is made from the text.
  The side panel lists all fields and edits the selected one: general
  (name with dots for groups, tooltip, visibility: visible / hidden /
  visible, not printed / hidden, but printed; locked; required), value and
  options per type (default value, several lines, password, maximum length,
  one box per character; entries with value=label, typed values, several
  entries, sorting; value when on, on by default, mark: check, cross, dot,
  square, diamond, star; button label), appearance (font, size or fit,
  bold, italic, alignment, text, border and fill color, border width and
  style) and position and size in millimetres. Several selected fields can
  be locked, made required or hidden together.
- **Backend `pdf_mutate::form_design`.** Fields are written complete:
  entry in /AcroForm /Fields (parent fields for names with dots, one field
  with kids for a radio group), widget on the page, flags, /DA with its
  font in /DR, and an appearance stream for every type (text, choice and
  button captions through the existing text layout; check boxes, radio
  buttons and empty signature fields drawn as vector shapes, the mark also
  recorded in /MK /CA as other programs do), so no /NeedAppearances is
  needed. Changing a field keeps what the designer does not know about it;
  renaming moves it in the field tree; deleting removes widget, field,
  emptied parents and its entry in the calculation order. Tauri commands
  `add_form_field`, `update_form_fields`, `delete_form_fields`, each one
  undo step; `list_form_fields` reports the full description of every
  field.

### Fixed
- **A field whose name has dots takes a value.** The fill-in code took a
  parent field for the field itself when its kids were fields and widgets
  at once (the usual layout), and reported "field not found".
- **A drop-down or list whose entries changed offers the new entries** when
  filling in; the control on the page kept the entries it was built with.
- **Hidden form fields are not offered for filling in** and are skipped by
  "next field".

Not yet part of the designer (planned in #74): alignment tools and grid,
tab order with exceptions, formats, validation and calculations (script
engine), show/hide rules, actions, automatic field detection. Not compared
with Adobe Acrobat yet.

## [1.12.0] — 2026-12-16

Every PRC model with a triangle mesh opens interactively (part of #23).

For users, in short:
- **CAD models (PRC) in 3D PDFs open in the 3D view (#23)**: models with
  "highly compressed" geometry, of which most only showed their preview
  image, are now decoded exactly. Of 640 sample models, 593 open
  interactively (452 before); the other 47 hold no triangle mesh at all.
- **Smoother shading for these models**: the normals stored in the file
  are used instead of computed ones.

### Changed
- **PRC: the decoder for highly compressed tessellation is rewritten to
  reproduce the writer bit for bit (#23).** Every point of such a mesh is
  built from points before it, and over thin triangles a difference in the
  last bit grows by sixteen orders of magnitude within sixty points; 1.11
  could only detect that and leave the model out. The decoder now follows
  ISO 14739-1 as corrected by the PDF Association's public errata
  (pdf-association/pdf-issues #727 with its decompression outline, #773,
  #869, #870), which three independent readers follow with identical
  results:
  - points are absolute: a piece starts at the origin of the tessellation
    plus its first offset (the origin was added at the end, which changes
    every last bit);
  - which way a triangle faces, and with it which neighbour comes first,
    is the sign of an inner product with the normal decoded for its first
    corner, not a stored bit and not carried over from the neighbour;
  - normals are decoded with the standard's four-term series for sine and
    cosine, each power formed by repeated multiplication, in systems
    normalized with `PrcPt::Length`; a reference to one of a point's
    normals counts back from the last;
  - a vector that cannot be normalized stays as it is; the fallback system
    of `MakeOrthoRep` works on its own copy of X.
  The trial decoding of both readings, the self-check by rounding order
  and the heuristics of 1.11 are gone: the decoder is half the size and
  faster. A mesh is shown when every stored array (points, reference
  flags, references, normal bits, normal angles) is used up exactly.
- **PRC: stored normals are shown** instead of normals computed from the
  crease angle.

Measured: on the model that exists with plain and with compressed
tessellation, all 51 meshes and all 65,354 points are within the tolerance
of the original (1.11: 37 meshes shown, 12 decoded wrong and held back). On
the sample corpus all 34,859 compressed meshes in 166 files decode with
every array used up (1.11: 31,479 meshes, 25 files); loading all 640
samples takes 14.6 s (1.11: 15 s).

## [1.11.0] — 2026-12-16

More PRC models in 3D PDFs open interactively (part of #23).

For users, in short:
- **More CAD models (PRC) open in the 3D view (#23)**: models stored with
  "highly compressed" geometry are decoded more reliably. Of 640 sample
  models, 452 now open interactively (432 before); the rest keep their
  preview image and the hint with the reason, as before.

### Added
- **PRC: the walk through a highly compressed mesh follows the stored
  normals (#23).** The decoder used to carry the winding from triangle to
  triangle; where a model's triangles are not wound alike it took a wrong
  turn and everything after it ended up in the wrong place. The "reversed"
  bit of a stored normal says which way a triangle faces, and with that
  which neighbour comes first; the decoder follows it now (both readings of
  the bit are tried per mesh, some writers wind against their normals).
  Triangles lower than two tolerances, which rounding can turn over, are
  tried both ways like triangles without area.
- **PRC: stored normals are decoded** (azimuth and elevation in a system of
  their triangle, settled on sample files) and used as evidence: a triangle
  that takes over normals from its neighbours has to face their way.
- **PRC: the length of a vector as the writer takes it**: Newton's iteration
  on the squared length rounded to single precision (annex of the PRC
  working draft) instead of `sqrt`; the two differ in the last bit for one
  vector in four.

### Changed
- **PRC: a new self-check decides whether a compressed mesh is shown.** A
  mesh passes when its normal data adds up, no triangle faces against the
  normals it reuses, no turn was taken without evidence, planar faces are
  planar, and its points do not depend on the last bits of the arithmetic:
  it is decoded with the sums rounded in four orders and no point may move
  by more than a quarter of the tolerance. Meshes without stored normals
  pass when they are stable and do not turn at a triangle too low to have
  a reliable winding. The old check (winding, folded triangles, edges)
  rejected sound meshes and let a wrong one through. Measured on a model
  that exists with plain and with compressed tessellation: all 37 meshes
  that pass are right to within the tolerance, all 12 wrong ones are
  rejected. On the sample corpus 31,479 of 34,859 compressed meshes pass
  (23,196 before) and 25 of 166 files with compressed tessellation open
  completely (5 before). A model is still shown completely or not at all.
  Loading takes longer for compressed models (the check decodes a mesh up
  to five times): all 640 samples in 15 s instead of 10.5 s.
- Developer tool `prc_compare` (`crates/pdf_3d/examples`) compares the
  decoded points of a compressed model with the plain copy of the same
  model; `docs/prc-viewing.md` section 3 has the findings, including what
  was tried without success to reproduce the writer's arithmetic bit for
  bit.

## [1.10.5] — 2026-12-16

Error messages in the language of the interface (#63).

For users, in short:
- **Error messages in German or English (#63)**: when something fails, the
  message now says what went wrong in the language of the interface (file
  could not be read or written, wrong certificate password, invalid page
  range, damaged PDF or 3D model, timestamp server unreachable …) instead
  of an English technical text.

### Fixed
- **Backend error messages localized (#63).** The Rust side reports most
  failures as English text; `ui/src/errtext.ts` now recognizes the known
  ones (file and folder errors, PDF parse errors, page ranges, PKCS#12,
  timestamp server, Windows certificate store, 3D models, Ghostscript,
  Tesseract, LibreOffice, virtual printer) and `t()` puts every `{e}`
  through it, so they appear as a sentence in the UI language with the
  path and the system message (which Windows already writes in its own
  language) kept. Unknown messages are shown unchanged. Export and
  protection errors go through the same path. Test `errtext.test.mjs`
  also checks that the Rust messages it expects still exist.

## [1.10.4] — 2026-12-16

Tauri CLI 2.13 with its new installer template.

### Changed
- **Tauri CLI 2.10 → 2.13, installer template carried over.** Upstream
  split the template into include files (the reinstall page now lives in
  `pages\reinstall.nsh`), quotes the program path in the file
  association, and adds a downgrade guard and hook points. The Docura
  changes are carried over unchanged in behavior: an installed copy is
  updated in place (no "uninstall first" page, no directory page;
  repair for the same version, downgrade only after asking), the update
  keeps the desktop-shortcut box hidden, the previous `.pdf` handler stays
  the one the uninstaller restores, and a failed signature of the
  uninstaller still stops the build. The reinstall page is skipped in
  update mode by a small wrapper (`DocuraPageReinstall`) in front of
  Tauri's own page function instead of editing it.

## [1.10.3] — 2026-12-16

Dependencies brought up to date (second step: new major versions).

### Changed
- **New major versions of dependencies.** lopdf 0.38 → 0.47,
  pdfium-render 0.8 → 0.9 (held at the API level of the bundled PDFium,
  build 7789, with the `pdfium_7763` feature), windows 0.58 → 0.62, ureq
  2 → 3 (update check, OCR language download and signature timestamps;
  TLS now through rustls with aws-lc), notify 9, rust_xlsxwriter 0.104,
  resvg 0.50, lru 0.19, dirs 7, parking_lot 0.13, base64 0.23, getrandom
  0.4, weezl 0.2; on the UI side Vite 5 → 8 (minifies with oxc instead of
  esbuild) and TypeScript 5.6 → 7.
- **Kept back:** the RustCrypto crates of the signature code (der, spki,
  pkcs8, x509-cert, rsa, p256, sha2 …), because their new line needs cms
  0.3 and pkcs12 0.2, which exist only as release candidates; the Tauri
  CLI, whose new installer template comes in its own step.

## [1.10.2] — 2026-12-16

Dependencies brought up to date (first step).

### Changed
- **Dependencies updated.** All Rust crates to their newest compatible
  versions (`cargo update`, about 290 packages, among them Tauri 2.10 →
  2.13 and its plugins); on the UI side the Tauri packages to match
  (`@tauri-apps/api` 2.13, plugins autostart 2.7, dialog 2.9, fs 2.8,
  opener 2.7) and Lucide 1.17 → 1.93. The Tauri CLI stays at 2.10.1 for
  now: its new installer template needs the Docura changes carried over
  first. Major updates that need code changes (lopdf, pdfium-render, Vite,
  TypeScript, the RustCrypto crates …) follow separately.

### Fixed
- **Test of the printer setup on Windows checkouts.** The check of the
  old paper forms looked for a blank line as `\n\n` and failed where git
  writes CRLF line ends.

## [1.10.1] — 2026-12-16

Clearer English and an installer in German and English (#63).

For users, in short:
- **English interface revised (#63)**: consistent US English, Windows-style
  capitalization, mistakes fixed; the explanation of the virtual printer
  matches the driver of 1.9 again (also in German).
- **The installer speaks German or English**, following Windows (#63).

### Fixed
- **English interface revised (#63).** About 90 English texts rewritten:
  US spelling throughout (color, rasterize, canceled), sentence case for
  labels and buttons as in Windows ("Fit width", "Save as", "Fill &
  sign"), one term per thing (strikethrough, note, pen, choose), error
  messages as sentences ("Could not save the signature: …" instead of
  "save signature error: …"), and outright mistakes fixed ("Print them",
  "Thumbs", "Digital sign"). The virtual printer's explanation now
  matches the driver of 1.9 (jobs arrive as XPS; the converter setting is
  for PostScript jobs only) in English and German. `docs/i18n-glossary.md`
  holds the rules and the core terms; `tests/i18n.test.mjs` checks that
  both dictionaries have the same keys and placeholders and that the
  English follows the rules.
- **Installer in German and English (#63).** The setup speaks the language
  of Windows: Tauri's own pages and our update, repair and downgrade texts
  and the printer messages exist in both languages (`LangString` in
  `nsis/hooks.nsi`).

## [1.10.0] — 2026-12-16

Settings now take effect with "Save" (#62).

For users, in short:
- **Settings have Save and Cancel (#62).** Changes apply only when saved;
  closing the settings without saving discards them (after asking). The
  close cross of every dialog sits at the top right.

### Changed
- **Settings take effect with "Save" (#62).** Until now every change in
  the settings applied at once; a slip could not be undone. The settings
  are now a form: Save and Cancel sit in a footer that stays visible below
  the scrolling sections, Save is only active when something changed, and
  "Unsaved changes" shows next to it. Closing with ✕, Cancel, Escape or a
  click beside the dialog discards the changes and asks first when there
  are any; the next time the settings show what was saved. The theme still
  shows at once as a preview and returns to the saved one on discard;
  switching the PDF/A converter adjusts the allowed level the same way.
  The language changes when saved (the window reloads, after offering to
  save an open document). Actions in the dialog – save a PDF/A copy,
  install or repair the printer, check for updates – act at once as
  before. The close cross of every dialog now sits at the right edge of
  its header, where the window's own close button is. Node test
  `tests/settingsform.test.mjs`, browser test
  `tests/browser/settingsdialog.test.mjs`.

## [1.9.0] — 2026-12-15

The virtual printer takes any page size, also a custom one from Word
(#50), and converts jobs much faster; Docura builds on Linux too.

For users, in short:
- **Free page sizes in "Docura PDF" (#50).** A custom page size set in
  Word (e.g. 500 × 300 mm) or in any other program now comes out of the
  printer exactly; before, it arrived as Letter. All named sizes up to A0
  stay, and the paper list shows their names in the language of Windows.
  Print jobs are converted in a few hundredths of a second. The update
  switches the printer over by itself, also when it runs silently.
- **3D view: zooming in no longer cuts the model open (#37).**
- **Scrolling past the end of a document no longer shifts the window
  (#38).**
- **Licence:** Apache-2.0 with the Commons Clause (see below).

### Added
- **Virtual printer: free page sizes, also from Word (#50).** A custom
  page size in Word (e.g. 500 × 300 mm or 123 × 456 mm), a free size from
  any other program and all 29 named sizes up to A0 now come out of
  "Docura PDF" exactly; before, free sizes from Word arrived as Letter.
  The driver package "Docura PDF Driver" 2.0 describes the printer with a
  GPD (`CUSTOMSIZE` up to 3276 mm, names of Windows' own sizes in the
  language of Windows) and has no filter: the spooler hands each job over
  as XPS, and the new converter `pdf_xps` (pure Rust) turns it into PDF –
  pages, fonts as subsets with searchable text, vector graphics,
  transparency, JPEG images unchanged. It is far faster than the
  PostScript route: 17–27 ms per job where Ghostscript needs 0.5–4.5 s and
  `pdf_ps` 0.07–0.7 s, with smaller files. The update from 1.8 replaces the
  PostScript package in place (same name) and removes the paper forms it
  left that duplicate Windows' own sizes. Where Windows does not accept
  the package the printer stays on the PostScript class driver (Letter/A4)
  and PostScript jobs are converted as before. A failed XPS job gets its
  own message (Ghostscript cannot step in). `scripts/gen-printer-gpd.ps1`
  writes the GPD, `scripts/printer-forms.ps1` lists and repairs the form
  database, `scripts/printer-e2e-real.ps1` checks Word/Excel through the
  installed printer (`docs/free-page-sizes.md`).
- **Linux build.** `mise run build` produces an AppImage, a deb and an rpm
  (unsigned; settings in `src-tauri/tauri.linux.conf.json`). PDFium is
  bundled as `libpdfium.so` (same build 149.0.7789 as the Windows DLL) and
  found under `usr/lib/Docura PDF/resources` of the package. Windows-only
  parts (virtual printer, printer driver, bundled Tesseract, signing) are
  not included.
- **Toolbox `docura`.** `scripts/linux/toolbox-setup.sh` builds a Fedora
  toolbox with every build dependency (`scripts/linux/packages.txt`), so
  the host stays clean. `scripts/linux/docura.sudoers` optionally lets the
  host install or remove exactly those packages without a password.

### Changed
- **mise replaces just.** `mise.toml` pins Rust 1.100.1, Node 22.24.0 and
  pnpm 10.34.10 and holds all former recipes as tasks (`mise run <task>`,
  same names). `rust-toolchain.toml` is pinned to 1.100.1 as well; CI
  installs its tools with mise.
- **Relicensed to Apache-2.0 with the Commons Clause.** Using, changing and
  sharing Docura PDF is now free for everyone, companies included. Selling
  it, or a product or service whose value derives substantially from it,
  is not allowed. Still source-available, not open source. Versions up to
  1.8.0 keep the PolyForm Noncommercial License 1.0.0.
- **Browser test for the save indicator no longer races the clock (#45).**
  The fake backend holds the save until the test releases it, and the
  "message disappears after 3 s" checks wait on a page timer instead of a
  fixed sleep.

### Fixed
- **3D view: zooming in no longer cuts the model open (#37).** The camera's
  near and far planes were set once per view and not updated while zooming
  with the mouse wheel. After about 6 notches the front of the model was
  cut away, after about 15 the view was empty; zooming out far enough
  dropped the model behind the far plane. Both planes now follow the camera
  on every move, so the model can be zoomed up close to its surface. The
  cross-section tool is unaffected.
- **Scrolling past the end of a document no longer shifts the window
  content (#38).** Scrolling on at the document end, or with the wheel over
  the title bar, moved the whole window content up for a moment and cut off
  the title bar. Chromium's elastic overscroll is now off for the window;
  the panes inside it scroll as before.

## [1.8.0] — 2026-12-05

The virtual printer prints large paper sizes up to A0 (#31), and the
settings menu stays in place (#48).

For users, in short:
- **"Docura PDF" offers every common paper size up to A0 (#31).** Word,
  Excel and other programs now list A3, A2, A1, A0, the ISO B and JIS B
  sizes, Tabloid/Ledger, ANSI C–E and the architectural sizes Arch A–E1,
  and the PDF comes out in exactly that size, without margins and in
  colour. Before, the printer only knew Letter and A4 and larger pages
  were cut off. Free page sizes set in Word still arrive as Letter (#50).
  The setup moves the existing printer over by itself, also when it runs
  silently (`/S`); on Windows on ARM the printer keeps Letter and A4.
- **The settings menu no longer jumps sideways (#48)** when "Virtual
  printer (Print to PDF)" is selected.

### Added
- **Virtual printer: paper sizes up to A0 (#31).** "Docura PDF" gets a
  driver of its own, "Docura PDF Driver": a signed v4 driver package
  without code of its own that renders with Microsoft's PostScript filter
  like before, but offers all ISO (A0–A6, B1–B5), JIS (B4, B5), ANSI
  (Letter … E) and architectural (Arch A–E1) sizes, no unprintable margin
  and colour. Word, Excel and other programs offer these sizes; A3, A0,
  Arch D, ANSI E and the others arrive exactly at that size, landscape
  pages upright. Free page sizes come through from XPS programs, from Word
  they still arrive as Letter (follow-up #50). The setup adds the signing
  certificate to the computer's "Trusted Publishers" store, imports the
  package without any prompt (also with `/S`), moves an existing printer
  from the class driver, removes driver, packages and certificate on
  uninstall, and falls back to the class driver (Letter/A4, as before) with
  the reason in `printer-setup.log` where Windows does not accept the
  package (ARM64, S mode). The settings show which driver the printer uses
  and offer a new attempt on the class driver. The built-in converter stays
  faster than Ghostscript on large pages: five heavy A0 pages (photo,
  gradient, transparency) in 0.7 s against 4.3 s, simple pages in
  1–8 ms against 155–175 ms. `just printer-driver` builds and signs the
  package; `scripts/verify-signature.ps1` fails a release with an unsigned
  catalog; `scripts/printer-driver-admin-test.ps1` is the elevated install
  test (`docs/printer-driver.md`).

### Fixed
- **Settings menu no longer shifts when "Virtual printer (Print to PDF)"
  is selected (#48).** The selected entry turns semibold; that entry is the
  longest, so its semibold label widened the menu on the left and pushed
  the settings next to it about 8 px to the right whenever it was selected
  by click, keyboard or by scrolling to its section. Every entry now keeps
  room for its semibold label, so the menu keeps its size and position and
  the full label stays readable. The ribbon tabs and the tabs in the
  document properties, watermark and signature dialogs had the same
  effect on a smaller scale (the tabs after the selected one moved by 1 to
  3 px); they now stay put as well, also when the ribbon tabs wrap in a
  narrow window. In a narrow window the buttons of the PDF/A and virtual
  printer settings move to a second row instead of being cut off at the
  left. Browser test
  `tests/browser/menuwidth.test.mjs`.

## [1.7.1] — 2026-12-04

The window buttons in the title bar light up evenly again (#44).

For users, in short:
- **Minimize, maximize and close color the whole title bar height when
  the mouse is over them (#44)**, like the settings button next to them
  and the window buttons of other Windows programs. Before, only a strip
  around the symbol changed color; close showed a red band in the middle
  of the bar.

### Fixed
- **Title bar buttons: hover color over the full bar height (#44).**
  Minimize, maximize and close only colored a strip around the icon on
  hover (close: a red band in the middle of the bar), while the settings
  button next to them filled the whole height. All four now color the full
  title bar height, like the Windows caption buttons; close stays red and
  reaches the top and right edge of the window. Browser test
  `tests/browser/titlebar.test.mjs` checks size and hover color in the
  light, dark and Docura themes.

## [1.7.0] — 2026-12-04

Docura shows whether a document is saved, and confirms each save with a
short message (#40). Setup and program are digitally signed (publisher:
Lukas Bastian).

For users, in short:
- **You can see at a glance whether the document is saved (#40).** Next to
  the document name in the title bar a badge says "Saved", "Not saved",
  "Saving…" or "Save failed". While there are unsaved changes, the Save
  button has a dot and the window title (taskbar) a "•".
- **A short message confirms each save** ("Saved: Invoice.pdf") and
  disappears by itself. When saving fails, a message says why in plain
  words, for example no write permission or the file is open in another
  program, and stays until it is closed.
- **Undo back to the saved state shows "Saved" again**, and pressing
  Ctrl+S twice in quick succession no longer writes the file twice.
- **Setup and program are digitally signed.** Windows names "Lukas
  Bastian" as the publisher instead of "Unknown publisher", for example in
  the administrator prompt of the setup and in the file properties.

### Added
- **Signed setup and app.** Release builds sign the app
  (`desktop-tauri.exe`), the uninstaller and the setup with Authenticode
  (publisher Lukas Bastian, certificate by Certum, SHA-256 with an RFC 3161
  timestamp), so Windows no longer shows "Unknown publisher". `just build`
  signs when `DOCURA_SIGN_THUMBPRINT` is set (through
  `scripts/sign-windows.ps1`, which leaves third-party files such as
  `pdfium.dll`, Tesseract and the NSIS plugins unsigned) and builds
  unsigned as before otherwise; `just release` fails when the setup is not
  signed (`just verify-signature`). The 1.6.0 setup was re-uploaded signed
  on 2026-12-04 (same commit and version). See README, "Code signing".
- **Saved / unsaved indicator (#40).** Next to the document name in the
  title bar a badge shows "Saved", "Not saved", "Saving…" or "Save failed",
  each with its own symbol, word and tooltip; the Save button gets a dot and
  the window title (taskbar) a "•" while there are unsaved changes. A new
  or converted document counts as unsaved until it is written to a file.
  After a save a short message ("Saved: Invoice.pdf") appears above the
  status bar and disappears by itself without taking the focus; a failed
  save shows a message that stays until it is closed and says why in plain
  words (no write permission, file open in another program, disk full,
  write-protected drive, folder missing) with the system error below.
  The state follows a revision the backend gives every state of the
  document (every edit a new one, undo/redo the one of the restored
  state), so undoing back to the saved state shows "Saved" again. Only a
  change of the password protection, which is not in the undo history,
  stays unsaved until the next save.

### Fixed
- **Undo back to the saved state counted as unsaved (#40).** Every undo
  marked the document as changed, even when it returned exactly to the
  state last written to the file. Undo and redo now restore the revision
  of that state, so the document counts as saved again.
- **Pressing Ctrl+S during a running save wrote the file twice (#40).**
  The second save started another write to the same file (same temporary
  file, so renaming it could fail). Only one save runs at a time now;
  Ctrl+S during a save joins the running one.

## [1.6.0] — 2026-12-04

3D PDFs: PRC models open interactively (part of #23). A crash risk when a
PDF/A conversion and the viewer rendered at the same time is fixed (#34).

For users, in short:
- **PRC models in 3D PDFs open interactively (part of #23).** PRC is the
  format CAD programs export; such models now open in the same 3D view as
  U3D models (turn, zoom, model tree, saved views) when they are stored with
  plain tessellation, that is, as ready-made triangles (a few models with
  highly compressed tessellation open too, when their mesh passes a strict
  check). For any other model the preview image stays, with a hint that
  names the reason, for example
  "it contains only exact CAD geometry, no triangle mesh" or "its highly
  compressed geometry could not be decoded reliably".
- **A crash risk is fixed (#34).** Docura could crash when a PDF/A
  conversion (Save as PDF/A, batch conversion, or the "Docura PDF" printer
  with a PDF/A level) and the viewer rendered at the same time.
- **The viewer stays responsive during such conversions.** Pages that the
  conversion has to render as an image no longer hold up scrolling and
  zooming for the whole page.

### Added
- **3D PDFs: PRC models are shown (part of #23).** A 3D annotation with a
  PRC model (the format CAD exporters write) now opens in the same 3D view
  as U3D: model tree with assemblies, parts and bodies, the file's saved
  views, render modes, lighting schemes, projection, section plane,
  fullscreen and "Save 3D data…". Read are the product structure,
  transforms, visibility, colours and materials, plain tessellation
  (triangles, fans, strips) and highly compressed tessellation where the
  decoded mesh passes a strict check against what the file itself stores.
  A model is shown completely or not at all: when one of its compressed
  meshes fails that check, or the model holds only exact CAD geometry
  (B-rep without a triangle mesh), is empty, damaged or too large, the
  poster stays and the hint names the reason. Of 617 PRC models from public
  3D PDFs, 409 are shown: all 404 with plain tessellation and 5 of the 166
  with highly compressed tessellation (the rest of #23 stays open).

### Fixed
- **Crash when two parts of the app used PDFium at the same time (#34).**
  PDFium is one library for the whole process and not thread-safe, but each
  engine only locked itself. The built-in PDF/A converter has an engine of
  its own for the pages it renders as an image (PDF/A-1 with transparency,
  JPEG 2000, fonts that cannot be repaired); when such a conversion ran
  while the viewer rendered or read text, two threads called PDFium at once
  and the app could crash. Present since 1.4.0. Now one process-wide lock
  covers every PDFium call, including opening and closing documents.
- **The viewer stays responsive during a PDF/A conversion.** With the
  shared lock, a page the converter renders at 300 DPI would block the
  viewer for the whole page; it now renders in strips, so the viewer waits
  for one strip at most (a heavy page at 150 %: 339 ms → 33 ms median).

### Third-party
- `prc` 0.3.0 by Kristóf Ralovich (MIT), the PRC parser, vendored with small
  changes under `vendor/prc` (list in `vendor/prc/VENDORED.md`); license
  text installed as `licenses/3d/prc-LICENSE.txt`. The decoder for highly
  compressed tessellation is Docura's own, written from the public PRC
  working draft (ISO/TC171/SC2 N570) and US patent 8,207,965 (listed as
  expired on Google Patents); the cargo feature `prc-compressed-tess` of
  `pdf_3d` leaves it out.

## [1.5.0] — 2026-12-03

Printing to "Docura PDF" no longer needs Ghostscript: Docura converts the
print job itself (#2). Form fields scale with the page (#28).

For users, in short:
- **Printing to "Docura PDF" works without Ghostscript (#2).** Docura's own
  converter turns the print job into a PDF, faster than Ghostscript did.
- **Text in printed PDFs is searchable** and can be copied when the font is
  installed on the computer.
- **The file is named after the print job**, for example
  `Rechnung 4711.pdf` instead of `printed-<number>.pdf`.
- **Ghostscript remains an optional fallback.** When it is installed it can
  be chosen as the converter, and it takes over a job the built-in converter
  cannot process.
- **The installer no longer asks for Ghostscript.** An installed "Docura
  PDF" printer is moved over to the new version as it is; one that the test
  build 1.4.90 had switched to "Microsoft Print To PDF" is moved back to its
  PostScript driver.
- **Paper sizes above A4 still land on A4 or Letter.** The printer offers
  only these two until it gets a driver package of its own (#31).
- **Form fields scale with the page (#28)**: their text follows zoom and
  rotation and matches the document.

### Changed
- **Nothing needs Ghostscript any more (#2).** The virtual printer "Docura
  PDF" keeps its driver, but the PostScript it delivers is now converted to
  PDF by Docura's own converter (new crate `pdf_ps`, pure Rust) instead of
  Ghostscript. What changes for users:
  - Printing works without Ghostscript. The installer no longer asks to
    download it.
  - Text in printed PDFs can be searched and copied when the font is
    installed on the computer (before: never). Text in fonts with PostScript
    outlines (OpenType CFF) and in fonts that are not installed stays
    visible but not searchable, as before.
  - The PDF is ready sooner: the conversion takes a third to a fraction of
    the time Ghostscript needed (13 real print jobs: 2 to 180 ms instead of
    170 to 590 ms).
  - Files are as small as before or smaller. Photographs an application
    sends losslessly stay lossless (Ghostscript re-encoded them as JPEG), so
    such files can be larger than before.
  - The file in `Documents\Docura PDF` is named after the print job, for
    example `Rechnung 4711.pdf` (a counter is added when the name exists,
    characters Windows does not allow are replaced); jobs without a usable
    name, and jobs printed while Docura PDF was not running, get
    `Docura PDF <date> <time>.pdf`. Before: `printed-<number>.pdf`.
  - Several jobs sent at once all arrive (before, only the last one of a
    burst survived).
  - Unchanged: the printer offers the paper sizes Letter and A4. Larger
    formats need a driver package of our own (#31).
- **Ghostscript is an optional second converter.** Settings > Virtual
  printer > "PostScript conversion" offers "Built-in" (standard) and
  "Ghostscript" (while it is installed). With "Built-in", a job the converter
  cannot process goes to Ghostscript if it is installed; otherwise the app
  says so and keeps the job file. The Ghostscript PDF/A converter can still
  be chosen as well.
- **Test builds 1.4.90 only:** the route through "Microsoft Print To PDF" is
  gone. The installer moves a "Docura PDF" printer on that driver back to the
  PostScript driver, removes the `.pdf` port and notes it in
  `printer-setup.log`; in the app, Settings > Virtual printer offers "Repair
  printer" for such a printer.

### Fixed
- **PDF/A export shrinks the fonts of PDFs printed with "Microsoft Print To
  PDF"** (the Windows printer of that name). That driver writes its font
  descriptors inline, which the size reduction skipped; such files stayed up
  to five times larger than needed.
- **Form fields scale with the page (#28).** The text in a form field had a
  fixed size on screen, whatever the zoom and whatever size the form asks
  for; boxes stayed behind for a moment after each zoom step; on rotated
  pages the text did not turn with the page; alignment was ignored; with the
  field highlight switched off the value showed twice. A field that is not
  being edited now shows the page's own rendering of it, so it matches the
  document at every zoom, rotation and display scaling. The editor that
  opens in a field uses the field's font size (in page points), colour,
  alignment, padding and direction.
- **Filled-in fields carry their appearance in the saved file.** Text and
  choice fields get a new appearance stream with the font size of the field
  (or a fitted size for auto-sized fields) instead of relying on
  /NeedAppearances; viewers that ignore that flag showed them empty, and
  viewers that honour it redrew every field of the document.
- **Form fields no longer disappear at deep zoom**, where the page is drawn
  through sharp detail windows.

## [1.4.0] — 2026-11-26

PDF/A is built in, at every level, without Ghostscript (#3). 3D PDFs: U3D
models are shown and 3D models can be inserted (#1). Note icons stay upright
on rotated pages (#15).

For users, in short:
- **PDF/A without Ghostscript (#3).** "Save as PDF/A", the batch conversion
  and the virtual printer convert with the built-in converter, at every
  level (1a to 4f). Ghostscript is optional now: only the virtual printer
  still needs it, to read the print job.
- **3D PDFs (#1).** U3D models are shown interactively in the page, and 3D
  models (glTF/GLB, OBJ, STL, PLY, 3MF) can be inserted.
- **Note icons on rotated pages (#15)** stay upright and at the clicked
  point.
- **New setting "Keep images lossless"** (German: "Bilder verlustfrei
  lassen") in Settings › PDF/A export. By default the PDF/A converter stores
  photographs as JPEG to keep files small; with the setting on, no image is
  changed.
- The settings no longer show "Not found" for Ghostscript when it is
  installed (#24).

### Added
- **Built-in PDF/A converter (#3).** The new crate `pdf_pdfa` turns any PDF
  into PDF/A in pure Rust, for all eleven levels: 1a, 1b, 2a, 2b, 2u, 3a, 3b,
  3u, 4, 4e and 4f. It needs no Ghostscript. What it does:
  - sRGB output intent; `DeviceCMYK` content gets a calibrated default space.
  - Fonts that are not embedded, or embedded with wrong widths or missing
    glyphs, are embedded again from the system fonts or from their own
    program, with exact widths and a Unicode mapping. Fonts wrapped in an
    OpenType file are unwrapped for PDF/A-1, which does not know that form.
  - Comments keep their look: flags and appearances are corrected, missing
    appearances are drawn, types a level does not allow are removed.
  - **Forms stay fillable.** The Ghostscript path flattened them.
  - JavaScript and other active content are removed.
  - Attachments per level: removed (part 1), attached PDFs converted to PDF/A
    (parts 2 and 4), any file kept and linked (part 3 and 4f).
  - Levels a: an existing structure tree is repaired; documents without one
    are tagged automatically (text, images, artifacts).
  - Spot colours: every colorant of a DeviceN space is described, and
    Separations with the same name use the same definition.
  - Pages larger than 14400 units are scaled to fit and keep their printed
    size through `UserUnit`; page boxes outside their MediaBox are clipped.
  - PDF/A-1 pages with transparency, JPEG 2000 or more than eight DeviceN
    colorants, and pages whose font cannot be repaired, are stored as an
    image with an invisible text layer, so they stay searchable.
  - PDF/A-1 limits real numbers to ±32767. Large drawings in a fine unit go
    beyond that (an A0 plan written in 1/720 inch has coordinates up to
    33 700); such coordinates are written as the nearest whole number, which
    moves a line by less than 0.02 mm on that plan. Later parts have no such
    limit and stay untouched.
  - Page-size images (a scanned or rendered plan: a few megabytes in the
    file, gigabytes of samples) are never held in memory as a whole. Above
    512 MiB of samples an image is decoded row by row and packed in bands
    on all cores. Three such plans of 2.4 to 3.0 GB of samples take 2.0 to
    2.6 s and 64 to 76 MiB each, where Ghostscript takes 18 to 23 s and
    does not make them smaller (here: 45 % smaller, every sample the
    same). Images of that size are not stored as JPEG.
  - Clear errors instead of a non-conformant file: a password-protected
    input, PDF/A-4f without an attachment.
  - Smaller files, without loss: data other programs store for their own
    editing (`PieceInfo`, for example from Illustrator) is left out, with a
    note in the status bar; embedded fonts lose the outlines of glyphs the
    document does not use and the tables no PDF viewer reads; images
    stored without loss are packed tighter (Flate with a PNG predictor).
    Text and rendering stay identical: a test compares the extracted text
    and every rendered page with and without the reduction (1492 pages, no
    pixel differs). Fonts a form needs for new input, Type 1 fonts and
    fonts whose use cannot be told for sure are left as they are.
  - **Photographs are stored as JPEG**, as Ghostscript does, but more
    carefully. Only images that look like a photograph are touched; line
    art, screenshots, text-like, small, masked, indexed and 1-bit images
    stay lossless, and so does everything that is JPEG already. No
    downsampling, no chroma subsampling, the colour space stays (CMYK
    remains CMYK). Every result is decoded and measured against the
    original: it is used only with SSIM of at least 0.98, PSNR of at least
    34 dB and a stream at least a fifth smaller, otherwise the original
    stays. On Ghostscript's own two CMYK test photographs that is SSIM
    0.983 where Ghostscript's settings give 0.946 and 0.894. The status
    bar says how many images were recompressed.
- **"Keep images lossless"** ("Bilder verlustfrei lassen") in Settings ›
  PDF/A export (off by default) switches the JPEG step off: no image is
  changed then.
- **Converter choice** in Settings › PDF/A export: "Built-in" (default) or
  "Ghostscript" (the previous method, only 1b/2b/3b). All levels are offered
  in the settings and in the convert pane.
- **Conformance tests against veraPDF.** `just pdfa-check` stages veraPDF
  (`scripts/fetch-verapdf.ps1`) and validates 31 synthetic test files at all
  eleven levels: 302 conversions pass, 39 are the expected refusals
  (password-protected input, 4f without an attachment), none fails.
  `just pdfa-coverage` reports the test coverage (every function runs,
  94.7 % of the lines), `just pdfa-bench` compares speed, size and
  conformance with Ghostscript: on the test files and on 17 documents
  shipped with Ghostscript the built-in converter is 10 to 14 times faster,
  and every output validates. Its files are still larger (7.8 MiB against
  4.7 MiB for the 17 documents, from 17.8 MiB without size reduction):
  Ghostscript also turns screenshots with text into JPEG, recodes JPEGs a
  second time, converts CMYK to RGB and uses a much lower quality.
  `docs/pdfa-rewrite.md` lists what remains, with numbers.
- **CI.** A GitHub Actions workflow runs `just pdfa-check` on every pull
  request and on pushes to main; a conversion that veraPDF rejects fails it.
- **3D PDFs: show U3D models and insert 3D models (#1).** A 3D
  annotation with a U3D model now opens in the page: a "3D" badge marks it,
  a click (or the file's own activation on page open) replaces the poster
  with an interactive view. Orbit, pan and zoom with the mouse; a toolbar
  offers the file's saved views, render modes (solid, wireframe,
  transparent, illustration and others), the lighting schemes, perspective /
  orthographic projection, the model tree with visibility per part or
  group, a section plane, fullscreen and the export of the model data.
  Files without a poster (common for LaTeX and tool exports, which showed
  an empty area before) get a rendered preview. RichMedia annotations with
  a U3D asset are treated the same way.
- **Insert a 3D model.** Edit → "3D model": pick a glTF/GLB, OBJ (+MTL),
  STL, PLY or 3MF file, check it in a preview (up axis, units) and drag a
  rectangle on the page. The model is written as U3D with seven preset
  views (isometric, front, back, left, right, top, bottom) and a poster, so
  other viewers show it too. The poster stays upright on rotated pages.
- 3D models appear in the comment list as "3D model" (with their own
  filter entry) and can be removed with the eraser; extracting, inserting
  and rotating pages keep the model, redaction removes it.
- New crate `pdf_3d`: U3D (ECMA-363) decoder with arithmetic decoding,
  scene graph, materials, textures and progressive meshes, hardened against
  damaged files, and a U3D writer.

### Changed
- "Save as PDF/A", the batch conversion and the virtual printer use the
  built-in converter. The virtual printer still needs Ghostscript to turn the
  print job (PostScript) into a PDF; the PDF/A step after that is built in.
- A document opened with its password can be saved as PDF/A (the copy is not
  protected, since PDF/A forbids encryption).
- Conversion notes (removed signatures, JavaScript, attachments, rendered
  pages) and errors appear translated in the status bar.

### Fixed
- **PDF/A-4 could be selected but never worked (#3).** Ghostscript has no
  PDF/A-4 mode and aborted with a range check error.
- Ghostscript output did not pass validation: the app called it without an
  output intent, so veraPDF rejects its 1b/2b/3b files for device colours
  (none of 46 test documents passed at any of the three levels). The
  built-in converter is validated at every level.
- Images stored with LZW and the TIFF predictor, or with a PNG predictor
  below 8 bits per component, are decoded correctly (lopdf handles
  neither; such an LZW image came out garbled).
- **Note icons stay upright on rotated pages (#15).** On a page with
  /Rotate, or in a rotated view, the icon of a sticky note lay on its side
  and beside the clicked point: PDFium turns the icon with the page, although
  text annotations are never rotated (they behave as NoRotate, and PDFium
  ignores the explicit flag as well). The renderer now draws the note icons
  itself: upright, right of and below the pinned corner, in the note's
  colour, the same on every page and in print, image export and thumbnails.
  The icon follows /Name (note sheet, speech bubble for Acrobat's `Comment`,
  caret for `Insert`); an appearance stream of the note is not used, as in
  Acrobat. The hover area, the popup and the eraser follow the icon. Saved
  files are unchanged, they were correct before.
- The eraser deletes a sticky note when its icon is clicked (the click used
  to open the note instead), and an XFDF export and import keeps a note on a
  rotated page in its place.
- **Settings showed "Not found. Install from ghostscript.com" although
  Ghostscript was found (#24).** The stylesheet had no rule for a plain
  `class="hidden"`, so elements hidden that way stayed visible. The same
  cause is fixed for the virtual printer's "Ghostscript is required" warning
  (shown even with Ghostscript installed), the "Type" and "Import" sections
  of the signature dialog and the Windows certificate section of the digital
  signature dialog (all shown at once instead of only the active tab).

### Known limits
- PRC models are not shown interactively: poster or nothing, a hint, and
  the export of the raw data.
- Inserted models carry one colour per part; textures and vertex colours of
  the source file are not written.
- U3D line and point sets, animations and bones are not shown; section
  planes are not capped.
- Texture layers with generated coordinates (planar, cylindrical,
  spherical, reflection mapping) are not drawn and a layer's intensity is
  not applied; the 3D view's tooltip names such layers.
- A model without any view in the PDF is lit by its own lights, or by the
  "CAD" scheme when it has none. Acrobat shows it unlit there (only what
  the materials emit, so most such models appear black); camera and
  background are the same as in Acrobat.
- Shading is measured against Acrobat for the "CAD" scheme (mean
  deviation 0.01 of the display range) and spot-checked for "Day" and
  "Red" (0.02); the other schemes use the same model with unverified light
  tables.

### Verified
- Files written by Docura (the inserter and the sample generator) were
  checked in Adobe Acrobat Reader 26.003 and Foxit PDF Reader 2026.1:
  camera convention, the preset views, colours, model tree and poster
  match what Docura shows. The shading follows Acrobat's lighting model
  (lights fixed to the model, headlamp at the camera, highlight exponent
  4), measured on a sphere in all seven preset views.
- U3D files from other tools without a view in the PDF open with Acrobat's
  default camera (azimuth 202.5, elevation 11.25 degrees, fitted to the
  bounding box) and its dark grey background. All texture layers of a
  material are drawn with the blend function the shader declares
  (replace, add, multiply, blend by alpha or by a constant); Intel's
  textured test scenes match Acrobat's picture pixel for pixel when unlit.
- `pnpm test:browser` (apps/desktop-tauri/ui) runs the 3D viewer in a
  headless Edge or Chrome and compares its picture with reference crops
  taken from Acrobat Reader.

### Third-party
- three.js 0.187.0 (MIT, with fflate, MIT) for the 3D view and the model
  import, loaded only when a document has 3D content or a model is
  inserted. The progressive mesh decoder is a Rust port of the decoder in
  Intel's Universal 3D Sample Software (Apache-2.0). Notices and license
  texts: `crates/pdf_3d/licenses/`, installed under `licenses/3d/`.

## [1.3.2] — 2026-11-23

Installer: a new version installs over the installed one, no uninstall first
(#4). The app points out new versions (#18).

Coming from 1.3.1: install 1.3.2 once by hand, since 1.3.1 does not look for
new versions yet. Run the setup over the installed copy; it updates it in
place (no uninstall; settings, signatures, shortcuts and the printer stay).
From 1.3.2 on, the app points out newer versions itself.

### Added
- **Update hint (#18).** At startup (at most once a day) and on "Check for
  updates" in Settings → Updates, the app asks GitHub for the latest release.
  A newer version shows a small card above the status bar with the version,
  the first paragraph of the release notes, "Download" (opens the release's
  setup in the browser; it updates in place since #4) and "Release notes".
  Closing the card hides that version at startup; a newer one shows again.
  The startup check can be turned off in Settings → Updates. Without a
  network, or when GitHub answers with an error, it stays silent. Only the
  request itself is sent: no identifiers, no version or usage data.

### Fixed
- **Updating no longer means uninstalling first (#4).** The setup of a newer
  version showed an "Already Installed" page (the stock Tauri installer page)
  that recommended and preselected "Uninstall before installing", so every
  update ran the full uninstaller: the virtual printer was removed and added
  again, shortcuts and the autostart entry were dropped, and the uninstaller
  offered to delete the app data. The setup now updates an installed copy in
  place: the welcome page names both versions, there is no "Already
  Installed" or directory page, program files and the Tesseract folder are
  replaced, and the install directory, settings, saved signatures,
  shortcuts, autostart and the printer stay (the printer setup only checks
  it). A running Docura PDF is closed after asking (`/S`: without asking),
  as is a Tesseract still running from the install folder. Running the same
  version again repairs it in place; an older version asks before it
  replaces a newer one. Ghostscript is only offered at the first
  installation. One setup per release serves new installations and updates;
  updates from 1.3.1 on are in place.
- **Uninstalling after an update restores the previous `.pdf` handler.**
  Every installation over an existing copy saved Docura's own file class as
  the handler to restore, so after an update the uninstaller left `.pdf`
  pointing at a class it had just deleted.

## [1.3.1] — 2026-11-23

Edit cleanup (#8): more shapes, inline text format, one color picker, more fonts.
Installer: virtual printer set up during installation (#5), Tesseract bundled
for OCR (#6), per-machine install. Text boxes (#11), stamps, signatures and
text marks (#13) stay upright on pages with /Rotate.

### Added
- **More shapes** in Comment → Shapes, grouped as lines / shapes / symbols:
  double arrow, polyline, triangle, diamond, hexagon, star, free polygon,
  cloud, speech bubble and check mark, besides rectangle, ellipse, line and
  arrow. They are saved as real PDF annotations (/Polygon, /PolyLine, /Line;
  the cloud is a /Polygon with the cloudy border effect Acrobat uses) with
  their own appearance streams, and named in the comment list via /Subj.
  Polygon and polyline are placed click by click (double click or Enter
  finishes, Backspace removes the last point, Esc cancels).
- **Fill color** for closed shapes (none by default).
- **XFDF export / import of shapes** now carries polygons (incl. the cloud)
  and polylines with their `<vertices>`, plus for every shape the fill
  (`interior-color`), border `width`, cloudy border (`style`, `intensity`),
  `intent`, line endpoints (`start` / `end`, so arrows keep their direction),
  line endings (`head` / `tail`, polylines can now carry arrow heads too) and
  `subject`. Acrobat-style `x,y;x,y` vertex lists are read as well.
- **Color picker** for every color button (markup / shape color, fill, sign
  marks, text and background color): 16 preset colors, recently used custom
  colors and a custom picker (saturation / brightness field, hue slider, hex
  and R/G/B fields). Background and fill offer "none".
- **Bundled open fonts** for text boxes and page text: Roboto, Open Sans,
  Lato, Montserrat, Lora, Source Serif 4, Roboto Mono and Caveat (SIL Open
  Font License 1.1, license files shipped under `licenses/fonts/`). A text box
  embeds the font once per document (Type0 / Identity-H with /ToUnicode, so
  copy and search work); edited page text embeds it via PDFium and is
  recognized again on the next edit. Adds about 4 MB to the executable
  (about 1.3 MB to the compressed installer).

### Changed
- The text format controls (font, size, bold, italic, text and background
  color) sit directly next to "Text" in the Edit tab instead of only in the
  floating bar; both stay in sync and the ribbon sets the style of the next
  text box when none is open. The last text style is remembered.
- **The installer installs per machine** (`C:\Program Files\Docura PDF`,
  administrator prompt) instead of per user. An existing per-user install is
  removed first (app data and an enabled autostart are kept), so `.pdf` files
  do not keep opening the old copy.
- The installer no longer asks whether to install the virtual printer; it
  always does.

### Fixed
- **The installer sets up the virtual printer (#5).** It had to be installed
  again from the app after every installation. The installer ran per user
  without administrator rights, and adding a printer port / printer needs
  them; the step also still used the pre-rename names (printer "rustpdf",
  `rustpdf-spool.ps` under a literal `$PROGRAMDATA` path, which is not an
  NSIS constant) and passed the driver name unquoted to PowerShell — and
  every failure was swallowed. The installer now runs elevated, registers
  "Docura PDF" on `%ProgramData%\DocuraPDF\spool\docura-spool.ps` exactly
  like the in-app button (`nsis/printer-setup.ps1`, run by the 64-bit
  PowerShell), logs to `%ProgramData%\DocuraPDF\printer-setup.log`, and
  shows a message if it fails. Uninstalling removes the printer again.
- **OCR works right after installation (#6).** The installer ships
  Tesseract 5.4 (UB-Mannheim build: `tesseract.exe` and the DLLs it loads)
  with the `deu` and `eng` models in `<install dir>\tesseract`, licenses
  included. The app uses it first and points it at its own `tessdata`, so no
  PATH or environment setup is needed. `scripts/fetch-tesseract.ps1`
  (`just tesseract`) stages it, pinned by SHA-256; the installer build stops
  if it is missing. The bundle carries full license texts in
  `tesseract\licenses\` (GPL-2.0, GPL-3.0, LGPL-2.1, Apache-2.0, GCC runtime
  exception and every library's own license) and a notice that it is under
  its own licenses, not Docura's. Its complete corresponding source
  (Tesseract at the UB Mannheim tag plus MSYS2 recipe and upstream source of
  every bundled library, JBIG-KIT and GNU libiconv included) is built by
  `scripts/fetch-tesseract-sources.ps1` (`just tesseract-sources`) and
  attached to each GitHub release, not put into the installer.
- **Text boxes stay upright on pages with /Rotate (#11).** A text box's
  appearance only countered the app's view rotation, not the page's own
  `/Rotate`, which viewers apply to annotations as well. On pages stored
  portrait with `/Rotate 90` (common for CAD plans) new text ran top to
  bottom. Text boxes now counter both, wherever they are written (Text tool,
  editing, date mark, XFDF import). An existing turned text box is fixed by
  clicking it once and saving.
- **Stamps, signatures and text marks stay upright on pages with /Rotate
  (#13).** Image stamps and placed signatures were drawn unrotated into PDF
  space, so on such pages they lay turned by 90° (upside down at 180°), and
  the stamp tool ignored the view rotation too. Underline, strike-through and
  squiggly ran across the text there and took their thickness from the text
  length. Stamps are now scaled to the box as seen and turned back; text marks
  are built as the page is displayed, and the QuadPoints of all text marks
  (highlight too) start at the edge other viewers read the direction from.

## [1.3.0] — 2026-11-19

Text editing reworked (#7); zooming large plans is fast.

### Added
- **Edit existing text.** With the Text tool armed, every line of text on the
  page — native text as well as an OCR layer — is outlined and can be clicked
  and retyped. The old text is removed from the page content and the new text
  drawn at the same baseline in the closest standard font (sans / serif /
  monospace, bold / italic kept); on scans the printed line is painted over
  with the sampled page color first. Characters beyond Latin-1 use an embedded
  system font. Editing works line by line; text does not reflow.
  Text from fonts without a Unicode mapping (PDFs printed through a
  PostScript / XPS driver, the virtual printer included — copy and search
  yield gibberish there) is read back by matching the embedded glyphs against
  the installed fonts. Where the original font is not installed the editor
  opens empty on the line, which stays visible until typing starts.
  Where the line's font is installed on this machine (identified by those
  glyphs or by its PostScript name) the new text is written with that very
  font, embedded once per page, so an edited line looks like its neighbours;
  changing family / bold / italic in the format bar switches to the standard
  fonts. Arial, Times New Roman and Courier New are never embedded — the
  standard fonts are their metric twins.
- **Floating format bar** on the text editor: font family, size, bold, italic,
  text color, background color / transparent, delete, done. It replaces the
  "Text format" popover in the ribbon. Text boxes can be dragged by the grip.
- Text boxes can use Times and Courier besides Helvetica, each bold / italic.

### Changed
- **Text boxes stay editable.** Clicking a text box reopens it in the editor
  (text, style, position); the change is one undo step. Emptying it deletes it.
- The Text tool places a box with a single click; the box grows with the text
  instead of clipping at a pre-drawn rectangle. Enter starts a new line,
  Ctrl+Enter or a click outside finishes, Esc cancels.
- The mouse wheel zooms by a factor per notch (×1.2 with Ctrl, ×1.25 in
  hand mode) instead of a fixed +10 %, which crawled at high zoom; touchpad
  pinch zooms smoothly.

### Fixed — zooming large plans
- **Zooming lagged seconds behind.** Every wheel notch started a sharp
  region render (up to 2 s each on scanned plans) that PDFium can't abort,
  so they queued up — 5–8 s of backlog after a quick zoom. Region renders
  now run one at a time, wait until the wheel settles, and only the newest
  view is rendered; the previous sharp window stays visible (scaled) while
  zooming instead of dropping back to the blurry preview.
- **Sharp regions were slow just above the preview resolution.** Scanned
  plans now get a resolution pyramid (½ and ¼ besides full resolution);
  each region uses the coarsest level that is still sharp, so a
  viewer-sized region renders in ~50–100 ms instead of 0.6–1.9 s.
- After a big zoom step the visible area is rendered sharp first, the
  whole-page bitmap (only seen when panning further) afterwards.
- **Opening plans took 9–12 s when the window wasn't focused.** Windows
  moved the decoder to efficiency cores at low clocks on hybrid CPUs
  (Intel 12th gen and later); decoding and rendering threads now opt out
  of power throttling (2.4–3.4 s on the test laptop).
- **Zooming rebuilt the whole text layer on every step.** The selectable
  text is now laid out once per page and only rescaled while zooming
  (about 20 layout passes per zoom gesture instead of several hundred to
  over a thousand).

## [1.2.0] — 2026-11-09

More room for the document: the ribbon can auto-hide.

### Added
- **Ribbon auto-hide.** A small arrow at the right end of the tab row toggles
  the ribbon: arrow down = always shown, arrow up = auto-hide — the command
  row then only slides in (as an overlay, the document doesn't move) while
  the pointer is on the tabs or the ribbon, giving the document ~80 px more
  height. Remembered across starts; Ctrl+F1 toggles it as well.

## [1.1.1] — 2026-11-09

Faster, complete rendering of large CAD / scanned plans.

### Fixed — large CAD / scanned plans
- **Plans with huge scanned images rendered half black.** PDFium refuses to
  inflate more than 1 GiB from a single Flate stream, so the lower part of
  multi-gigapixel scans (often mistaken for DRM on signed plans) stayed black.
  Such images are now decoded once on open (streamed inflate + PNG unfilter,
  multi-threaded) into a downsampled preview proxy and a tiled full-resolution
  proxy; PDFium renders from those. Annotation appearances (stamps, signature
  widgets) are flattened into the full-resolution proxy so they still show.
  Saving still writes the original bytes.
- **Opening and zooming plans was very slow.** Whole-page renders of these
  plans took 2–3 s each (PDFium re-decodes the image every time); with the
  preview proxy they take ~60 ms. Deep zoom keeps a capped whole-page bitmap
  and renders only the visible window sharply (new `render_region` command),
  and zooming holds re-renders until the wheel settles.
- **Hand tool could not reach the left part of wide pages at high zoom.**
  The page list centred with `align-items: center`, which pushes overflow off
  the left edge where it can't be scrolled to; it now uses `safe center`.

## [1.1.0] — 2026-11-08

The v1.1 "Performance & Polish" milestone: a simpler, more intuitive UI, save
with unsaved-changes protection, and a broad bug-fix pass over the UI, the
Tauri backend and the PDF crates.

### Changed — simpler UI
- **Seven task-oriented tabs instead of nine.** Start (view tools), Kommentieren,
  Seiten (page grid: rotate / delete / extract / insert / merge / split),
  Bearbeiten (text, image, watermark, header/footer), Ausfüllen & Signieren
  (forms + signatures + digital ID), Konvertieren (Word/Excel/images/text/HTML,
  create PDF, PDF/A, OCR) and Schützen. Duplicated commands (OCR, Office
  export, extract, rotate, text box) now live in exactly one place, and every
  ribbon group carries a caption.
- **Status bar.** Status messages, page navigation and zoom (zoom steps,
  presets, fit width / fit page) moved into a bottom status bar; the go-to
  popup is replaced by the page box (Ctrl+G focuses it).
- **Welcome screen.** Without a document the window shows a large "PDF öffnen"
  button, the drag-and-drop hint, shortcuts to merge / images → PDF /
  Office → PDF and the recently opened files.
- Commands that need a document are greyed out until one is open; the
  Konvertieren tab no longer hides the document (batch PDF/A opens on demand).
- Delete mode removed: select pages in the Seiten grid and delete (with
  confirmation, undoable).
- Split got a real dialog ("every N pages" or page ranges, with a live
  preview) — the old `window.prompt` never worked inside the WebView.
- Page drag & drop in the Seiten grid shows a clear insertion bar, a ghost of
  the grabbed page and dashed outlines on the pages being moved; dropping a
  page onto itself no longer moves it to the end.
- **Restricted PDFs stay restricted.** Protecting with permissions but no owner
  password now uses a random owner password instead of the user password
  (which made every user an owner and voided the restrictions).

### Added
- **Save (Ctrl+S) and unsaved-changes protection.** "Speichern" writes back to
  the opened file (temp documents such as merge results ask for a location);
  a "•" in the title marks unsaved changes, and opening another file, changing
  the language or closing the window asks to save, discard or cancel.
- Escape closes the topmost dialog (else the search bar / presentation, else
  disarms the active tool); every dialog closes on a backdrop click.

### Fixed
- **Script injection from PDF content (security).** Annotation subtypes,
  signer names and verification details from a PDF were inserted as HTML with
  CSP disabled; they are now escaped / set as text.
- Pending redaction marks are discarded when pages change (delete, reorder,
  insert, undo) instead of blacking out the wrong page; the ✕ on a mark no
  longer removes a different mark.
- Page tools (markup, shapes, eraser, sign marks, hand) are mutually exclusive
  and disarmed when switching tabs; clicks inside a text box / note editor no
  longer start a new one.
- Radio-button groups: every option renders and can be selected.
- Form "next/previous field" works from the ribbon and waits for the target
  page to render; filling a field enables Undo.
- Late results (OCR, digital signing, redaction, text/link layers, thumbnails,
  comment lists) are dropped when the document changed meanwhile.
- Double clicks no longer sign / merge / convert / redact twice.
- Missing translations (e.g. the "Schutz anwenden" button showed its raw key)
  and ~150 hard-coded English status messages are now localized.
- Saving writes to a temp file and renames it over the target, so a failure
  mid-write can't destroy the original.

### Fixed — PDF processing (`pdf_mutate`, `pdf_sign`, `pdf_pdfium`, …)
- **Redaction removed content for real**: original images, XObjects, fonts and
  the page thumbnail of a redacted page were still in the file; shared content
  streams of other pages were blanked. Deleted / unextracted pages and
  sanitized metadata no longer linger in the saved PDF either.
- A second digital signature corrupted the first (ByteRange placeholder search
  hit the old signature); signing no longer drops inline AcroForm fields, and
  non-ASCII reason / name / location are written as proper PDF text.
- Watermark, header/footer and OCR no longer wipe fonts and images of pages
  that inherit `/Resources`; adding a text box no longer wipes form fields.
- Reorder / insert keep inherited MediaBox, Resources, CropBox and Rotate.
- Rotated pages: header/footer, watermarks, annotation positions (eraser,
  notes, XFDF) and region export now use the displayed orientation.
- Malformed PDFs: `/Parent` / `/Kids` cycles, bad ByteRanges and truncated DER
  no longer hang or crash; XFDF import keeps umlauts and imports squiggly.
- Case-insensitive search matches umlauts; permissions report the print and
  fill-forms bits correctly; a second image watermark keeps the first one;
  transparent PNG watermarks keep their alpha.
- Ghostscript (PDF/A, virtual printer) works with `%` in file names; temp
  files are cleaned up on errors; a document that fails to open is released.

### Added (earlier in this cycle)
- **Foxit-style ribbon redesign.** Three-tier chrome: a title bar with the app
  icon + a compact icon-only quick-access toolbar (open/save/print/undo/redo/
  page-nav), a flat text tab strip with an accent underline on the active tab,
  and a ribbon body of uniform icon-over-label command buttons. Closely-related
  actions are grouped into clean dropdowns (Markup shapes, Text options, Export,
  Create, Sign marks, page Rotate/Insert). Split the former combined `edit` tab
  into dedicated **Comment** and **View** tabs, mirroring Foxit's layout. The
  per-tab show/hide matrix was collapsed to one compact `:not()` rule per tab.
- **Squiggly (wavy) text markup.** A new text-markup annotation alongside
  highlight/underline/strikeout, drawn as a wavy underline appearance stream
  (`MarkupKind::Squiggly`, subtype `Squiggly`); the three markup tools are now
  individual ribbon buttons instead of a dropdown.
- **Fuller Edit tab.** "Text einfügen" (free text), "Text erkennen" (OCR) and a
  "Nach Office" (Word/Excel) dropdown are now surfaced on the Edit tab too,
  reusing the existing OCR/export handlers.
- **High-contrast theme + accessibility pass.** A new High-contrast theme
  (black/white with a yellow accent and solid borders) in Settings → Appearance,
  a visible keyboard focus outline everywhere (`:focus-visible`), `aria-label`s
  mirrored from tooltips onto icon-only buttons, and a `lang` attribute for
  assistive tech.
- **Default-zoom setting.** A new "Default zoom" dropdown (fit page / width /
  actual) in Settings → Appearance, persisted and applied to documents on open.
- **Render-cache budget setting.** Settings → Performance now exposes the
  render cache as a memory budget in MB (default 256, floor 16), persisted in
  `settings.json` and applied on startup.

### Changed
- **Text-markup annotations now carry an appearance stream.** Highlight,
  underline and strikeout each write an explicit `/AP /N` form instead of
  relying on the viewer to synthesise one, so they render identically across
  viewers and when printed or flattened. Highlights use the Multiply blend mode
  so the text underneath stays readable (a real-highlighter look) instead of a
  flat wash; underline/strikeout draw a clean per-line stroke at the baseline /
  mid-line.
- **Render cache is now byte-budgeted.** `pdf_cache` evicts by an approximate
  MB budget instead of a fixed entry count, a better proxy for actual memory
  given how much encoded page sizes vary.
- **Bounded render pool with viewport priority.** Page rendering now keeps up to
  three `render_page` calls in flight (nearest-to-viewport first) instead of
  rendering strictly one at a time, so a page encodes while the next
  rasterises. PDFium rasterisation stays serialised (it is not thread-safe); a
  render epoch drops superseded results so stale bitmaps never paint after a
  zoom/rotate.
- **Parallel OCR.** OCR now recognises pages across a bounded pool of Tesseract
  processes (up to 6, one per core) instead of one page at a time — a large
  speed-up on multi-page scans. Core budget is split between the pool and each
  process's OpenMP threads, so a single-page job still uses all cores. (Tesseract
  has no usable GPU path, so multithreading is the available lever.)
- **Page loading skeleton.** Never-rendered pages show a blank sheet with a soft
  shimmer instead of the old diagonal hatch.
- **Persistent thumbnail cache.** Thumbnails are cached on disk
  (`<app_cache>/thumbnails`) keyed by a document content hash, so the strip
  fills instantly when reopening a file in a later session. The cache is
  invalidated automatically when a document is edited and pruned to 200 MB on
  startup.
- **System tray + autostart.** A tray icon (Open / Quit) plus two Settings →
  System options: "keep running in the tray on close" (the window hides instead
  of quitting so the print-to-PDF spool watcher stays active) and "start at
  login".
- **Settings window redesigned.** A vertical navigation rail replaces the long
  stacked layout: each entry scrolls its section into view (with a scrollspy
  highlight) and horizontal scrolling is gone.
- **Relicensed to PolyForm Noncommercial 1.0.0** (source-available): free for
  noncommercial use, commercial license required for for-profit companies.
  Replaces the previous MIT/Apache-2.0 dual license.

## [1.0.1] — 2026-06-13

Bug fixes and small tools for the v1.0 OCR and annotation features.

### Fixed
- **OCR found no text with downloaded language packs.** TSV word boxes are
  now requested via `-c tessedit_create_tsv=1` instead of the `tsv`
  configfile. The configfile lives in `<tessdata>/configs/`, which a
  downloaded language-pack directory (passed as `--tessdata-dir`) does not
  have, so Tesseract silently fell back to plain-text output and the parser
  found zero words. Only affected downloaded languages (e.g. `deu`), not the
  bundled-system `eng`.
- **OCR text landed off-page on some PDFs (e.g. Canva exports).** Appended
  content (the OCR text layer and every overlay) is now isolated from the
  existing page content with `q`/`Q`. Content streams that leave a
  non-identity CTM active no longer drag the injected text far off-page —
  which had made it unsearchable (`FPDFText_GetBoundedText` over the page
  rect found nothing) and unselectable.
- **Selection/highlight boxes of tightly spaced words overlapped.** The text
  layer now scales each run's glyphs horizontally to its box width, so the
  invisible selection text no longer overflows into the neighbouring word.
- **Highlighting words produced doubled, darker overlapping marks.** Markup
  rectangles are merged per line before the annotation is created, yielding
  one continuous bar instead of overlapping per-word quads.

### Added
- **Eraser tool.** Click an annotation to delete it (Edit tab, next to the
  markup tools). Undo restores it.
- **Extract Selected** is now also available in the Organize ribbon, before
  the split tool.

## [1.0.0] — 2026-06-12

Milestone v1.0 "OCR & Scans": scanned documents become searchable.

### Added
- **OCR (Texterkennung).** New group in the Convert tab. Tesseract is
  driven as an external CLI (detected like Ghostscript: `TESSERACT` env
  var, PATH, Program Files, `%LOCALAPPDATA%\Programs` — UB-Mannheim
  build recommended, never bundled). Pages are rendered at 300 DPI,
  recognised words are injected as an **invisible text layer** (render
  mode 3, Helvetica/WinAnsi, `Tz`-scaled to the word boxes, /Rotate
  0/90/180/270 handled) — the page becomes searchable/extractable while
  the scan image stays untouched. Undo works like any other mutation.
- **Language packs.** OCR dialog lists 20 curated languages (plus
  everything the local Tesseract reports); missing packs are downloaded
  on first use from `tessdata_fast` into the app config dir and passed
  via `--tessdata-dir`. Combos like `deu+eng` work across system and
  downloaded packs. Selected language persists in the settings.
- **Image preprocessing.** Optional (on by default): contrast stretch
  (1–99 percentile), 3×3 median despeckle, and deskew (±5°, projection
  profile scoring on the Otsu-binarised image).
- **Batch OCR.** Pick multiple PDFs and an output folder; each file is
  OCRed (pages that already carry text are skipped) and written as
  `<name>_ocr.pdf`. Encrypted inputs are skipped.
- **Scan detection.** When an opened document's first pages contain no
  extractable text, a dismissible banner offers to run OCR directly.
- Progress events (`ocr-progress`) drive per-page/per-file status; new
  error markers `TESSERACT_MISSING` / `OCR_LANG_MISSING` map to
  localized messages (de/en fully covered).

### Tests
- `pdf_pdfium/tests/ocr_layer.rs`: injected layer is searchable,
  reports as hidden text, hit rectangles match the word boxes (±8 pt),
  rendering stays visually unchanged, rotated pages work.
- `desktop-tauri` `ocr::tests::tesseract_roundtrip`: end-to-end against
  a real Tesseract install (skips when absent).

## [0.9.5] — 2026-06-11

Rebrand: the app is now **Docura PDF**.

### Changed
- **Name.** Product, window/taskbar title, installer, uninstall entry,
  Start-menu shortcut, file-association ProgID (`DocuraPDF.pdf`) and the
  virtual printer (now "Docura PDF", output folder `Dokumente\Docura
  PDF`) all use the new name. App identifier changed to `com.docura.pdf`
  — settings, recents and saved signatures are migrated automatically
  from the old `com.rustpdf.app` config dir on first start.
- **Logo.** New violet Docura logo everywhere: exe/installer/file icons
  (rasterized from `CI/Logo.svg`, background stripped, multi-size .ico),
  title-bar glyph and the logo-with-wordmark as the viewer's empty state
  — both shipped as cropped vector SVGs. Generator:
  `cargo run -p pdf_mutate --example brand_icons`.

### Added
- **Docura theme.** Third theme in the logo's violet palette (alongside
  light and dark), selectable in the settings.

## [0.9.4] — 2026-06-11

### Fixed
- **Hatched placeholder flashing on zoom.** Changing zoom (or rotation)
  dropped every page bitmap and showed the diagonal-striped placeholder
  until the re-render landed. The stale bitmap now stays visible as a
  scaled preview (briefly soft, then sharp); the placeholder only appears
  for pages that were never rendered.

## [0.9.3] — 2026-06-11

### Fixed
- **Console window flashing on startup.** Every spawned console helper
  (the Ghostscript version probe runs on each app start; also soffice
  and the PowerShell calls of the virtual-printer setup) briefly opened
  a terminal window — very visible when opening a PDF via the file
  association. All child processes now start with CREATE_NO_WINDOW.

## [0.9.2] — 2026-06-11

### Added
- **PDF file association.** The installer now registers rustpdf as a PDF
  handler (ProgID + "open with" entry), so it can be picked under
  Windows' "Öffnen mit" and as the default app for .pdf. Double-clicking
  a PDF (or dragging one onto the exe) opens it directly: the CLI path
  argument is consumed by the frontend on startup.

### Changed
- Installer/window icon now ships the multi-resolution `icon.ico`.

## [0.9.1] — 2026-06-11

Milestone v0.9 completed (PDF → PowerPoint deliberately deferred).

### Added
- **Export as Word (.docx).** New `pdf_export` crate reconstructs text
  flow from the page layout — lines from vertical overlap, paragraphs
  from leading gaps, headings from size jumps — and writes a flowed
  document (page breaks between PDF pages). Meant for further editing,
  not layout fidelity.
- **Export as Excel (.xlsx).** One worksheet per page; lines become rows
  and columns are clustered from the x-start positions of the text runs
  (~10 pt tolerance). Numeric cells are written as numbers. Works for
  visually tabular PDFs; prose lands in column A.
- **Office → PDF.** Converts Word/Excel/PowerPoint/OpenDocument files via
  LibreOffice headless (`soffice --convert-to pdf`; found in Program
  Files or PATH) and opens the result directly in the app. Shows a
  localized hint when LibreOffice is not installed.

### Fixed
- **Word/Excel exports were rejected by Office for many real-world
  PDFs.** PDFium emits C0 control characters (e.g. U+0002) for glyphs
  without a Unicode mapping; they ended up unescaped in the OOXML and
  Word/Excel refused the file. The engine now strips them from text
  extraction, layout, char boxes and hidden-text scans (also cleaning up
  text selection), and `pdf_export` additionally sanitizes all run text
  (defense in depth). Verified via Word/Excel COM automation on a
  previously failing sample.

## [0.9.0] — 2026-06-11

Milestone v0.9 "Export & Konvertierung", first block. (Supersedes the
0.8.2 tag — same content, renumbered to match the roadmap milestone.)

### Added
- **Export pages as PNG/JPG.** Convert-tab dialog with format, resolution
  (96–600 DPI) and page scope (all / current / range); pages render via
  PDFium and land as `name_pNNN.png|jpg` in a chosen folder.
- **Export as plain text.** All pages via PDFium text extraction, blank
  line between pages, saved as UTF-8 `.txt`.
- **Export as simple HTML.** One paragraph per text line, pages as
  `<section>` separated by `<hr>` — meant for copy-paste, not layout
  fidelity.
- **Images → PDF.** Pick multiple PNG/JPG/BMP/WebP files and get a new
  PDF with one page per image (page size = pixel size at 72 dpi). JPEGs
  are embedded as-is (no recompression), other formats as lossless
  Flate-compressed RGB. The result opens directly in the app, like a
  merge result. E2E-tested: opens in PDFium, page sizes and rendered
  pixel colors match the inputs.

## [0.8.1] — 2026-06-11

### Changed
- **Integrated title bar.** Native window decorations are off; the ribbon's
  tab row now doubles as the title bar — app icon and tabs on the left, a
  draggable area with the current document name in the middle, and themed
  minimize/maximize/close buttons on the right (close hovers red, the
  middle icon switches between maximize and restore). Drag to move,
  double-click to maximize, taskbar/alt-tab title stays in sync. Saves a
  full bar of vertical space and follows the light/dark theme.

## [0.8.0] — 2026-06-11

Completes milestone v0.8 "Sicherheit & Redaktion": redaction, metadata
sanitising, hidden-content discovery and pattern redaction (the password
protection block shipped earlier with 0.7.1).

### Added
- **Redaction (Schwärzen).** New tool in the Protect tab: drag boxes over
  content, review/remove the pending marks (✕ on each box), then apply with
  a confirmation. Affected pages are rasterised at ~200 DPI with the regions
  blacked out in pixel data and the page content replaced by that bitmap —
  original text, vectors, images and the page's annotations are removed from
  the file, not merely covered (verified end-to-end: the secret string is
  absent from the raw bytes and from text extraction). Trade-off: redacted
  pages become images (no selectable text); byte-level undo still works
  until the file is saved.
- **Clean metadata.** One click in the Protect tab strips the /Info
  dictionary, XMP /Metadata streams (catalog and pages) and private
  /PieceInfo data.
- **Find hidden content.** New scan in the Protect tab reports content a
  reader doesn't (obviously) see: optional-content layers with their
  default visibility (hidden layers ship content that isn't displayed),
  all comments/annotations (links, popups and form widgets excluded), and
  invisible text — characters drawn with text rendering mode 3, detected
  via PDFium's per-character render mode and grouped into snippets.
  Read-only report dialog; nothing is modified.
- **Pattern redaction.** Regex search over the page text marks every match
  as a pending redaction box (one per matched line, mapped via per-character
  bounding boxes). Presets for e-mail addresses and phone numbers plus a
  custom-regex field; matches feed into the normal redaction flow —
  review the marks, then apply.
- Dev utilities: `cargo run -p pdf_mutate --example make_big` (generate a
  many-page text PDF) and `cargo run -p pdf_pdfium --example bench_text`
  (time open/render/text-layout per page).

## [0.7.3] — 2026-06-10

### Added
- **Interactive sticky-note popups.** Note icons on the page are now
  clickable: hovering previews the note in its yellow sticky look, a click
  pins it open, a second click closes it. Popups flip to the left near the
  page edge and track zoom/rotation (new per-page note layer).

### Changed
- **Lucide icon set.** All ~75 toolbar/panel buttons switched from
  emoji/unicode glyphs to Lucide SVG icons (ISC license, tree-shaken,
  `stroke: currentColor` so they follow the light/dark theme). Covers the
  ribbon (all tabs), comment panel, merge/convert bars, sign marks and the
  settings gear; duplicate emoji inside i18n button labels removed; the
  comment list's annotation-type icons use Lucide too.
- **Sidebar tabs are icons.** "Miniaturen / Gliederung / Dateien" no longer
  overflow the 200 px sidebar — the tabs show grid / tree / paperclip icons
  with the localized name as tooltip.
- Sticky-note editor restyled onto shared CSS classes and localized
  (German/English) instead of hardcoded English strings.

## [0.7.2] — 2026-06-10

### Added
- **Themed Windows title bar.** The native title bar follows the app theme
  (DWM caption/text color + dark-mode hint, Windows 11+); applied on startup
  and on every theme switch.
- Dev utility `cargo run -p pdf_mutate --example make_encrypted` — generates
  AES-256-protected sample PDFs (password, optional owner password, page
  count) for manual testing.

### Fixed
- **Permissions of AES-256-protected PDFs read as "all denied".**
  pdfium-render's permission helpers fail for security handler revisions 5/6,
  so every flag read as `false` — and a save would have re-encrypted the file
  with everything denied. Permissions are now read from the raw `/P` bits via
  `FPDF_GetDocPermissions`; the document properties dialog also shows the
  correct handler revision ("Standard (rev 6, AES-256)").

## [0.7.1] — 2026-06-10

Start of milestone v0.8 — "Sicherheit & Redaktion": password protection
(open, protect, permissions). Redaction and sanitization follow in a later
release.

### Added
- **Open password-protected PDFs.** PDFium opens the file with the user or
  owner password; a proper password modal replaces the previous
  `window.prompt()` call, which WebView2 does not support — password entry
  was effectively broken before. Up to 3 attempts, localized messages.
- **Protect tab.** New ribbon tab with a protect dialog: open password
  (user), permissions password (owner), and permission switches for
  printing, modification, copying and annotating. AES-256 (V5/R6) via a new
  `pdf_mutate::encryption` module; protection is applied when the file is
  saved (the dialog chains straight into Save As). "Remove protection"
  un-sets it the same way.
- **Decrypt-at-open / re-encrypt-at-save architecture.** Protected documents
  are flattened to a plaintext working copy on open (raw `FPDF_SaveAsCopy`
  with `FPDF_REMOVE_SECURITY`; pdfium-render's safe wrapper hardcodes
  `flags = 0`), so rendering, all lopdf mutations, undo/redo and forms work
  unchanged; `save_pdf_as` re-applies the tracked protection settings
  (`AppState.doc_crypto`). Permissions of the original file are preserved.
- **Encrypted-input guard.** Merge and insert-pages reject password-protected
  input files with a clear localized message instead of silently producing a
  broken document (lopdf cannot parse encrypted files).
- E2E test `pdf_pdfium/tests/encryption_roundtrip.rs`: lopdf-encrypt →
  pdfium-open (wrong/user/owner password) → flatten → text extraction +
  lopdf mutation on the plaintext copy.

### Changed
- Document properties of a protected document now report the tracked
  protection settings ("AES-256 (applied on save)") instead of pdfium's view
  of the decrypted in-memory copy, which would claim "Unprotected".
- Opening a protected document shows a 🔒 status note; PDF/A export notes
  that PDF/A forbids encryption (protection is not applied there).
- Digital signing is blocked while password protection is active
  (re-encrypting on save would invalidate the signature's `/ByteRange`);
  the UI points to the Protect tab.

### Known limitations
- Signature verification on documents that were signed *and* encrypted
  reports invalid — the flattened working copy no longer matches the signed
  bytes.
- Owner-only-restricted files (no open password) are re-encrypted on save
  with an empty user password and their original permission bits.

## [0.7.0] — 2026-06-09

Milestone v0.7 — "Fill & Sign". Visual filling/signing plus cryptographic
PAdES digital signatures, a Foxit-style UI redesign, theming, German/English
localization, and native printing.

### Added
- **Forms tab.** Dedicated ribbon tab for AcroForm filling: field navigation
  (previous/next), required-field validation, reset, a field-highlight toggle,
  and a live field counter. (The backend form-fill from v0.6 is unchanged.)
- **Sign tab — visual Fill & Sign.** Draw / type / import a reusable
  signature and initials (stored as PNG under the app config dir); click-to-
  place check / cross / dot / date / text marks. Reuses the existing
  annotation writers (ink / shape / freetext / stamp).
- **Transparent stamps.** `add_stamp` now preserves an image's alpha channel
  via an `/SMask` soft mask, so drawn signatures keep their transparency
  instead of painting an opaque white box. Opaque images still use JPEG.
- **Digital signatures (PAdES).** New `pdf_sign` crate (pure RustCrypto):
  - PAdES-B-B detached CMS `SignedData` with the ESS signing-certificate-v2
    signed attribute; signing key from a **PKCS#12** `.pfx` (PBES2) or the
    **Windows certificate store** (CNG / `NCryptSignHash`).
  - Signing is an **incremental PDF update**, so any pre-existing signature
    stays valid.
  - **RFC 3161 timestamp** support upgrades signatures to PAdES-B-T.
  - **Verification**: recomputes the `/ByteRange` digest, verifies the CMS
    signature and signer certificate, and reports validity, coverage, signer
    CN and timestamp presence.
  - Tauri commands `sign_pdf_pkcs12`, `sign_pdf_windows_cert`,
    `list_windows_certificates`, `verify_signatures`, plus a Sign-tab signing
    modal and verification panel.
- **Theme switch.** Light / dark interface toggle in Settings (persisted),
  with light as the default.
- **Localization (i18n).** German (default) and English, switchable in
  Settings; the entire UI chrome and the new feature strings are translated.

### Changed
- **Foxit-style UI redesign.** The interface moved to a light Office-ribbon
  look (CSS variables, light ribbon, blue accent, dark page canvas); the dark
  theme is now an opt-in `body.theme-dark` variable override.
- **Printing opens the native Windows print dialog.** `print_document` now
  shows `PrintDlgW` and rasterises each page onto the chosen printer's device
  context (`StretchDIBits`) instead of silently spooling the PDF to the
  default printer. New engine method `PdfEngine::print_with_dialog`.
- Workspace version bumped to 0.7.0.

### Notes
- PKCS#12 import supports PBES2 (AES/3DES) only; legacy RC2-encrypted `.pfx`
  files must be re-exported with `-keypbe AES-256-CBC -certpbe AES-256-CBC`.
- The Windows-cert-store signer and native printing compile cleanly but were
  not runtime-verified in CI; digital signatures were cross-checked with
  OpenSSL but should also be validated in Adobe Reader / poppler `pdfsig`.

## [0.6.2] — 2026-05-17

### Changed
- **UI refactor.** Split `apps/desktop-tauri/ui/src/main.ts` (≈4700 LOC
  monolith) into 10 cohesive modules: `types`, `template`, `state`, `dom`,
  `viewer`, `doc`, `edit`, `annot`, `chrome`, `main`. Shared state is a single
  object; cross-module hooks (annotations / form refresh / form-field render)
  go through a callback registry to keep imports acyclic. Behaviour
  preserved end-to-end.
- **FreeText annotation.** Backend `FreeTextAnnotation` gains `bg_color`
  (RGBA — alpha 0 = transparent), `font_family` (currently "Helv", typed
  open for future fonts), and `rotation_quadrant` (0/1/2/3). Default
  background is white opaque, default text colour black; the previous debug
  yellow fill is gone.
- **Text tool moved out of the Draw group.** Edit ribbon now has its own
  *Text* section with foreground / background colour pickers, a transparent
  toggle, font dropdown, and font size input.

### Fixed
- FreeText annotations now render correctly: the appearance rectangle is
  read from the in-DOM editor *before* removing it. Previously
  `getBoundingClientRect` on a just-detached textarea collapsed to 0×0 and
  the annotation landed off-page with zero size.
- FreeText reads upright in rotated viewer modes. The appearance stream now
  selects a text matrix and line-advance vector per `rotation_quadrant`, so
  text and multi-line layout follow the user's view orientation.

## [0.6.1] — 2026-05-17

### Changed
- Synchronised the workspace `Cargo.toml` and `tauri.conf.json` to `0.6.1`.
  Both manifests had been left at `0.4.0` while the release tags advanced
  through `0.5.x` and `0.6.x`.

## [0.6.0] — Milestone: Forms

### Added
- AcroForm field detection and inline HTML rendering (text, checkbox,
  radio, combobox, listbox, push button, signature placeholder).
- Form field editing round-trips through the backend (`list_form_fields`,
  `set_form_field`).
- Form reset (`reset_form`).
- Required-field validation with on-page highlighting of missing fields.
- Signature field placeholders (visual only — cryptography not yet wired).

### Notes
- Field-level JS calculations are still open (see roadmap; planned via
  `boa` for v0.7-era work).

## [0.5.2] / [0.5.1] / [0.5.0] — Milestone: Annotation

### Added
- Text markup: highlight, underline, strikeout, with colour picker.
- Shape annotations: rectangle, circle, line, arrow, free-hand ink.
- Free-text annotation (drag a rectangle, type, commit).
- Sticky notes (click on the page, type a comment).
- Stamp annotation (pick an image, drag a rectangle to place it).
- Region extract (drag a rectangle, save as a new single-page PDF).
- Comment panel with per-kind / per-author / has-content filters.
- XFDF export and import (hand-rolled writer + parser).
- Print / no-print flag per annotation.
- `pdf_mutate::annotations` module backed by `lopdf` for all writes.

## [0.4] — Milestone: Export & Virtual Printer

### Added
- Save as PDF/A-1b/2b/3b/4 via Ghostscript `pdfwrite` pipeline.
- Ghostscript auto-detection (registry + PATH search) with install link.
- Settings overlay (PDF/A default level, Ghostscript status, virtual
  printer status).
- Windows virtual printer named **rustpdf**:
  - Uses the Microsoft PS Class Driver from DriverStore (pnputil fallback).
  - Watches a spool folder under `%ProgramData%\rustpdf\spool` with notify.
  - Converts incoming PS jobs to PDF via Ghostscript.
  - Auto-opens the produced PDF in the running rustpdf window (Tauri
    event).
  - ACLs set on the spool folder (SYSTEM Full + Authenticated Users
    Modify).
- NSIS installer with optional printer-driver setup and a Ghostscript
  install hint. Bundles `pdfium.dll` as a resource for offline install.
- Batch PDF → PDF/A converter pane (multi-file in, output folder out).

## [0.3.x] — Milestone: Organisation

### Added
- Delete pages, extract pages, rotate (persistent), reorder by drag.
- Insert pages from another PDF (before / after / end).
- Merge multiple PDFs into a new document (Organize subview).
- Split a PDF by page-range spec.
- Save / Save As.
- Undo / Redo stack scoped per document.
- Text watermark (font, rotation, opacity, gray).
- Image watermark (scale, opacity, anchor, margin).
- Header / footer with `{page}` and `{total}` tokens, configurable
  font/margin/first-page/gray.
- `pdf_mutate` crate introduced as the structural mutation backend on top
  of `lopdf`. Reserved for organise operations and overlay drawing;
  PDFium stays read-only for content.

## [0.2.x] — Milestone: Navigation & Comfort

### Added
- Continuous scroll mode (virtualised), double-page spread, single-page.
- Goto-page popup (Ctrl+G).
- Per-page and document-wide rotate (display only at this stage).
- History back/forward via internal links.
- Clickable links: internal page targets + external URLs via opener
  plugin.
- Attachments panel + save to disk.
- Fullscreen (F11) and presentation (F5) modes.
- Native Windows print dialog (`print_document`).
- Dark / invert mode for the page bitmap.
- Document properties dialog (metadata + permissions).

## [0.1] — Milestone: Reader MVP

### Added
- Open PDF via dialog and the FS plugin.
- Page rendering as raster image with zoom (Ctrl+Wheel, buttons, preset
  dropdown).
- Page navigation: wheel, arrow / PgUp / PgDn, page-number input.
- Fit-to-width / fit-to-page modes.
- Text search on the current page and across the whole document with
  per-hit highlighting and navigation.
- Text selection and copy (selection layer on top of the bitmap).
- Thumbnail sidebar with click-to-navigate.
- Outline / bookmarks sidebar (TOC).
- Asynchronous render pool — no UI freeze on heavy pages.
- LRU page cache keyed by `(doc, page, zoom, rotation)`.
- Recent files list.
- Drag & drop a PDF onto the window.
- Keyboard shortcuts: Ctrl+O, Ctrl+F, Ctrl+±/0, Ctrl+G.

[0.6.2]: https://github.com/InfinityRed-Code/rustpdf/commit/42c4689
[0.6.1]: https://github.com/InfinityRed-Code/rustpdf/commit/869a5b6
[0.6.0]: https://github.com/InfinityRed-Code/rustpdf/commit/12fc51d
[0.5.2]: https://github.com/InfinityRed-Code/rustpdf/commit/96f3244
[0.5.1]: https://github.com/InfinityRed-Code/rustpdf/commit/aabdb00
[0.5.0]: https://github.com/InfinityRed-Code/rustpdf/commit/3f8693d
[0.4]: https://github.com/InfinityRed-Code/rustpdf/commit/dc1bf9a
[0.3.x]: https://github.com/InfinityRed-Code/rustpdf/commit/262e660
[0.2.x]: https://github.com/InfinityRed-Code/rustpdf/commit/a66d872
[0.1]: https://github.com/InfinityRed-Code/rustpdf/commit/c9809ae
