// Form designer (#74): create form fields on the page, select, move and
// resize them, and edit their properties.
//
// While the designer is on, the fill-in overlays are hidden and every field
// shows as a box with its name. A press on a box selects it (Shift adds),
// a drag moves the selection, the handles of a single selected box resize
// it; with a field tool armed, a drag on the page draws a new field (a
// click makes one of the default size). Every change goes to the backend
// as one undo step and comes back with the document snapshot.
//
// Geometry and naming live in formdesign-geom.ts (no DOM, unit-tested).

import { invoke } from "@tauri-apps/api/core";
import type { DocSnapshot, FieldActionKind, FieldDesign, FormFieldInfo, FormFieldKind, RectPt, Slot } from "./types";
import { checkForm, type Finding } from "./formdesign-check";
import { state, callbacks } from "./state";
import { t } from "./i18n";
import { setStatus } from "./dom";
import { applyDocSnapshot } from "./doc";
import { effectiveRotation } from "./viewer";
import { fieldBoxPercent, shownRect } from "./form-geom";
import {
  HANDLES, alignBoxes, boxesIn, defaultDesign, distributeBoxes, fieldTabOrder, moveBoxes, nameProblem, newFieldBox, pageRect, resizeBox, sameSize,
  shownPage, snapMove, tabSort, uniqueName, type Align,
  type Box, type Handle,
} from "./formdesign-geom";
import { disarmAllTools, findSlotFromTarget } from "./annot";
import { allowScripts } from "./formscripts";
import {
  buildCalc, buildFormat, buildValidate, calcInputs, calcOrder, formulaScript, parseCalc, parseFormat, parseValidate, renameInCalc,
  type CalcFunction, type CalcSpec, type FormatSpec, type ValidateSpec,
} from "./formdesign-scripts";
import { buildRules, COUNTER, OPS_WITH_VALUE, parseRules, pruneRules, renameInRules, type Rule, type RuleAction, type RuleCond, type RuleOp } from "./formdesign-rules";

/** A pointer movement below this many CSS pixels is a click, not a drag. */
const DRAG_SLOP = 3;
/** Points per millimetre. */
const MM = 72 / 25.4;
/** Grid step in points (2.5 mm); every second line is drawn. */
const GRID = 2.5 * MM;
const GRID_KEY = "docura-fd-grid";

type Drag =
  | { mode: "create"; page: number; kind: FormFieldKind; start: { x: number; y: number }; el: HTMLElement }
  | { mode: "move"; page: number; keys: string[]; boxes: Box[]; start: { x: number; y: number }; px: { x: number; y: number }; moved: boolean; now: Box[] }
  | { mode: "band"; page: number; start: { x: number; y: number }; el: HTMLElement; add: boolean }
  | { mode: "resize"; page: number; key: string; box: Box; handle: Handle; start: { x: number; y: number }; now: Box };

type Suggestion = { page: number; kind: FormFieldKind; rect: RectPt; name: string };

const fd = {
  on: false,
  tool: null as FormFieldKind | null,
  /** Selected widgets, as `page:annot_index`. */
  selected: new Set<string>(),
  drag: null as Drag | null,
  /** Name of a field just created: selected once it shows up. */
  selectByName: null as string | null,
  /** Names to select once the fields have been read again (their places
   * in the page change with the tab order; several are pasted at once). */
  selectNames: null as { names: Set<string>; before: FormFieldInfo[] } | null,
  /** Fields catch on a grid while they are moved. */
  grid: localStorage.getItem(GRID_KEY) === "1",
  /** The tab order is shown and edited instead of the properties. */
  tabView: false,
  /** Setting the tab order by clicking: the next place per page. */
  pick: null as Map<number, number> | null,
  /** The check report is shown instead of the properties. */
  checkView: false,
  /** Places that look like fields, offered on the page. */
  suggestions: [] as Suggestion[],
  /** The rules of the form, and the field list they were read for. */
  rules: [] as Rule[],
  rulesFor: null as FormFieldInfo[] | null,
  busy: false,
};

const keyOf = (f: FormFieldInfo) => `${f.page}:${f.annot_index ?? 0}`;

function fieldByKey(key: string): FormFieldInfo | undefined {
  return state.formFields.find((f) => keyOf(f) === key);
}

function selectedFields(): FormFieldInfo[] {
  return state.formFields.filter((f) => fd.selected.has(keyOf(f)));
}

/** The field as the designer describes it; fields the backend could not
 * read in full fall back to what the list of fields says. */
function designOf(f: FormFieldInfo): FieldDesign {
  if (f.design) return f.design;
  const d = defaultDesign(f.kind, f.id);
  d.readonly = f.readonly;
  d.required = f.required;
  d.value = f.value ?? "";
  return d;
}

export function formDesignOn(): boolean {
  return fd.on;
}

// ---------- Geometry on a slot ----------

function pageOf(idx: number) {
  const sz = state.pageSizes[idx];
  return sz ? { sz, rot: effectiveRotation(idx), shown: shownPage(effectiveRotation(idx), sz) } : null;
}

/** The pointer in points of the shown page of `slot`. */
function pointerPt(slot: Slot, idx: number, ev: PointerEvent): { x: number; y: number } | null {
  const p = pageOf(idx);
  const bb = slot.wrap.getBoundingClientRect();
  if (!p || bb.width <= 0 || bb.height <= 0) return null;
  return { x: ((ev.clientX - bb.left) / bb.width) * p.shown.w, y: ((ev.clientY - bb.top) / bb.height) * p.shown.h };
}

function boxOf(f: FormFieldInfo): Box | null {
  const p = pageOf(f.page);
  if (!p) return null;
  const s = shownRect(f.rect_pt, p.rot, p.sz);
  return { x: s.x, y: s.y, w: s.w, h: s.h };
}

function placeBox(el: HTMLElement, b: Box, shown: { w: number; h: number }) {
  const pc = fieldBoxPercent({ ...b, pageW: shown.w, pageH: shown.h });
  el.style.left = `${pc.left}%`;
  el.style.top = `${pc.top}%`;
  el.style.width = `${pc.width}%`;
  el.style.height = `${pc.height}%`;
}

// ---------- Rendering ----------

function layerOf(slot: Slot, create: boolean): HTMLElement | null {
  let layer = slot.wrap.querySelector<HTMLElement>(":scope > .fdLayer");
  if (!layer && create) {
    layer = document.createElement("div");
    layer.className = "fdLayer";
    slot.wrap.appendChild(layer);
  }
  return layer;
}

function renderDesignFor(pageIdx: number) {
  const slot = state.slots[pageIdx];
  if (!slot) return;
  const p = pageOf(pageIdx);
  if (!fd.on || !p) {
    layerOf(slot, false)?.remove();
    return;
  }
  const layer = layerOf(slot, true)!;
  layer.replaceChildren();
  layer.style.setProperty("--gx", `${((GRID * 2) / p.shown.w) * 100}%`);
  layer.style.setProperty("--gy", `${((GRID * 2) / p.shown.h) * 100}%`);
  const single = fd.selected.size === 1;
  const places = fd.tabView ? new Map(tabOrdered(pageIdx).map((f, i) => [keyOf(f), i + 1])) : null;
  for (const f of state.formFieldsByPage.get(pageIdx) ?? []) {
    const b = boxOf(f);
    if (!b || b.w <= 0 || b.h <= 0) continue;
    const key = keyOf(f);
    const d = designOf(f);
    const el = document.createElement("div");
    el.className = `fdBox fd-${f.kind}`;
    el.dataset.key = key;
    el.title = `${t(`fd.kind.${f.kind}`)}: ${f.id}`;
    if (d.readonly) el.classList.add("locked");
    if (d.required) el.classList.add("required");
    if (d.visibility === "hidden" || d.visibility === "print_only") el.classList.add("hiddenField");
    const label = document.createElement("span");
    label.className = "fdName";
    label.textContent = f.id;
    el.appendChild(label);
    if (places?.has(key)) {
      const no = document.createElement("span");
      no.className = "fdTabNo";
      no.textContent = String(places.get(key));
      el.appendChild(no);
    }
    if (fd.selected.has(key)) {
      el.classList.add("selected");
      if (single) {
        for (const h of HANDLES) {
          const grip = document.createElement("span");
          grip.className = `fdHandle fd-h-${h}`;
          grip.dataset.handle = h;
          el.appendChild(grip);
        }
      }
    }
    placeBox(el, b, p.shown);
    layer.appendChild(el);
  }
  fd.suggestions.forEach((s, i) => {
    if (s.page !== pageIdx) return;
    const r = shownRect(s.rect, p.rot, p.sz);
    const el = document.createElement("div");
    el.className = "fdGhost";
    el.dataset.suggestion = String(i);
    el.title = `${t(`fd.kind.${s.kind}`)}${s.name ? `: ${s.name}` : ""}`;
    placeBox(el, { x: r.x, y: r.y, w: r.w, h: r.h }, p.shown);
    layer.appendChild(el);
  });
}

/** Looks for places on the current page that could be fields. */
async function detectFields() {
  if (!state.currentDoc || fd.busy) return;
  const page = state.currentPage;
  try {
    const found = await invoke<{ kind: FormFieldKind; rect: RectPt; name: string }[]>("detect_form_fields", { document: state.currentDoc, page });
    fd.suggestions = [...fd.suggestions.filter((s) => s.page !== page), ...found.map((s) => ({ ...s, page }))];
    fd.checkView = false;
    fd.tabView = false;
    setStatus(found.length ? t("fd.sug.found", { n: found.length, page: page + 1 }) : t("fd.sug.nothing"));
  } catch (e) {
    setStatus(t("fd.error", { e: String(e) }));
  }
  renderAll();
}

/** Makes fields of suggestions. The page already draws their frames, so
 * the fields come without border and background. */
async function acceptSuggestions(list: Suggestion[]) {
  if (!list.length) return;
  const taken = state.formFields.map((f) => f.id);
  const fields = list.map((s) => {
    const base = s.name && !nameProblem(s.name) ? s.name : "";
    let name = base && !taken.includes(base) ? base : "";
    for (let n = 2; base && !name; n++) if (!taken.includes(`${base} ${n}`)) name = `${base} ${n}`;
    name ||= uniqueName(t(`fd.base.${s.kind}`), taken);
    taken.push(name);
    const design = { ...defaultDesign(s.kind, name), border_color: null, fill_color: null, tooltip: base };
    if (s.kind === "text" && s.rect.y1 - s.rect.y0 > 36) design.multiline = true;
    return { page: s.page, rect: s.rect, design };
  });
  const left = fd.suggestions.filter((s) => !list.includes(s));
  if (await commit("add_form_fields", { fields })) {
    fd.suggestions = left;
    setStatus(t("fd.sug.added", { n: fields.length }));
    renderAll();
  }
}

function suggestionSection(): HTMLElement {
  const note = document.createElement("p");
  note.className = "fdNote";
  note.textContent = t("fd.sug.hint");
  return section(t("fd.sec.suggest", { n: fd.suggestions.length }), [
    note,
    button(t("fd.sug.all"), "", () => void acceptSuggestions([...fd.suggestions]), "fdWide"),
    button(t("fd.sug.none"), "", () => { fd.suggestions = []; renderAll(); }, "fdWide"),
  ]);
}

