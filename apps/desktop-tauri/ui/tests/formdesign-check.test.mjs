// Form designer (#74): what the check report finds, and that a sound form
// gives no findings.
import assert from "node:assert/strict";
import { test } from "node:test";
import { checkForm } from "../src/formdesign-check.ts";
import { defaultDesign } from "../src/formdesign-geom.ts";
import * as calc from "../src/formdesign-scripts.ts";

const page = (p) => (p === 0 || p === 1 ? { w: 595, h: 842 } : null);
let slot = 0;
const field = (kind, id, design = {}, rect = null, pageNo = 0) => {
  const i = slot++;
  return {
    id, kind, page: pageNo, annot_index: i,
    rect_pt: rect ?? { x0: 50, y0: 40 + 30 * i, x1: 250, y1: 60 + 30 * i },
    design: { ...defaultDesign(kind, id), tooltip: id, ...design },
  };
};
const codes = (fields, rules = []) => checkForm(fields, rules, page, calc).map((f) => `${f.level}:${f.code}${f.detail ? `(${f.detail})` : ""}:${f.names.join("+")}`);

test("a sound form has no findings", () => {
  slot = 0;
  const fields = [
    field("text", "menge"), field("text", "preis"),
    field("text", "summe", { calculate_script: 'AFSimple_Calculate("PRD", new Array("menge", "preis"));', readonly: true, required: true }),
    field("checkbox", "agb"), field("radio", "art", { export_value: "a" }), field("radio", "art", { export_value: "b" }),
    field("combobox", "land", { options: [{ export: "DE", label: "Deutschland" }] }),
    field("pushbutton", "leeren", { action: "reset", action_fields: ["menge"] }),
    field("text", "weiter", { tab_next: "menge" }, null, 1),
  ];
  const rules = [{ targets: ["land"], all: true, conds: [{ field: "agb", op: "checked", value: "" }], then: "show", value: "", clear: false }];
  assert.deepEqual(codes(fields, rules), []);
});

test("places: off the page, on top of each other", () => {
  slot = 0;
  const a = field("text", "a", {}, { x0: 500, y0: 40, x1: 620, y1: 60 });
  const b = field("text", "b", {}, { x0: 50, y0: 100, x1: 250, y1: 120 });
  const c = field("checkbox", "c", {}, { x0: 60, y0: 104, x1: 72, y1: 116 });
  const d = field("text", "d", {}, { x0: 240, y0: 100, x1: 400, y1: 120 });
  const e = field("text", "e", {}, { x0: 50, y0: 100, x1: 250, y1: 120 }, 1);
  assert.deepEqual(codes([a, b, c, d, e]), ["error:outside:a", "warn:overlap:b+c"]);
});

test("what points at fields that are gone, and calculations that go round", () => {
  slot = 0;
  const fields = [
    field("text", "a", { calculate_script: 'AFSimple_Calculate("SUM", new Array("b", "weg"));' }),
    field("text", "b", { calculate_script: "/** BVCALC a + 1 EVCALC **/\nevent.value = AFMakeNumber(getField(\"a\").value) + 1;" }),
    field("text", "c", { tab_next: "fort" }),
    field("pushbutton", "k", { action: "reset", action_fields: ["a", "nirgends"] }),
    field("pushbutton", "s", { action: "go_to_page", action_page: 7 }),
    field("text", "kunde.name", { calculate_script: 'AFSimple_Calculate("SUM", new Array("kunde"));' }),
  ];
  const rules = [{ targets: ["c", "tot"], all: true, conds: [{ field: "fehlt", op: "notEmpty", value: "" }], then: "hide", value: "", clear: false }];
  assert.deepEqual(codes(fields, rules).sort(), [
    "error:calcCycle:a",
    "error:calcUnknown(weg):a",
    "error:jumpUnknown(fort):c",
    "error:pageUnknown(8):s",
    "error:resetUnknown(nirgends):k",
    "error:ruleUnknown(fehlt):c",
    "error:ruleUnknown(tot):c",
  ]);
});

test("scripts that do not parse; fields nobody can use", () => {
  slot = 0;
  const fields = [
    field("text", "a", { validate_script: "if (", tooltip: "" }),
    field("pushbutton", "k", { action: "script", action_script: "app.alert(;" }),
    field("pushbutton", "leer", { tooltip: " " }),
    field("text", "pflicht", { required: true, readonly: true }),
    field("checkbox", "haken", { required: true, readonly: true }),
    field("listbox", "liste"),
    field("radio", "allein", { export_value: "x" }),
    field("radio", "gleich", { export_value: "x" }), field("radio", "gleich", { export_value: "x" }),
    field("text", "selbst"),
    field("text", "versteckt", { tooltip: "", visibility: "hidden" }),
  ];
  const rules = [{ targets: ["selbst"], all: true, conds: [{ field: "selbst", op: "notEmpty", value: "" }], then: "hide", value: "", clear: false }];
  const found = codes(fields, rules);
  assert.equal(found.filter((c) => c.startsWith("error:script(validate: ")).length, 1);
  assert.equal(found.filter((c) => c.startsWith("error:script(action: ")).length, 1);
  assert.deepEqual(found.filter((c) => c.startsWith("warn")).sort(), [
    "warn:buttonIdle:leer", "warn:noOptions:liste", "warn:noTooltip:a+leer", "warn:radioAlone:allein", "warn:radioSameValue:gleich",
    "warn:requiredLocked:haken", "warn:requiredLocked:pflicht", "warn:ruleSelf:selbst",
  ]);
  // Errors come first.
  assert.deepEqual(found.map((c) => c.split(":")[0]), [...found.map((c) => c.split(":")[0])].sort());
});
