// Issue #44: the buttons at the right end of the title bar (settings,
// minimize, maximize, close) color the whole bar height on hover, the way
// the Windows caption buttons do, not only a strip around the icon. Real
// markup and stylesheet in a headless browser (app-page.js). Run with
// `pnpm test:browser`; skipped when no Chromium is installed.

import test, { after, before } from "node:test";
import assert from "node:assert/strict";
import { findBrowser, startViewerPage } from "./harness.mjs";

const skip = findBrowser() ? false : "no Chromium (Edge or Chrome) found; set DOCURA_TEST_BROWSER";
let page;
before(async () => {
  if (!skip) page = await startViewerPage({ width: 1100, height: 700, page: "/tests/browser/app.html", ready: "appTestReady" });
});
after(async () => { await page?.close(); });

const BUTTONS = ["settingsBtnTop", "winMin", "winMax", "winClose"];
const ev = (body) => page.evaluate(body);

/** Bar and button boxes in CSS pixels (device scale 1). */
const boxes = () => ev(`
  const r = (el) => { const b = el.getBoundingClientRect(); return { left: b.left, top: b.top, right: b.right, bottom: b.bottom }; };
  return { bar: r(document.querySelector(".titleBar")),
           buttons: Object.fromEntries(${JSON.stringify(BUTTONS)}.map((id) => [id, r(document.getElementById(id))])) };
`);

const hover = async (x, y) => {
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  await ev("await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))");
};

const rgb = (css) => css.match(/\d+/g).slice(0, 3).map(Number);

test("title bar buttons span the full bar height and sit flush right", { skip }, async () => {
  const { bar, buttons } = await boxes();
  assert.ok(bar.bottom - bar.top >= 30, `bar height ${bar.bottom - bar.top}`);
  for (const id of BUTTONS) {
    assert.equal(buttons[id].top, bar.top, `${id}: top edge`);
    assert.equal(buttons[id].bottom, bar.bottom, `${id}: bottom edge`);
  }
  assert.equal(buttons.winClose.right, bar.right, "close button reaches the window edge");
});

for (const theme of ["light", "dark", "docura"]) {
  test(`${theme} theme: hover color fills each button from top to bottom`, { skip }, async () => {
    await ev(`appTest.theme(${JSON.stringify(theme)})`);
    const { bar, buttons } = await boxes();
    const barBg = rgb(await ev(`return getComputedStyle(document.querySelector(".titleBar")).backgroundColor`));
    for (const id of BUTTONS) {
      const b = buttons[id];
      await hover((b.left + b.right) / 2, (b.top + b.bottom) / 2);
      const bg = rgb(await ev(`return getComputedStyle(document.getElementById(${JSON.stringify(id)})).backgroundColor`));
      assert.notDeepEqual(bg, barBg, `${id}: hover color differs from the bar`);
      if (id === "winClose") assert.deepEqual(bg, [0xe8, 0x11, 0x23], "close: Windows red");
      // A pixel column left of the centered icon, over the whole bar height.
      const x = Math.round(b.left) + 3;
      const shot = await page.screenshot({ x, y: bar.top, width: 1, height: bar.bottom - bar.top });
      for (let y = 0; y < shot.height; y++) {
        assert.deepEqual(shot.at(0, y), bg, `${id}: row ${y} of ${shot.height} has the hover color`);
      }
    }
    await hover(5, bar.bottom + 200);
  });
}