/** The check report: what is wrong with the form, a line per finding. */
function checkPanel(): HTMLElement[] {
  const findings: Finding[] = checkForm(state.formFields, fd.rules, (page) => pageOf(page)?.shown ?? null, { calcInputs, calcOrder, parseCalc });
  const summary = document.createElement("p");
  summary.className = "fdNote";
  const errors = findings.filter((f) => f.level === "error").length;
  summary.textContent = findings.length ? t("fd.chk.count", { errors, warnings: findings.length - errors }) : t("fd.chk.ok");
  const rows = findings.map((f) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = `fdFinding ${f.level}`;
    const mark = document.createElement("b");
    mark.textContent = f.level === "error" ? "✕" : "!";
    const text = document.createElement("span");
    text.textContent = t(`fd.chk.${f.code}`, { names: f.names.join(", "), detail: f.detail });
    b.append(mark, text);
    b.addEventListener("click", () => {
      fd.selected = new Set(f.keys);
      const first = fieldByKey(f.keys[0]);
      if (first) state.slots[first.page]?.wrap.scrollIntoView({ block: "nearest" });
      renderAll();
    });
    return b;
  });
  return [section(t("fd.sec.report"), [summary, ...rows])];
}

function renderAll() {
  for (let i = 0; i < state.slots.length; i++) renderDesignFor(i);
  renderPanel();
  syncToolbar();
}

function syncToolbar() {
  document.querySelectorAll<HTMLButtonElement>(".fdTool").forEach((b) => {
    b.classList.toggle("active", fd.on && b.dataset.kind === fd.tool);
    b.disabled = !fd.on || !state.currentDoc;
  });
  const del = document.getElementById("fdDeleteBtn") as HTMLButtonElement | null;
  if (del) del.disabled = !fd.on || fd.selected.size === 0;
  document.body.classList.toggle("formDesign", fd.on);
  document.body.classList.toggle("formDesignTool", fd.on && fd.tool !== null);
  document.body.classList.toggle("formDesignGrid", fd.on && fd.grid);
  document.body.classList.toggle("formDesignPick", fd.on && fd.pick !== null);
  document.getElementById("fdGridBtn")?.classList.toggle("active", fd.grid);
  document.getElementById("fdTabBtn")?.classList.toggle("active", fd.on && fd.tabView);
  document.getElementById("fdCheckBtn")?.classList.toggle("active", fd.on && fd.checkView);
  for (const id of ["fdGridBtn", "fdTabBtn", "fdCheckBtn", "fdDetectBtn"]) {
    const b = document.getElementById(id) as HTMLButtonElement | null;
    if (b) b.disabled = !fd.on;
  }
  const all = document.getElementById("fdAllPagesBtn") as HTMLButtonElement | null;
  if (all) all.disabled = !fd.on || fd.selected.size === 0;
  // Arranging needs two fields on a page, distributing three.
  const most = Math.max(0, ...[...groupByPage(selectedFields()).values()].map((l) => l.length));
  document.querySelectorAll<HTMLButtonElement>(".fdArr").forEach((b) => {
    b.disabled = !fd.on || most < (b.dataset.arr?.startsWith("dist") ? 3 : 2);
  });
}

/** While a field is dragged, the page image still shows it where it was.
 * The box takes a picture of the field along, and a patch in the colour of
 * the page next to the field covers the old place, so the field is seen
 * moving and not only its frame. */
function liftField(slot: Slot, el: HTMLElement, b: Box, shown: { w: number; h: number }, withPicture: boolean) {
  if (el.classList.contains("lifted")) return;
  el.classList.add("lifted");
  const img = slot.img;
  const layer = layerOf(slot, true)!;
  const patch = document.createElement("div");
  patch.className = "fdPatch";
  placeBox(patch, b, shown);
  layer.prepend(patch);
  if (!img.naturalWidth || !img.naturalHeight) return;
  try {
    const sx = img.naturalWidth / shown.w, sy = img.naturalHeight / shown.h;
    const w = Math.max(Math.round(b.w * sx), 1), h = Math.max(Math.round(b.h * sy), 1);
    const c = document.createElement("canvas");
    c.width = w + 4;
    c.height = h + 4;
    const ctx = c.getContext("2d", { willReadFrequently: true })!;
    // Two pixels of the page around the field, for the colour of the patch.
    ctx.drawImage(img, Math.round(b.x * sx) - 2, Math.round(b.y * sy) - 2, w + 4, h + 4, 0, 0, w + 4, h + 4);
    const px = ctx.getImageData(0, 0, 1, 1).data;
    if (px[3] > 0) patch.style.background = `rgb(${px[0]}, ${px[1]}, ${px[2]})`;
    if (withPicture) {
      const pic = document.createElement("canvas");
      pic.width = w;
      pic.height = h;
      pic.getContext("2d")!.drawImage(c, 2, 2, w, h, 0, 0, w, h);
      el.style.backgroundImage = `url(${pic.toDataURL()})`;
    }
  } catch {
    // No picture: the frame alone moves, as before.
  }
}

// ---------- Backend ----------

/** Runs one change of the designer and shows the document it gives back. */
async function commit(cmd: string, args: Record<string, unknown>): Promise<boolean> {
  if (!state.currentDoc || fd.busy) return false;
  fd.busy = true;
  try {
    const snap = await invoke<DocSnapshot>(cmd, { document: state.currentDoc, ...args });
    applyDocSnapshot(snap);
    return true;
  } catch (e) {
    setStatus(t("fd.error", { e: String(e) }));
    // The boxes may show a drag that did not happen.
    renderAll();
    return false;
  } finally {
    fd.busy = false;
  }
}

function edit(f: FormFieldInfo, design: FieldDesign, box?: Box) {
  const p = pageOf(f.page);
  return {
    page: f.page,
    annot_index: f.annot_index ?? 0,
    rect: box && p ? pageRect(box, p.rot, p.sz) : null,
    design,
  };
}

async function createField(kind: FormFieldKind, page: number, box: Box) {
  const p = pageOf(page);
  if (!p) return;
  const name = uniqueName(t(`fd.base.${kind}`), state.formFields.map((f) => f.id));
  const design = defaultDesign(kind, name);
  if (kind === "pushbutton") design.caption = t("fd.kind.pushbutton");
  fd.selectByName = name;
  fd.selected.clear();
  if (await commit("add_form_field", { page, rect: pageRect(box, p.rot, p.sz), design })) {
    setStatus(t("fd.added", { name }));
  } else {
    fd.selectByName = null;
  }
}

async function updateDesign(change: (d: FieldDesign) => void) {
  const fields = selectedFields();
  if (!fields.length) return;
  const edits = fields.map((f) => {
    const d = structuredClone(designOf(f));
    change(d);
    return edit(f, d);
  });
  await commit("update_form_fields", { edits });
}

async function deleteSelected() {
  const fields = selectedFields();
  if (!fields.length) return;
  const refs = fields.map((f) => ({ page: f.page, annot_index: f.annot_index ?? 0 }));
  fd.selected.clear();
  if (await commit("delete_form_fields", { fields: refs })) setStatus(t("fd.deleted", { n: refs.length }));
}

async function duplicateSelected() {
  const fields = selectedFields();
  if (fields.length !== 1) return;
  const f = fields[0];
  const p = pageOf(f.page);
  const b = boxOf(f);
  if (!p || !b) return;
  const d = structuredClone(designOf(f));
  // A radio button stays in its group; anything else needs a name of its own.
  if (f.kind === "radio") d.export_value = "";
  else d.name = uniqueName(f.id.replace(/\d+$/, "") || t(`fd.base.${f.kind}`), state.formFields.map((x) => x.id));
  d.checked = false;
  const [moved] = moveBoxes([b], 12, 12, p.shown);
  fd.selectByName = f.kind === "radio" ? null : d.name;
  fd.selected.clear();
  await commit("add_form_field", { page: f.page, rect: pageRect(moved, p.rot, p.sz), design: d });
}

async function nudge(dx: number, dy: number) {
  const fields = selectedFields();
  if (!fields.length) return;
  const byPage = new Map<number, FormFieldInfo[]>();
  for (const f of fields) byPage.set(f.page, [...(byPage.get(f.page) ?? []), f]);
  const edits: ReturnType<typeof edit>[] = [];
  for (const [page, list] of byPage) {
    const p = pageOf(page);
    if (!p) continue;
    const boxes = list.map((f) => boxOf(f)!);
    moveBoxes(boxes, dx, dy, p.shown).forEach((b, i) => edits.push(edit(list[i], designOf(list[i]), b)));
  }
  await commit("update_form_fields", { edits });
}

// ---------- Arranging, copies, tab order ----------

function groupByPage(fields: FormFieldInfo[]): Map<number, FormFieldInfo[]> {
  const out = new Map<number, FormFieldInfo[]>();
  for (const f of fields) out.set(f.page, [...(out.get(f.page) ?? []), f]);
  return out;
}

/** Selects fields by name once they have been read again. */
function reselect(names: Iterable<string>) {
  fd.selectNames = { names: new Set(names), before: state.formFields };
}

async function arrange(how: string) {
  const edits: ReturnType<typeof edit>[] = [];
  for (const [page, list] of groupByPage(selectedFields())) {
    const p = pageOf(page);
    if (!p || list.length < 2) continue;
    const boxes = list.map((f) => boxOf(f)!);
    const next = how === "width" || how === "height" ? sameSize(boxes, how, p.shown)
      : how === "disth" ? distributeBoxes(boxes, "h")
      : how === "distv" ? distributeBoxes(boxes, "v")
      : alignBoxes(boxes, how as Align);
    next.forEach((b, i) => {
      const was = boxes[i];
      if (b.x !== was.x || b.y !== was.y || b.w !== was.w || b.h !== was.h) edits.push(edit(list[i], designOf(list[i]), b));
    });
  }
  if (edits.length) await commit("update_form_fields", { edits });
}

type Copied = { page: number; box: Box; design: FieldDesign };
/** Copied fields; kept across documents. */
let clipboard: Copied[] = [];

function copySelected() {
  clipboard = selectedFields().flatMap((f) => {
    const box = boxOf(f);
    return box ? [{ page: f.page, box, design: structuredClone(designOf(f)) }] : [];
  });
  if (clipboard.length) setStatus(t("fd.copied", { n: clipboard.length }));
}

/** A copy of a field for `page`: a name of its own (a radio button stays
 * in its group and gets a value of its own), not ticked. */
function copyFor(item: Copied, page: number, dx: number, taken: string[]) {
  const p = pageOf(page);
  if (!p) return null;
  const design = structuredClone(item.design);
  if (design.kind === "radio") design.export_value = "";
  else {
    design.name = uniqueName(design.name.replace(/\d+$/, "") || t(`fd.base.${design.kind}`), taken);
    taken.push(design.name);
  }
  design.checked = false;
  const [box] = moveBoxes([{ ...item.box, w: Math.min(item.box.w, p.shown.w), h: Math.min(item.box.h, p.shown.h) }], dx, dx, p.shown);
  return { page, rect: pageRect(box, p.rot, p.sz), design };
}

