// Form designer (#74): formats, validation and calculations are written as
// the calls Acrobat writes, and read back from them.
import assert from "node:assert/strict";
import { test } from "node:test";
import { buildCalc, buildFormat, buildValidate, calcInputs, calcOrder, formulaScript, parseCalc, parseFormat, parseValidate, renameInCalc } from "../src/formdesign-scripts.ts";

test("formats round-trip through their scripts", () => {
  const specs = [
    { type: "number", dec: 2, sep: 2, neg: 0, currency: " €", prepend: false },
    { type: "number", dec: 0, sep: 0, neg: 2, currency: "$", prepend: true },
    { type: "percent", dec: 1, sep: 2 },
    { type: "date", pattern: "dd.mm.yyyy" },
    { type: "time", pattern: "HH:MM" },
    { type: "mask", mask: "99999" },
  ];
  for (const spec of specs) {
    const s = buildFormat(spec);
    assert.deepEqual(parseFormat(s.format, s.keystroke), spec);
  }
  assert.deepEqual(buildFormat(specs[0]), { format: 'AFNumber_Format(2, 2, 0, 0, " €", false);', keystroke: 'AFNumber_Keystroke(2, 2, 0, 0, " €", false);' });
  assert.deepEqual(buildFormat({ type: "none" }), { format: "", keystroke: "" });
  assert.deepEqual(parseFormat("", ""), { type: "none" });
  // What Acrobat writes for the same thing, and what nobody wrote here.
  assert.deepEqual(parseFormat('AFNumber_Format(2, 0, 0, 0, "", true);', 'AFNumber_Keystroke(2, 0, 0, 0, "", true);'), { type: "number", dec: 2, sep: 0, neg: 0, currency: "", prepend: true });
  assert.deepEqual(parseFormat("event.value = event.value.toUpperCase();", ""), { type: "custom" });
  assert.deepEqual(parseFormat("AFDate_FormatEx(pattern);", ""), { type: "custom" });
});

test("a range check round-trips; no bound means no check", () => {
  assert.equal(buildValidate({ type: "range", min: 1, max: 10 }), "AFRange_Validate(true, 1, true, 10);");
  assert.equal(buildValidate({ type: "range", min: null, max: 99.5 }), "AFRange_Validate(false, 0, true, 99.5);");
  assert.equal(buildValidate({ type: "range", min: null, max: null }), "");
  assert.deepEqual(parseValidate("AFRange_Validate(true, 1, true, 10);"), { type: "range", min: 1, max: 10 });
  assert.deepEqual(parseValidate("AFRange_Validate(false, 0, true, 99.5);"), { type: "range", min: null, max: 99.5 });
  assert.deepEqual(parseValidate(""), { type: "none" });
  assert.deepEqual(parseValidate("if (event.value == 3) event.rc = false;"), { type: "custom" });
});

test("a formula becomes JavaScript, and says what is wrong", () => {
  const names = ["menge", "preis", "mwst", "kunde.rabatt", "größe"];
  assert.deepEqual(formulaScript("menge * preis * (1 + mwst / 100)", names), {
    script: '/** BVCALC menge * preis * (1 + mwst / 100) EVCALC **/\nevent.value = AFMakeNumber(getField("menge").value) * AFMakeNumber(getField("preis").value) * (1 + AFMakeNumber(getField("mwst").value) / 100);',
  });
  assert.ok("script" in formulaScript("-kunde.rabatt + größe*2.5", names));
  assert.deepEqual(formulaScript("menge * peis", names), { error: "unknown", name: "peis" });
  for (const bad of ["menge preis", "menge * ", "(menge", "menge)", "menge ^ 2", "* menge", "2 (menge)", "alert(1)"]) {
    assert.equal(formulaScript(bad, [...names, "alert"]).error, "syntax", bad);
  }
  assert.deepEqual(formulaScript("  ", names), { error: "empty" });
});

test("calculations round-trip and follow a renamed field", () => {
  const sum = buildCalc({ type: "sum", fields: ["a", "pos.b"] }, []);
  assert.equal(sum, 'AFSimple_Calculate("SUM", new Array("a", "pos.b"));');
  assert.deepEqual(parseCalc(sum), { type: "sum", fields: ["a", "pos.b"] });
  assert.deepEqual(parseCalc('AFSimple_Calculate("PRD", "a, b");'), { type: "product", fields: ["a", "b"] });
  for (const type of ["product", "average", "min", "max"]) assert.equal(parseCalc(buildCalc({ type, fields: ["x"] }, [])).type, type);
  const formula = buildCalc({ type: "formula", formula: "a * b" }, ["a", "b"]);
  assert.deepEqual(parseCalc(formula), { type: "formula", formula: "a * b" });
  assert.equal(buildCalc({ type: "formula", formula: "a * nix" }, ["a"]), "");
  assert.equal(buildCalc({ type: "sum", fields: [] }, []), "");
  assert.deepEqual(parseCalc("event.value = 1;"), { type: "custom" });
  assert.deepEqual(parseCalc(""), { type: "none" });

  assert.equal(renameInCalc(sum, "a", "anzahl"), 'AFSimple_Calculate("SUM", new Array("anzahl", "pos.b"));');
  assert.deepEqual(parseCalc(renameInCalc(formula, "b", "preis")), { type: "formula", formula: "a * preis" });
  assert.ok(renameInCalc(formula, "b", "preis").includes('getField("preis")'));
  assert.equal(renameInCalc("event.value = getField('a').value;", "a", "z"), "event.value = getField('a').value;");
  assert.deepEqual(calcInputs(formula), ["a", "b"]);
});

test("the suggested order calculates a field after what it reads", () => {
  const f = (name, script) => ({ name, script });
  const fields = [
    f("brutto", buildCalc({ type: "sum", fields: ["netto", "mwst"] }, [])),
    f("mwst", buildCalc({ type: "formula", formula: "netto * 0.19" }, ["netto"])),
    f("netto", buildCalc({ type: "formula", formula: "menge * preis" }, ["menge", "preis"])),
  ];
  assert.deepEqual(calcOrder(fields), { order: ["netto", "mwst", "brutto"], cycle: null });
  const loop = [f("a", buildCalc({ type: "sum", fields: ["b"] }, [])), f("b", buildCalc({ type: "sum", fields: ["a"] }, []))];
  assert.notEqual(calcOrder(loop).cycle, null);
  // A parent name: the sum of all positions comes after each of them.
  const group = [f("summe", buildCalc({ type: "sum", fields: ["pos"] }, [])), f("pos.eins", buildCalc({ type: "formula", formula: "x * 2" }, ["x"]))];
  assert.deepEqual(calcOrder(group).order, ["pos.eins", "summe"]);
});
