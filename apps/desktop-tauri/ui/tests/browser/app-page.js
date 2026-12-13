// Page side of the app tests: the real app markup, stylesheet and document
// code (template.ts, doc.ts) in a plain browser, with a fake Tauri backend
// in place of the Rust side. The fake keeps revisions the way lib.rs does
// (DocUndo::revision) and sends `doc-revision` events.

const DOC = "11111111-2222-3333-4444-555555555555";
const PAGE = { width_pt: 595, height_pt: 842 };

const fake = {
  /** Revision of the open document; a stack of earlier ones for undo. */
  revision: 0,
  lastRevision: 0,
  seq: 0,
  undo: [],
  redo: [],
  /** Next save_pdf_as fails with this message. */
  failSave: null,
  /** Milliseconds save_pdf_as takes. */
  saveDelay: 0,
  /** What the native "Save as" dialog returns. */
  saveAsPath: null,
  saves: [],
  windowTitle: "",
  listeners: new Map(),
};

const callbacks = new Map();
let nextCallback = 1;

function emit(event, payload) {
  for (const id of fake.listeners.get(event) ?? []) callbacks.get(id)?.({ event, id: 0, payload });
}

function changed() {
  fake.seq++;
  emit("doc-revision", { document: DOC, revision: fake.revision, seq: fake.seq });
}

// Gate for the next save, set by appTest.holdNextSave(): save_pdf_as stops
// there until appTest.releaseSave(), so a test can look at the app during a
// save without racing a timer.
let saveGate = null;
const deferred = () => {
  let resolve;
  const promise = new Promise((r) => { resolve = r; });
  return { promise, resolve };
};

const snapshot = () => ({ page_count: 1, page_sizes: [PAGE], outline: [], detail_scale: null });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function handle(cmd, args) {
  switch (cmd) {
    case "plugin:event|listen": {
      const list = fake.listeners.get(args.event) ?? [];
      list.push(args.handler);
      fake.listeners.set(args.event, list);
      return list.length;
    }
    case "plugin:window|set_title":
      fake.windowTitle = args.value;
      return null;
    case "plugin:dialog|save":
      return fake.saveAsPath;
    case "undo_status":
      return { undo: fake.undo.length, redo: fake.redo.length, revision: fake.revision, seq: fake.seq };
    case "undo_doc":
    case "redo_doc": {
      const [from, to] = cmd === "undo_doc" ? [fake.undo, fake.redo] : [fake.redo, fake.undo];
      if (!from.length) return null;
      to.push(fake.revision);
      fake.revision = from.pop();
      changed();
      return snapshot();
    }
    case "save_pdf_as": {
      const revision = fake.revision;
      if (saveGate && !saveGate.taken) {
        saveGate.taken = true;
        saveGate.reached.resolve();
        await saveGate.release.promise;
      }
      await sleep(fake.saveDelay);
      if (fake.failSave) {
        const e = fake.failSave;
        fake.failSave = null;
        throw e;
      }
      fake.saves.push({ path: args.path, revision });
      return revision;
    }
    case "recent_files":
    case "list_attachments_cmd":
      return [];
    default:
      throw `not available in the test page: ${cmd}`;
  }
}

window.__TAURI_INTERNALS__ = {
  metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
  transformCallback(cb) {
    const id = nextCallback++;
    callbacks.set(id, cb);
    return id;
  },
  unregisterCallback(id) { callbacks.delete(id); },
  invoke: (cmd, args) => handle(cmd, args ?? {}),
  convertFileSrc: (p) => p,
};

localStorage.setItem("rustpdf-lang", "de");
const i18n = await import("/src/i18n.ts");
i18n.initI18n();
const { applyTemplate } = await import("/src/template.ts");
const { initDom } = await import("/src/dom.ts");
applyTemplate();
initDom();
const doc = await import("/src/doc.ts");
doc.initDoc();
const { TOAST_MS } = await import("/src/saveui.ts");

window.appTest = {
  fake,
  doc,
  /** Opens "C:\Docs\Rechnung.pdf" (or a never-saved merge result) with
   * `pages` A4 pages. */
  open({ temp = false, path = "C:\\Docs\\Rechnung.pdf", pages = 1 } = {}) {
    saveGate?.release.resolve();
    saveGate = null;
    Object.assign(fake, { revision: 0, seq: 0, undo: [], redo: [], saves: [] });
    doc.applyOpenedDoc(
      { id: DOC, page_count: pages, page_sizes: Array(pages).fill(PAGE), outline: [], protected: false, detail_scale: null },
      path, { temp },
    );
  },
  /** The next save_pdf_as waits until releaseSave(). */
  holdNextSave() {
    saveGate = { taken: false, reached: deferred(), release: deferred() };
  },
  /** Resolves once the held save has reached the backend and waits there;
   * fails after 10 s if it never does (instead of hanging the test). */
  saveHeld() {
    const late = new Promise((_, reject) => setTimeout(() => reject(new Error("the save did not reach the backend")), 10000));
    return Promise.race([saveGate.reached.promise, late]);
  },
  releaseSave() { saveGate.release.resolve(); },
  /** Resolves when the time of a success message is up: a page timer of
   * TOAST_MS started after the message. Timers with an equal or shorter
   * timeout that started earlier run first (HTML setTimeout ordering), so
   * after this an ok message has been hidden by its own timer, however
   * late timers fire under load. */
  afterToastTime() { return new Promise((r) => setTimeout(r, TOAST_MS)); },
  /** Any edit: the backend records it and gives a fresh revision. */
  edit() {
    fake.undo.push(fake.revision);
    fake.redo = [];
    fake.revision = ++fake.lastRevision;
    changed();
  },
  badge() {
    const el = document.getElementById("saveBadge");
    const cs = getComputedStyle(el);
    return {
      state: el.dataset.state ?? null,
      text: el.textContent,
      title: el.title,
      visible: cs.display !== "none",
      color: cs.color,
      background: cs.backgroundColor,
      hasIcon: !!el.querySelector("svg"),
    };
  },
  toast() {
    const el = document.getElementById("saveToast");
    const cs = getComputedStyle(el);
    return {
      visible: cs.display !== "none",
      kind: el.classList.contains("error") ? "error" : el.classList.contains("ok") ? "ok" : null,
      role: el.getAttribute("role"),
      text: el.textContent,
      pointerEvents: cs.pointerEvents,
      count: document.querySelectorAll(".saveToast").length,
      children: el.querySelectorAll(".saveToastTitle").length,
    };
  },
  titles() {
    return { bar: document.getElementById("titlebarTitle").textContent, window: fake.windowTitle };
  },
  saveDotShown() {
    return getComputedStyle(document.getElementById("saveBtn"), "::after").content !== "none";
  },
  theme(name) {
    for (const t of ["theme-dark", "theme-docura", "theme-contrast"]) document.body.classList.toggle(t, t === `theme-${name}`);
  },
  /** Contrast of the badge's text against what is behind it. */
  badgeContrast() {
    const el = document.getElementById("saveBadge");
    const fg = getComputedStyle(el).color;
    let bg = getComputedStyle(el).backgroundColor;
    if (/rgba\(.*, 0\)$/.test(bg) || bg === "transparent") bg = getComputedStyle(el.closest(".titleBar")).backgroundColor;
    const lum = (c) => {
      const [r, g, b] = c.match(/[\d.]+/g).slice(0, 3).map(Number).map((v) => {
        v /= 255;
        return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const [a, b] = [lum(fg), lum(bg)].sort((x, y) => y - x);
    return (a + 0.05) / (b + 0.05);
  },
};
window.appTestReady = true;
