// Ghostscript is only an optional fallback (issue #2). The virtual printer
// uses "Microsoft Print To PDF" by default; the PostScript driver with
// Ghostscript and the Ghostscript PDF/A converter stay selectable while
// Ghostscript is installed. What the settings show is decided in vpview.ts
// and pdfa.ts.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { effectiveRoute, virtualPrinterView } from "../src/vpview.ts";

// A computer without Ghostscript after a new installation.
const base = {
  installed: true,
  printer_name: "Docura PDF",
  port_path: "C:\\ProgramData\\DocuraPDF\\spool\\docura-spool.pdf",
  output_dir: "C:\\Users\\x\\Documents\\Docura PDF",
  ghostscript_available: false,
  ghostscript_version: null,
  supported: true,
  route: "pdf",
  installed_route: "pdf",
  pdf_driver_available: true,
};
const withGs = { ghostscript_available: true, ghostscript_version: "10.07.0" };

test("standard: PDF route installed, no Ghostscript, nothing to warn about", () => {
  assert.deepEqual(virtualPrinterView(base), {
    status: "vp.installed", ok: true, canInstall: false, canUninstall: true,
    installLabel: "btn.installPrinter", warnings: [],
    // The fallback is not offered, the hint says where Ghostscript comes from.
    fallbackSelectable: false, showGhostscriptHint: true,
  });
  assert.equal(effectiveRoute(base), "pdf");
});

test("the fallback is offered while Ghostscript is installed", () => {
  const v = virtualPrinterView({ ...base, ...withGs });
  assert.equal(v.fallbackSelectable, true);
  assert.equal(v.showGhostscriptHint, false);
  assert.deepEqual(v.warnings, []);
});

test("not installed yet: install the PDF route", () => {
  const v = virtualPrinterView({ ...base, installed: false, installed_route: null });
  assert.equal(v.status, "vp.notInstalled");
  assert.equal(v.ok, false);
  assert.equal(v.canInstall, true);
  assert.equal(v.canUninstall, false);
  assert.equal(v.installLabel, "btn.installPrinter");
  assert.deepEqual(v.warnings, []);
});

test("a printer of version 1.4 (PostScript) is offered the switch to the PDF route", () => {
  // Not migrated yet (e.g. the installer could not turn on the Windows feature).
  const old = { ...base, installed_route: "postscript" };
  const v = virtualPrinterView(old);
  assert.equal(v.canInstall, true);
  assert.equal(v.installLabel, "btn.switchPrinter");
  // Jobs still take the PostScript route, and Ghostscript is missing.
  assert.deepEqual(v.warnings, ["set.vpWarn", "set.vpSwitchHint"]);
  assert.equal(effectiveRoute(old), "postscript");
  // The select can show what is installed.
  assert.equal(v.fallbackSelectable, true);
  // With Ghostscript the old printer keeps working; only the hint stays.
  assert.deepEqual(virtualPrinterView({ ...old, ...withGs }).warnings, ["set.vpSwitchHint"]);
});

test("fallback chosen and installed: works with Ghostscript, warns without", () => {
  const fallback = { ...base, route: "postscript", installed_route: "postscript" };
  const ok = virtualPrinterView({ ...fallback, ...withGs });
  assert.deepEqual(ok.warnings, []);
  assert.equal(ok.canInstall, false);
  // Ghostscript was removed later: the choice stays visible, with a warning.
  const broken = virtualPrinterView(fallback);
  assert.deepEqual(broken.warnings, ["set.vpWarn"]);
  assert.equal(broken.fallbackSelectable, true);
  assert.equal(broken.showGhostscriptHint, true);
});

test("choosing the fallback for a PDF printer offers the switch", () => {
  const v = virtualPrinterView({ ...base, ...withGs, route: "postscript" });
  assert.equal(v.installLabel, "btn.switchPrinter");
  assert.equal(v.canInstall, true);
  assert.deepEqual(v.warnings, ["set.vpSwitchHint"]);
  assert.equal(effectiveRoute({ ...base, route: "postscript" }), "pdf");
});

test("PDF route without the Windows driver: the install button turns the feature on", () => {
  // The setup script enables "Microsoft Print to PDF" (elevated), so the
  // button stays usable; the warning explains what is missing.
  const v = virtualPrinterView({ ...base, installed: false, installed_route: null, pdf_driver_available: false });
  assert.equal(v.canInstall, true);
  assert.deepEqual(v.warnings, ["set.vpNoPdfDriver"]);
  // The missing driver does not matter for an installed fallback printer.
  const fallback = { ...base, ...withGs, route: "postscript", installed_route: "postscript", pdf_driver_available: false };
  assert.deepEqual(virtualPrinterView(fallback).warnings, []);
});

test("a printer with a foreign driver is not offered a switch", () => {
  const v = virtualPrinterView({ ...base, installed_route: null });
  assert.equal(v.canInstall, false);
  assert.equal(v.installLabel, "btn.installPrinter");
  assert.equal(effectiveRoute({ ...base, installed_route: null }), "pdf");
});

test("other systems: nothing to do", () => {
  assert.deepEqual(virtualPrinterView({ ...base, supported: false, installed: false }), {
    status: "vp.onlyWindows", ok: false, canInstall: false, canUninstall: false,
    installLabel: "btn.installPrinter", warnings: [],
    fallbackSelectable: false, showGhostscriptHint: false,
  });
});

const template = readFileSync(new URL("../src/template.ts", import.meta.url), "utf8");
const i18n = readFileSync(new URL("../src/i18n.ts", import.meta.url), "utf8");

test("the settings offer the PDF route first; fallbacks start disabled and are labelled", () => {
  const route = template.slice(template.indexOf('<select id="vpRoute">'), template.indexOf("set.vpRouteHint"));
  assert.match(route, /<option value="pdf" selected>[^<]*<\/option>\s*<option value="postscript" disabled>/);
  const engine = template.slice(template.indexOf('<select id="pdfaEngine">'), template.indexOf('id="gsStatus"'));
  assert.match(engine, /<option value="builtin" selected>[^<]*<\/option>\s*<option value="ghostscript" disabled>/);
  // The download hints sit next to the fallback choices and start hidden.
  for (const id of ["gsInstall", "vpGsHint"]) {
    assert.match(template, new RegExp(`<div id="${id}" class="hidden"`), id);
  }
  assert.equal(template.split("ghostscript.com/releases/gsdnld.html").length - 1, 2);
});

test("every text exists in English and German, and the fallbacks are called that", () => {
  const keys = [
    "set.vpRoute", "vp.route.postscript", "vp.route.pdf", "set.vpRouteHint", "set.vpGsHint",
    "set.vpNoPdfDriver", "set.vpSwitchHint", "btn.switchPrinter", "pdfa.engine.ghostscript", "gs.notFound",
  ];
  const values = (key) => [...i18n.matchAll(new RegExp(`"${key.replace(".", "\\.")}": "((?:[^"\\\\]|\\\\.)*)"`, "g"))].map((m) => m[1]);
  for (const key of keys) assert.equal(values(key).length, 2, `${key} in English and German`);
  for (const key of ["vp.route.postscript", "pdfa.engine.ghostscript"]) {
    const [en, de] = values(key);
    assert.match(en, /fallback/i, key);
    assert.match(de, /Rückfall/, key);
  }
  // No text claims any more that something needs Ghostscript by default.
  for (const text of values("set.pdfaHint")) assert.doesNotMatch(text, /still needs|weiterhin/);
});
