// Form designer (#74): the check report. Looks over the fields of a form
// for what is wrong or will surprise whoever fills it in: fields off the
// page or on top of each other, calculations, rules, jumps and buttons
// that name fields that are gone, calculations that read themselves,
// scripts that do not parse, fields nobody can fill in. No DOM.

import type { FieldDesign, FormFieldKind, RectPt } from "./types";
import type { Rule } from "./formdesign-rules";

export interface CheckField {
  id: string;
  page: number;
  annot_index?: number;
  kind: FormFieldKind;
  rect_pt: RectPt;
  design?: FieldDesign | null;
}

export interface Finding {
  level: "error" | "warn";
  /** What was found; the text is `fd.chk.<code>`. */
  code: string;
  /** The widgets it is about, as `page:annot_index`. */
  keys: string[];
  /** Names of those fields. */
  names: string[];
  /** The other name involved: a field that is gone, a script's error. */
  detail: string;
}

const keyOf = (f: CheckField) => `${f.page}:${f.annot_index ?? 0}`;

/** Why `script` is not JavaScript, or null. Where scripts cannot be
 * compiled (a strict content policy), nothing is said. */
function syntaxError(script: string): string | null {
  if (!script.trim()) return null;
  try {
    new Function(script);
    return null;
  } catch (e) {
    return e instanceof SyntaxError ? e.message : null;
  }
}

/** What the check needs to know about calculations (formdesign-scripts;
 * handed in, so this module runs under node without a bundler). */
export interface CalcReader {
  calcInputs(script: string): string[];
  calcOrder(fields: { name: string; script: string }[]): { cycle: string | null };
  parseCalc(script: string): { type: string };
}

/** The findings for `fields`; `pages` gives the size of a page in points
 * (as displayed, like `rect_pt`), `rules` are the rules of the form. */
export function checkForm(fields: CheckField[], rules: Rule[], pages: (page: number) => { w: number; h: number } | null, calc: CalcReader): Finding[] {
  const { calcInputs, calcOrder, parseCalc } = calc;
  const out: Finding[] = [];
  const add = (level: Finding["level"], code: string, about: CheckField[], detail = "") =>
    out.push({ level, code, keys: about.map(keyOf), names: [...new Set(about.map((f) => f.id))], detail });
  const names = new Set(fields.map((f) => f.id));
  // A parent name stands for the fields below it.
  const known = (n: string) => names.has(n) || [...names].some((x) => x.startsWith(`${n}.`));
  const byName = (n: string) => fields.filter((f) => f.id === n);

  for (const f of fields) {
    const size = pages(f.page);
    const r = f.rect_pt;
    if (size && (r.x0 < -1 || r.y0 < -1 || r.x1 > size.w + 1 || r.y1 > size.h + 1)) add("error", "outside", [f]);
  }
  // Fields on top of each other: the smaller one is covered by a third or more.
  for (let i = 0; i < fields.length; i++) {
    for (let j = i + 1; j < fields.length; j++) {
      const a = fields[i], b = fields[j];
      if (a.page !== b.page) continue;
      const w = Math.min(a.rect_pt.x1, b.rect_pt.x1) - Math.max(a.rect_pt.x0, b.rect_pt.x0);
      const h = Math.min(a.rect_pt.y1, b.rect_pt.y1) - Math.max(a.rect_pt.y0, b.rect_pt.y0);
      if (w <= 0 || h <= 0) continue;
      const area = (x: CheckField) => (x.rect_pt.x1 - x.rect_pt.x0) * (x.rect_pt.y1 - x.rect_pt.y0);
      if (w * h >= 0.3 * Math.min(area(a), area(b))) add("warn", "overlap", [a, b]);
    }
  }

  const seen = new Set<string>();
  const calculated: { name: string; script: string }[] = [];
  for (const f of fields) {
    const d = f.design;
    if (!d) continue;
    // What belongs to the field, not to each of its widgets, is said once.
    const first = !seen.has(f.id);
    seen.add(f.id);
    if (first) {
      for (const [code, script] of [["format", d.format_script], ["keystroke", d.keystroke_script], ["validate", d.validate_script], ["calculate", d.calculate_script]] as const) {
        const err = syntaxError(script);
        if (err) add("error", "script", [f], `${code}: ${err}`);
      }
      if (d.calculate_script) {
        calculated.push({ name: f.id, script: d.calculate_script });
        for (const n of calcInputs(d.calculate_script)) if (!known(n)) add("error", "calcUnknown", [f], n);
        if (parseCalc(d.calculate_script).type !== "custom" && calcInputs(d.calculate_script).includes(f.id)) add("error", "calcSelf", [f]);
      }
      if (d.required && d.readonly && !d.calculate_script && (f.kind === "checkbox" || f.kind === "radio" ? !byName(f.id).some((w) => w.design?.checked) : !d.value)) {
        add("warn", "requiredLocked", [f]);
      }
      if ((f.kind === "combobox" || f.kind === "listbox") && d.options.length === 0) add("warn", "noOptions", [f]);
      if (f.kind === "radio") {
        const group = byName(f.id);
        if (group.length === 1) add("warn", "radioAlone", group);
        const values = group.map((w) => w.design?.export_value ?? "");
        if (new Set(values).size < values.length) add("warn", "radioSameValue", group);
      }
    }
    const err = syntaxError(d.action === "script" ? d.action_script : "");
    if (err) add("error", "script", [f], `action: ${err}`);
    if (d.tab_next && !names.has(d.tab_next)) add("error", "jumpUnknown", [f], d.tab_next);
    if (d.action === "reset") for (const n of d.action_fields) if (!known(n)) add("error", "resetUnknown", [f], n);
    if (d.action === "go_to_page" && !pages(d.action_page)) add("error", "pageUnknown", [f], String(d.action_page + 1));
    if (f.kind === "pushbutton" && d.action === "none") add("warn", "buttonIdle", [f]);
  }
  const cycle = calcOrder(calculated).cycle;
  if (cycle) add("error", "calcCycle", byName(cycle).slice(0, 1));

  for (const r of rules) {
    const gone = [...new Set([...r.targets, ...r.conds.map((c) => c.field)])].filter((n) => !names.has(n));
    const about = fields.filter((f) => r.targets.includes(f.id));
    for (const n of gone) add("error", "ruleUnknown", about, n);
    const self = r.conds.find((c) => r.targets.includes(c.field) && (r.then === "hide" || r.then === "show" || r.then === "lock"));
    // A field that hides or locks itself cannot be brought back by hand.
    if (self) add("warn", "ruleSelf", byName(self.field).slice(0, 1));
  }

  // Screen readers read the tooltip as the field's name: one line for all.
  const unnamed = fields.filter((f) => f.design && !f.design.tooltip.trim() && f.design.visibility !== "hidden");
  const once = unnamed.filter((f, i) => unnamed.findIndex((x) => x.id === f.id) === i);
  if (once.length) add("warn", "noTooltip", once);

  return out.sort((a, b) => Number(b.level === "error") - Number(a.level === "error"));
}
