// Form designer (#74): boxes drawn, moved and resized on the page as shown
// end up at the right place of the page itself, and stay on it.
import assert from "node:assert/strict";
import { test } from "node:test";
import { shownRect } from "../src/form-geom.ts";
import { clampBox, defaultDesign, defaultSize, dragBox, moveBoxes, nameProblem, newFieldBox, pageRect, resizeBox, shownPage, uniqueName, MIN_SIDE } from "../src/formdesign-geom.ts";

const sz = { width_pt: 612, height_pt: 792 };

test("a box of the shown page maps back to the page at every view rotation", () => {
  const r = { x0: 72, y0: 100, x1: 272, y1: 122 };
  for (const rot of [0, 1, 2, 3]) {
    const s = shownRect(r, rot, sz);
    assert.deepEqual(pageRect({ x: s.x, y: s.y, w: s.w, h: s.h }, rot, sz), r, `rotation ${rot}`);
    assert.deepEqual(shownPage(rot, sz), { w: s.pageW, h: s.pageH });
  }
});

test("a drag gives the box between its corners, cut at the page", () => {
  const page = shownPage(0, sz);
  assert.deepEqual(dragBox({ x: 300, y: 200 }, { x: 100, y: 150 }, page), { x: 100, y: 150, w: 200, h: 50 });
  assert.deepEqual(dragBox({ x: 600, y: 780 }, { x: 700, y: 900 }, page), { x: 600, y: 780, w: 12, h: 12 });
  assert.deepEqual(dragBox({ x: -20, y: -5 }, { x: 30, y: 40 }, page), { x: 0, y: 0, w: 30, h: 40 });
});

test("a click makes a field of the default size, on the page", () => {
  const page = shownPage(0, sz);
  const at = { x: 100, y: 100 };
  assert.deepEqual(newFieldBox("text", at, { x: 102, y: 101 }, page), { x: 100, y: 100, w: 150, h: 22 });
  assert.deepEqual(newFieldBox("checkbox", at, at, page), { x: 100, y: 100, w: 14, h: 14 });
  // Near the border the field is moved in, not cut.
  assert.deepEqual(newFieldBox("signature", { x: 600, y: 780 }, { x: 600, y: 780 }, page), { x: 412, y: 742, w: 200, h: 50 });
  // A real drag is taken as drawn; check boxes and radio buttons stay square.
  assert.deepEqual(newFieldBox("text", at, { x: 180, y: 140 }, page), { x: 100, y: 100, w: 80, h: 40 });
  assert.deepEqual(newFieldBox("radio", at, { x: 180, y: 130 }, page), { x: 100, y: 100, w: 30, h: 30 });
  for (const kind of ["text", "checkbox", "radio", "combobox", "listbox", "pushbutton", "signature"]) {
    const d = defaultSize(kind);
    assert.ok(d.w >= MIN_SIDE && d.h >= MIN_SIDE, kind);
  }
});

test("resizing moves the edges of the handle and stops at the page and at the smallest size", () => {
  const page = shownPage(0, sz);
  const b = { x: 100, y: 100, w: 200, h: 40 };
  assert.deepEqual(resizeBox(b, "se", 20, 10, page), { x: 100, y: 100, w: 220, h: 50 });
  assert.deepEqual(resizeBox(b, "nw", 20, 10, page), { x: 120, y: 110, w: 180, h: 30 });
  assert.deepEqual(resizeBox(b, "n", 999, -30, page), { x: 100, y: 70, w: 200, h: 70 });
  assert.deepEqual(resizeBox(b, "e", -500, 0, page), { x: 100, y: 100, w: MIN_SIDE, h: 40 });
  assert.deepEqual(resizeBox(b, "w", 500, 0, page), { x: 300 - MIN_SIDE, y: 100, w: MIN_SIDE, h: 40 });
  assert.deepEqual(resizeBox(b, "e", 5000, 0, page), { x: 100, y: 100, w: 512, h: 40 });
  assert.deepEqual(resizeBox(b, "nw", -5000, -5000, page), { x: 0, y: 0, w: 300, h: 140 });
});

test("a group moves as one and stays on the page", () => {
  const page = shownPage(0, sz);
  const boxes = [{ x: 10, y: 10, w: 100, h: 20 }, { x: 400, y: 700, w: 200, h: 50 }];
  assert.deepEqual(moveBoxes(boxes, 5, 5, page), [{ x: 15, y: 15, w: 100, h: 20 }, { x: 405, y: 705, w: 200, h: 50 }]);
  // Right and bottom: the second box hits the border after 12 and 42.
  assert.deepEqual(moveBoxes(boxes, 100, 100, page), [{ x: 22, y: 52, w: 100, h: 20 }, { x: 412, y: 742, w: 200, h: 50 }]);
  assert.deepEqual(moveBoxes(boxes, -100, -100, page), [{ x: 0, y: 0, w: 100, h: 20 }, { x: 390, y: 690, w: 200, h: 50 }]);
  assert.deepEqual(moveBoxes([], 5, 5, page), []);
  assert.deepEqual(clampBox({ x: 700, y: -10, w: 50, h: 20 }, page), { x: 562, y: 0, w: 50, h: 20 });
});

