// Issue #38: scrolling on at the end of a document must leave the window
// layout alone. Past the end of the viewer the wheel scroll chains up to
// the root; Chromium's elastic overscroll (on by default on Windows, so in
// WebView2) then stretched the whole page and the title bar slid up by
// about 19 px for a moment. The stretch happens in the compositor only:
// scrollTop and getBoundingClientRect stay put, so the check compares
// screenshots. Real markup and stylesheet in a headless browser
// (app-page.js) with elastic overscroll switched on. Run with
// `pnpm test:browser`; skipped when no Chromium is installed.

import test, { after, before } from "node:test";
import assert from "node:assert/strict";
import { findBrowser, startViewerPage } from "./harness.mjs";

const skip = findBrowser() ? false : "no Chromium (Edge or Chrome) found; set DOCURA_TEST_BROWSER";
const W = 1100, H = 700;
let page;
before(async () => {
  if (!skip) {
    page = await startViewerPage({
      width: W, height: H, page: "/tests/browser/app.html", ready: "appTestReady",
      args: ["--enable-features=ElasticOverscroll"],
    });
  }
});
after(async () => { await page?.close(); });

const ev = (body) => page.evaluate(body);
const wheel = (x, y, deltaY) => page.send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: 0, deltaY });

/** The window chrome above the viewer (title bar, tabs, ribbon). */
let chrome;
let base;

/** How far the chrome is shown moved up against `base` (pixels, 0 = in
 * place): the vertical offset that matches it best. */
async function chromeShift() {
  const shot = await page.screenshot(chrome);
  let best = 0, bestErr = Infinity;
  for (let s = -40; s <= 40; s++) {
    let err = 0, n = 0;
    for (let y = 0; y < chrome.height; y++) {
      const yy = y - s;
      if (yy < 0 || yy >= chrome.height) continue;
      for (let x = 0; x < chrome.width; x += 3) {
        const a = base.at(x, y), b = shot.at(x, yy);
        err += Math.abs(a[0] - b[0]) + Math.abs(a[1] - b[1]) + Math.abs(a[2] - b[2]);
        n++;
      }
    }
    err /= n;
    if (err < bestErr) { bestErr = err; best = s; }
  }
  return best;
}

/** Largest shift seen while wheeling down hard at (x, y), screenshot after
 * every notch. */
async function maxShiftWhileWheeling(x, y) {
  let max = 0;
  for (let i = 0; i < 8; i++) {
    await wheel(x, y, 1200);
    max = Math.max(max, Math.abs(await chromeShift()));
  }
  await ev("await new Promise((r) => setTimeout(r, 1000))");
  return max;
}

test("wheel past the end of a 12-page document leaves the window in place", { skip }, async () => {
  // Only the "Start" ribbon panel shows, as in the app (edit.ts setRibbonTab).
  await ev(`
    for (const el of document.querySelectorAll(".ribbonBody > [data-ribbon]")) el.classList.toggle("offTab", el.dataset.ribbon !== "reader");
    appTest.open({ pages: 12 });
    await new Promise((r) => setTimeout(r, 300));
  `);
  const viewerTop = await ev(`return Math.floor(document.getElementById("viewer").getBoundingClientRect().top)`);
  chrome = { x: 0, y: 0, width: W, height: viewerTop };
  base = await page.screenshot(chrome);

  // Scroll to the last page with the wheel, then keep going.
  const mid = { x: W / 2, y: viewerTop + 200 };
  for (let i = 0; i < 80; i++) await wheel(mid.x, mid.y, 600);
  await ev("await new Promise((r) => setTimeout(r, 1500))");
  const atEnd = await ev(`
    const v = document.getElementById("viewer");
    (await import("/src/viewer.ts")).updateCurrentFromScroll();
    return { end: v.scrollTop >= v.scrollHeight - v.clientHeight - 1,
             page: document.getElementById("pageInput").value,
             total: document.getElementById("pageTotal").textContent };
  `);
  assert.deepEqual(atEnd, { end: true, page: "12", total: "/ 12" });

  // The check can see the stretch at all: with the root left at the
  // default, the same input moves the chrome.
  await ev(`document.documentElement.style.overscrollBehavior = "auto"`);
  const unguarded = await maxShiftWhileWheeling(mid.x, mid.y);
  await ev(`document.documentElement.style.overscrollBehavior = ""`);
  assert.ok(unguarded > 0, "elastic overscroll is active in the test browser");

  assert.equal(await maxShiftWhileWheeling(mid.x, mid.y), 0, "chrome moved while wheeling past the end");
  // Over the title bar the wheel reaches the root directly.
  assert.equal(await maxShiftWhileWheeling(W / 2, 15), 0, "chrome moved while wheeling over the title bar");

  const layout = await ev(`return { scrollTop: document.scrollingElement.scrollTop,
    barTop: document.querySelector(".titleBar").getBoundingClientRect().top }`);
  assert.deepEqual(layout, { scrollTop: 0, barTop: 0 });
});