async function addCopies(items: { page: number; rect: unknown; design: FieldDesign }[], done: string) {
  if (!items.length) return;
  fd.selected.clear();
  reselect(items.map((i) => i.design.name));
  if (await commit("add_form_fields", { fields: items })) setStatus(t(done, { n: items.length }));
  else fd.selectNames = null;
}

async function pasteFields() {
  const page = Math.min(state.currentPage, state.slots.length - 1);
  const taken = state.formFields.map((f) => f.id);
  // On the page it came from, a copy sits a little off the original.
  await addCopies(clipboard.flatMap((c) => copyFor(c, page, c.page === page ? 12 : 0, taken) ?? []), "fd.pasted");
}

async function copyToAllPages() {
  const fields = selectedFields();
  if (!fields.length) return;
  if (state.slots.length < 2) {
    setStatus(t("fd.onePage"));
    return;
  }
  const taken = state.formFields.map((f) => f.id);
  const items = [];
  for (let page = 0; page < state.slots.length; page++) {
    for (const f of fields) {
      const box = boxOf(f);
      if (f.page === page || !box) continue;
      const c = copyFor({ page: f.page, box, design: designOf(f) }, page, 0, taken);
      if (c) items.push(c);
    }
  }
  await addCopies(items, "fd.onAllPages");
}

/** The fields of a page in the order Tab walks through them. */
function tabOrdered(page: number): FormFieldInfo[] {
  return fieldTabOrder(state.formFieldsByPage.get(page) ?? []);
}

/** Writes the tab order of a page: the fields in their new order, and how
 * the page orders them ("R" rows, "C" columns, none: as listed). */
async function setTabOrder(page: number, ordered: FormFieldInfo[], tabs: string | null) {
  if (fd.selected.size) reselect(selectedFields().map((f) => f.id));
  const ok = await commit("set_form_tab_order", { page, order: ordered.map((f) => f.annot_index ?? 0), tabs });
  if (!ok) fd.selectNames = null;
}

function setTabMode(page: number, mode: string) {
  const list = state.formFieldsByPage.get(page) ?? [];
  if (mode === "R" || mode === "C") {
    const boxes = list.map((f) => ({ x: f.rect_pt.x0, y: f.rect_pt.y0, w: f.rect_pt.x1 - f.rect_pt.x0, h: f.rect_pt.y1 - f.rect_pt.y0 }));
    void setTabOrder(page, tabSort(boxes, mode === "R" ? "rows" : "columns").map((i) => list[i]), mode);
  } else {
    // Keep the order the page had; from now on it is the listed one.
    void setTabOrder(page, tabOrdered(page), null);
  }
}

function moveInTabOrder(f: FormFieldInfo, to: number) {
  const rest = tabOrdered(f.page).filter((x) => x !== f);
  rest.splice(Math.min(Math.max(to, 0), rest.length), 0, f);
  return setTabOrder(f.page, rest, null);
}

/** Setting the order by clicking: this field takes the next place. */
async function pickTab(f: FormFieldInfo) {
  if (!fd.pick || fd.busy) return;
  const n = fd.pick.get(f.page) ?? 0;
  fd.pick.set(f.page, n + 1);
  await moveInTabOrder(f, n);
}

function setPick(on: boolean) {
  fd.pick = on ? new Map() : null;
  if (on) setStatus(t("fd.tab.picking"));
  renderPanel();
  syncToolbar();
}

function setTabView(on: boolean) {
  fd.tabView = on;
  if (on) fd.checkView = false;
  fd.pick = null;
  if (on) fd.tool = null;
  renderAll();
}

function tabPanel(): HTMLElement[] {
  const out: HTMLElement[] = [];
  const note = document.createElement("p");
  note.className = "fdNote";
  note.textContent = t("fd.tab.note");
  const pick = document.createElement("button");
  pick.type = "button";
  pick.className = "fdWide";
  pick.classList.toggle("active", fd.pick !== null);
  pick.textContent = fd.pick ? t("fd.tab.picking") : t("fd.tab.pick");
  pick.addEventListener("click", () => setPick(!fd.pick));
  out.push(note, pick);
  const pages = [...state.formFieldsByPage.keys()].sort((a, b) => a - b);
  if (!pages.length) {
    const empty = document.createElement("p");
    empty.className = "fdEmpty";
    empty.textContent = t("fd.noFields");
    out.push(empty);
  }
  for (const page of pages) {
    const list = tabOrdered(page);
    if (!list.length) continue;
    const tabs = list[0].page_tabs ?? "";
    const modes: [string, string][] = [["", t("fd.tab.manual")], ["R", t("fd.tab.rows")], ["C", t("fd.tab.columns")]];
    if (tabs === "S") modes.push(["S", t("fd.tab.structure")]);
    const rows: Row[] = [row(t("fd.tab.mode"), select(modes.some(([m]) => m === tabs) ? tabs : "", modes, (m) => setTabMode(page, m)))];
    list.forEach((f, i) => {
      const r = document.createElement("div");
      r.className = "fdTabRow";
      r.classList.toggle("selected", fd.selected.has(keyOf(f)));
      const name = document.createElement("span");
      name.textContent = `${i + 1}. ${f.id}`;
      name.title = `${t(`fd.kind.${f.kind}`)}: ${f.id}`;
      name.addEventListener("click", () => {
        fd.selected = new Set([keyOf(f)]);
        state.slots[f.page]?.wrap.scrollIntoView({ block: "nearest" });
        renderAll();
      });
      const btn = (text: string, tip: string, to: number, off: boolean) => {
        const b = document.createElement("button");
        b.type = "button";
        b.textContent = text;
        b.title = tip;
        b.disabled = off;
        b.addEventListener("click", () => void moveInTabOrder(f, to));
        return b;
      };
      r.append(name, btn("↑", t("fd.tab.up"), i - 1, i === 0), btn("↓", t("fd.tab.down"), i + 1, i === list.length - 1));
      rows.push(r);
    });
    out.push(section(t("page.one", { n: page + 1 }), rows));
  }
  return out;
}

// ---------- Typing into a field ----------

/** Fields whose content is text that can be typed on the page. */
function canType(f: FormFieldInfo): boolean {
  return f.kind === "text" || f.kind === "pushbutton" || (f.kind === "combobox" && designOf(f).editable);
}

/** Opens an editor in the box of `f`: the value of a text field (or an
 * editable drop-down), the label of a button. `typed` is the character
 * that started it and replaces the content; without it the content is kept
 * and the caret goes to its end. Enter or leaving the editor commits (in a
 * field with several lines Enter is a line break, Ctrl+Enter commits),
 * Escape gives up. */
function startTyping(f: FormFieldInfo, typed: string | null) {
  const slot = state.slots[f.page];
  const p = pageOf(f.page);
  const box = slot && layerOf(slot, false)?.querySelector<HTMLElement>(`.fdBox[data-key="${keyOf(f)}"]`);
  if (!slot || !p || !box || box.querySelector(".fdEdit")) return;
  const d = designOf(f);
  const caption = f.kind === "pushbutton";
  const before = caption ? d.caption : d.value;
  const ed = document.createElement(d.multiline && !caption ? "textarea" : "input");
  ed.className = "fdEdit";
  if (ed instanceof HTMLInputElement) ed.type = d.password ? "password" : "text";
  if (d.max_len > 0 && !caption) ed.maxLength = d.max_len;
  ed.value = typed ?? before;
  ed.spellcheck = false;
  // As large as the field writes it (0 = fitted to the height of the box).
  const scale = slot.wrap.getBoundingClientRect().width / p.shown.w;
  const h = boxOf(f)?.h ?? 12;
  const pt = d.font_size > 0 ? d.font_size : d.multiline ? 12 : Math.min(Math.max(h * 0.65, 4), 12);
  ed.style.fontSize = `${Math.max(pt * scale, 8)}px`;
  ed.style.textAlign = caption ? "center" : (["left", "center", "right"][d.align] ?? "left");
  ed.style.fontFamily = d.font_family === "Times" ? "Times New Roman, serif" : d.font_family === "Cour" ? "Courier New, monospace" : "Arial, Helvetica, sans-serif";
  ed.style.fontWeight = d.bold ? "700" : "400";
  ed.style.fontStyle = d.italic ? "italic" : "normal";
  let done = false;
  const finish = (keep: boolean) => {
    if (done) return;
    done = true;
    const value = ed.value;
    ed.remove();
    box.classList.remove("typing");
    if (!keep || value === before) return;
    const next = structuredClone(d);
    if (caption) next.caption = value;
    else next.value = value;
    void commit("update_form_fields", { edits: [edit(f, next)] });
  };
  (ed as HTMLElement).addEventListener("keydown", (ev: KeyboardEvent) => {
    ev.stopPropagation();
    if (ev.key === "Escape") finish(false);
    else if (ev.key === "Enter" && (ed instanceof HTMLInputElement || ev.ctrlKey || ev.metaKey)) finish(true);
    else return;
    ev.preventDefault();
  });
  ed.addEventListener("blur", () => finish(true));
  box.classList.add("typing");
  box.appendChild(ed);
  ed.focus();
  ed.setSelectionRange(ed.value.length, ed.value.length);
}

// ---------- Pointer ----------

let lastPress = { key: "", at: 0 };

function onPointerDown(ev: PointerEvent) {
  if (!fd.on || ev.button !== 0 || fd.busy) return;
  const target = ev.target as HTMLElement;
  if (target.closest(".formDesignPanel, .fdEdit")) return;
  const hit = findSlotFromTarget(target);
  if (!hit) return;
  const pt = pointerPt(hit.slot, hit.idx, ev);
  const p = pageOf(hit.idx);
  if (!pt || !p) return;
  const boxEl = target.closest<HTMLElement>(".fdBox");
  const handle = target.closest<HTMLElement>(".fdHandle")?.dataset.handle as Handle | undefined;
  // The designer owns every press on a page: no other tool acts on it.
  ev.preventDefault();
  ev.stopPropagation();
  (document.activeElement as HTMLElement | null)?.blur?.();

  const ghost = target.closest<HTMLElement>(".fdGhost");
  if (ghost) {
    const s = fd.suggestions[Number(ghost.dataset.suggestion)];
    if (s) void acceptSuggestions([s]);
    return;
  }
  if (fd.pick) {
    const f = boxEl && fieldByKey(boxEl.dataset.key!);
    if (f) void pickTab(f);
    return;
  }
  if (boxEl && handle) {
    const f = fieldByKey(boxEl.dataset.key!);
    const b = f && boxOf(f);
    if (f && b) fd.drag = { mode: "resize", page: hit.idx, key: keyOf(f), box: b, handle, start: pt, now: b };
  } else if (boxEl && !fd.tool) {
    const key = boxEl.dataset.key!;
    if (ev.shiftKey || ev.ctrlKey) {
      if (fd.selected.has(key)) fd.selected.delete(key);
      else fd.selected.add(key);
    } else if (!fd.selected.has(key)) {
      fd.selected = new Set([key]);
    }
    renderAll();
    // A second press on the same field: type into it.
    const again = lastPress.key === key && ev.timeStamp - lastPress.at < 450;
    lastPress = { key, at: ev.timeStamp };
    const only = fieldByKey(key);
    if (again && only && fd.selected.size === 1 && canType(only)) {
      startTyping(only, null);
      return;
    }
    const fields = selectedFields().filter((f) => f.page === hit.idx);
    if (fd.selected.has(key) && fields.length) {
      const boxes = fields.map((f) => boxOf(f)!);
      fd.drag = { mode: "move", page: hit.idx, keys: fields.map(keyOf), boxes, start: pt, px: { x: ev.clientX, y: ev.clientY }, moved: false, now: boxes };
    }
  } else if (fd.tool) {
    const el = document.createElement("div");
    el.className = "fdBox fdNew";
    layerOf(hit.slot, true)!.appendChild(el);
    placeBox(el, { x: pt.x, y: pt.y, w: 0, h: 0 }, p.shown);
    fd.drag = { mode: "create", page: hit.idx, kind: fd.tool, start: pt, el };
  } else {
    // Empty page: a frame that selects what it touches (a click clears).
    const el = document.createElement("div");
    el.className = "fdBand";
    layerOf(hit.slot, true)!.appendChild(el);
    placeBox(el, { x: pt.x, y: pt.y, w: 0, h: 0 }, p.shown);
    fd.drag = { mode: "band", page: hit.idx, start: pt, el, add: ev.shiftKey || ev.ctrlKey };
  }
  if (fd.drag) {
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp, { once: true });
  }
}