test("new fields get a free name and names are checked", () => {
  assert.equal(uniqueName("Text", []), "Text1");
  assert.equal(uniqueName("Text", ["Text1", "Text2", "text3", "Text4"]), "Text3");
  assert.equal(nameProblem("kunde.name"), null);
  assert.equal(nameProblem("  "), "empty");
  assert.equal(nameProblem("a..b"), "dots");
  assert.equal(nameProblem("a."), "dots");
});

test("a new field starts visible, unlocked and with a border", () => {
  const d = defaultDesign("text", "Text1");
  assert.deepEqual([d.kind, d.name, d.readonly, d.required, d.visibility, d.border_width], ["text", "Text1", false, false, "visible", 1]);
  assert.equal(defaultDesign("radio", "r").check_style, "circle");
  assert.equal(defaultDesign("checkbox", "c").check_style, "check");
  assert.deepEqual(defaultDesign("pushbutton", "b").fill_color, [0.9, 0.9, 0.9]);
});

// ---------- Arranging ----------
import { alignBoxes, boxesIn, distributeBoxes, sameSize, snapMove, tabSort, unionBox } from "../src/formdesign-geom.ts";

const page = { w: 612, h: 792 };
const three = [{ x: 50, y: 100, w: 100, h: 20 }, { x: 80, y: 150, w: 60, h: 30 }, { x: 200, y: 120, w: 40, h: 10 }];

test("aligning keeps sizes and lines the boxes up on the box around them", () => {
  assert.deepEqual(unionBox(three), { x: 50, y: 100, w: 190, h: 80 });
  assert.deepEqual(alignBoxes(three, "left").map((b) => b.x), [50, 50, 50]);
  assert.deepEqual(alignBoxes(three, "right").map((b) => b.x + b.w), [240, 240, 240]);
  assert.deepEqual(alignBoxes(three, "hcenter").map((b) => b.x + b.w / 2), [145, 145, 145]);
  assert.deepEqual(alignBoxes(three, "top").map((b) => b.y), [100, 100, 100]);
  assert.deepEqual(alignBoxes(three, "bottom").map((b) => b.y + b.h), [180, 180, 180]);
  assert.deepEqual(alignBoxes(three, "vcenter").map((b) => b.y + b.h / 2), [140, 140, 140]);
  for (const how of ["left", "hcenter", "right", "top", "vcenter", "bottom"]) {
    assert.deepEqual(alignBoxes(three, how).map((b) => [b.w, b.h]), three.map((b) => [b.w, b.h]));
  }
  // One box alone has nothing to line up with.
  assert.deepEqual(alignBoxes([three[0]], "right"), [three[0]]);
});

test("same size takes the largest, distributing makes the gaps equal", () => {
  assert.deepEqual(sameSize(three, "width", page).map((b) => b.w), [100, 100, 100]);
  assert.deepEqual(sameSize(three, "height", page).map((b) => b.h), [30, 30, 30]);
  const h = distributeBoxes(three, "h");
  // Outer boxes stay; the gaps are (190 - 200) / 2 = -5 each (they overlap).
  assert.deepEqual([h[0].x, h[2].x], [50, 200]);
  assert.equal(h[1].x - (h[0].x + h[0].w), h[2].x - (h[1].x + h[1].w));
  const v = distributeBoxes(three, "v");
  // By position: box 0 (y 100), box 2 (y 120), box 1 (y 150).
  assert.deepEqual([v[0].y, v[1].y], [100, 150]);
  assert.equal(v[2].y - (v[0].y + v[0].h), v[1].y - (v[2].y + v[2].h));
  assert.deepEqual(distributeBoxes(three.slice(0, 2), "h"), three.slice(0, 2));
});

test("the rubber band takes every box it touches", () => {
  assert.deepEqual(boxesIn({ x: 0, y: 0, w: 60, h: 110 }, three), [0]);
  assert.deepEqual(boxesIn({ x: 70, y: 110, w: 140, h: 50 }, three), [0, 1, 2]);
  assert.deepEqual(boxesIn({ x: 300, y: 300, w: 10, h: 10 }, three), []);
});

