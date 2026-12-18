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
    format_script: "", keystroke_script: "", validate_script: "", calculate_script: "",
    action: "none", action_fields: [], action_page: 0, action_uri: "", action_script: "",
    tab_skip: false, tab_next: "", tab_next_op: "", tab_next_value: "",
  };
}

// ---------- Arranging (part 2 of #74) ----------

export type Align = "left" | "hcenter" | "right" | "top" | "vcenter" | "bottom";

/** The smallest box around `boxes`. */
export function unionBox(boxes: Box[]): Box {
  const x = Math.min(...boxes.map((b) => b.x)), y = Math.min(...boxes.map((b) => b.y));
  return { x, y, w: Math.max(...boxes.map((b) => b.x + b.w)) - x, h: Math.max(...boxes.map((b) => b.y + b.h)) - y };
}

/** Lines the boxes up on an edge or the middle of the box around them. */
export function alignBoxes(boxes: Box[], how: Align): Box[] {
  if (boxes.length < 2) return boxes.map((b) => ({ ...b }));
  const u = unionBox(boxes);
  return boxes.map((b) => {
    switch (how) {
      case "left": return { ...b, x: u.x };
      case "hcenter": return { ...b, x: u.x + (u.w - b.w) / 2 };
      case "right": return { ...b, x: u.x + u.w - b.w };
      case "top": return { ...b, y: u.y };
      case "vcenter": return { ...b, y: u.y + (u.h - b.h) / 2 };
      case "bottom": return { ...b, y: u.y + u.h - b.h };
    }
  });
}

/** Gives every box the width or height of the largest. */
export function sameSize(boxes: Box[], side: "width" | "height", page: { w: number; h: number }): Box[] {
  if (boxes.length < 2) return boxes.map((b) => ({ ...b }));
  const k = side === "width" ? "w" : "h";
  const most = Math.max(...boxes.map((b) => b[k]));
  return boxes.map((b) => clampBox({ ...b, [k]: most }, page));
}

/** Equal gaps between the boxes along an axis; the outer two stay. */
export function distributeBoxes(boxes: Box[], axis: "h" | "v"): Box[] {
  if (boxes.length < 3) return boxes.map((b) => ({ ...b }));
  const pos = axis === "h" ? "x" : "y", len = axis === "h" ? "w" : "h";
  const order = boxes.map((_, i) => i).sort((a, b) => boxes[a][pos] - boxes[b][pos] || a - b);
  const first = boxes[order[0]], last = boxes[order[order.length - 1]];
  const free = last[pos] + last[len] - first[pos] - boxes.reduce((s, b) => s + b[len], 0);
  const gap = free / (boxes.length - 1);
  const out = boxes.map((b) => ({ ...b }));
  let at = first[pos];
  for (const i of order) {
    out[i][pos] = at;
    at += boxes[i][len] + gap;
  }
  return out;
}

/** Boxes that `area` touches (rubber-band selection). */
export function boxesIn(area: Box, boxes: Box[]): number[] {
  return boxes.flatMap((b, i) => (b.x < area.x + area.w && b.x + b.w > area.x && b.y < area.y + area.h && b.y + b.h > area.y ? [i] : []));
}

export type Snap = { dx: number; dy: number; guideX: number | null; guideY: number | null };

/** A move of `boxes` by (dx, dy) that catches on what is near: an edge or
 * the middle of another field or of the page (a guide line shows where),
 * else the grid when `grid` > 0. `tol` is how near, in points. */
export function snapMove(boxes: Box[], others: Box[], dx: number, dy: number, page: { w: number; h: number }, grid: number, tol: number): Snap {
  const u = unionBox(boxes);
  const axis = (pos: "x" | "y", len: "w" | "h", d: number, size: number): { d: number; guide: number | null } => {
    const lines = [0, size / 2, size, ...others.flatMap((o) => [o[pos], o[pos] + o[len] / 2, o[pos] + o[len]])];
    let best: { d: number; guide: number | null } = { d, guide: null };
    let nearest = tol;
    for (const part of [0, u[len] / 2, u[len]]) {
      const at = u[pos] + d + part;
      for (const line of lines) {
        const off = Math.abs(line - at);
        if (off < nearest) {
          nearest = off;
          best = { d: line - part - u[pos], guide: line };
        }
      }
    }
    if (best.guide === null && grid > 0) best = { d: Math.round((u[pos] + d) / grid) * grid - u[pos], guide: null };
    return best;
  };
  const x = axis("x", "w", dx, page.w), y = axis("y", "h", dy, page.h);
  return { dx: x.d, dy: y.d, guideX: x.guide, guideY: y.guide };
}