const bandBox = (a: { x: number; y: number }, b: { x: number; y: number }): Box =>
  ({ x: Math.min(a.x, b.x), y: Math.min(a.y, b.y), w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) });

function showGuides(layer: HTMLElement | null, x: number | null, y: number | null, shown: { w: number; h: number }) {
  document.querySelectorAll(".fdGuide").forEach((e) => e.remove());
  if (!layer) return;
  const line = (cls: string, side: "left" | "top", share: number) => {
    const g = document.createElement("div");
    g.className = `fdGuide ${cls}`;
    g.style[side] = `${share * 100}%`;
    layer.appendChild(g);
  };
  if (x !== null) line("fdGuideX", "left", x / shown.w);
  if (y !== null) line("fdGuideY", "top", y / shown.h);
}

function onPointerMove(ev: PointerEvent) {
  const drag = fd.drag;
  if (!drag) return;
  const slot = state.slots[drag.page];
  const p = pageOf(drag.page);
  const pt = slot && pointerPt(slot, drag.page, ev);
  if (!slot || !p || !pt) return;
  const layer = layerOf(slot, true)!;
  const dx = pt.x - drag.start.x, dy = pt.y - drag.start.y;
  if (drag.mode === "band") {
    placeBox(drag.el, bandBox(drag.start, pt), p.shown);
  } else if (drag.mode === "create") {
    const b = newFieldBox(drag.kind, drag.start, pt, p.shown);
    placeBox(drag.el, b, p.shown);
  } else if (drag.mode === "resize") {
    drag.now = resizeBox(drag.box, drag.handle, dx, dy, p.shown);
    const el = layer.querySelector<HTMLElement>(`.fdBox[data-key="${drag.key}"]`);
    if (el) {
      liftField(slot, el, drag.box, p.shown, false);
      placeBox(el, drag.now, p.shown);
    }
  } else {
    if (!drag.moved && Math.hypot(ev.clientX - drag.px.x, ev.clientY - drag.px.y) < DRAG_SLOP) return;
    drag.moved = true;
    // Catches on other fields, the middle of the page and the grid; Alt moves freely.
    const others = (state.formFieldsByPage.get(drag.page) ?? []).filter((f) => !drag.keys.includes(keyOf(f))).flatMap((f) => boxOf(f) ?? []);
    const scale = slot.wrap.getBoundingClientRect().width / p.shown.w;
    const s = ev.altKey ? { dx, dy, guideX: null, guideY: null } : snapMove(drag.boxes, others, dx, dy, p.shown, fd.grid ? GRID : 0, 5 / scale);
    drag.now = moveBoxes(drag.boxes, s.dx, s.dy, p.shown);
    showGuides(layer, s.guideX, s.guideY, p.shown);
    drag.keys.forEach((key, i) => {
      const el = layer.querySelector<HTMLElement>(`.fdBox[data-key="${key}"]`);
      if (!el) return;
      liftField(slot, el, drag.boxes[i], p.shown, true);
      placeBox(el, drag.now[i], p.shown);
    });
  }
}

function onPointerUp(ev: PointerEvent) {
  window.removeEventListener("pointermove", onPointerMove);
  const drag = fd.drag;
  fd.drag = null;
  if (!drag) return;
  const slot = state.slots[drag.page];
  const p = pageOf(drag.page);
  const pt = slot && pointerPt(slot, drag.page, ev);
  showGuides(null, null, null, { w: 1, h: 1 });
  if (drag.mode === "band") {
    drag.el.remove();
    if (!drag.add) fd.selected.clear();
    const area = pt ? bandBox(drag.start, pt) : null;
    if (area && (area.w > 2 || area.h > 2)) {
      const list = state.formFieldsByPage.get(drag.page) ?? [];
      const boxes = list.map((f) => boxOf(f) ?? { x: -1, y: -1, w: 0, h: 0 });
      for (const i of boxesIn(area, boxes)) fd.selected.add(keyOf(list[i]));
    }
    renderAll();
    return;
  }
  if (drag.mode === "create") {
    drag.el.remove();
    if (p && pt) void createField(drag.kind, drag.page, newFieldBox(drag.kind, drag.start, pt, p.shown));
    return;
  }
  if (drag.mode === "resize") {
    const f = fieldByKey(drag.key);
    const same = drag.now.x === drag.box.x && drag.now.y === drag.box.y && drag.now.w === drag.box.w && drag.now.h === drag.box.h;
    if (f && !same) void commit("update_form_fields", { edits: [edit(f, designOf(f), drag.now)] });
    return;
  }
  if (!drag.moved) return;
  const edits = drag.keys.flatMap((key, i) => {
    const f = fieldByKey(key);
    return f ? [edit(f, designOf(f), drag.now[i])] : [];
  });
  if (edits.length) void commit("update_form_fields", { edits });
}

function onKeyDown(ev: KeyboardEvent) {
  if (!fd.on) return;
  const el = ev.target as HTMLElement | null;
  if (el?.closest("input, textarea, select, [contenteditable]")) return;
  const step = ev.shiftKey ? 10 : 1;
  const one = fd.selected.size === 1 ? selectedFields()[0] : undefined;
  const arrows: Record<string, [number, number]> = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
  const mod = (ev.ctrlKey || ev.metaKey) && !ev.altKey;
  const letter = ev.key.toLowerCase();
  if (ev.key === "Escape") {
    if (fd.pick) setPick(false);
    else if (fd.tool) setTool(null);
    else if (fd.selected.size) {
      fd.selected.clear();
      renderAll();
    } else return;
  } else if ((ev.key === "Delete" || ev.key === "Backspace") && fd.selected.size) {
    void deleteSelected();
  } else if (arrows[ev.key] && fd.selected.size) {
    void nudge(...arrows[ev.key]);
  } else if (mod && letter === "a") {
    fd.selected = new Set(state.formFields.map(keyOf));
    renderAll();
  } else if (mod && letter === "c" && fd.selected.size) {
    copySelected();
  } else if (mod && letter === "v" && clipboard.length) {
    void pasteFields();
  } else if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "d" && fd.selected.size === 1) {
    void duplicateSelected();
  } else if (one && ev.key === " " && (one.kind === "checkbox" || one.kind === "radio")) {
    // Space sets the box as it does when filling in.
    void updateDesign((x) => { x.checked = one.kind === "radio" ? true : !x.checked; });
  } else if (one && canType(one) && (ev.key === "Enter" || ev.key === "F2")) {
    startTyping(one, null);
  } else if (one && canType(one) && ev.key.length === 1 && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
    startTyping(one, ev.key);
  } else {
    return;
  }
  ev.preventDefault();
  ev.stopPropagation();
}

// ---------- Mode and tools ----------

function setTool(kind: FormFieldKind | null) {
  fd.tool = fd.tool === kind ? null : kind;
  if (fd.tool && fd.tabView) {
    fd.tabView = false;
    fd.pick = null;
    renderAll();
  }
  if (fd.tool) setStatus(t("fd.drawHint", { kind: t(`fd.kind.${fd.tool}`) }));
  syncToolbar();
}

export function setFormDesign(on: boolean) {
  if (on === fd.on) return;
  if (on && !state.currentDoc) return;
  fd.on = on;
  fd.tool = null;
  fd.selected.clear();
  fd.drag = null;
  fd.tabView = false;
  fd.checkView = false;
  fd.suggestions = [];
  fd.pick = null;
  if (on) {
    disarmAllTools();
    setStatus(t("fd.on"));
  }
  document.getElementById("formDesignPanel")?.classList.toggle("hidden", !on);
  renderAll();
}

function syncWithTab() {
  setFormDesign(state.ribbonTab === "forms" && !!state.currentDoc);
}

// ---------- Properties panel ----------

const hex = (c: [number, number, number]) => "#" + c.map((v) => Math.round(Math.min(Math.max(v, 0), 1) * 255).toString(16).padStart(2, "0")).join("");
const rgb = (h: string): [number, number, number] => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255) as [number, number, number];

/** The entries of a drop-down or list as a list to edit: one line per
 * entry with what the user sees, "+" adds one. The value stored in the PDF
 * is made here: the same as the shown text, and for an entry that came with
 * a value of its own, that value is kept. */
