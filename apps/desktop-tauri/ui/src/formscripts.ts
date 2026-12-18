// Whether the scripts of a form run (formats, validation, calculations).
//
// They run in a sandbox in the backend (crates/pdf_formjs) that cannot
// reach files, the network or the app. Still, a script is code from
// whoever made the file, so the user decides: the setting "Form scripts"
// says always, ask (once per document, the default) or never. Scripts the
// user makes in the form designer are their own and run without asking.

import { invoke } from "@tauri-apps/api/core";
import { ask } from "@tauri-apps/plugin-dialog";
import { state } from "./state";
import { t } from "./i18n";

export type ScriptMode = "always" | "ask" | "never";
export const SCRIPT_MODE_KEY = "docura-form-scripts";

export function scriptMode(): ScriptMode {
  const v = localStorage.getItem(SCRIPT_MODE_KEY);
  return v === "always" || v === "never" ? v : "ask";
}

/** What was decided for a document, by its id. */
const decided = new Map<string, boolean>();

const scriptsOf = (f: { design?: { format_script: string; keystroke_script: string; validate_script: string; calculate_script: string; action_script: string } | null }) =>
  f.design ? [f.design.format_script, f.design.keystroke_script, f.design.validate_script, f.design.calculate_script, f.design.action_script] : [];

export function formHasScripts(): boolean {
  return state.formFields.some((f) => !!f.has_rules || scriptsOf(f).some((s) => !!s));
}

/** A change of one field can change others. */
export function formHasCalc(): boolean {
  return state.formFields.some((f) => !!f.has_rules || !!f.design?.calculate_script);
}

/** Whether the scripts of the open document run (decided, and yes). */
export function scriptsAllowed(): boolean {
  return !!state.currentDoc && decided.get(state.currentDoc) === true;
}

export async function allowScripts(allowed: boolean): Promise<void> {
  const doc = state.currentDoc;
  if (!doc || decided.get(doc) === allowed) return;
  decided.set(doc, allowed);
  await invoke("set_form_scripts_allowed", { document: doc, allowed });
}

/** Before the first value goes into a form with scripts: decide, asking
 * the user if the setting says so. */
export async function decideScripts(): Promise<void> {
  const doc = state.currentDoc;
  if (!doc || decided.has(doc) || !formHasScripts()) return;
  const mode = scriptMode();
  let allowed = mode === "always";
  if (mode === "ask") {
    try {
      allowed = await ask(t("form.scriptsAsk"), { title: t("form.scriptsTitle"), kind: "warning", okLabel: t("form.scriptsRun"), cancelLabel: t("form.scriptsSkip") });
    } catch {
      allowed = window.confirm(t("form.scriptsAsk"));
    }
  }
  await allowScripts(allowed);
}
