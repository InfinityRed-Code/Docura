// Issue #40: saved / unsaved indicator and the message after saving, with
// the real markup, stylesheet and save code (doc.ts) in a headless browser
// and a fake backend (app-page.js). Run with `pnpm test:browser`; skipped
// when no Chromium is installed.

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
const badge = () => ev("return appTest.badge()");
const toast = () => ev("return appTest.toast()");

test("opened file: saved, nothing marked", { skip }, async () => {
  await ev("appTest.open()");
  const b = await badge();
  assert.equal(b.state, "saved");
  assert.equal(b.visible, true);
  assert.equal(b.text, "Gespeichert");
  assert.ok(b.hasIcon, "a symbol, not only a color");
  assert.match(b.title, /Rechnung\.pdf/);
  const titles = await ev("return appTest.titles()");
  assert.equal(titles.bar, "Rechnung.pdf — Docura PDF");
  assert.equal(titles.window, "Rechnung.pdf — Docura PDF");
  assert.equal(await ev("return appTest.saveDotShown()"), false);
  assert.equal((await toast()).visible, false);
});

test("an edit shows 'not saved' in badge, Save button and window title", { skip }, async () => {
  await ev("appTest.open(); appTest.edit()");
  const b = await badge();
  assert.equal(b.state, "unsaved");
  assert.equal(b.text, "Nicht gespeichert");
  assert.match(b.title, /Strg\+S/);
  const titles = await ev("return appTest.titles()");
  assert.equal(titles.bar, "• Rechnung.pdf — Docura PDF");
  assert.equal(titles.window, "• Rechnung.pdf — Docura PDF");
  assert.equal(await ev("return appTest.saveDotShown()"), true);
});

test("save: 'saving', then saved and a short message that keeps the focus where it was", { skip }, async () => {
  await ev(`
    appTest.open(); appTest.edit();
    const input = document.getElementById("searchInput");
    input.closest(".hidden")?.classList.remove("hidden");
    input.value = ""; input.focus();
    appTest.holdNextSave();
    window.saving = appTest.doc.saveDocument();
    await appTest.saveHeld();
  `);
  // The backend holds the save until the test lets it go: no race with a
  // timer, however slow the machine is (issue #45). Let it go before
  // checking, so a failed check does not leave the save hanging.
  const during = await badge();
  await ev("appTest.releaseSave()");
  assert.equal(during.state, "saving");
  assert.equal(during.text, "Speichert…");
  assert.equal(await ev("return await window.saving"), true);
  assert.equal((await badge()).state, "saved");
  assert.equal(await ev("return appTest.titles().window"), "Rechnung.pdf — Docura PDF");
  const t = await toast();
  assert.equal(t.visible, true);
  assert.equal(t.kind, "ok");
  assert.equal(t.role, "status");
  assert.match(t.text, /Gespeichert: Rechnung\.pdf/);
  assert.equal(t.pointerEvents, "none", "clicks go through the message");
  // Typing goes on in the field that had the focus.
  assert.equal(await ev(`return document.activeElement?.id`), "searchInput");
  await page.send("Input.insertText", { text: "abc" });
  assert.equal(await ev(`return document.getElementById("searchInput").value`), "abc");
  assert.deepEqual(
    await ev("return appTest.fake.saves.map((s) => [s.path, s.revision === appTest.fake.revision])"),
    [["C:\\Docs\\Rechnung.pdf", true]],
  );
  // Gone by itself after a few seconds.
  await ev("await appTest.afterToastTime()");
  assert.equal((await toast()).visible, false);
  await ev(`document.getElementById("searchInput").blur()`);
});

test("saving again and again: one message, not a pile, and one write at a time", { skip }, async () => {
  await ev(`
    appTest.open(); appTest.edit();
    appTest.fake.saveDelay = 50;
    const a = appTest.doc.saveDocument(), b = appTest.doc.saveDocument();
    window.same = a === b;
    await a;
    await appTest.doc.saveDocument();
    await appTest.doc.saveDocument();
    appTest.fake.saveDelay = 0;
  `);
  assert.equal(await ev("return window.same"), true, "Ctrl+S during a save joins it");
  assert.equal(await ev("return appTest.fake.saves.length"), 3);
  const t = await toast();
  assert.equal(t.count, 1);
  assert.equal(t.children, 1);
});