function optionsEditor(d: FieldDesign, apply: (change: (x: FieldDesign) => void) => Promise<void>): HTMLElement {
  const box = document.createElement("div");
  box.className = "fdOptions";
  const taken = (label: string, except = -1) => d.options.some((o, i) => i !== except && (o.label === label || o.export === label));
  d.options.forEach((o, i) => {
    const line = document.createElement("div");
    line.className = "fdOption";
    const input = textInput(o.label, (v) => {
      const label = v.trim();
      if (label === o.label) return;
      if (label && taken(label, i)) {
        setStatus(t("fd.optionDup"));
        renderPanel();
        return;
      }
      void apply((x) => {
        const old = x.options[i];
        if (!old) return;
        if (!label) x.options.splice(i, 1);
        else x.options[i] = { export: old.export === old.label ? label : old.export, label };
        const now = label ? x.options[i].export : "";
        if (x.value === old.export) x.value = now;
        if (x.default_value === old.export) x.default_value = now;
      });
    });
    const up = document.createElement("button");
    up.type = "button";
    up.textContent = "↑";
    up.title = t("fd.optionUp");
    up.disabled = i === 0;
    up.addEventListener("click", () => void apply((x) => { [x.options[i - 1], x.options[i]] = [x.options[i], x.options[i - 1]]; }));
    const del = document.createElement("button");
    del.type = "button";
    del.textContent = "✕";
    del.title = t("fd.optionRemove");
    del.addEventListener("click", () => void apply((x) => {
      const [gone] = x.options.splice(i, 1);
      if (x.value === gone?.export) x.value = "";
      if (x.default_value === gone?.export) x.default_value = "";
    }));
    line.append(input, up, del);
    box.appendChild(line);
  });
  const line = document.createElement("div");
  line.className = "fdOption";
  const input = document.createElement("input");
  input.type = "text";
  input.id = "fdNewOption";
  input.placeholder = t("fd.optionNew");
  const add = document.createElement("button");
  add.type = "button";
  add.textContent = "+";
  add.title = t("fd.optionAdd");
  const addNow = () => {
    const label = input.value.trim();
    if (!label) {
      input.focus();
      return;
    }
    if (taken(label)) {
      setStatus(t("fd.optionDup"));
      return;
    }
    input.value = "";
    // Ready for the next entry once the list has been drawn again.
    void apply((x) => { x.options.push({ export: label, label }); }).then(() => document.getElementById("fdNewOption")?.focus());
  };
  add.addEventListener("click", addNow);
  input.addEventListener("keydown", (ev) => {
    if (ev.key !== "Enter") return;
    ev.preventDefault();
    addNow();
  });
  line.append(input, add);
  box.appendChild(line);
  return box;
}

type Row = HTMLElement;

function row(label: string, control: HTMLElement): Row {
  const r = document.createElement("label");
  r.className = "fdRow";
  const s = document.createElement("span");
  s.textContent = label;
  r.append(s, control);
  return r;
}

/** A row whose control is a block of its own (not inside a label). */
function stack(label: string, control: HTMLElement): Row {
  const r = document.createElement("div");
  r.className = "fdStack";
  const s = document.createElement("span");
  s.textContent = label;
  r.append(s, control);
  return r;
}

function textInput(value: string, apply: (v: string) => void, type = "text"): HTMLInputElement {
  const i = document.createElement("input");
  i.type = type;
  i.value = value;
  i.addEventListener("change", () => {
    // Taken over: no longer something the user is still typing.
    i.defaultValue = i.value;
    apply(i.value);
  });
  return i;
}

function numberInput(value: number, apply: (v: number) => void, min = 0, step = 1): HTMLInputElement {
  const i = textInput(String(value), (v) => {
    const n = Number(v.replace(",", "."));
    if (Number.isFinite(n)) apply(Math.max(n, min));
  }, "number");
  i.min = String(min);
  i.step = String(step);
  return i;
}

function check(label: string, value: boolean, apply: (v: boolean) => void): Row {
  const r = document.createElement("label");
  r.className = "fdCheck";
  const i = document.createElement("input");
  i.type = "checkbox";
  i.checked = value;
  i.addEventListener("change", () => apply(i.checked));
  const s = document.createElement("span");
  s.textContent = label;
  r.append(i, s);
  return r;
}

function select<T extends string | number>(value: T, items: [T, string][], apply: (v: T) => void): HTMLSelectElement {
  const s = document.createElement("select");
  for (const [v, label] of items) {
    const o = document.createElement("option");
    o.value = String(v);
    o.textContent = label;
    s.appendChild(o);
  }
  s.value = String(value);
  s.addEventListener("change", () => apply((typeof value === "number" ? Number(s.value) : s.value) as T));
  return s;
}

/** A colour that may be absent ("none"). */
function colorInput(value: [number, number, number] | null, optional: boolean, apply: (v: [number, number, number] | null) => void): HTMLElement {
  const wrap = document.createElement("span");
  wrap.className = "fdColor";
  const c = document.createElement("input");
  c.type = "color";
  c.value = hex(value ?? [1, 1, 1]);
  c.disabled = value === null;
  c.addEventListener("change", () => apply(rgb(c.value)));
  wrap.appendChild(c);
  if (optional) {
    const none = document.createElement("input");
    none.type = "checkbox";
    none.checked = value !== null;
    none.title = t("fd.colorOn");
    none.addEventListener("change", () => apply(none.checked ? rgb(c.value) : null));
    wrap.prepend(none);
  }
  return wrap;
}

function section(title: string, rows: (Row | null | false)[]): HTMLElement {
  const s = document.createElement("section");
  const h = document.createElement("h4");
  h.textContent = title;
  s.appendChild(h);
  for (const r of rows) if (r) s.appendChild(r);
  return s;
}

function fieldList(): HTMLElement {
  const list = document.createElement("div");
  list.className = "fdList";
  if (!state.formFields.length) {
    const empty = document.createElement("p");
    empty.className = "fdEmpty";
    empty.textContent = t("fd.noFields");
    list.appendChild(empty);
    return list;
  }
  const sorted = [...state.formFields].sort((a, b) => a.page - b.page || a.rect_pt.y0 - b.rect_pt.y0 || a.rect_pt.x0 - b.rect_pt.x0);
  let page = -1;
  for (const f of sorted) {
    if (f.page !== page) {
      page = f.page;
      const h = document.createElement("h4");
      h.textContent = t("page.one", { n: page + 1 });
      list.appendChild(h);
    }
    const b = document.createElement("button");
    b.type = "button";
    b.className = "fdListItem";
    if (fd.selected.has(keyOf(f))) b.classList.add("selected");
    const d = designOf(f);
    const marks = [d.readonly && t("fd.mark.locked"), d.required && t("fd.mark.required"), d.visibility !== "visible" && t("fd.mark.hidden")].filter(Boolean).join(", ");
    b.textContent = `${f.id} · ${t(`fd.kind.${f.kind}`)}${marks ? ` (${marks})` : ""}`;
    b.addEventListener("click", (ev) => {
      const key = keyOf(f);
      if (ev.shiftKey || ev.ctrlKey) {
        if (fd.selected.has(key)) fd.selected.delete(key);
        else fd.selected.add(key);
      } else fd.selected = new Set([key]);
      state.slots[f.page]?.wrap.scrollIntoView({ block: "nearest" });
      renderAll();
    });
    list.appendChild(b);
  }
  return list;
}

// ---------- Format, validation, calculation ----------

/** A type chosen in a section before it has what it needs to be written
 * (a sum without fields, an empty script), by field and section. */
const drafts = new Map<string, string>();

/** Scripts made here are the user's own: they run from now on. */
async function setScripts(change: (x: FieldDesign) => void) {
  await allowScripts(true);
  await updateDesign(change);
}

/** Reads the rules of the form when its fields have been read anew. */
function loadRules() {
  const fields = state.formFields;
  if (fd.rulesFor === fields || !state.currentDoc) return;
  fd.rulesFor = fields;
  if (!fields.some((f) => f.has_rules)) {
    fd.rules = [];
    return;
  }
  void invoke<string>("form_rules", { document: state.currentDoc }).then((script) => {
    if (fd.rulesFor !== fields) return;
    fd.rules = parseRules(script);
    renderPanel();
  }).catch(() => {});
}

/** Writes the rules, without what points at fields that are gone. */
async function writeRules(rules: Rule[], edits: ReturnType<typeof edit>[] = [], names?: string[]) {
  await allowScripts(true);
  const next = pruneRules(rules, names ?? state.formFields.map((f) => f.id));
  // Shown at once; the document answers with the same.
  fd.rules = next;
  await commit("set_form_rules", { script: buildRules(next), edits });
}

/** What a click on a button does. */
function actionSection(f: FormFieldInfo, d: FieldDesign): HTMLElement {
  const key = `${keyOf(f)}:a`;
  const kind = (drafts.get(key) ?? d.action) as FieldActionKind;
  const kinds: FieldActionKind[] = ["none", "reset", "go_to_page", "first_page", "prev_page", "next_page", "last_page", "print", "uri", "script"];
  const write = (change: (x: FieldDesign) => void, script = false) => {
    drafts.delete(key);
    void (script ? setScripts(change) : updateDesign(change));
  };
  const rows: (Row | null | false)[] = [
    row(t("fd.act.type"), select<FieldActionKind>(kind, kinds.map((k) => [k, t(`fd.act.${k}`)] as [FieldActionKind, string]), (v) => {
      // An address and a script have to be typed first.
      if (v === "uri" || v === "script") {
        drafts.set(key, v);
        renderPanel();
      } else {
        write((x) => { x.action = v; x.action_page = Math.min(x.action_page, state.pageCount - 1); });
      }
    })),
  ];
  if (kind === "reset") {
    const names = [...new Set(state.formFields.filter((x) => x.kind !== "pushbutton" && x.kind !== "signature").map((x) => x.id))];
    const pick = document.createElement("div");
    pick.className = "fdPick";
    for (const n of names) {
      pick.appendChild(check(n, d.action_fields.includes(n), (on) => write((x) => { x.action_fields = on ? [...x.action_fields, n] : x.action_fields.filter((c) => c !== n); })));
    }
    const note = document.createElement("p");
    note.className = "fdNote";
    note.textContent = t("fd.act.resetHint");
    rows.push(stack(t("fd.act.resetFields"), pick), note);
  } else if (kind === "go_to_page") {
    rows.push(row(t("fd.act.page"), numberInput(d.action_page + 1, (v) => write((x) => { x.action_page = Math.min(Math.max(Math.round(v), 1), state.pageCount) - 1; }), 1)));
  } else if (kind === "uri") {
    rows.push(stack(t("fd.act.address"), textInput(d.action === "uri" ? d.action_uri : "", (v) => {
      const url = v.trim();
      if (!/^(https?:\/\/|mailto:)[\x21-\x7e]+$/i.test(url)) {
        setStatus(t("fd.act.badAddress"));
        return;
      }
      write((x) => { x.action = "uri"; x.action_uri = url; });
    })));
    const note = document.createElement("p");
    note.className = "fdNote";
    note.textContent = t("fd.act.addressHint");
    rows.push(note);
  } else if (kind === "script") {
    rows.push(stack(t("fd.act.scriptText"), codeArea(d.action === "script" ? d.action_script : "", (v) => write((x) => {
      x.action = v.trim() ? "script" : "none";
      x.action_script = v;
    }, true))));
  }
  return section(t("fd.sec.action"), rows);
}

