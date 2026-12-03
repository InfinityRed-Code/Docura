// The virtual printer has one route (the PostScript driver) and two
// converters for its jobs: the built-in one (standard) and Ghostscript,
// which is offered only while it is installed (issue #2). What the settings
// show is decided in vpview.ts and pdfa.ts.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { printJobFailedMessage, virtualPrinterView } from "../src/vpview.ts";

// A computer without Ghostscript after a new installation.
const base = {
  installed: true,
  printer_name: "Docura PDF",
  port_path: "C:\\ProgramData\\DocuraPDF\\spool\\docura-spool.ps",
  output_dir: "C:\\Users\\x\\Documents\\Docura PDF",
  ghostscript_available: false,
  ghostscript_version: null,
  supported: true,
  converter: "builtin",
  needs_repair: false,
};
const withGs = { ghostscript_available: true, ghostscript_version: "10.07.0" };

test("standard: installed, built-in converter, no Ghostscript, nothing to warn about", () => {
  assert.deepEqual(virtualPrinterView(base), {
    status: "vp.installed", ok: true, canInstall: false, canUninstall: true,
    installLabel: "btn.installPrinter", warnings: [],
    // Ghostscript is not offered; the hint says it is optional and where it comes from.
    ghostscriptSelectable: false, showGhostscriptHint: true,
  });
});

test("Ghostscript is offered as converter while it is installed", () => {
  const v = virtualPrinterView({ ...base, ...withGs });
  assert.equal(v.ghostscriptSelectable, true);
  assert.equal(v.showGhostscriptHint, false);
  assert.deepEqual(v.warnings, []);
  // Chosen and installed: nothing to say either.
  assert.deepEqual(virtualPrinterView({ ...base, ...withGs, converter: "ghostscript" }).warnings, []);
});

test("Ghostscript chosen but uninstalled: still shown, and the settings say who converts", () => {
  const v = virtualPrinterView({ ...base, converter: "ghostscript" });
  assert.equal(v.ghostscriptSelectable, true, "the select can show the chosen value");
  assert.deepEqual(v.warnings, ["set.vpGsMissing"]);
  assert.equal(v.ok, true, "printing works: the built-in converter takes over");
});

test("not installed yet: install", () => {
  const v = virtualPrinterView({ ...base, installed: false });
  assert.equal(v.status, "vp.notInstalled");
  assert.equal(v.ok, false);
  assert.equal(v.canInstall, true);
  assert.equal(v.canUninstall, false);
  assert.equal(v.installLabel, "btn.installPrinter");
  assert.deepEqual(v.warnings, []);
});

test("a printer a test build put on another driver is offered the repair", () => {
  const v = virtualPrinterView({ ...base, needs_repair: true });
  assert.equal(v.status, "vp.needsRepair");
  assert.equal(v.ok, false);
  assert.equal(v.canInstall, true);
  assert.equal(v.installLabel, "btn.repairPrinter");
  assert.equal(v.canUninstall, true);
  assert.deepEqual(v.warnings, ["set.vpRepairHint"]);
  // The flag means nothing without a printer.
  assert.equal(virtualPrinterView({ ...base, installed: false, needs_repair: true }).installLabel, "btn.installPrinter");
});

test("other systems: nothing to do", () => {
  assert.deepEqual(virtualPrinterView({ ...base, installed: false, supported: false, ...withGs }), {
    status: "vp.onlyWindows", ok: false, canInstall: false, canUninstall: false,
    installLabel: "btn.installPrinter", warnings: [],
    ghostscriptSelectable: false, showGhostscriptHint: false,
  });
});

const template = readFileSync(new URL("../src/template.ts", import.meta.url), "utf8");
const i18n = readFileSync(new URL("../src/i18n.ts", import.meta.url), "utf8");
const chrome = readFileSync(new URL("../src/chrome.ts", import.meta.url), "utf8");

test("the settings offer exactly two converters, the built-in one first; Ghostscript starts disabled", () => {
  const select = template.slice(template.indexOf('<select id="vpConverter">'), template.indexOf("set.vpConverterHint"));
  assert.match(select, /<option value="builtin" selected>[^<]*<\/option>\s*<option value="ghostscript" disabled>/);
  assert.equal(select.split("<option").length - 1, 2);
  const engine = template.slice(template.indexOf('<select id="pdfaEngine">'), template.indexOf('id="gsStatus"'));
  assert.match(engine, /<option value="builtin" selected>[^<]*<\/option>\s*<option value="ghostscript" disabled>/);
  // The download hints sit next to the Ghostscript choices and start hidden.
  for (const id of ["gsInstall", "vpGsHint"]) {
    assert.match(template, new RegExp(`<div id="${id}" class="hidden"`), id);
  }
  assert.equal(template.split("ghostscript.com/releases/gsdnld.html").length - 1, 2);
});