test("undo back to the saved state shows saved; undo past it and redo do not", { skip }, async () => {
  await ev("appTest.open(); appTest.edit(); await appTest.doc.saveDocument(); appTest.edit();");
  assert.equal((await badge()).state, "unsaved");
  await ev("await appTest.doc.refreshUndoUi(); await appTest.doc.doUndo()");
  assert.equal((await badge()).state, "saved");
  await ev("await appTest.doc.doUndo()");
  assert.equal((await badge()).state, "unsaved", "before the saved state");
  await ev("await appTest.doc.doRedo()");
  assert.equal((await badge()).state, "saved");
  await ev("await appTest.doc.doRedo()");
  assert.equal((await badge()).state, "unsaved");
});

test("failed save: 'save failed' with the reason; the message stays until closed", { skip }, async () => {
  await ev(`
    appTest.open(); appTest.edit();
    appTest.fake.failSave = "write C:\\\\Docs\\\\Rechnung.pdf: Zugriff verweigert (os error 5)";
    window.ok = await appTest.doc.saveDocument();
  `);
  assert.equal(await ev("return window.ok"), false);
  const b = await badge();
  assert.equal(b.state, "failed");
  assert.equal(b.text, "Speichern fehlgeschlagen");
  assert.match(b.title, /Keine Schreibberechtigung/);
  assert.equal(await ev("return appTest.titles().window"), "• Rechnung.pdf — Docura PDF");
  let t = await toast();
  assert.equal(t.kind, "error");
  assert.equal(t.role, "alert");
  assert.match(t.text, /„Rechnung\.pdf“ wurde nicht gespeichert/);
  assert.match(t.text, /Keine Schreibberechtigung für diesen Ort\./);
  assert.match(t.text, /Zugriff verweigert \(os error 5\)/);
  // Past the time a success message would have gone, even if timers fire late.
  await ev("await appTest.afterToastTime()");
  assert.equal((await toast()).visible, true, "an error does not go away by itself");
  await ev(`document.querySelector(".saveToastClose").click()`);
  assert.equal((await toast()).visible, false);
  // The next save works: saved, and the failure is gone.
  await ev("await appTest.doc.saveDocument()");
  assert.equal((await badge()).state, "saved");
  t = await toast();
  assert.equal(t.kind, "ok");
});

test("a merged / converted document counts as unsaved until 'Save as'", { skip }, async () => {
  await ev(`appTest.open({ temp: true, path: "C:\\\\Temp\\\\merge-1.pdf" })`);
  let b = await badge();
  assert.equal(b.state, "unsaved");
  assert.match(b.title, /Noch nicht als Datei gespeichert/);
  await ev(`appTest.fake.saveAsPath = "C:\\\\Docs\\\\Zusammen.pdf"; await appTest.doc.saveDocument();`);
  b = await badge();
  assert.equal(b.state, "saved");
  assert.match(b.title, /Zusammen\.pdf/);
  assert.equal(await ev("return appTest.titles().window"), "Zusammen.pdf — Docura PDF");
  assert.match((await toast()).text, /Gespeichert: Zusammen\.pdf/);
});

test("password protection change: unsaved until saved, even after undo", { skip }, async () => {
  await ev("appTest.open(); appTest.doc.markDirty()");
  assert.equal((await badge()).state, "unsaved");
  await ev("appTest.edit(); await appTest.doc.refreshUndoUi(); await appTest.doc.doUndo()");
  assert.equal((await badge()).state, "unsaved");
  await ev("await appTest.doc.saveDocument()");
  assert.equal((await badge()).state, "saved");
});

test("readable in every theme", { skip }, async () => {
  const states = {
    saved: "appTest.open()",
    unsaved: "appTest.open(); appTest.edit()",
    failed: `appTest.open(); appTest.edit(); appTest.fake.failSave = "write x: Zugriff verweigert (os error 5)"; await appTest.doc.saveDocument();`,
  };
  for (const theme of ["light", "dark", "docura", "contrast"]) {
    await ev(`appTest.theme(${JSON.stringify(theme)})`);
    for (const [state, setup] of Object.entries(states)) {
      await ev(setup);
      assert.equal((await badge()).state, state);
      const c = await ev("return appTest.badgeContrast()");
      assert.ok(c >= 4.5, `${theme}/${state}: contrast ${c.toFixed(2)} < 4.5`);
    }
  }
  await ev(`appTest.theme("light"); document.querySelector(".saveToastClose")?.click()`);
});