/** How Tab treats the field: passed by, and where it goes on from it. */
function tabSection(f: FormFieldInfo, d: FieldDesign): HTMLElement {
  const set = (change: (x: FieldDesign) => void) => void updateDesign(change);
  const names = [...new Set(state.formFields.filter((x) => x.kind !== "signature").map((x) => x.id))].filter((n) => n !== f.id);
  const targets: [string, string][] = [["", t("fd.tabs.nextField")], ...names.map((n) => [n, n] as [string, string])];
  if (d.tab_next && !names.includes(d.tab_next)) targets.push([d.tab_next, d.tab_next]);
  const ops = f.kind === "checkbox" ? ["", "checked", "unchecked"] : f.kind === "radio" ? ["", "is", "isNot", "checked", "unchecked"] : ["", "is", "isNot", "empty", "notEmpty"];
  const choices = choicesOf(f.id);
  const valued = d.tab_next_op === "is" || d.tab_next_op === "isNot";
  const note = document.createElement("p");
  note.className = "fdNote";
  note.textContent = t("fd.tabs.hint");
  return section(t("fd.sec.tabs"), [
    check(t("fd.tabs.skip"), d.tab_skip, (v) => set((x) => { x.tab_skip = v; })),
    f.kind !== "pushbutton" && row(t("fd.tabs.next"), select(d.tab_next, targets, (v) => set((x) => {
      x.tab_next = v;
      if (!v) { x.tab_next_op = ""; x.tab_next_value = ""; }
    }))),
    !!d.tab_next && row(t("fd.tabs.when"), select(ops.includes(d.tab_next_op) ? d.tab_next_op : "", ops.map((o) => [o, o ? t(`fd.rule.op.${o}`) : t("fd.tabs.always")] as [string, string]), (v) => set((x) => {
      x.tab_next_op = v;
      if (v !== "is" && v !== "isNot") x.tab_next_value = "";
    }))),
    !!d.tab_next && valued && row(t("fd.tabs.value"), choices
      ? select(d.tab_next_value, (choices.some(([v]) => v === d.tab_next_value) ? choices : [[d.tab_next_value, d.tab_next_value] as [string, string], ...choices]), (v) => set((x) => { x.tab_next_value = v; }))
      : textInput(d.tab_next_value, (v) => set((x) => { x.tab_next_value = v; }))),
    note,
  ]);
}

/** The operators that make sense for a field of this kind. */
function opsFor(kind: FormFieldKind | undefined): RuleOp[] {
  if (kind === "checkbox") return ["checked", "unchecked"];
  if (kind === "radio") return ["is", "isNot", "checked", "unchecked"];
  if (kind === "combobox" || kind === "listbox") return ["is", "isNot", "empty", "notEmpty"];
  return ["is", "isNot", "contains", "gt", "lt", "empty", "notEmpty"];
}

/** The values a field can take when it offers a choice: [value, label]. */
function choicesOf(name: string): [string, string][] | null {
  const widgets = state.formFields.filter((x) => x.id === name);
  const first = widgets[0];
  if (!first) return null;
  if (first.kind === "radio") return widgets.map((w) => w.design?.export_value ?? "").filter(Boolean).map((v) => [v, v]);
  if (first.kind === "combobox" || first.kind === "listbox") return (first.design?.options ?? []).map((o) => [o.export, o.label]);
  return null;
}

function button(text: string, tip: string, click: () => void, cls = ""): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = text;
  b.title = tip;
  if (cls) b.className = cls;
  b.addEventListener("click", click);
  return b;
}

/** The rules that act on every one of `fields`, and a way to add one. */
function rulesSection(fields: FormFieldInfo[]): HTMLElement {
  const targets = [...new Set(fields.map((f) => f.id))];
  const others = [...new Set(state.formFields.map((x) => x.id))].filter((n) => !targets.includes(n));
  const kindOf = (name: string) => state.formFields.find((x) => x.id === name)?.kind;
  const rows: Row[] = [];
  const mine = fd.rules.map((r, i) => ({ r, i })).filter(({ r }) => targets.every((n) => r.targets.includes(n)));
  const change = (i: number, next: Rule | null) => void writeRules(next ? fd.rules.map((r, j) => (j === i ? next : r)) : fd.rules.filter((_, j) => j !== i));

  for (const { r, i } of mine) {
    const box = document.createElement("div");
    box.className = "fdRule";
    const line = (label: string, ...controls: HTMLElement[]) => {
      const l = document.createElement("div");
      l.className = "fdRuleLine";
      const s = document.createElement("span");
      s.textContent = label;
      l.append(s, ...controls);
      box.appendChild(l);
    };
    r.conds.forEach((c, ci) => {
      const setCond = (next: RuleCond) => change(i, { ...r, conds: r.conds.map((x, j) => (j === ci ? next : x)) });
      const names = others.includes(c.field) || !c.field ? others : [c.field, ...others];
      const ops = opsFor(kindOf(c.field));
      const op = ops.includes(c.op) ? c.op : ops[0];
      const controls: HTMLElement[] = [
        select(c.field, names.map((n) => [n, n] as [string, string]), (v) => {
          const allowed = opsFor(kindOf(v));
          setCond({ field: v, op: allowed.includes(c.op) ? c.op : allowed[0], value: "" });
        }),
        select<RuleOp>(op, ops.map((o) => [o, t(`fd.rule.op.${o}`)] as [RuleOp, string]), (v) => setCond({ ...c, op: v })),
      ];
      if (OPS_WITH_VALUE.includes(op)) {
        const choices = op === "is" || op === "isNot" ? choicesOf(c.field) : null;
        controls.push(choices
          ? select(c.value, (choices.some(([v]) => v === c.value) ? choices : [[c.value, c.value] as [string, string], ...choices]), (v) => setCond({ ...c, op, value: v }))
          : textInput(c.value, (v) => setCond({ ...c, op, value: v })));
      }
      if (r.conds.length > 1) controls.push(button("✕", t("fd.rule.removeCond"), () => change(i, { ...r, conds: r.conds.filter((_, j) => j !== ci) })));
      line(ci === 0 ? t("fd.rule.when") : r.all ? t("fd.rule.and") : t("fd.rule.or"), ...controls);
    });
    const more: HTMLElement[] = [button("+", t("fd.rule.addCond"), () => change(i, { ...r, conds: [...r.conds, { field: r.conds[0]?.field ?? others[0], op: opsFor(kindOf(r.conds[0]?.field ?? others[0]))[0], value: "" }] }))];
    if (r.conds.length > 1) more.push(select<string>(r.all ? "all" : "any", [["all", t("fd.rule.all")], ["any", t("fd.rule.any")]], (v) => change(i, { ...r, all: v === "all" })));
    line("", ...more);
    const actions: RuleAction[] = ["show", "hide", "lock", "unlock", "require", "unrequire", "set", "clear"];
    const then: HTMLElement[] = [select<RuleAction>(r.then, actions.map((a) => [a, t(`fd.rule.do.${a}`)] as [RuleAction, string]), (v) => change(i, { ...r, then: v }))];
    if (r.then === "set") then.push(textInput(r.value, (v) => change(i, { ...r, value: v })));
    line(t("fd.rule.then"), ...then);
    const counter = COUNTER[r.then];
    if (counter) line(t("fd.rule.else"), Object.assign(document.createElement("output"), { textContent: t(`fd.rule.do.${counter}`) }));
    if (r.then === "show" || r.then === "hide") box.appendChild(check(t("fd.rule.clear"), r.clear, (v) => change(i, { ...r, clear: v })));
    const also = r.targets.filter((n) => !targets.includes(n));
    if (also.length) {
      const note = document.createElement("p");
      note.className = "fdNote";
      note.textContent = t("fd.rule.also", { names: also.join(", ") });
      box.appendChild(note);
    }
    // Off for the selected fields; the rule goes when no field is left.
    box.appendChild(button(t("fd.rule.remove"), "", () => change(i, also.length ? { ...r, targets: also } : null), "fdWide"));
    rows.push(box);
  }
  if (!others.length) {
    const note = document.createElement("p");
    note.className = "fdNote";
    note.textContent = t("fd.rule.noFields");
    rows.push(note);
  } else {
    rows.push(button(t("fd.rule.add"), "", () => {
      // Starts with a box to tick, if there is one: the usual case.
      const first = others.find((n) => kindOf(n) === "checkbox") ?? others[0];
      void writeRules([...fd.rules, { targets, all: true, conds: [{ field: first, op: opsFor(kindOf(first)).includes("checked") ? "checked" : "notEmpty", value: "" }], then: "show", value: "", clear: false }]);
    }, "fdWide"));
  }
  return section(t("fd.sec.rules"), rows);
}

/** A field got a new name: the calculations and rules that read it follow. */
async function renameField(f: FormFieldInfo, d: FieldDesign, name: string) {
  if (name === f.id) return;
  const edits = [edit(f, { ...structuredClone(d), name })];
  for (const o of state.formFields) {
    const script = o.design?.calculate_script;
    if (o === f || !o.design || !script) continue;
    const next = renameInCalc(script, f.id, name);
    if (next !== script) edits.push(edit(o, { ...structuredClone(o.design), calculate_script: next }));
  }
  // Jumps and reset buttons that name the field.
  for (const o of state.formFields) {
    if (o === f || !o.design || (o.design.tab_next !== f.id && !o.design.action_fields.includes(f.id))) continue;
    const at = edits.findIndex((e) => e.page === o.page && e.annot_index === (o.annot_index ?? 0));
    const base = at >= 0 ? edits[at].design : structuredClone(o.design);
    const next = { ...base, tab_next: base.tab_next === f.id ? name : base.tab_next, action_fields: base.action_fields.map((n) => (n === f.id ? name : n)) };
    if (at >= 0) edits[at] = edit(o, next);
    else edits.push(edit(o, next));
  }
  // Other widgets of the name (a radio group) keep it: nothing to follow.
  const last = state.formFields.filter((x) => x.id === f.id).length === 1;
  if (last && fd.rules.some((r) => r.targets.includes(f.id) || r.conds.some((c) => c.field === f.id))) {
    await writeRules(renameInRules(fd.rules, f.id, name), edits, state.formFields.map((x) => (x.id === f.id ? name : x.id)));
    return;
  }
  await commit("update_form_fields", { edits });
}

function codeArea(value: string, apply: (v: string) => void): HTMLTextAreaElement {
  const a = document.createElement("textarea");
  a.className = "fdCode";
  a.rows = 4;
  a.spellcheck = false;
  a.value = value;
  a.addEventListener("change", () => {
    a.defaultValue = a.value;
    apply(a.value);
  });
  return a;
}

const SEPARATORS: [number, string][] = [[2, "1.234,56"], [0, "1,234.56"], [3, "1234,56"], [1, "1234.56"]];
const DATE_PATTERNS = ["dd.mm.yyyy", "d.m.yyyy", "dd.mm.yy", "yyyy-mm-dd", "mm/dd/yyyy", "d. mmmm yyyy", "mmm d, yyyy"];
const TIME_PATTERNS = ["HH:MM", "HH:MM:ss", "h:MM tt", "h:MM:ss tt"];