test("a move catches on other fields, the page middle and the grid", () => {
  const b = [{ x: 100, y: 300, w: 80, h: 20 }];
  const other = [{ x: 300, y: 500, w: 100, h: 20 }];
  // Left edge 2 pt off the other field's left edge: caught, with a guide.
  let s = snapMove(b, other, 198, 0, page, 0, 4);
  assert.deepEqual([s.dx, s.guideX, s.dy, s.guideY], [200, 300, 0, null]);
  // Right edge to the other's right edge.
  s = snapMove(b, other, 221.5, 0, page, 0, 4);
  assert.deepEqual([s.dx, s.guideX], [220, 400]);
  // Middle of the page (306): the box middle is at 140 + dx.
  s = snapMove(b, [], 165, 0, page, 0, 4);
  assert.deepEqual([s.dx, s.guideX], [166, 306]);
  // Nothing near: free, or on the grid.
  s = snapMove(b, [], 33.3, 41.2, page, 0, 4);
  assert.deepEqual([s.dx, s.dy, s.guideX, s.guideY], [33.3, 41.2, null, null]);
  s = snapMove(b, [], 33.3, 41.2, page, 10, 2);
  assert.deepEqual([s.dx, s.dy], [30, 40]);
});

test("the tab order goes row by row or column by column", () => {
  // Two rows of two; the right box of the first row sits a little lower.
  const grid = [{ x: 300, y: 104, w: 100, h: 20 }, { x: 50, y: 100, w: 100, h: 20 }, { x: 50, y: 200, w: 100, h: 20 }, { x: 300, y: 200, w: 100, h: 20 }];
  assert.deepEqual(tabSort(grid, "rows"), [1, 0, 2, 3]);
  assert.deepEqual(tabSort(grid, "columns"), [1, 2, 0, 3]);
  assert.deepEqual(tabSort([], "rows"), []);
});

import { fieldTabOrder } from "../src/formdesign-geom.ts";

test("fields are walked as the page says: annotation order, rows or columns", () => {
  const f = (id, page, annot_index, x, y, page_tabs) => ({ id, page, annot_index, page_tabs, rect_pt: { x0: x, y0: y, x1: x + 100, y1: y + 20 } });
  const ids = (list) => list.map((x) => x.id).join(" ");
  // No /Tabs: the order of the annotations, page by page.
  assert.equal(ids(fieldTabOrder([f("b", 1, 0, 0, 0), f("z", 0, 2, 50, 50), f("a", 0, 1, 300, 300)])), "a z b");
  const page = (tabs) => [f("br", 0, 0, 300, 200, tabs), f("tl", 0, 1, 50, 100, tabs), f("bl", 0, 2, 50, 200, tabs), f("tr", 0, 3, 300, 100, tabs)];
  assert.equal(ids(fieldTabOrder(page("R"))), "tl tr bl br");
  assert.equal(ids(fieldTabOrder(page("C"))), "tl bl tr br");
  assert.equal(ids(fieldTabOrder(page("S"))), "br tl bl tr");
});

test("Tab passes fields by and takes a field's jump when it holds", async () => {
  const { jumpHolds, tabStep } = await import("../src/formdesign-geom.ts");
  const f = (id, design = {}) => ({ id, design: { tab_skip: false, tab_next: "", tab_next_op: "", tab_next_value: "", ...design } });
  const order = [f("a"), f("b", { tab_skip: true }), f("c", { tab_next: "e", tab_next_op: "is", tab_next_value: "Nein" }), f("d"), f("e"), f("z", { tab_skip: true })];
  const ids = (at, dir, value = "") => tabStep(order, at, dir, value)?.id ?? null;
  assert.equal(ids(0, 1), "c");
  assert.equal(ids(2, 1, "Ja"), "d");
  assert.equal(ids(2, 1, "Nein"), "e");
  // Backwards there are no jumps; the ends wrap around the passed-by field.
  assert.equal(ids(2, -1, "Nein"), "a");
  assert.equal(ids(4, 1), "a");
  assert.equal(ids(0, -1), "e");
  // A field that is passed by can be left like any other.
  assert.equal(ids(1, 1), "c");
  // A jump to a field that is gone, or to itself: the next field.
  assert.equal(tabStep([f("a", { tab_next: "nobody" }), f("b")], 0, 1, "").id, "b");
  assert.equal(tabStep([f("a", { tab_next: "a" }), f("b")], 0, 1, "").id, "b");
  assert.equal(tabStep([f("a")], 0, 1, ""), null);
  assert.equal(tabStep([f("a"), f("b", { tab_skip: true })], 0, 1, ""), null);

  assert.deepEqual(["", "is", "isNot", "empty", "notEmpty", "checked", "unchecked", "?"].map((op) => jumpHolds(op, "x", "x")), [true, true, false, false, true, true, false, false]);
  assert.equal(jumpHolds("checked", "", "Off"), false);
  assert.equal(jumpHolds("unchecked", "", "Off"), true);
});
