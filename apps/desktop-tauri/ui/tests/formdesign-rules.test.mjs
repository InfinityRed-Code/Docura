// Form designer (#74): rules are one script with the rules as JSON in its
// first comment; the designer reads them back from there. The script
// itself is run by the engine test of pdf_formjs (tests/rules-sample.js).
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import { buildRules, complete, parseRules, pruneRules, renameInRules } from "../src/formdesign-rules.ts";

const sample = [
  { targets: ["firma", "ustid"], all: true, conds: [{ field: "gewerblich", op: "checked", value: "" }], then: "show", value: "", clear: true },
  { targets: ["rabatt"], all: false, conds: [{ field: "summe", op: "gt", value: "100" }, { field: "kunde.art", op: "is", value: "Stamm */ \"x\"" }], then: "unlock", value: "", clear: false },
  { targets: ["hinweis"], all: true, conds: [{ field: "summe", op: "lt", value: "0,5" }, { field: "kunde.art", op: "notEmpty", value: "" }], then: "set", value: "Mindestmenge", clear: false },
  { targets: ["ustid"], all: true, conds: [{ field: "gewerblich", op: "checked", value: "" }, { field: "land", op: "contains", value: "DE" }], then: "require", value: "", clear: false },
];
const fixture = new URL("../../../../crates/pdf_formjs/tests/rules-sample.js", import.meta.url);

test("rules round-trip through their script", () => {
  const script = buildRules(sample);
  assert.deepEqual(parseRules(script), sample);
  assert.deepEqual(parseRules(`\n  ${script}`), sample);
  // The JSON cannot end the comment it sits in.
  assert.equal(script.split("\n")[0].match(/\*\//g).length, 1);
  assert.doesNotThrow(() => new Function("display", script));
});

test("the script the engine test runs is the one the designer writes", () => {
  // UPDATE_FIXTURE=1 writes it anew after a change of the script.
  if (process.env.UPDATE_FIXTURE) fs.writeFileSync(fixture, buildRules(sample) + "\n");
  assert.equal(fs.readFileSync(fixture, "utf8").replace(/\r\n/g, "\n"), buildRules(sample) + "\n");
});

test("rules that say nothing are not written; other scripts hold no rules", () => {
  const empty = { targets: [], all: true, conds: [], then: "hide", value: "", clear: false };
  assert.equal(complete(empty), false);
  assert.equal(complete({ ...empty, targets: ["a"], conds: [{ field: "", op: "is", value: "" }] }), false);
  assert.equal(buildRules([empty, { ...empty, targets: ["a"] }]), "");
  assert.deepEqual(parseRules(""), []);
  assert.deepEqual(parseRules("event.value = 1;"), []);
  assert.deepEqual(parseRules("/* DOCURA-RULES 1 nonsense */"), []);
  assert.deepEqual(parseRules('/* DOCURA-RULES 1 [{"then":"explode"},{"then":"hide","targets":["a",3],"conds":[{"field":"b","op":"is"},{"op":"?"}]}] */'),
    [{ targets: ["a"], all: true, conds: [{ field: "b", op: "is", value: "" }], then: "hide", value: "", clear: false }]);
});

test("rules follow a renamed field and lose a deleted one", () => {
  const renamed = renameInRules(sample, "gewerblich", "firmenkunde");
  assert.deepEqual(renamed[0].conds[0].field, "firmenkunde");
  assert.deepEqual(renameInRules(sample, "ustid", "nr")[0].targets, ["firma", "nr"]);
  const left = pruneRules(sample, ["firma", "gewerblich", "summe", "rabatt", "land"]);
  // "ustid" and "hinweis" are gone, and the condition on "kunde.art".
  assert.deepEqual(left.map((r) => r.targets), [["firma"], ["rabatt"]]);
  assert.deepEqual(left[1].conds.map((c) => c.field), ["summe"]);
});