function scriptSections(f: FormFieldInfo, d: FieldDesign): HTMLElement[] {
  const key = keyOf(f);
  const out: HTMLElement[] = [];
  const draft = (sec: string, type: string, apply: (() => void) | null) => {
    if (apply) {
      drafts.delete(`${key}:${sec}`);
      apply();
    } else {
      drafts.set(`${key}:${sec}`, type);
      renderPanel();
    }
  };

  // What the field shows.
  const parsedFormat = parseFormat(d.format_script, d.keystroke_script);
  const formatType = (drafts.get(`${key}:f`) ?? parsedFormat.type) as FormatSpec["type"];
  const writeFormat = (spec: FormatSpec) => draft("f", spec.type, () => {
    const s = buildFormat(spec);
    void setScripts((x) => { x.format_script = s.format; x.keystroke_script = s.keystroke; });
  });
  const startFormat: Record<string, FormatSpec> = {
    none: { type: "none" },
    number: { type: "number", dec: 2, sep: 2, neg: 0, currency: "", prepend: false },
    percent: { type: "percent", dec: 0, sep: 2 },
    date: { type: "date", pattern: "dd.mm.yyyy" },
    time: { type: "time", pattern: "HH:MM" },
    mask: { type: "mask", mask: "99999" },
  };
  const formatRows: (Row | null | false)[] = [
    row(t("fd.fmt.type"), select<string>(formatType, [
      ["none", t("fd.fmt.none")], ["number", t("fd.fmt.number")], ["percent", t("fd.fmt.percent")], ["date", t("fd.fmt.date")],
      ["time", t("fd.fmt.time")], ["mask", t("fd.fmt.mask")], ["custom", t("fd.script.custom")],
    ], (v) => (v === "custom" ? draft("f", "custom", null) : writeFormat(startFormat[v])))),
  ];
  const fmt = parsedFormat;
  if (formatType === "number" && fmt.type === "number") {
    formatRows.push(
      row(t("fd.fmt.decimals"), numberInput(fmt.dec, (v) => writeFormat({ ...fmt, dec: Math.min(Math.round(v), 10) }))),
      row(t("fd.fmt.separators"), select(fmt.sep, SEPARATORS, (v) => writeFormat({ ...fmt, sep: v }))),
      row(t("fd.fmt.currency"), textInput(fmt.currency, (v) => writeFormat({ ...fmt, currency: v }))),
      check(t("fd.fmt.currencyFirst"), fmt.prepend, (v) => writeFormat({ ...fmt, prepend: v })),
      row(t("fd.fmt.negative"), select(fmt.neg === 2 || fmt.neg === 3 ? 2 : 0, [[0, "-1.234"], [2, "(1.234)"]], (v) => writeFormat({ ...fmt, neg: v }))),
    );
  } else if (formatType === "percent" && fmt.type === "percent") {
    formatRows.push(
      row(t("fd.fmt.decimals"), numberInput(fmt.dec, (v) => writeFormat({ ...fmt, dec: Math.min(Math.round(v), 10) }))),
      row(t("fd.fmt.separators"), select(fmt.sep, SEPARATORS, (v) => writeFormat({ ...fmt, sep: v }))),
    );
  } else if ((formatType === "date" && fmt.type === "date") || (formatType === "time" && fmt.type === "time")) {
    const patterns = fmt.type === "date" ? DATE_PATTERNS : TIME_PATTERNS;
    const items = (patterns.includes(fmt.pattern) ? patterns : [fmt.pattern, ...patterns]).map((p) => [p, p] as [string, string]);
    formatRows.push(row(t("fd.fmt.pattern"), select(fmt.pattern, items, (v) => writeFormat({ ...fmt, pattern: v }))));
  } else if (formatType === "mask" && fmt.type === "mask") {
    formatRows.push(row(t("fd.fmt.maskText"), textInput(fmt.mask, (v) => writeFormat(v.trim() ? { type: "mask", mask: v.trim() } : { type: "none" }))));
    const note = document.createElement("p");
    note.className = "fdNote";
    note.textContent = t("fd.fmt.maskHint");
    formatRows.push(note);
  } else if (formatType === "custom") {
    formatRows.push(
      stack(t("fd.script.format"), codeArea(d.format_script, (v) => draft("f", "custom", () => void setScripts((x) => { x.format_script = v; })))),
      stack(t("fd.script.keystroke"), codeArea(d.keystroke_script, (v) => draft("f", "custom", () => void setScripts((x) => { x.keystroke_script = v; })))),
    );
  }
  out.push(section(t("fd.sec.format"), formatRows));

  // Which values it takes.
  const parsedCheck = parseValidate(d.validate_script);
  const checkType = (drafts.get(`${key}:v`) ?? parsedCheck.type) as ValidateSpec["type"];
  const writeCheck = (spec: ValidateSpec) => {
    const script = buildValidate(spec);
    // A range without bounds is nothing yet: keep the rows open.
    if (spec.type === "range" && !script) draft("v", "range", null);
    else draft("v", spec.type, () => void setScripts((x) => { x.validate_script = script; }));
  };
  const bound = (v: string): number | null => {
    const n = Number(v.trim().replace(",", "."));
    return v.trim() === "" || !Number.isFinite(n) ? null : n;
  };
  const range = parsedCheck.type === "range" ? parsedCheck : { type: "range" as const, min: null, max: null };
  const checkRows: (Row | null | false)[] = [
    row(t("fd.check.type"), select<string>(checkType, [["none", t("fd.check.none")], ["range", t("fd.check.range")], ["custom", t("fd.script.custom")]],
      (v) => (v === "none" ? writeCheck({ type: "none" }) : draft("v", v, null)))),
  ];
  if (checkType === "range") {
    checkRows.push(
      row(t("fd.check.min"), textInput(range.min === null ? "" : String(range.min), (v) => writeCheck({ ...range, min: bound(v) }))),
      row(t("fd.check.max"), textInput(range.max === null ? "" : String(range.max), (v) => writeCheck({ ...range, max: bound(v) }))),
    );
  } else if (checkType === "custom") {
    checkRows.push(stack(t("fd.script.validate"), codeArea(d.validate_script, (v) => draft("v", "custom", () => void setScripts((x) => { x.validate_script = v; })))));
  }
  out.push(section(t("fd.sec.check"), checkRows));

  // Where its value comes from.
  const names = [...new Set(state.formFields.map((x) => x.id))].filter((n) => n !== f.id);
  const parsedCalc = parseCalc(d.calculate_script);
  const calcType = (drafts.get(`${key}:c`) ?? parsedCalc.type) as CalcSpec["type"];
  const writeCalc = (spec: CalcSpec) => {
    const script = buildCalc(spec, names);
    if (spec.type !== "none" && !script) {
      draft("c", spec.type, null);
      return;
    }
    draft("c", spec.type, () => void setScripts((x) => {
      // A calculated field is not typed into, unless the user says so.
      if (!x.calculate_script && script) x.readonly = true;
      x.calculate_script = script;
    }));
  };
  const simple = ["sum", "product", "average", "min", "max"] as CalcFunction[];
  const chosen = "fields" in parsedCalc ? parsedCalc.fields : [];
  const calcRows: (Row | null | false)[] = [
    row(t("fd.calc.type"), select<string>(calcType, [
      ["none", t("fd.calc.none")], ...simple.map((k) => [k, t(`fd.calc.${k}`)] as [string, string]), ["formula", t("fd.calc.formula")], ["custom", t("fd.script.custom")],
    ], (v) => {
      if (v === "none") writeCalc({ type: "none" });
      else if ((simple as string[]).includes(v)) writeCalc({ type: v as CalcFunction, fields: chosen });
      else draft("c", v, null);
    })),
  ];
  if ((simple as string[]).includes(calcType)) {
    const pick = document.createElement("div");
    pick.className = "fdPick";
    for (const n of names) {
      pick.appendChild(check(n, chosen.includes(n), (on) => writeCalc({ type: calcType as CalcFunction, fields: on ? [...chosen, n] : chosen.filter((c) => c !== n) })));
    }
    if (!names.length) pick.textContent = t("fd.calc.noFields");
    calcRows.push(stack(t("fd.calc.fields"), pick));
  } else if (calcType === "formula") {
    calcRows.push(stack(t("fd.calc.formulaText"), textInput(parsedCalc.type === "formula" ? parsedCalc.formula : "", (v) => {
      const r = formulaScript(v, names);
      if ("error" in r && r.error !== "empty") {
        setStatus(r.error === "unknown" ? t("fd.calc.unknown", { name: r.name ?? "" }) : t("fd.calc.syntax"));
        return;
      }
      writeCalc("error" in r ? { type: "none" } : { type: "formula", formula: v });
    })));
    const note = document.createElement("p");
    note.className = "fdNote";
    note.textContent = t("fd.calc.formulaHint");
    calcRows.push(note);
  } else if (calcType === "custom") {
    calcRows.push(stack(t("fd.script.calculate"), codeArea(d.calculate_script, (v) => draft("c", "custom", () => void setScripts((x) => {
      if (!x.calculate_script && v.trim()) x.readonly = true;
      x.calculate_script = v;
    })))));
  }
  out.push(section(t("fd.sec.calc"), calcRows));

  // The order of all calculations of the form.
  const calculated = [...new Map(state.formFields.filter((x) => x.design?.calculate_script).map((x) => [x.id, x])).values()]
    .sort((a, b) => (a.design?.calc_index ?? 1e9) - (b.design?.calc_index ?? 1e9));
  if (calculated.length > 1) {
    const order = calculated.map((x) => x.id);
    const write = (next: string[]) => void commit("set_form_calc_order", { names: next });
    const rows: Row[] = calculated.map((x, i) => {
      const r = document.createElement("div");
      r.className = "fdTabRow";
      r.classList.toggle("selected", x.id === f.id);
      const name = document.createElement("span");
      name.textContent = `${i + 1}. ${x.id}`;
      const btn = (text: string, tip: string, to: number, off: boolean) => {
        const b = document.createElement("button");
        b.type = "button";
        b.textContent = text;
        b.title = tip;
        b.disabled = off;
        b.addEventListener("click", () => {
          const next = order.filter((n) => n !== x.id);
          next.splice(to, 0, x.id);
          write(next);
        });
        return b;
      };
      r.append(name, btn("↑", t("fd.tab.up"), i - 1, i === 0), btn("↓", t("fd.tab.down"), i + 1, i === order.length - 1));
      return r;
    });
    const auto = document.createElement("button");
    auto.type = "button";
    auto.className = "fdWide";
    auto.textContent = t("fd.calc.autoOrder");
    auto.addEventListener("click", () => {
      const r = calcOrder(calculated.map((x) => ({ name: x.id, script: x.design?.calculate_script ?? "" })));
      if (r.cycle) setStatus(t("fd.calc.cycle", { name: r.cycle }));
      if (r.order.join("\n") !== order.join("\n")) write(r.order);
    });
    out.push(section(t("fd.sec.calcOrder"), [...rows, auto]));
  }
  return out;
}

