// Form designer (#74): the scripts behind "format", "validate" and
// "calculate". The designer writes the calls Acrobat itself writes
// (AFNumber_Format, AFDate_FormatEx, AFRange_Validate, AFSimple_Calculate,
// the "simplified field notation" of a formula), so other programs
// recognise them as that format or calculation, and reads them back.
// Anything else is a script of the user's own ("custom"). No DOM.

export type FormatSpec =
  | { type: "none" }
  /** sep: 0 "1,234.56", 1 "1234.56", 2 "1.234,56", 3 "1234,56". neg: 0 minus, 2 parentheses. */
  | { type: "number"; dec: number; sep: number; neg: number; currency: string; prepend: boolean }
  | { type: "percent"; dec: number; sep: number }
  | { type: "date"; pattern: string }
  | { type: "time"; pattern: string }
  /** 9 a digit, A a letter, O a letter or digit, X anything. */
  | { type: "mask"; mask: string }
  | { type: "custom" };

export type ValidateSpec = { type: "none" } | { type: "range"; min: number | null; max: number | null } | { type: "custom" };

export const CALC_FUNCTIONS = { sum: "SUM", product: "PRD", average: "AVG", min: "MIN", max: "MAX" } as const;
export type CalcFunction = keyof typeof CALC_FUNCTIONS;
export type CalcSpec =
  | { type: "none" }
  | { type: CalcFunction; fields: string[] }
  | { type: "formula"; formula: string }
  | { type: "custom" };

const str = (s: string) => JSON.stringify(s);

/** The arguments of `name(...)` when `script` is exactly that call. */
function call(script: string, name: string): unknown[] | null {
  const m = new RegExp(`^${name}\\(([\\s\\S]*)\\);?$`).exec(script.trim());
  if (!m) return null;
  try {
    return JSON.parse(`[${m[1]}]`) as unknown[];
  } catch {
    return null;
  }
}

export function buildFormat(spec: FormatSpec): { format: string; keystroke: string } {
  switch (spec.type) {
    case "number": {
      const args = `${spec.dec}, ${spec.sep}, ${spec.neg}, 0, ${str(spec.currency)}, ${spec.prepend}`;
      return { format: `AFNumber_Format(${args});`, keystroke: `AFNumber_Keystroke(${args});` };
    }
    case "percent":
      return { format: `AFPercent_Format(${spec.dec}, ${spec.sep});`, keystroke: `AFPercent_Keystroke(${spec.dec}, ${spec.sep});` };
    case "date":
      return { format: `AFDate_FormatEx(${str(spec.pattern)});`, keystroke: `AFDate_KeystrokeEx(${str(spec.pattern)});` };
    case "time":
      return { format: `AFTime_FormatEx(${str(spec.pattern)});`, keystroke: `AFTime_KeystrokeEx(${str(spec.pattern)});` };
    case "mask":
      return { format: "", keystroke: `AFSpecial_KeystrokeEx(${str(spec.mask)});` };
    default:
      return { format: "", keystroke: "" };
  }
}

export function parseFormat(format: string, keystroke: string): FormatSpec {
  if (!format.trim() && !keystroke.trim()) return { type: "none" };
  const num = (v: unknown, or: number) => (typeof v === "number" ? v : or);
  let a = call(format, "AFNumber_Format");
  if (a) return { type: "number", dec: num(a[0], 2), sep: num(a[1], 0), neg: num(a[2], 0), currency: typeof a[4] === "string" ? a[4] : "", prepend: a[5] === true };
  a = call(format, "AFPercent_Format");
  if (a) return { type: "percent", dec: num(a[0], 0), sep: num(a[1], 0) };
  a = call(format, "AFDate_FormatEx");
  if (a && typeof a[0] === "string") return { type: "date", pattern: a[0] };
  a = call(format, "AFTime_FormatEx");
  if (a && typeof a[0] === "string") return { type: "time", pattern: a[0] };
  a = call(keystroke, "AFSpecial_KeystrokeEx");
  if (a && typeof a[0] === "string" && !format.trim()) return { type: "mask", mask: a[0] };
  return { type: "custom" };
}

export function buildValidate(spec: ValidateSpec): string {
  if (spec.type !== "range" || (spec.min === null && spec.max === null)) return "";
  return `AFRange_Validate(${spec.min !== null}, ${spec.min ?? 0}, ${spec.max !== null}, ${spec.max ?? 0});`;
}

export function parseValidate(script: string): ValidateSpec {
  if (!script.trim()) return { type: "none" };
  const a = call(script, "AFRange_Validate");
  if (a && a.length === 4 && typeof a[1] === "number" && typeof a[3] === "number") {
    return { type: "range", min: a[0] === true ? a[1] : null, max: a[2] === true ? a[3] : null };
  }
  return { type: "custom" };
}

const NAME = /[A-Za-z_\u00C0-\uFFFF][\w\u00C0-\uFFFF]*(?:\.[\w\u00C0-\uFFFF]+)*/y;
const NUMBER = /\d+(?:\.\d+)?/y;

/** A formula with field names (`menge * preis * (1 + mwst / 100)`) as the
 * JavaScript that calculates it, or what is wrong with it. */
