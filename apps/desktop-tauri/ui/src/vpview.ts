import type { VirtualPrinterInfo } from "./types";

/** What Settings › Virtual printer shows for a printer status. */
export type VirtualPrinterView = {
  /** i18n key of the status line and whether it is good news. */
  status: "vp.onlyWindows" | "vp.installed" | "vp.notInstalled";
  ok: boolean;
  canInstall: boolean;
  canUninstall: boolean;
  /** Label of the install button: install, or switch an installed printer to the chosen route. */
  installLabel: "btn.installPrinter" | "btn.switchPrinter";
  /** i18n keys of the warnings to show. */
  warnings: Array<"set.vpWarn" | "set.vpNoPdfDriver" | "set.vpSwitchHint">;
};

/**
 * The route print jobs take right now: the one of the installed printer,
 * or the chosen one while no printer is installed.
 */
export function effectiveRoute(info: VirtualPrinterInfo): "postscript" | "pdf" {
  const r = info.installed ? (info.installed_route ?? info.route) : info.route;
  return r === "pdf" ? "pdf" : "postscript";
}

export function virtualPrinterView(info: VirtualPrinterInfo): VirtualPrinterView {
  if (!info.supported) {
    return { status: "vp.onlyWindows", ok: false, canInstall: false, canUninstall: false, installLabel: "btn.installPrinter", warnings: [] };
  }
  const chosen = info.route === "pdf" ? "pdf" : "postscript";
  // Installed with the driver of the other route: installing again switches it.
  const mismatch = info.installed && info.installed_route != null && info.installed_route !== chosen;
  const warnings: VirtualPrinterView["warnings"] = [];
  // Ghostscript only matters where PostScript has to be converted.
  if (effectiveRoute(info) === "postscript" && !info.ghostscript_available) warnings.push("set.vpWarn");
  if (chosen === "pdf" && !info.pdf_driver_available) warnings.push("set.vpNoPdfDriver");
  if (mismatch) warnings.push("set.vpSwitchHint");
  return {
    status: info.installed ? "vp.installed" : "vp.notInstalled",
    ok: info.installed,
    canInstall: (!info.installed || mismatch) && !(chosen === "pdf" && !info.pdf_driver_available),
    canUninstall: info.installed,
    installLabel: mismatch ? "btn.switchPrinter" : "btn.installPrinter",
    warnings,
  };
}
