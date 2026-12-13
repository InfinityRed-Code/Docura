// Zooming the live 3D viewer with the mouse wheel (#37). Run with
// `pnpm test:browser`; skipped when no Chromium is installed.
//
// Near and far plane used to be set once per view. Zooming in then cut the
// model open after about 6 wheel notches and emptied the view after about
// 15; zooming out far enough dropped it behind the far plane.

import test, { after, before } from "node:test";
import assert from "node:assert/strict";
import { findBrowser, packScene, startViewerPage } from "./harness.mjs";

const skip = findBrowser() ? false : "no Chromium (Edge or Chrome) found; set DOCURA_TEST_BROWSER";
const W = 480, H = 360;
let page;
before(async () => { if (!skip) page = await startViewerPage(); });
after(async () => { await page?.close(); });

function sphereGeometry(radius) {
  const rings = 32, segments = 64;
  const positions = [], normals = [], indices = [];
  for (let j = 0; j <= rings; j++) {
    const theta = (Math.PI * j) / rings;
    for (let i = 0; i <= segments; i++) {
      const phi = (2 * Math.PI * i) / segments;
      const n = [Math.sin(theta) * Math.cos(phi), Math.sin(theta) * Math.sin(phi), Math.cos(theta)];
      normals.push(...n);
      positions.push(n[0] * radius, n[1] * radius, n[2] * radius);
    }
  }
  const row = segments + 1;
  for (let j = 0; j < rings; j++) {
    for (let i = 0; i < segments; i++) {
      const a = j * row + i, b = a + 1, c = a + row, d = a + row + 1;
      if (j > 0) indices.push(a, c, b);
      if (j + 1 < rings) indices.push(b, c, d);
    }
  }
  return { positions, normals, indices };
}

/** A red sphere (radius 100) around a green core (radius 30): the core
 * shows only when the shell is cut open. */
function shellAndCore() {
  const identity = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
  const material = (rgb) => ({ diffuse: [...rgb, 1], ambient: [0, 0, 0], specular: [0, 0, 0], emissive: [0, 0, 0], layers: [], vertex_colors: false, lighting: true });
  return packScene({
    geometries: [sphereGeometry(100), sphereGeometry(30)],
    instances: [
      { node: "Schale", path: ["Schale"], matrix: identity, geometry: 0, material: 0 },
      { node: "Kern", path: ["Kern"], matrix: identity, geometry: 1, material: 1 },
    ],
    materials: [material([0.9, 0.1, 0.1]), material([0.1, 0.9, 0.1])],
    tree: [{ name: "Schale", kind: "model", parents: [""] }, { name: "Kern", kind: "model", parents: [""] }],
    bounds: [[-100, -100, -100], [100, 100, 100]],
  });
}

async function wheel(notches) {
  // One notch of a Windows mouse wheel: deltaY 100 (negative = zoom in).
  for (let i = 0; i < Math.abs(notches); i++) {
    await page.send("Input.dispatchMouseEvent", { type: "mouseWheel", x: W / 2, y: H / 2, deltaX: 0, deltaY: notches < 0 ? 100 : -100 });
  }
  await page.evaluate("await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))");
}

async function centerPixel() {
  const shot = await page.screenshot({ x: 0, y: 0, width: W, height: H });
  return shot.at(W >> 1, H >> 1);
}

test("zooming in with the wheel neither cuts the model open nor drops it, nor does zooming out", { skip }, async () => {
  await page.evaluate(`viewerTest.show(${JSON.stringify(shellAndCore())}, { w: ${W}, h: ${H} })`);
  await page.evaluate("await viewerTest.ready()");
  // The orbit target is the model's center: the camera reaches the shell
  // (distance 100) only after about 36 notches.
  let zoom = 0;
  for (const target of [0, 3, 6, 9, 12, 15, 20, 25, 30, 0, -20, -40]) {
    await wheel(target - zoom);
    zoom = target;
    const [r, g, b] = await centerPixel();
    assert.ok(r > g + 40 && r > b + 40, `${zoom} notches: center pixel ${[r, g, b]} is not the red shell (green = cut open, grey = gone)`);
  }
  await page.evaluate("viewerTest.close()");
});