test("nothing of the Print-To-PDF route is left in the interface", () => {
  for (const [name, text] of [["template", template], ["i18n", i18n], ["chrome", chrome]]) {
    assert.doesNotMatch(text, /Microsoft Print|vpRoute|vp\.route\.|set_vprinter_route|switchPrinter|vpNoPdfDriver/, name);
  }
  assert.match(chrome, /set_vprinter_converter/);
});

test("every text exists in English and German", () => {
  const keys = [
    "set.vpConverter", "vp.converter.builtin", "vp.converter.ghostscript", "set.vpConverterHint", "set.vpGsHint",
    "set.vpGsMissing", "set.vpRepairHint", "btn.repairPrinter", "vp.needsRepair", "pdfa.engine.ghostscript", "gs.notFound",
  ];
  const values = (key) => [...i18n.matchAll(new RegExp(`"${key.replaceAll(".", "\\.")}": "((?:[^"\\\\]|\\\\.)*)"`, "g"))].map((m) => m[1]);
  for (const key of keys) assert.equal(values(key).length, 2, `${key} in English and German`);
  assert.deepEqual(values("vp.converter.builtin"), ["Built-in", "Integriert"]);
  assert.deepEqual(values("vp.converter.ghostscript"), ["Ghostscript", "Ghostscript"]);
  // The hint is honest about paper sizes: the driver offers Letter and A4.
  for (const text of values("set.vpConverterHint")) assert.match(text, /Letter/);
  // No text claims any more that something needs Ghostscript by default.
  for (const text of values("set.pdfaHint")) assert.doesNotMatch(text, /still needs|weiterhin/);
});

test("a failed print job: why, and where the job file is, in the language of the interface", () => {
  const kept = "C:\\ProgramData\\DocuraPDF\\spool\\failed-job-1796220925138677800.ps";
  const keys = (m) => m.map((p) => p.key);
  assert.deepEqual(keys(printJobFailedMessage({ reason: "both", kept })), ["vp.fail.intro", "vp.fail.both", "vp.fail.kept"]);
  assert.deepEqual(printJobFailedMessage({ reason: "both", kept })[2].params, { path: kept });
  assert.deepEqual(keys(printJobFailedMessage({ reason: "builtin_without_ghostscript", kept })), ["vp.fail.intro", "vp.fail.builtinWithoutGs", "vp.fail.kept"]);
  assert.deepEqual(keys(printJobFailedMessage({ reason: "unreadable", kept: null })), ["vp.fail.intro", "vp.fail.unreadable", "vp.fail.notKept"]);
  assert.equal(printJobFailedMessage({ reason: "ghostscript", kept })[1].key, "vp.fail.ghostscript");
  assert.equal(printJobFailedMessage({ reason: "not_written", kept })[1].key, "vp.fail.notWritten");
  assert.equal(printJobFailedMessage({ reason: "something new", kept })[1].key, "vp.fail.unknown");
  // Every reason the backend sends (Failure in vprinter.rs, snake_case) has a text.
  const rust = readFileSync(new URL("../../src-tauri/src/vprinter.rs", import.meta.url), "utf8");
  const variants = rust.slice(rust.indexOf("enum Failure {"), rust.indexOf("}", rust.indexOf("enum Failure {"))).match(/^\s+([A-Z]\w+),/gm).map((v) => v.trim().slice(0, -1).replace(/[A-Z]/g, (c, i) => (i ? "_" : "") + c.toLowerCase()));
  assert.deepEqual(variants, ["unreadable", "builtin_without_ghostscript", "both", "ghostscript", "not_written"]);
  for (const v of variants) assert.notEqual(printJobFailedMessage({ reason: v, kept })[1].key, "vp.fail.unknown", v);
  const values = (key) => [...i18n.matchAll(new RegExp(`"${key.replaceAll(".", "\\.")}": "((?:[^"\\\\]|\\\\.)*)"`, "g"))].map((m) => m[1]);
  for (const key of ["vp.jobFailed", "vp.jobFailedTitle", "vp.fail.intro", "vp.fail.unreadable", "vp.fail.builtinWithoutGs", "vp.fail.both", "vp.fail.ghostscript", "vp.fail.notWritten", "vp.fail.unknown", "vp.fail.kept", "vp.fail.notKept"]) {
    const [en, de] = values(key);
    assert.ok(en && de, `${key} in English and German`);
    // No English in the German text (the old message mixed both).
    assert.doesNotMatch(de, /\b(the|could not|print job|converter)\b/i, key);
  }
  for (const text of values("vp.fail.kept")) assert.match(text, /\{path\}/);
  // The status line has no parameter left that could carry English text.
  for (const text of values("vp.jobFailed")) assert.doesNotMatch(text, /\{e\}/);
});
