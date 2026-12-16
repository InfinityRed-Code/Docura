// Issue #62: the close cross sits at the right edge of every dialog header,
// and the settings have Save / Cancel in a footer that stays visible below
// the scrolling body, also in a small window. Real markup and stylesheet in
// a headless browser (app-page.js). Run with `pnpm test:browser`; skipped
// when no Chromium is installed. The draft/save logic is tested in Node
// (tests/settingsform.test.mjs).

import test, { after, before } from "node:test";
import assert from "node:assert/strict";
import { findBrowser, startViewerPage } from "./harness.mjs";

const skip = findBrowser() ? false : "no Chromium (Edge or Chrome) found; set DOCURA_TEST_BROWSER";
let page;
before(async () => {
  if (!skip) page = await startViewerPage({ width: 1100, height: 700, page: "/tests/browser/app.html", ready: "appTestReady" });
});
after(async () => { await page?.close(); });

const ev = (body) => page.evaluate(body);
const frames = () => ev("await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))");
const viewport = async (width, height) => {
  await page.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
  await frames();
};
const show = async (id, open) => {
  await ev(`document.getElementById(${JSON.stringify(id)}).classList.toggle("hidden", ${!open})`);
  await frames();
};
const box = (selector) => ev(`
  const el = document.querySelector(${JSON.stringify(selector)});
  if (!el) return null;
  const b = el.getBoundingClientRect();
  return { left: b.left, right: b.right, top: b.top, bottom: b.bottom, width: b.width, height: b.height };
`);

// Every dialog with a header and a close cross in it.
const dialogs = () => ev(`return [...document.querySelectorAll(".propsOverlay")].filter((o) => o.id && o.querySelector(".propsHeader .propsClose")).map((o) => o.id)`);

test("the close cross is at the right edge of every dialog header", { skip }, async () => {
  await viewport(1100, 700);
  const ids = await dialogs();
  assert.ok(ids.length >= 10, `${ids.length} dialogs`);
  for (const overlay of ids) {
    const cross = `#${overlay} .propsHeader .propsClose`;
    await show(overlay, true);
    const header = await box(`#${overlay} .propsHeader`);
    const x = await box(cross);
    assert.ok(header && x, overlay);
    assert.ok(header.right - x.right <= 8, `${overlay}: cross ${x.right.toFixed(1)} not at the header's right edge ${header.right.toFixed(1)}`);
    assert.ok(x.left > header.left + header.width / 2, `${overlay}: cross in the right half`);
    await show(overlay, false);
  }
});

for (const [w, h] of [[1100, 700], [520, 420]]) {
  test(`settings footer with Save and Cancel stays visible at ${w} x ${h}`, { skip }, async () => {
    await viewport(w, h);
    await show("settingsOverlay", true);
    const modal = await box(".settingsModal");
    const footer = await box(".settingsFooter");
    const save = await box("#settingsSave");
    const cancel = await box("#settingsCancel");
    assert.ok(footer.bottom <= modal.bottom + 0.5 && footer.top >= modal.top, "footer inside the dialog");
    assert.ok(modal.bottom <= h && modal.top >= 0, "dialog inside the window");
    for (const [name, b] of [["Save", save], ["Cancel", cancel]]) {
      assert.ok(b.width > 0 && b.top >= footer.top && b.bottom <= footer.bottom + 0.5, `${name} in the footer`);
    }
    // The body scrolls; the footer does not move with it.
    const before = await box(".settingsFooter");
    await ev(`document.getElementById("settingsBody").scrollTop = 100000`);
    await frames();
    assert.deepEqual(await box(".settingsFooter"), before);
    // Nothing changed yet: Save is off, no "unsaved" note.
    assert.equal(await ev(`return document.getElementById("settingsSave").disabled`), true);
    assert.equal(await ev(`return document.getElementById("settingsDirty").classList.contains("hidden")`), true);
    assert.deepEqual(await ev(`return [document.getElementById("settingsSave").textContent, document.getElementById("settingsCancel").textContent]`), ["Speichern", "Abbrechen"]);
    await show("settingsOverlay", false);
  });
}
