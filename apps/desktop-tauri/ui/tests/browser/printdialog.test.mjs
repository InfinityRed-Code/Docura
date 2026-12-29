// Print dialog: what the user chooses is what the backend gets. Real markup
// and dialog code in a headless browser (app-page.js), with a fake spooler.
// Run with `pnpm test:browser`; skipped when no Chromium is installed.

import test, { after, before } from "node:test";
import assert from "node:assert/strict";
import { findBrowser, startViewerPage } from "./harness.mjs";

const skip = findBrowser() ? false : "no Chromium (Edge or Chrome) found; set DOCURA_TEST_BROWSER";
let page;
const ev = (body) => page.evaluate(body);

before(async () => {
  if (skip) return;
  page = await startViewerPage({ width: 1100, height: 700, page: "/tests/browser/app.html", ready: "appTestReady" });
  await ev(`
    const real = window.__TAURI_INTERNALS__.invoke;
    window.calls = [];
    const options = {
      Laser: { can_color: false, can_duplex: true, copies: 1, collate: true, color: false, duplex: "long", orientation: null, paper: "A4" },
      Tinte: { can_color: true, can_duplex: false, copies: 1, collate: true, color: true, duplex: "off", orientation: null, paper: "A3" },
    };
    window.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "list_printers") return [{ name: "Laser", is_default: false }, { name: "Tinte", is_default: true }];
      if (cmd === "printer_options") {
        // The slow printer answers after the fast one.
        if (args.printer === "Laser") await new Promise((r) => setTimeout(r, window.laserDelay ?? 0));
        return options[args.printer];
      }
      if (cmd === "printer_properties") {
        window.calls.push({ cmd, args });
        return { ...options[args.printer], color: false, copies: 3, orientation: "landscape", paper: "A5" };
      }
      if (cmd === "print_document") { window.calls.push({ cmd, args }); return true; }
      return real(cmd, args);
    };
    const { state } = await import("/src/state.ts");
    Object.assign(state, { currentDoc: "doc-1", currentDocPath: "C:\\\\x\\\\Bericht.pdf", pageCount: 9, currentPage: 3 });
    const print = await import("/src/print.ts");
    print.initPrint();
    window.openPrint = print.triggerPrint;
    window.$ = (id) => document.getElementById(id);
    window.choose = (id, value) => { $(id).value = value; $(id).dispatchEvent(new Event("change", { bubbles: true })); };
    window.wait = (ms) => new Promise((r) => setTimeout(r, ms));
  `);
});
after(async () => { await page?.close(); });

const open = () => ev(`window.calls.length = 0; await openPrint();`);
const calls = () => ev(`return window.calls`);

test("opens on the default printer with its settings and prints everything", { skip }, async () => {
  await open();
  assert.deepEqual(await ev(`return [$("printPrinter").value, $("printColor").value, $("printColor").disabled, $("printDuplex").disabled, $("printPaper").textContent]`),
    ["Tinte", "color", false, true, "Papier: A3"]);
  await ev(`$("printCommit").click(); await wait(20)`);
  const [call] = await calls();
  assert.deepEqual(call, { cmd: "print_document", args: { document: "doc-1", job: {
    printer: "Tinte", pages: [0, 1, 2, 3, 4, 5, 6, 7, 8], copies: 1, collate: true, color: true,
    duplex: "off", orientation: "auto", scaling: "fit", title: "Bericht",
  } } });
  assert.equal(await ev(`return $("printOverlay").classList.contains("hidden")`), true);
});

test("page range, black and white and copies reach the job; a wrong range keeps the dialog open", { skip }, async () => {
  await open();
  await ev(`choose("printScope", "range"); $("printRange").value = "2-3, 12"; $("printCommit").click(); await wait(20)`);
  assert.equal(await ev(`return $("printError").textContent`), "Der Bereich „12“ geht über die letzte Seite (9) hinaus.");
  assert.deepEqual(await calls(), []);
  await ev(`$("printRange").value = "2-3, 8-"; choose("printColor", "gray"); $("printCopies").value = "2"; $("printCommit").click(); await wait(20)`);
  const { job } = (await calls())[0].args;
  assert.deepEqual([job.pages, job.color, job.copies], [[1, 2, 7, 8], false, 2]);
  await open();
  await ev(`choose("printScope", "current"); $("printCommit").click(); await wait(20)`);
  assert.deepEqual((await calls())[0].args.job.pages, [3]);
});

test("the driver's settings come back into the dialog", { skip }, async () => {
  await open();
  await ev(`$("printProps").click(); await wait(20)`);
  assert.equal((await calls())[0].args.choices.color, true);
  assert.deepEqual(await ev(`return [$("printColor").value, $("printCopies").value, $("printOrientation").value, $("printPaper").textContent]`),
    ["gray", "3", "landscape", "Papier: A5"]);
  await ev(`$("printClose").click()`);
});

test("a slow printer's late answer does not replace the settings of the chosen one", { skip }, async () => {
  await open();
  await ev(`window.laserDelay = 80; choose("printPrinter", "Laser"); choose("printPrinter", "Tinte"); await wait(150)`);
  assert.deepEqual(await ev(`return [$("printPaper").textContent, $("printColor").disabled, $("printCommit").disabled]`), ["Papier: A3", false, false]);
  await ev(`$("printClose").click()`);
});

test("everything fits into the dialog", { skip }, async () => {
  await open();
  await ev(`choose("printScope", "range")`);
  const over = await ev(`
    const m = document.querySelector("#printOverlay .propsModal").getBoundingClientRect();
    return [...document.querySelectorAll("#printOverlay select, #printOverlay input, #printOverlay button")]
      .filter((e) => { const b = e.getBoundingClientRect(); return !b.width || b.left < m.left || b.right > m.right || b.bottom > m.bottom; }).map((e) => e.id);
  `);
  assert.deepEqual(over, []);
  if (process.env.DOCURA_SHOT) {
    const { writeFileSync } = await import("node:fs");
    const shot = await page.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(process.env.DOCURA_SHOT, Buffer.from((shot.result ?? shot).data, "base64"));
  }
});
