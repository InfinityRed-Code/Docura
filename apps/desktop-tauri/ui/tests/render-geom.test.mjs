// Issue #90: pages are rendered in screen pixels, so that the web view
// shows them pixel for pixel (render-geom.ts).
import assert from "node:assert/strict";
import { test } from "node:test";
import { baseZoom, cssSize, screenRect } from "../src/render-geom.ts";

const A4 = 595 * 842;
const BUDGET = 12_000_000;

test("the page is rendered at the view zoom while the bitmap fits the budget", () => {
  assert.equal(baseZoom(0.75, A4, 1, BUDGET, null), 0.75);
  assert.equal(baseZoom(0.75, A4, 1.5, BUDGET, null), 0.75);
  assert.equal(baseZoom(2, A4, 2, BUDGET, 0), 2);
});

test("the budget counts screen pixels", () => {
  // A4 fills 12 megapixels at zoom 4.89 on a plain screen …
  const plain = baseZoom(10, A4, 1, BUDGET, null);
  assert.ok(Math.abs(plain - Math.sqrt(BUDGET / A4)) < 1e-9);
  // … and at half of that where every CSS pixel is two screen pixels.
  const dense = baseZoom(10, A4, 2, BUDGET, null);
  assert.ok(Math.abs(dense - plain / 2) < 1e-9);
  for (const [zoom, scale] of [[10, 1], [10, 1.25], [10, 1.5], [10, 2], [3, 2]]) {
    const z = baseZoom(zoom, A4, scale, BUDGET, null);
    assert.ok(A4 * (z * scale) ** 2 <= BUDGET * (1 + 1e-9), `${zoom} at ${scale}`);
  }
});

test("a proxied scan is not rendered finer than its proxy", () => {
  assert.equal(baseZoom(4, A4, 1, BUDGET, 1.5), 1.5);
  assert.equal(baseZoom(4, A4, 2, BUDGET, 1.5), 0.75);
  assert.equal(baseZoom(0.5, A4, 2, BUDGET, 1.5), 0.5);
});

test("windows in screen pixels neither overlap nor leave a gap", () => {
  assert.deepEqual(screenRect(256, 0, 2048, 768, 1), { x: 256, y: 0, width: 1792, height: 768 });
  assert.deepEqual(screenRect(256, 0, 2048, 768, 1.5), { x: 384, y: 0, width: 2688, height: 1152 });
  for (const scale of [1.25, 1.5, 1.75, 2.25]) {
    const a = screenRect(0, 0, 301, 77, scale);
    const b = screenRect(301, 77, 902, 555, scale);
    assert.equal(a.x + a.width, b.x, `x at ${scale}`);
    assert.equal(a.y + a.height, b.y, `y at ${scale}`);
  }
});

test("a bitmap is laid out at its size in screen pixels", () => {
  assert.equal(cssSize(670, 1.5) * 1.5, 670);
  assert.equal(cssSize(595, 1), 595);
  // 446 CSS pixels would stretch 670 screen pixels to 669.
  assert.notEqual(cssSize(670, 1.5), 446);
});
