// Print dialog: printer, pages, copies, color, duplex, orientation, scaling.
// The backend (src-tauri/src/print.rs) knows the printers and does the
// printing; paper size, tray and the like are set in the driver's own
// dialog, opened from here.

import { invoke } from "@tauri-apps/api/core";
import { state } from "./state";
import { errText, t } from "./i18n";
import { setStatus } from "./dom";
import { docBaseName } from "./doc";
import { parsePageRange } from "./pagerange";

type PrinterEntry = { name: string; is_default: boolean };
type PrinterOptions = {
  can_color: boolean;
  can_duplex: boolean;
  copies: number;
  collate: boolean;
  color: boolean;
  duplex: string;
  orientation: string | null;
  paper: string;
};

const MAX_COPIES = 999;

const byId = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const select = (id: string) => byId<HTMLSelectElement>(id);
const input = (id: string) => byId<HTMLInputElement>(id);

/** Printer used last in this session; the Windows default before that. */
let lastPrinter = "";
/** Counts printer changes, so that a slow (network) printer's late answer
 * does not overwrite the settings of the one chosen after it. */
let request = 0;
/** The settings of the chosen printer are known. */
let ready = false;

export async function triggerPrint() {
  if (!state.currentDoc || !byId("printOverlay").classList.contains("hidden")) return;
  let printers: PrinterEntry[];
  try {
    printers = await invoke<PrinterEntry[]>("list_printers");
  } catch (e) {
    setStatus(t("st.printError", { e: errText(e) }));
    return;
  }
  if (!state.currentDoc) return;
  if (printers.length === 0) {
    setStatus(t("print.noPrinter"));
    return;
  }
  const sel = select("printPrinter");
  sel.replaceChildren(...printers.map((p) =>
    new Option(p.is_default ? t("print.defaultPrinter", { name: p.name }) : p.name, p.name)));
  const start = printers.find((p) => p.name === lastPrinter) ?? printers.find((p) => p.is_default) ?? printers[0];
  sel.value = start.name;

  select("printScope").value = "all";
  select("printScope").options[1].text = t("print.current", { n: state.currentPage + 1 });
  input("printRange").value = "";
  input("printRange").placeholder = `1-${state.pageCount}`;
  select("printOrientation").value = "auto";
  select("printScaling").value = "fit";
  syncScope();
  byId("printOverlay").classList.remove("hidden");
  sel.focus();
  await loadPrinter();
}

function close() {
  request++;
  byId("printOverlay").classList.add("hidden");
}

function showError(text: string) {
  byId("printError").textContent = text;
}

function setReady(on: boolean) {
  ready = on;
  byId<HTMLButtonElement>("printCommit").disabled = !on;
  byId<HTMLButtonElement>("printProps").disabled = !on;
}

/** Read what the chosen printer can do and is set to. */
async function loadPrinter() {
  const mine = ++request;
  setReady(false);
  showError("");
  byId("printPaper").textContent = t("print.loading");
  try {
    const o = await invoke<PrinterOptions>("printer_options", { printer: select("printPrinter").value });
    if (mine !== request) return;
    showOptions(o);
    setReady(true);
  } catch (e) {
    if (mine !== request) return;
    byId("printPaper").textContent = "";
    showError(errText(e));
  }
}

function showOptions(o: PrinterOptions) {
  select("printColor").value = o.color ? "color" : "gray";
  select("printColor").disabled = !o.can_color;
  select("printDuplex").value = o.duplex;
  select("printDuplex").disabled = !o.can_duplex;
  input("printCopies").value = String(o.copies);
  input("printCollate").checked = o.collate;
  if (o.orientation) select("printOrientation").value = o.orientation;
  byId("printPaper").textContent = o.paper ? t("print.paper", { name: o.paper }) : "";
  syncCopies();
}

function syncScope() {
  const range = select("printScope").value === "range";
  byId("printRangeRow").classList.toggle("hidden", !range);
  showError("");
}

/** Collating means nothing for a single copy. */
function syncCopies() {
  input("printCollate").disabled = copies() === 1;
}

function copies(): number {
  const n = Math.floor(Number(input("printCopies").value));
  return Number.isFinite(n) ? Math.min(MAX_COPIES, Math.max(1, n)) : 1;
}

function choices() {
  return {
    copies: copies(),
    collate: input("printCollate").checked,
    color: select("printColor").value === "color",
    duplex: select("printDuplex").value,
    orientation: select("printOrientation").value,
  };
}

function chosenPages(): number[] | null {
  const scope = select("printScope").value;
  if (scope === "current") return [state.currentPage];
  const r = parsePageRange(scope === "all" ? "1-" : input("printRange").value, state.pageCount);
  if ("pages" in r) return r.pages;
  showError(t(r.error.key, r.error.params));
  input("printRange").focus();
  return null;
}

async function openProperties() {
  if (!ready) return;
  const mine = request;
  setReady(false);
  showError("");
  try {
    const o = await invoke<PrinterOptions | null>("printer_properties", {
      printer: select("printPrinter").value,
      choices: choices(),
    });
    if (mine !== request) return;
    if (o) showOptions(o);
  } catch (e) {
    if (mine !== request) return;
    showError(errText(e));
  }
  setReady(true);
}

async function commit() {
  if (!ready || !state.currentDoc) return;
  showError("");
  const pages = chosenPages();
  if (!pages) return;
  const job = {
    printer: select("printPrinter").value,
    pages,
    ...choices(),
    scaling: select("printScaling").value,
    title: docBaseName(),
  };
  const document = state.currentDoc;
  lastPrinter = job.printer;
  close();
  setStatus(t("st.printing", { name: job.printer }));
  try {
    const printed = await invoke<boolean>("print_document", { document, job });
    setStatus(printed ? t("st.printSent") : t("st.printCancelled"));
  } catch (e) {
    setStatus(t("st.printError", { e: errText(e) }));
  }
}

export function initPrint() {
  byId("printBtn").addEventListener("click", () => void triggerPrint());
  byId("printClose").addEventListener("click", close);
  byId("printCancel").addEventListener("click", close);
  byId("printCommit").addEventListener("click", () => void commit());
  byId("printProps").addEventListener("click", () => void openProperties());
  select("printPrinter").addEventListener("change", () => void loadPrinter());
  select("printScope").addEventListener("change", () => {
    syncScope();
    if (select("printScope").value === "range") input("printRange").focus();
  });
  input("printCopies").addEventListener("input", syncCopies);
  // Enter in a field prints, as in every print dialog.
  byId("printOverlay").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && e.target instanceof HTMLInputElement) {
      e.preventDefault();
      void commit();
    }
  });
}
