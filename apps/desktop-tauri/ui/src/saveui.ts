// Saved / unsaved indicator in the title bar and the short message after a
// save (issue #40). Only DOM work: doc.ts decides what to show (see
// savestate.ts). No Tauri imports, so the browser tests load it as is.

import { t } from "./i18n";
import type { SaveView } from "./savestate";

// Lucide shapes (circle-check, circle-dot, loader-circle, triangle-alert):
// every state has its own symbol, not only its own color.
const svg = (body: string) =>
  `<svg class="saveIco" viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" ` +
  `stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;
const ICONS: Record<Exclude<SaveView, "none">, string> = {
  saved: svg(`<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>`),
  unsaved: svg(`<circle cx="12" cy="12" r="10"/><circle cx="12" cy="12" r="4" fill="currentColor"/>`),
  saving: svg(`<path d="M21 12a9 9 0 1 1-6.219-8.56"/>`),
  failed: svg(`<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>`),
};

export interface BadgeInfo {
  /** File name the tooltip names. */
  name: string;
  /** Never written to a file (new or converted document). */
  neverSaved: boolean;
  /** Plain-language reason of the last failed save. */
  error: string | null;
}

export function badgeTooltip(view: SaveView, info: BadgeInfo): string {
  switch (view) {
    case "saved": return t("save.tip.saved", { name: info.name });
    case "unsaved": return info.neverSaved ? t("save.tip.new") : t("save.tip.unsaved");
    case "saving": return t("save.tip.saving", { name: info.name });
    case "failed": return t("save.tip.failed", { reason: info.error ?? "" });
    default: return "";
  }
}

/** Shows `view` in the badge element (symbol + word + tooltip). */
export function renderSaveBadge(el: HTMLElement, view: SaveView, info: BadgeInfo): void {
  if (view === "none") {
    el.className = "saveBadge hidden";
    el.removeAttribute("data-state");
    el.replaceChildren();
    el.removeAttribute("title");
    return;
  }
  const tip = badgeTooltip(view, info);
  if (el.dataset.state === view && el.title === tip) return;
  el.className = `saveBadge ${view}`;
  el.dataset.state = view;
  el.title = tip;
  el.innerHTML = `${ICONS[view]}<span class="saveBadgeText"></span>`;
  el.querySelector(".saveBadgeText")!.textContent = t(`save.state.${view}`);
}

// ---------- Message after saving ----------
//
// One message at a time: a new one replaces the old (saving three times
// in a row shows one message, not three). Success disappears by itself and
// lets clicks through; a failure stays until closed or until a later save
// works. Neither takes the focus, so typing goes on where it was.

export const TOAST_MS = 3000;
let hideTimer: ReturnType<typeof setTimeout> | null = null;

export interface ToastContent {
  kind: "ok" | "error";
  title: string;
  /** Failure: the reason in plain words. */
  reason?: string;
  /** Failure: the technical message (OS error). */
  detail?: string;
  /** Full path, as tooltip. */
  path?: string;
}

export function showSaveToast(host: HTMLElement, c: ToastContent, ms = TOAST_MS): void {
  if (hideTimer !== null) clearTimeout(hideTimer);
  hideTimer = null;
  const ok = c.kind === "ok";
  host.className = `saveToast ${c.kind}`;
  host.setAttribute("role", ok ? "status" : "alert");
  host.setAttribute("aria-live", ok ? "polite" : "assertive");
  if (c.path) host.title = c.path;
  else host.removeAttribute("title");
  const body = document.createElement("div");
  body.className = "saveToastBody";
  const title = document.createElement("div");
  title.className = "saveToastTitle";
  title.textContent = c.title;
  body.appendChild(title);
  if (c.reason) {
    const r = document.createElement("div");
    r.className = "saveToastReason";
    r.textContent = c.reason;
    body.appendChild(r);
  }
  if (c.detail) {
    const d = document.createElement("div");
    d.className = "saveToastDetail";
    d.textContent = c.detail;
    body.appendChild(d);
  }
  const icon = document.createElement("span");
  icon.className = "saveToastIcon";
  icon.innerHTML = ok ? ICONS.saved : ICONS.failed;
  host.replaceChildren(icon, body);
  if (!ok) {
    const close = document.createElement("button");
    close.type = "button";
    close.className = "saveToastClose";
    close.title = t("tip.close");
    close.setAttribute("aria-label", t("tip.close"));
    close.textContent = "✕";
    close.addEventListener("click", () => hideSaveToast(host));
    host.appendChild(close);
  }
  if (ok) hideTimer = setTimeout(() => hideSaveToast(host), ms);
}

export function hideSaveToast(host: HTMLElement): void {
  if (hideTimer !== null) clearTimeout(hideTimer);
  hideTimer = null;
  host.className = "saveToast hidden";
  host.replaceChildren();
}
