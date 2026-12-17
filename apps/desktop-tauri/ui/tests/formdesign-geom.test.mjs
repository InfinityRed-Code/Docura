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
