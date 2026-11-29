// Settings › Virtual printer with two print routes (issue #2): PostScript
// driver + Ghostscript (as before) and "Microsoft Print To PDF" without
// Ghostscript. What the section shows is decided in vpview.ts.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { effectiveRoute, virtualPrinterView } from "../src/vpview.ts";

const base = {
  installed: true,
  printer_name: "Docura PDF",
  port_path: "C:\\ProgramData\\DocuraPDF\\spool\\docura-spool.ps",
  output_dir: "C:\\Users\\x\\Documents\\Docura PDF",
  ghostscript_available: true,
  ghostscript_version: "10.07.0",
  supported: true,
  route: "postscript",
  installed_route: "postscript",
  pdf_driver_available: true,
};

test("as before: installed PostScript printer with Ghostscript", () => {
  const v = virtualPrinterView(base);
  assert.deepEqual(v, {
    status: "vp.installed", ok: true, canInstall: false, canUninstall: true,
    installLabel: "btn.installPrinter", warnings: [],
  });
});

test("PostScript route without Ghostscript warns", () => {
  assert.deepEqual(virtualPrinterView({ ...base, ghostscript_available: false }).warnings, ["set.vpWarn"]);
  // Also while nothing is installed and the PostScript route is chosen.
  const v = virtualPrinterView({ ...base, installed: false, installed_route: null, ghostscript_available: false });
  assert.equal(v.status, "vp.notInstalled");
  assert.equal(v.canInstall, true);
  assert.equal(v.canUninstall, false);
  assert.deepEqual(v.warnings, ["set.vpWarn"]);
});

test("PDF route needs no Ghostscript", () => {
  const v = virtualPrinterView({ ...base, route: "pdf", installed_route: "pdf", ghostscript_available: false });
  assert.deepEqual(v.warnings, []);
  assert.equal(v.canInstall, false);
  assert.equal(effectiveRoute({ ...base, route: "pdf", installed_route: "pdf" }), "pdf");
});

test("choosing the other route offers to switch the installed printer", () => {
  const v = virtualPrinterView({ ...base, route: "pdf", ghostscript_available: false });
  assert.equal(v.canInstall, true);
  assert.equal(v.installLabel, "btn.switchPrinter");
  // Jobs still take the PostScript route until then.
  assert.deepEqual(v.warnings, ["set.vpWarn", "set.vpSwitchHint"]);
  assert.equal(effectiveRoute({ ...base, route: "pdf" }), "postscript");
  const back = virtualPrinterView({ ...base, route: "postscript", installed_route: "pdf" });
  assert.equal(back.installLabel, "btn.switchPrinter");
  assert.deepEqual(back.warnings, ["set.vpSwitchHint"]);
});

test("PDF route without the Windows driver cannot be installed", () => {
  const v = virtualPrinterView({ ...base, installed: false, installed_route: null, route: "pdf", pdf_driver_available: false });
  assert.equal(v.canInstall, false);
  assert.deepEqual(v.warnings, ["set.vpNoPdfDriver"]);
  // The missing driver does not matter for the PostScript route.
  assert.deepEqual(virtualPrinterView({ ...base, pdf_driver_available: false }).warnings, []);
});

test("a printer with a foreign driver is not offered a switch", () => {
  const v = virtualPrinterView({ ...base, installed_route: null });
  assert.equal(v.canInstall, false);
  assert.equal(v.installLabel, "btn.installPrinter");
  assert.equal(effectiveRoute({ ...base, installed_route: null, route: "pdf" }), "pdf");
});

test("other systems: nothing to do", () => {
  const v = virtualPrinterView({ ...base, supported: false, installed: false });
  assert.deepEqual(v, {
    status: "vp.onlyWindows", ok: false, canInstall: false, canUninstall: false,
    installLabel: "btn.installPrinter", warnings: [],
  });
});

test("the settings offer both routes, PostScript first, and every text exists in both languages", () => {
  const template = readFileSync(new URL("../src/template.ts", import.meta.url), "utf8");
  const select = template.slice(template.indexOf('<select id="vpRoute">'), template.indexOf("set.vpRouteHint"));
  assert.match(select, /<option value="postscript" selected>[^<]*<\/option>\s*<option value="pdf">/);
  const i18n = readFileSync(new URL("../src/i18n.ts", import.meta.url), "utf8");
  for (const key of ["set.vpRoute", "vp.route.postscript", "vp.route.pdf", "set.vpRouteHint", "set.vpNoPdfDriver", "set.vpSwitchHint", "btn.switchPrinter"]) {
    assert.equal(i18n.split(`"${key}":`).length - 1, 2, `${key} in English and German`);
  }
});
