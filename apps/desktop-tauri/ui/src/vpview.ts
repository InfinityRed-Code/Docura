import type { VirtualPrinterInfo } from "./types";

/** What Settings › Virtual printer shows for a printer status. */
export type VirtualPrinterView = {
  /** i18n key of the status line and whether it is good news. */
  status: "vp.onlyWindows" | "vp.installed" | "vp.notInstalled" | "vp.needsRepair";
  ok: boolean;
  canInstall: boolean;
  canUninstall: boolean;
  /** Label of the install button: install, or repair a printer that is on another driver or port. */
  installLabel: "btn.installPrinter" | "btn.repairPrinter";
  /** i18n keys of the warnings to show. */
  warnings: Array<"set.vpRepairHint" | "set.vpGsMissing">;
  /**
   * Ghostscript can be chosen as converter: while it is installed, or while
   * it is what is chosen (so the select can show it).
   */
  ghostscriptSelectable: boolean;
  /** Tell that Ghostscript is optional and where to get it. */
  showGhostscriptHint: boolean;
};

export function virtualPrinterView(info: VirtualPrinterInfo): VirtualPrinterView {
  if (!info.supported) {
    return {
      status: "vp.onlyWindows", ok: false, canInstall: false, canUninstall: false, installLabel: "btn.installPrinter", warnings: [],
      ghostscriptSelectable: false, showGhostscriptHint: false,
    };
  }
  // On another driver or port (a test build put it on "Microsoft Print To
  // PDF"): installing again moves it back.
  const repair = info.installed && info.needs_repair;
  const warnings: VirtualPrinterView["warnings"] = [];
  if (repair) warnings.push("set.vpRepairHint");
  // Chosen but gone: the built-in converter does the work.
  if (info.converter === "ghostscript" && !info.ghostscript_available) warnings.push("set.vpGsMissing");
  return {
    status: !info.installed ? "vp.notInstalled" : repair ? "vp.needsRepair" : "vp.installed",
    ok: info.installed && !repair,
    canInstall: !info.installed || repair,
    canUninstall: info.installed,
    installLabel: repair ? "btn.repairPrinter" : "btn.installPrinter",
    warnings,
    ghostscriptSelectable: info.ghostscript_available || info.converter === "ghostscript",
    showGhostscriptHint: !info.ghostscript_available,
  };
}
