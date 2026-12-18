// Form designer (#74): rules. "When field A is ticked, show fields B and
// C, otherwise hide them": conditions on the values of fields, and what
// follows for other fields (shown, hidden, locked, required, a value).
//
// All rules of a form are one script: the calculation of a hidden text
// field (pdf_mutate::form_design::RULES_FIELD). Viewers with form scripts
// run calculations after every change, so the rules work there too. The
// script starts with the rules as JSON in a comment; that is what the
// designer reads back. No DOM.

export type RuleOp = "is" | "isNot" | "contains" | "gt" | "lt" | "empty" | "notEmpty" | "checked" | "unchecked";
export type RuleAction = "show" | "hide" | "lock" | "unlock" | "require" | "unrequire" | "set" | "clear";

export interface RuleCond {
  field: string;
  op: RuleOp;
  /** What the value is compared with; unused by empty, checked and their opposites. */
  value: string;
}

export interface Rule {
  /** The fields the rule acts on. */
  targets: string[];
  /** Every condition has to hold (true) or one of them (false). */
  all: boolean;
  conds: RuleCond[];
  then: RuleAction;
  /** The value "set" writes. */
  value: string;
  /** Show and hide: a field that gets hidden loses its value. */
  clear: boolean;
}

/** Operators that compare with a value. */
export const OPS_WITH_VALUE: RuleOp[] = ["is", "isNot", "contains", "gt", "lt"];

/** What happens when the conditions do not hold; "set" and "clear" have
 * no way back. */
export const COUNTER: Record<RuleAction, RuleAction | null> = {
  show: "hide", hide: "show", lock: "unlock", unlock: "lock", require: "unrequire", unrequire: "require", set: null, clear: null,
};

const MARK = "/* DOCURA-RULES 1 ";
const str = (s: string) => JSON.stringify(s);
const num = (s: string) => {
  const n = Number(s.trim().replace(",", "."));
  return Number.isFinite(n) && s.trim() !== "" ? String(n) : "NaN";
};

function condJs(c: RuleCond): string {
  const v = `v(${str(c.field)})`;
  switch (c.op) {
    case "is": return `${v} == ${str(c.value)}`;
    case "isNot": return `${v} != ${str(c.value)}`;
    case "contains": return `${v}.indexOf(${str(c.value)}) >= 0`;
    case "gt": return `n(${str(c.field)}) > ${num(c.value)}`;
    case "lt": return `n(${str(c.field)}) < ${num(c.value)}`;
    case "empty": return `${v} == ""`;
    case "notEmpty": return `${v} != ""`;
    case "checked": return `on(${str(c.field)})`;
    case "unchecked": return `!on(${str(c.field)})`;
  }
}

function actionJs(r: Rule): string {
  switch (r.then) {
    case "show": return `set(f, "display", r ? display.visible : display.hidden);${r.clear ? " if (!r) clear(f);" : ""}`;
    case "hide": return `set(f, "display", r ? display.hidden : display.visible);${r.clear ? " if (r) clear(f);" : ""}`;
    case "lock": return "set(f, \"readonly\", r);";
    case "unlock": return "set(f, \"readonly\", !r);";
    case "require": return "set(f, \"required\", r);";
    case "unrequire": return "set(f, \"required\", !r);";
    case "set": return `if (r && String(f.valueAsString) != ${str(r.value)}) f.value = ${str(r.value)};`;
    case "clear": return "if (r) clear(f);";
  }
}

/** A rule that says something: it has a target and a condition on a field. */
export const complete = (r: Rule) => r.targets.length > 0 && r.conds.length > 0 && r.conds.every((c) => !!c.field);

/** The script of `rules`; empty without a complete rule. */
export function buildRules(rules: Rule[]): string {
  const list = rules.filter(complete);
  if (!list.length) return "";
  // The comment must not end inside the JSON: "*\/" is the same string.
  const json = JSON.stringify(list).replace(/\*\//g, "*\\/");
  const lines = [
    `${MARK}${json} */`,
    "(function (doc) {",
    "  function v(name) { var f = doc.getField(name); return f ? String(f.valueAsString) : \"\"; }",
    "  function n(name) { var s = v(name).replace(\",\", \".\"); return s === \"\" ? NaN : Number(s); }",
    "  function on(name) { var s = v(name); return s !== \"\" && s !== \"Off\"; }",
    "  function clear(f) { var s = f.type == \"checkbox\" || f.type == \"radiobutton\" ? \"Off\" : \"\"; if (String(f.valueAsString) != s) f.value = s; }",
    "  function set(f, prop, x) { if (f[prop] !== x) f[prop] = x; }",
    "  function each(names, fn) { for (var i = 0; i < names.length; i++) { var f = doc.getField(names[i]); if (f) fn(f); } }",
    "  var r;",
  ];
  for (const r of list) {
    lines.push(`  r = ${r.conds.map((c) => `(${condJs(c)})`).join(r.all ? " && " : " || ")};`);
    lines.push(`  each([${r.targets.map(str).join(", ")}], function (f) { ${actionJs(r)} });`);
  }
  lines.push("})(this);");
  return lines.join("\n");
}

const OPS: RuleOp[] = ["is", "isNot", "contains", "gt", "lt", "empty", "notEmpty", "checked", "unchecked"];

/** The rules in a script the designer wrote; none for any other script. */
export function parseRules(script: string): Rule[] {
  const s = script.trimStart();
  if (!s.startsWith(MARK)) return [];
  const end = s.indexOf(" */");
  if (end < 0) return [];
  let raw: unknown;
  try {
    raw = JSON.parse(s.slice(MARK.length, end));
  } catch {
    return [];
  }
  if (!Array.isArray(raw)) return [];
  const text = (v: unknown) => (typeof v === "string" ? v : "");
  const out: Rule[] = [];
  for (const x of raw as Record<string, unknown>[]) {
    if (!x || typeof x !== "object" || !(text(x.then) in COUNTER)) continue;
    const conds = (Array.isArray(x.conds) ? (x.conds as Record<string, unknown>[]) : [])
      .filter((c) => c && OPS.includes(c.op as RuleOp))
      .map((c) => ({ field: text(c.field), op: c.op as RuleOp, value: text(c.value) }));
    out.push({
      targets: (Array.isArray(x.targets) ? x.targets : []).filter((n): n is string => typeof n === "string"),
      all: x.all !== false,
      conds,
      then: x.then as RuleAction,
      value: text(x.value),
      clear: x.clear === true,
    });
  }
  return out;
}

/** The rules after field `from` got the name `to`. */
export function renameInRules(rules: Rule[], from: string, to: string): Rule[] {
  const name = (n: string) => (n === from ? to : n);
  return rules.map((r) => ({ ...r, targets: r.targets.map(name), conds: r.conds.map((c) => ({ ...c, field: name(c.field) })) }));
}

/** The rules without what points at fields that are gone: such targets
 * and conditions are dropped, and rules left without either. */
export function pruneRules(rules: Rule[], names: Iterable<string>): Rule[] {
  const known = new Set(names);
  return rules
    .map((r) => ({ ...r, targets: r.targets.filter((n) => known.has(n)), conds: r.conds.filter((c) => !c.field || known.has(c.field)) }))
    .filter((r) => r.targets.length > 0);
}