function properties(f: FormFieldInfo): HTMLElement[] {
  const d = designOf(f);
  const set = (change: (x: FieldDesign) => void) => void updateDesign(change);
  const out: HTMLElement[] = [];
  const kind = f.kind;
  const isText = kind === "text";
  const isChoice = kind === "combobox" || kind === "listbox";
  const isBox = kind === "checkbox" || kind === "radio";
  const hasText = isText || isChoice || kind === "pushbutton";

  out.push(section(t("fd.sec.general"), [
    row(t("fd.kindLabel"), Object.assign(document.createElement("output"), { textContent: t(`fd.kind.${kind}`) })),
    row(kind === "radio" ? t("fd.group") : t("fd.name"), textInput(d.name, (v) => {
      const problem = nameProblem(v);
      if (problem) {
        setStatus(t(`fd.name.${problem}`));
        renderPanel();
        return;
      }
      void renameField(f, d, v.trim());
    })),
    row(t("fd.tooltip"), textInput(d.tooltip, (v) => set((x) => { x.tooltip = v; }))),
    row(t("fd.visibility"), select(d.visibility, [
      ["visible", t("fd.vis.visible")], ["hidden", t("fd.vis.hidden")],
      ["no_print", t("fd.vis.no_print")], ["print_only", t("fd.vis.print_only")],
    ], (v) => set((x) => { x.visibility = v; }))),
    kind !== "pushbutton" && check(t("fd.readonly"), d.readonly, (v) => set((x) => { x.readonly = v; })),
    kind !== "pushbutton" && check(t("fd.required"), d.required, (v) => set((x) => { x.required = v; })),
  ]));

  if (isText) {
    out.push(section(t("fd.sec.value"), [
      row(t("fd.value"), textInput(d.value, (v) => set((x) => { x.value = v; }))),
      row(t("fd.default"), textInput(d.default_value, (v) => set((x) => { x.default_value = v; }))),
      check(t("fd.multiline"), d.multiline, (v) => set((x) => { x.multiline = v; })),
      check(t("fd.password"), d.password, (v) => set((x) => { x.password = v; })),
      row(t("fd.maxLen"), numberInput(d.max_len, (v) => set((x) => { x.max_len = Math.round(v); }))),
      check(t("fd.comb"), d.comb, (v) => set((x) => { x.comb = v; })),
    ]));
  } else if (isChoice) {
    const entries: [string, string][] = [["", t("fd.none")], ...d.options.map((o) => [o.export, o.label] as [string, string])];
    out.push(section(t("fd.sec.value"), [
      stack(t("fd.options"), optionsEditor(d, updateDesign)),
      row(t("fd.value"), select(d.value, entries, (v) => set((x) => { x.value = v; }))),
      row(t("fd.default"), select(d.default_value, entries, (v) => set((x) => { x.default_value = v; }))),
      kind === "combobox" && check(t("fd.editable"), d.editable, (v) => set((x) => { x.editable = v; })),
      kind === "listbox" && check(t("fd.multiSelect"), d.multi_select, (v) => set((x) => { x.multi_select = v; })),
      check(t("fd.sorted"), d.sorted, (v) => set((x) => { x.sorted = v; })),
    ]));
  } else if (isBox) {
    out.push(section(t("fd.sec.value"), [
      row(t("fd.exportValue"), textInput(d.export_value, (v) => set((x) => { x.export_value = v.trim(); }))),
      check(t("fd.checked"), d.checked, (v) => set((x) => { x.checked = v; })),
      check(t("fd.defaultChecked"), d.default_checked, (v) => set((x) => { x.default_checked = v; })),
      row(t("fd.mark"), select(d.check_style, (["check", "cross", "circle", "square", "diamond", "star"] as const).map((m) => [m, t(`fd.markStyle.${m}`)] as [typeof m, string]), (v) => set((x) => { x.check_style = v; }))),
    ]));
  } else if (kind === "pushbutton") {
    out.push(section(t("fd.sec.value"), [row(t("fd.caption"), textInput(d.caption, (v) => set((x) => { x.caption = v; })))]));
  }

  if (kind === "pushbutton") out.push(actionSection(f, d));
  if (isText) out.push(...scriptSections(f, d));
  out.push(rulesSection([f]));
  if (kind !== "signature") out.push(tabSection(f, d));

  out.push(section(t("fd.sec.look"), [
    hasText && row(t("fd.font"), select(d.font_family, [["Helv", "Helvetica"], ["Times", "Times"], ["Cour", "Courier"]], (v) => set((x) => { x.font_family = v; }))),
    hasText && row(t("fd.fontSize"), numberInput(d.font_size, (v) => set((x) => { x.font_size = v; }), 0, 0.5)),
    hasText && check(t("fd.bold"), d.bold, (v) => set((x) => { x.bold = v; })),
    hasText && check(t("fd.italic"), d.italic, (v) => set((x) => { x.italic = v; })),
    (isText || isChoice) && row(t("fd.align"), select(d.align, [[0, t("fd.align.left")], [1, t("fd.align.center")], [2, t("fd.align.right")]], (v) => set((x) => { x.align = v; }))),
    kind !== "signature" && row(isBox ? t("fd.markColor") : t("fd.textColor"), colorInput(d.text_color, false, (v) => set((x) => { x.text_color = v ?? [0, 0, 0]; }))),
    row(t("fd.borderColor"), colorInput(d.border_color, true, (v) => set((x) => { x.border_color = v; }))),
    row(t("fd.fillColor"), colorInput(d.fill_color, true, (v) => set((x) => { x.fill_color = v; }))),
    row(t("fd.borderWidth"), numberInput(d.border_width, (v) => set((x) => { x.border_width = v; }), 0, 0.5)),
    row(t("fd.borderStyle"), select(d.border_style, (["solid", "dashed", "beveled", "inset", "underline"] as const).map((s) => [s, t(`fd.border.${s}`)] as [typeof s, string]), (v) => set((x) => { x.border_style = v; }))),
  ]));

  const b = boxOf(f);
  const p = pageOf(f.page);
  if (b && p) {
    const place = (change: (box: Box) => void) => {
      const next = { ...b };
      change(next);
      const [inside] = moveBoxes([{ ...next, w: Math.max(Math.min(next.w, p.shown.w), 6), h: Math.max(Math.min(next.h, p.shown.h), 6) }], 0, 0, p.shown);
      void commit("update_form_fields", { edits: [edit(f, d, inside)] });
    };
    const mm = (v: number) => Math.round((v / MM) * 10) / 10;
    out.push(section(t("fd.sec.place"), [
      row(t("fd.x"), numberInput(mm(b.x), (v) => place((x) => { x.x = v * MM; }), 0, 0.5)),
      row(t("fd.y"), numberInput(mm(b.y), (v) => place((x) => { x.y = v * MM; }), 0, 0.5)),
      row(t("fd.width"), numberInput(mm(b.w), (v) => place((x) => { x.w = v * MM; }), 1, 0.5)),
      row(t("fd.height"), numberInput(mm(b.h), (v) => place((x) => { x.h = v * MM; }), 1, 0.5)),
    ]));
  }
  return out;
}

function renderPanel() {
  const body = document.getElementById("formDesignBody");
  if (!body || !fd.on) return;
  // Keep what the user is typing when a refresh comes in between.
  const typing = document.activeElement as HTMLInputElement | null;
  if (typing && body.contains(typing) && typing.matches("input[type=text], input[type=number], textarea") && typing.value !== typing.defaultValue) return;
  // The line for a new entry keeps the caret, so entries can be typed one
  // after the other.
  const adding = typing?.id === "fdNewOption";
  const scroll = body.scrollTop;
  body.replaceChildren();
  const fields = selectedFields();
  if (fd.tabView) {
    body.append(...tabPanel());
    body.scrollTop = scroll;
    return;
  }
  if (fd.checkView) {
    body.append(...checkPanel());
    body.scrollTop = scroll;
    return;
  }
  if (fd.suggestions.length) body.append(suggestionSection());
  if (fields.length === 1) {
    body.append(...properties(fields[0]));
  } else if (fields.length > 1) {
    const all = (pick: (d: FieldDesign) => boolean) => fields.every((f) => pick(designOf(f)));
    body.append(section(t("fd.many", { n: fields.length }), [
      check(t("fd.readonly"), all((d) => d.readonly), (v) => void updateDesign((x) => { x.readonly = v; })),
      check(t("fd.required"), all((d) => d.required), (v) => void updateDesign((x) => { x.required = v; })),
      row(t("fd.visibility"), select(designOf(fields[0]).visibility, [
        ["visible", t("fd.vis.visible")], ["hidden", t("fd.vis.hidden")],
        ["no_print", t("fd.vis.no_print")], ["print_only", t("fd.vis.print_only")],
      ], (v) => void updateDesign((x) => { x.visibility = v; }))),
    ]), rulesSection(fields));
  }
  const listTitle = document.createElement("h4");
  listTitle.textContent = t("fd.fields", { n: state.formFields.length });
  body.append(listTitle, fieldList());
  body.scrollTop = scroll;
  if (adding) document.getElementById("fdNewOption")?.focus();
}

// ---------- Wiring ----------

/** Called when the fields of a page have been (re)read or its slot redrawn. */
function onFieldsRendered(pageIdx: number) {
  if (!fd.on) return;
  // Selection survives a reload as long as its widgets still exist.
  const keys = new Set(state.formFields.map(keyOf));
  for (const k of [...fd.selected]) if (!keys.has(k)) fd.selected.delete(k);
  if (fd.selectNames && fd.selectNames.before !== state.formFields) {
    const names = fd.selectNames.names;
    fd.selected = new Set(state.formFields.filter((f) => names.has(f.id)).map(keyOf));
    fd.selectNames = null;
  }
  if (fd.selectByName) {
    const f = state.formFields.find((x) => x.id === fd.selectByName);
    if (f) {
      fd.selected = new Set([keyOf(f)]);
      fd.selectByName = null;
    }
  }
  loadRules();
  renderDesignFor(pageIdx);
  renderPanel();
  syncToolbar();
}

export function initFormDesign() {
  callbacks.renderFormDesignFor = onFieldsRendered;
  // The "forms" ribbon tab is the designer: on while it is open.
  callbacks.ribbonTabChanged = syncWithTab;
  document.getElementById("formDesignCloseBtn")?.addEventListener("click", () => document.querySelector<HTMLElement>('.ribbonTab[data-ribbon-tab="sign"]')?.click());
  document.getElementById("fdDeleteBtn")?.addEventListener("click", () => void deleteSelected());
  document.querySelectorAll<HTMLButtonElement>(".fdTool").forEach((b) =>
    b.addEventListener("click", () => setTool(b.dataset.kind as FormFieldKind)));
  document.querySelectorAll<HTMLButtonElement>(".fdArr").forEach((b) =>
    b.addEventListener("click", () => void arrange(b.dataset.arr ?? "")));
  document.getElementById("fdAllPagesBtn")?.addEventListener("click", () => void copyToAllPages());
  document.getElementById("fdTabBtn")?.addEventListener("click", () => setTabView(!fd.tabView));
  document.getElementById("fdDetectBtn")?.addEventListener("click", () => void detectFields());
  document.getElementById("fdCheckBtn")?.addEventListener("click", () => {
    fd.checkView = !fd.checkView;
    if (fd.checkView) { fd.tabView = false; fd.pick = null; }
    renderAll();
  });
  document.getElementById("fdGridBtn")?.addEventListener("click", () => {
    fd.grid = !fd.grid;
    localStorage.setItem(GRID_KEY, fd.grid ? "1" : "0");
    syncToolbar();
  });
  // Before the page tools, which listen on the document.
  document.getElementById("viewer")?.addEventListener("pointerdown", onPointerDown);
  document.addEventListener("keydown", onKeyDown, true);
  // Another document: start over (selection and tool belong to the old one).
  document.addEventListener("rustpdf:doc-changed", () => {
    setFormDesign(false);
    syncWithTab();
  });
  syncToolbar();
}
