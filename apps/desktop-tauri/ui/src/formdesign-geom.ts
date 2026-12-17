// Geometry and naming of the form designer (#74): where a field box goes
// when it is drawn, moved or resized, and what a new field is called.
//
// Boxes are handled in the page as shown (view rotation applied, points,
// top-left origin, see `shownRect`) because that is what the pointer moves
// in, and turned back into the page's own coordinates for the backend.
//
// Pure, no DOM: tested with `pnpm test`.

import type { FieldDesign, FormFieldKind, PageSize, RectPt } from "./types";

/** A box in points of the page as shown. */
export type Box = { x: number; y: number; w: number; h: number };

/** Smallest side of a field, in points. */
export const MIN_SIDE = 6;

/** Size of the page as shown at view rotation `rot`. */
export function shownPage(rot: number, sz: PageSize): { w: number; h: number } {
  return rot & 1 ? { w: sz.height_pt, h: sz.width_pt } : { w: sz.width_pt, h: sz.height_pt };
}

/** Inverse of `shownRect`: a box of the shown page in the page's own
 * coordinates. */
export function pageRect(b: Box, rot: number, sz: PageSize): RectPt {
  const w0 = sz.width_pt, h0 = sz.height_pt;
  switch (rot & 3) {
    case 1: return { x0: b.y, y0: h0 - b.x - b.w, x1: b.y + b.h, y1: h0 - b.x };
    case 2: return { x0: w0 - b.x - b.w, y0: h0 - b.y - b.h, x1: w0 - b.x, y1: h0 - b.y };
    case 3: return { x0: w0 - b.y - b.h, y0: b.x, x1: w0 - b.y, y1: b.x + b.w };
    default: return { x0: b.x, y0: b.y, x1: b.x + b.w, y1: b.y + b.h };
  }
}

/** `b` moved back inside a page of `page` (its size is kept, unless it is
 * larger than the page). */
export function clampBox(b: Box, page: { w: number; h: number }): Box {
  const w = Math.min(b.w, page.w), h = Math.min(b.h, page.h);
  return { x: Math.min(Math.max(b.x, 0), page.w - w), y: Math.min(Math.max(b.y, 0), page.h - h), w, h };
}

/** The box spanned by two corners (a drag from `a` to `b`), inside the page. */
export function dragBox(a: { x: number; y: number }, b: { x: number; y: number }, page: { w: number; h: number }): Box {
  const cx = (v: number) => Math.min(Math.max(v, 0), page.w);
  const cy = (v: number) => Math.min(Math.max(v, 0), page.h);
  const x0 = cx(Math.min(a.x, b.x)), x1 = cx(Math.max(a.x, b.x));
  const y0 = cy(Math.min(a.y, b.y)), y1 = cy(Math.max(a.y, b.y));
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** The eight handles of a selected box: which edges each one moves. */
export const HANDLES = ["nw", "n", "ne", "e", "se", "s", "sw", "w"] as const;
export type Handle = (typeof HANDLES)[number];

/** `b` with the edges of `handle` moved by (`dx`, `dy`). An edge stops at
 * the page border and `MIN_SIDE` before the opposite edge. */
export function resizeBox(b: Box, handle: Handle, dx: number, dy: number, page: { w: number; h: number }): Box {
  let x0 = b.x, y0 = b.y, x1 = b.x + b.w, y1 = b.y + b.h;
  if (handle.includes("w")) x0 = Math.min(Math.max(x0 + dx, 0), x1 - MIN_SIDE);
  if (handle.includes("e")) x1 = Math.max(Math.min(x1 + dx, page.w), x0 + MIN_SIDE);
  if (handle.includes("n")) y0 = Math.min(Math.max(y0 + dy, 0), y1 - MIN_SIDE);
  if (handle.includes("s")) y1 = Math.max(Math.min(y1 + dy, page.h), y0 + MIN_SIDE);
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** Several boxes moved together by (`dx`, `dy`): the offset is cut so that
 * none of them leaves the page. */
export function moveBoxes(boxes: Box[], dx: number, dy: number, page: { w: number; h: number }): Box[] {
  if (!boxes.length) return [];
  const minX = Math.min(...boxes.map((b) => b.x)), maxX = Math.max(...boxes.map((b) => b.x + b.w));
  const minY = Math.min(...boxes.map((b) => b.y)), maxY = Math.max(...boxes.map((b) => b.y + b.h));
  const ox = Math.min(Math.max(dx, -minX), Math.max(page.w - maxX, -minX));
  const oy = Math.min(Math.max(dy, -minY), Math.max(page.h - maxY, -minY));
  return boxes.map((b) => ({ ...b, x: b.x + ox, y: b.y + oy }));
}

/** Size of a field made by a click instead of a drag. */
export function defaultSize(kind: FormFieldKind): { w: number; h: number } {
  switch (kind) {
    case "checkbox": case "radio": return { w: 14, h: 14 };
    case "listbox": return { w: 150, h: 60 };
    case "pushbutton": return { w: 100, h: 24 };
    case "signature": return { w: 200, h: 50 };
    default: return { w: 150, h: 22 };
  }
}

/** The box of a new field: the drag, or the default size at the click when
 * the drag was too small to be meant. Check boxes and radio buttons stay
 * square. */
export function newFieldBox(kind: FormFieldKind, a: { x: number; y: number }, b: { x: number; y: number }, page: { w: number; h: number }): Box {
  let box = dragBox(a, b, page);
  if (box.w < MIN_SIDE || box.h < MIN_SIDE) {
    const d = defaultSize(kind);
    box = clampBox({ x: a.x, y: a.y, w: d.w, h: d.h }, page);
  } else if (kind === "checkbox" || kind === "radio") {
    const side = Math.min(box.w, box.h);
    box = { ...box, w: side, h: side };
  }
  return box;
}

/** A name that no field has yet: `base` (a word for the kind of field, in
 * the language of the interface) with the first free number. */
export function uniqueName(base: string, taken: Iterable<string>): string {
  const used = new Set(taken);
  for (let n = 1; ; n++) {
    const name = `${base}${n}`;
    if (!used.has(name)) return name;
  }
}

/** Why `name` cannot be a field name, or null: parts separated by dots,
 * none empty. */
export function nameProblem(name: string): "empty" | "dots" | null {
  if (!name.trim()) return "empty";
  return name.split(".").some((p) => !p.trim()) ? "dots" : null;
}

/** What a new field of `kind` starts with. */
export function defaultDesign(kind: FormFieldKind, name: string): FieldDesign {
  const box = kind === "checkbox" || kind === "radio";
  return {
    kind, name, tooltip: "", value: "", default_value: "",
    checked: false, default_checked: false,
    readonly: false, required: false, no_export: false, visibility: "visible",
    multiline: false, password: false, comb: false, no_scroll: false, max_len: 0,
    options: [], editable: false, sorted: false, multi_select: false, commit_on_change: false,
    export_value: "", check_style: kind === "radio" ? "circle" : "check", caption: "",
    font_family: "Helv", bold: false, italic: false, font_size: 0,
    text_color: [0, 0, 0], align: 0,
    border_color: [0, 0, 0], fill_color: kind === "pushbutton" ? [0.9, 0.9, 0.9] : box ? [1, 1, 1] : null,
    border_width: 1, border_style: "solid", turns: 0,
  };
}