export function formulaScript(formula: string, names: Iterable<string>): { script: string } | { error: "empty" | "syntax" | "unknown"; name?: string } {
  const known = new Set(names);
  const src = formula.trim();
  if (!src) return { error: "empty" };
  let js = "", depth = 0, operand = false;
  for (let i = 0; i < src.length;) {
    const c = src[i];
    if (/\s/.test(c)) { i++; continue; }
    NAME.lastIndex = NUMBER.lastIndex = i;
    const name = NAME.exec(src), number = NUMBER.exec(src);
    if (name || number) {
      // Two values in a row: an operator is missing.
      if (operand) return { error: "syntax" };
      if (name && !known.has(name[0])) return { error: "unknown", name: name[0] };
      js += name ? `AFMakeNumber(getField(${str(name[0])}).value)` : number![0];
      i += (name ?? number)![0].length;
      operand = true;
    } else if (c === "(") {
      if (operand) return { error: "syntax" };
      depth++; js += "("; i++;
    } else if (c === ")") {
      if (!operand || --depth < 0) return { error: "syntax" };
      js += ")"; i++;
    } else if ("+-*/".includes(c)) {
      // A sign may start a value; any other operator needs one before it.
      if (!operand && c !== "-" && c !== "+") return { error: "syntax" };
      js += ` ${c} `; i++;
      operand = false;
    } else {
      return { error: "syntax" };
    }
  }
  if (!operand || depth !== 0) return { error: "syntax" };
  return { script: `/** BVCALC ${src} EVCALC **/\nevent.value = ${js};` };
}

export function buildCalc(spec: CalcSpec, names: Iterable<string>): string {
  if (spec.type === "formula") {
    const r = formulaScript(spec.formula, names);
    return "script" in r ? r.script : "";
  }
  if (spec.type === "none" || spec.type === "custom" || !spec.fields.length) return "";
  return `AFSimple_Calculate(${str(CALC_FUNCTIONS[spec.type])}, new Array(${spec.fields.map(str).join(", ")}));`;
}

export function parseCalc(script: string): CalcSpec {
  const s = script.trim();
  if (!s) return { type: "none" };
  const formula = /^\/\*\* BVCALC ([\s\S]*?) EVCALC \*\*\//.exec(s);
  if (formula) return { type: "formula", formula: formula[1].trim() };
  const m = /^AFSimple_Calculate\(\s*"(\w+)"\s*,\s*(?:new Array\(([\s\S]*)\)|("(?:[^"\\]|\\.)*"))\s*\);?$/.exec(s);
  const type = m && (Object.keys(CALC_FUNCTIONS) as CalcFunction[]).find((k) => CALC_FUNCTIONS[k] === m[1]);
  if (m && type) {
    try {
      const fields = m[3] !== undefined ? (JSON.parse(m[3]) as string).split(/\s*,\s*/).filter(Boolean) : (JSON.parse(`[${m[2]}]`) as string[]);
      if (fields.every((f) => typeof f === "string")) return { type, fields };
    } catch {
      // Not a list of names: the user's own script.
    }
  }
  return { type: "custom" };
}

/** Rewrites what a script says about a renamed field: the names in the
 * calls and formulas the designer writes. Scripts of the user's own are
 * left alone. */
export function renameInCalc(script: string, from: string, to: string): string {
  const spec = parseCalc(script);
  if (spec.type === "formula") {
    NAME.lastIndex = 0;
    const formula = spec.formula.replace(new RegExp(NAME.source, "g"), (n) => (n === from ? to : n));
    const names = [to, ...(formula.match(new RegExp(NAME.source, "g")) ?? [])];
    return buildCalc({ type: "formula", formula }, names) || script;
  }
  if (spec.type === "none" || spec.type === "custom") return script;
  return buildCalc({ type: spec.type, fields: spec.fields.map((f) => (f === from ? to : f)) }, []);
}

/** The fields a calculation reads, as far as the designer can tell. */
export function calcInputs(script: string): string[] {
  const spec = parseCalc(script);
  if (spec.type === "formula") return [...new Set(spec.formula.match(new RegExp(NAME.source, "g")) ?? [])];
  if (spec.type === "none" || spec.type === "custom") return [];
  return spec.fields;
}

/** Calculated fields in an order in which each comes after the fields it
 * reads; `cycle` names a field that (indirectly) reads itself. */
export function calcOrder(fields: { name: string; script: string }[]): { order: string[]; cycle: string | null } {
  const byName = new Map(fields.map((f) => [f.name, calcInputs(f.script)]));
  const order: string[] = [], state = new Map<string, 1 | 2>();
  let cycle: string | null = null;
  const visit = (name: string) => {
    if (state.get(name) === 2) return;
    if (state.get(name) === 1) { cycle ??= name; return; }
    state.set(name, 1);
    for (const input of byName.get(name) ?? []) {
      // A parent name stands for its children.
      for (const other of byName.keys()) if (other === input || other.startsWith(`${input}.`)) visit(other);
    }
    state.set(name, 2);
    order.push(name);
  };
  for (const f of fields) visit(f.name);
  return { order, cycle };
}
