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
  warnings: Array<"set.vpRepairHint" | "set.vpGsMissing" | "set.vpClassDriverHint">;
  /**
   * Which driver the printer uses and what that means for paper sizes; only
   * with our driver package switched on (`driver_package`).
   */
  driver: { key: "vp.driver.docura" | "vp.driver.class" | "vp.driver.other"; name: string } | null;
  /**
   * Ghostscript can be chosen as converter: while it is installed, or while
   * it is what is chosen (so the select can show it).
   */
  ghostscriptSelectable: boolean;
  /** Tell that Ghostscript is optional and where to get it. */
  showGhostscriptHint: boolean;
};

/** Why a print job gave no PDF (`Failure` in vprinter.rs). */
export type PrintJobFailure = "unreadable" | "builtin_without_ghostscript" | "both" | "ghostscript" | "not_written" | "xps";

/** The event "print-job-failed": why, and where the job file was kept. */
export type PrintJobFailed = { reason: PrintJobFailure; kept: string | null };

/**
 * The message for a failed print job, as i18n keys with their parameters:
 * that there is no PDF, why, and where the job file is. The technical
 * cause stays in the log; the message is in the language of the interface.
 */
export function printJobFailedMessage(f: PrintJobFailed): Array<{ key: string; params?: Record<string, string> }> {
  const reasons: Record<PrintJobFailure, string> = {
    unreadable: "vp.fail.unreadable",
    builtin_without_ghostscript: "vp.fail.builtinWithoutGs",
    both: "vp.fail.both",
    ghostscript: "vp.fail.ghostscript",
    not_written: "vp.fail.notWritten",
    xps: "vp.fail.xps",
  };
  return [
    { key: "vp.fail.intro" },
    { key: reasons[f.reason] ?? "vp.fail.unknown" },
    f.kept ? { key: "vp.fail.kept", params: { path: f.kept } } : { key: "vp.fail.notKept" },
  ];
}

/** Our own driver package (vprinter::DOCURA_DRIVER, #31/#50): every size up to A0 and free sizes. */
export const DOCURA_DRIVER = "Docura PDF Driver";
/** The class driver of Windows it falls back to (vprinter::PS_DRIVER): Letter and A4 only. */
export const PS_CLASS_DRIVER = "Microsoft PS Class Driver";

export function virtualPrinterView(info: VirtualPrinterInfo): VirtualPrinterView {
  if (!info.supported) {
    return {
      status: "vp.onlyWindows", ok: false, canInstall: false, canUninstall: false, installLabel: "btn.installPrinter", warnings: [],
      driver: null, ghostscriptSelectable: false, showGhostscriptHint: false,
    };
  }
  // On another driver or port (a test build put it on "Microsoft Print To
  // PDF"): installing again moves it back.
  const repair = info.installed && info.needs_repair;
  const warnings: VirtualPrinterView["warnings"] = [];
  if (repair) warnings.push("set.vpRepairHint");
  // With our driver package, a printer left on the class driver means
  // Windows refused the package at setup: say so and offer to try again.
  let driver: VirtualPrinterView["driver"] = null;
  let retryPackage = false;
  if (info.driver_package && info.installed && info.driver) {
    const key = info.driver === DOCURA_DRIVER ? "vp.driver.docura" : info.driver === PS_CLASS_DRIVER ? "vp.driver.class" : "vp.driver.other";
    driver = { key, name: info.driver };
    retryPackage = key === "vp.driver.class" && !repair;
    if (retryPackage) warnings.push("set.vpClassDriverHint");
  }
  // Chosen but gone: the built-in converter does the work.
  if (info.converter === "ghostscript" && !info.ghostscript_available) warnings.push("set.vpGsMissing");
  return {
    status: !info.installed ? "vp.notInstalled" : repair ? "vp.needsRepair" : "vp.installed",
    ok: info.installed && !repair,
    canInstall: !info.installed || repair || retryPackage,
    canUninstall: info.installed,
    installLabel: repair || retryPackage ? "btn.repairPrinter" : "btn.installPrinter",
    warnings,
    driver,
    ghostscriptSelectable: info.ghostscript_available || info.converter === "ghostscript",
    showGhostscriptHint: !info.ghostscript_available,
  };
}