/** The order in which Tab walks through boxes: row by row (left to right,
 * then down) or column by column (top to bottom, then right). Boxes whose
 * middle lies within the first box of a row (column) belong to it. */
export function tabSort(boxes: Box[], mode: "rows" | "columns"): number[] {
  const main = mode === "rows" ? "y" : "x", mainLen = mode === "rows" ? "h" : "w", cross = mode === "rows" ? "x" : "y";
  const left = boxes.map((_, i) => i).sort((a, b) => boxes[a][main] - boxes[b][main] || boxes[a][cross] - boxes[b][cross] || a - b);
  const out: number[] = [];
  while (left.length) {
    const head = boxes[left[0]];
    const line = left.filter((i) => {
      const mid = boxes[i][main] + boxes[i][mainLen] / 2;
      return i === left[0] || (mid >= head[main] && mid <= head[main] + head[mainLen]);
    });
    line.sort((a, b) => boxes[a][cross] - boxes[b][cross] || a - b);
    out.push(...line);
    for (const i of line) left.splice(left.indexOf(i), 1);
  }
  return out;
}

/** Fields in the order Tab walks through them: page by page, and on a page
 * as its /Tabs says, by rows ("R") or columns ("C"), else in the order of
 * the page's annotations. */
export function fieldTabOrder<T extends { page: number; annot_index?: number; rect_pt: RectPt; page_tabs?: string | null }>(fields: T[]): T[] {
  const pages = new Map<number, T[]>();
  for (const f of fields) pages.set(f.page, [...(pages.get(f.page) ?? []), f]);
  return [...pages.keys()].sort((a, b) => a - b).flatMap((p) => {
    const list = pages.get(p)!;
    const mode = list[0].page_tabs;
    if (mode === "R" || mode === "C") {
      const boxes = list.map((f) => ({ x: f.rect_pt.x0, y: f.rect_pt.y0, w: f.rect_pt.x1 - f.rect_pt.x0, h: f.rect_pt.y1 - f.rect_pt.y0 }));
      return tabSort(boxes, mode === "R" ? "rows" : "columns").map((i) => list[i]);
    }
    return [...list].sort((a, b) => (a.annot_index ?? 0) - (b.annot_index ?? 0));
  });
}

/** Whether a field's jump ("after this field go to ...") is taken for the
 * field's value. `op`: "" always, else is, isNot, empty, notEmpty,
 * checked, unchecked. A box that is not ticked has "Off". */
export function jumpHolds(op: string, wanted: string, value: string): boolean {
  switch (op) {
    case "": return true;
    case "is": return value === wanted;
    case "isNot": return value !== wanted;
    case "empty": return value === "";
    case "notEmpty": return value !== "";
    case "checked": return value !== "" && value !== "Off";
    case "unchecked": return value === "" || value === "Off";
    default: return false;
  }
}

type TabStop = { id: string; design?: { tab_skip: boolean; tab_next: string; tab_next_op: string; tab_next_value: string } | null };

/** Where Tab goes from place `at` of `order` (fields in tab order): to the
 * field the one at `at` names when its jump holds for `value` (forward
 * only), else to the next field that Tab does not pass by. Null: nowhere
 * else to go. */
export function tabStep<T extends TabStop>(order: T[], at: number, dir: 1 | -1, value: string): T | null {
  const from = order[at];
  if (!from) return null;
  const d = from.design;
  if (dir === 1 && d?.tab_next && jumpHolds(d.tab_next_op, d.tab_next_value, value)) {
    const target = order.find((f) => f.id === d.tab_next);
    if (target && target !== from) return target;
  }
  for (let i = 1; i < order.length; i++) {
    const f = order[(at + dir * i + order.length * i) % order.length];
    if (!f.design?.tab_skip && f !== from) return f;
  }
  return null;
}
