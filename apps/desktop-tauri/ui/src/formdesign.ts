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
import type { DocSnapshot, FieldDesign, FormFieldInfo, FormFieldKind, Slot } from "./types";
import { state, callbacks } from "./state";
import { t } from "./i18n";
import { setStatus } from "./dom";
import { applyDocSnapshot } from "./doc";
import { effectiveRotation } from "./viewer";
import { fieldBoxPercent, shownRect } from "./form-geom";
import {
  HANDLES, defaultDesign, moveBoxes, nameProblem, newFieldBox, pageRect, resizeBox, shownPage, uniqueName,
  type Box, type Handle,
} from "./formdesign-geom";
import { disarmAllTools, findSlotFromTarget } from "./annot";

/** A pointer movement below this many CSS pixels is a click, not a drag. */
const DRAG_SLOP = 3;
/** Points per millimetre. */
const MM = 72 / 25.4;

type Drag =
  | { mode: "create"; page: number; kind: FormFieldKind; start: { x: number; y: number }; el: HTMLElement }
  | { mode: "move"; page: number; keys: string[]; boxes: Box[]; start: { x: number; y: number }; px: { x: number; y: number }; moved: boolean; now: Box[] }
  | { mode: "resize"; page: number; key: string; box: Box; handle: Handle; start: { x: number; y: number }; now: Box };

const fd = {
  on: false,
  tool: null as FormFieldKind | null,
  /** Selected widgets, as `page:annot_index`. */
  selected: new Set<string>(),
  drag: null as Drag | null,
  /** Name of a field just created: selected once it shows up. */
  selectByName: null as string | null,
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
  const single = fd.selected.size === 1;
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
  } else if (fd.selected.size) {
    fd.selected.clear();
    renderAll();
  }
  if (fd.drag) {
    window.addEventListener("pointermove", onPointerMove);
    window.addEventListener("pointerup", onPointerUp, { once: true });
  }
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
  if (drag.mode === "create") {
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
    drag.now = moveBoxes(drag.boxes, dx, dy, p.shown);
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
  if (ev.key === "Escape") {
    if (fd.tool) setTool(null);
    else if (fd.selected.size) {
      fd.selected.clear();
      renderAll();
    } else return;
  } else if ((ev.key === "Delete" || ev.key === "Backspace") && fd.selected.size) {
    void deleteSelected();
  } else if (arrows[ev.key] && fd.selected.size) {
    void nudge(...arrows[ev.key]);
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
      set((x) => { x.name = v.trim(); });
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
    ]));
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
  if (fd.selectByName) {
    const f = state.formFields.find((x) => x.id === fd.selectByName);
    if (f) {
      fd.selected = new Set([keyOf(f)]);
      fd.selectByName = null;
    }
  }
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
