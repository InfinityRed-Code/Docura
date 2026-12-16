// Issue #63: the two dictionaries of i18n.ts stay in step, and the English
// one follows the rules of docs/i18n-glossary.md (US spelling, sentence
// case for labels, one term per thing, errors as sentences).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const src = readFileSync(new URL("../src/i18n.ts", import.meta.url), "utf8");

function dict(name) {
  const start = src.indexOf(`const ${name}: Dict = {`);
  const end = src.indexOf("\n};", start);
  assert.ok(start >= 0 && end > start, `dictionary ${name}`);
  const out = new Map();
  for (const m of src.slice(start, end).matchAll(/"([A-Za-z0-9._-]+)":\s*"((?:[^"\\]|\\.)*)"/g)) {
    assert.ok(!out.has(m[1]), `${name}: key ${m[1]} twice`);
    out.set(m[1], m[2]);
  }
  return out;
}
const en = dict("en");
const de = dict("de");
const placeholders = (v) => [...v.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();

test("both dictionaries have the same keys, placeholders and no empty texts", () => {
  assert.ok(en.size > 600);
  assert.deepEqual([...en.keys()].filter((k) => !de.has(k)), [], "only in English");
  assert.deepEqual([...de.keys()].filter((k) => !en.has(k)), [], "only in German");
  for (const [k, v] of en) {
    assert.deepEqual(placeholders(de.get(k)), placeholders(v), `placeholders of ${k}`);
    assert.ok(v.trim() && de.get(k).trim(), `${k} empty`);
  }
});

test("English: US spelling, no German left, one term per thing", () => {
  const rules = [
    [/[äöüÄÖÜß]/, "German letters"],
    [/\b(colour|rasteris|organis|recognis|licence|centre|favour|behaviour|cancell)/i, "British spelling"],
    [/\be-mail\b/i, "write “email”"],
    [/\bStrikeout\b/i, "write “Strikethrough”"],
    [/\b[Pp]ick (a|an|the|files|PDF|image|output)\b/, "write “Choose”"],
    [/\bNOT\b/, "no capitals for emphasis"],
  ];
  for (const [k, v] of en) {
    for (const [re, why] of rules) assert.ok(!re.test(v), `${k}: ${why}: ${v}`);
  }
});

test("English labels are in sentence case", () => {
  // Words that keep their capital inside a label.
  const proper = /^(PDF|PDF\/A\S*|OCR|Office|Docura|Windows|Ghostscript|XFDF|ANSI|ISO|3D|CAD|Excel|Word|PowerPoint|LibreOffice|GitHub|JPEG|PNG|JPG|HTML|Tesseract|RFC|DPI|XMP|PKCS#12|URL|Unicode|PAdES|U3D|PRC|PostScript|Ctrl\S*|F\d+|Esc|Enter|Shift\S*|PageUp|PageDown)$/;
  for (const [k, v] of en) {
    if (!/^(grp|lbl|fit|view|tab|btn|ptab|anchor|shape|font|export|split|merge|convert|wm|hf|sig|dsign)\./.test(k)) continue;
    if (v.length > 40 || /[.:!?]$/.test(v)) continue;
    const words = v.replace(/\([^)]*\)/g, "").split(/[\s/]+/).slice(1).map((w) => w.replace(/[^A-Za-z0-9#/.+-]/g, ""));
    const bad = words.filter((w) => /^[A-Z][a-z]/.test(w) && !proper.test(w));
    assert.deepEqual(bad, [], `${k}: “${v}” — sentence case`);
  }
});

test("English error messages are sentences, not 'x error: …'", () => {
  for (const [k, v] of en) {
    if (!/(Error|error)$/.test(k) && !/Fail$/.test(k)) continue;
    assert.ok(/^[A-Z“"🔒0-9{]/.test(v), `${k} starts with a capital: ${v}`);
    assert.ok(!/^[a-z]+ error\b/i.test(v) || /^(Detection|Print|PDF\/A|OCR)/.test(v), `${k}: write what failed as a sentence: ${v}`);
  }
});

test("the printer hint matches the driver of 1.9 (XPS, #50)", () => {
  assert.match(en.get("set.vpConverterHint"), /XPS/);
  assert.match(de.get("set.vpConverterHint"), /XPS/);
  assert.doesNotMatch(en.get("set.vpConverterHint"), /delivers each job as PostScript/);
  assert.doesNotMatch(de.get("set.vpConverterHint"), /liefert jeden Auftrag als PostScript/);
});
