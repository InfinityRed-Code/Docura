// Issue #63: the Rust side reports most failures as plain English text
// (`read <path>: <io error>`, `bad range: 3-x`, `pkcs12: key decrypt failed
// (wrong password?) …`). The UI shows them inside a localized sentence
// ("Saving failed: {e}"), so `t()` passes every `{e}` through here: known
// messages become a sentence in the UI language, the rest stays as it is
// (technical detail for a bug report). Errors of the operating system come
// localized already (Windows writes them in its own language).

export type Translate = (key: string, params?: Record<string, string | number>) => string;

interface Rule {
  re: RegExp;
  key: string;
  /** Placeholders of the message from the match. `e` is translated again,
   * so a wrapped error ("read x: <error>") is handled as well. */
  params?: (m: RegExpExecArray) => Record<string, string>;
}

const path = (m: RegExpExecArray) => ({ path: m[1], e: m[2] ?? "" });
const inner = (i: number) => (m: RegExpExecArray) => ({ e: m[i] });

/** First match wins; the specific forms come before the general ones. */
const RULES: Rule[] = [
  // Files and folders
  { re: /^(.+): file too large$/, key: "err.tooLarge", params: (m) => ({ path: m[1] }) },
  { re: /^not a 3D model file: (.+)$/, key: "err.not3d", params: (m) => ({ path: m[1] }) },
  { re: /^(?:read|open) (.+?): ([\s\S]+)$/, key: "err.read", params: path },
  { re: /^write temp (?:png|\S+?): ([\s\S]+)$/, key: "err.temp", params: inner(1) },
  { re: /^write (.+?): ([\s\S]+)$/, key: "err.write", params: path },
  { re: /^mkdir (.+?): ([\s\S]+)$/, key: "err.mkdir", params: path },
  { re: /^temp (?:dir|write|create [^:]*?): ([\s\S]+)$/, key: "err.temp", params: inner(1) },
  { re: /^too many files named '(.+)'$/, key: "err.tooManyFiles", params: (m) => ({ name: m[1] }) },
  { re: /^settings path unavailable$/, key: "err.settingsPath" },

  // Reading and changing the PDF
  { re: /^engine error: (?:open|reload): .*FormatError/, key: "err.notPdf" },
  { re: /^engine error: (?:open|reload): .*FileError/, key: "err.cannotOpen" },
  { re: /^engine error: document has no pages$/, key: "err.noPages" },
  { re: /^(?:pdf )?parse(?:\/serialize)?: ([\s\S]+)$/, key: "err.parse", params: (m) => ({ detail: m[1] }) },
  { re: /^cannot read the PDF: ([\s\S]+)$/, key: "err.parse", params: (m) => ({ detail: m[1] }) },
  { re: /^page index \d+ out of range \(pages: (\d+)\)$/, key: "err.pageGone", params: (m) => ({ count: m[1] }) },
  { re: /^page \d+ out of range \(doc has (\d+) pages\)$/, key: "err.pageGone", params: (m) => ({ count: m[1] }) },
  { re: /^cannot delete the only remaining page$/, key: "err.lastPage" },
  { re: /^document not loaded$/, key: "err.notLoaded" },
  { re: /^(?:encrypt|crypt): ([\s\S]+)$/, key: "err.encrypt", params: (m) => ({ detail: m[1] }) },
  { re: /^a user or owner password is required$/, key: "err.pwNeeded" },
  { re: /^update_freetext: text box not found$/, key: "err.textBoxGone" },
  { re: /^unknown font: (.+)$/, key: "err.font", params: (m) => ({ name: m[1] }) },
  { re: /^xfdf: no importable annotations$/, key: "err.xfdfEmpty" },
  { re: /^scheme not allowed: (.+)$/, key: "err.linkScheme", params: (m) => ({ url: m[1] }) },

  // Page ranges typed by the user (split, extract, print)
  { re: /^no ranges specified$/, key: "err.noRanges" },
  { re: /^bad (?:range|page): (.+)$/, key: "err.badRange", params: (m) => ({ part: m[1] }) },
  { re: /^range (.+) exceeds page count (\d+)$/, key: "err.rangeTooBig", params: (m) => ({ part: m[1], count: m[2] }) },
  { re: /^page (.+) out of range$/, key: "err.rangePage", params: (m) => ({ part: m[1] }) },

  // 3D models
  { re: /^(?:3D upload: bad format|not a (?:PRC|U3D) file)$/, key: "err.3dFormat" },
  { re: /^(?:3D upload: the model has no triangles|PRC model without a triangle mesh.*)$/, key: "err.3dNoMesh" },
  { re: /^(?:PRC|U3D) data is damaged: /, key: "err.3dDamaged" },
  { re: /^(?:PRC|U3D) model too large: /, key: "err.3dTooLarge" },

  // Digital signatures
  { re: /^pkcs12: .*\(wrong password\?\)/, key: "err.pfxPassword" },
  { re: /^pkcs12: no certificate in \.pfx$/, key: "err.pfxNoCert" },
  { re: /^pkcs12: no private key in \.pfx$/, key: "err.pfxNoKey" },
  { re: /^pkcs12: ([\s\S]+)$/, key: "err.pfxBad", params: (m) => ({ detail: m[1] }) },
  { re: /^invalid signature name$/, key: "err.sigName" },
  { re: /^timestamp \(RFC 3161\): TSA request failed: ([\s\S]+)$/, key: "err.tsaFailed", params: (m) => ({ detail: m[1] }) },
  { re: /^timestamp \(RFC 3161\): ([\s\S]+)$/, key: "err.tsaBad", params: (m) => ({ detail: m[1] }) },
  { re: /^windows cert store: ([\s\S]+)$/, key: "err.certStore", params: (m) => ({ detail: m[1] }) },
  { re: /^unsupported key algorithm: (.+)$/, key: "err.keyAlgo", params: (m) => ({ name: m[1] }) },

  // Helper programs
  { re: /^(?:Ghostscript could not be started|gs spawn): ([\s\S]+)$/, key: "err.gsStart", params: (m) => ({ detail: m[1] }) },
  { re: /^Ghostscript failed \([^)]*\): ([\s\S]*)$/, key: "err.gsFailed", params: (m) => ({ detail: m[1] }) },
  { re: /^gs failed: ([\s\S]*)$/, key: "err.gsFailed", params: (m) => ({ detail: m[1] }) },
  { re: /^tesseract spawn: ([\s\S]+)$/, key: "err.ocrStart", params: (m) => ({ detail: m[1] }) },
  { re: /^nothing recognised$/, key: "ocr.noText" },
  { re: /^soffice: ([\s\S]+)$/, key: "err.officeStart", params: (m) => ({ detail: m[1] }) },

  // Printing
  { re: /^printer not available: (.+)$/, key: "err.printerGone", params: (m) => ({ name: m[1] }) },
  { re: /^print job refused: ([\s\S]+)$/, key: "err.printRefused", params: (m) => ({ detail: m[1] }) },

  // Virtual printer
  { re: /^The built-in converter could not process this print job \(([\s\S]+?)\), and neither could Ghostscript: ([\s\S]+)$/,
    key: "err.convBoth", params: (m) => ({ detail: m[1], gs: m[2] }) },
  { re: /^The built-in converter could not process this print job \(([\s\S]+?)\)\. Ghostscript, the other converter, is not installed\.$/,
    key: "err.convNoGs", params: (m) => ({ detail: m[1] }) },
  { re: /^The built-in converter could not read this XPS print job \(([\s\S]+?)\)$/, key: "err.convXps", params: (m) => ({ detail: m[1] }) },
  { re: /^Printer setup failed\. Details: ([\s\S]+)$/, key: "err.printerSetup", params: (m) => ({ detail: m[1] }) },

  { re: /^user cancelled$/, key: "err.cancelled" },

  // Form scripts: a value the form refused, with what its script said.
  { re: /^FORM_REJECTED:\s*$/, key: "err.formRejected" },
  { re: /^FORM_REJECTED: ([\s\S]+)$/, key: "err.formRejectedWhy", params: inner(1) },
  { re: /^Invalid value: must be greater than or equal to (\S+) and less than or equal to (\S+)\.$/, key: "err.rangeBoth", params: (m) => ({ min: m[1], max: m[2] }) },
  { re: /^Invalid value: must be greater than or equal to (\S+)\.$/, key: "err.rangeMin", params: (m) => ({ min: m[1] }) },
  { re: /^Invalid value: must be less than or equal to (\S+)\.$/, key: "err.rangeMax", params: (m) => ({ max: m[1] }) },
  { re: /^Invalid date\/time: .* Field \[ (.+) \] should match format (.+)$/, key: "err.dateInvalid", params: (m) => ({ format: m[2] }) },
  { re: /^The value entered does not match the format of the field \[ .+? \] \( (.+) \)$/, key: "err.maskMismatch", params: (m) => ({ mask: m[1] }) },
  { re: /^The value entered does not match the format of the field \[ .+? \]$/, key: "err.formatMismatch" },

  // Form designer
  { re: /^(?:parse: )?FIELD_NAME_IN_USE$/, key: "err.fieldNameInUse" },
  { re: /^(?:parse: )?FIELD_NAME_INVALID$/, key: "err.fieldNameInvalid" },
  { re: /^(?:parse: )?FIELD_TOO_SMALL$/, key: "err.fieldTooSmall" },
  { re: /^(?:parse: )?FIELD_KIND_FIXED$/, key: "err.fieldKindFixed" },
  { re: /^(?:parse: )?FIELD_NOT_FOUND$/, key: "err.fieldNotFound" },
  { re: /^(?:parse: )?TAB_ORDER_INVALID$/, key: "err.tabOrderInvalid" },
  { re: /^(?:parse: )?ACTION_PAGE_INVALID$/, key: "err.actionPageInvalid" },
  { re: /^(?:parse: )?ACTION_URI_INVALID$/, key: "err.actionUriInvalid" },
  { re: /^(?:parse: )?FIELD_KIND_UNSUPPORTED$/, key: "err.fieldKindUnsupported" },
];

/** `raw` in the UI language when it is a known backend message, else
 * `raw` unchanged. */
export function localizeError(raw: string, t: Translate): string {
  const s = raw.trim().replace(/^Error: /, "");
  for (const rule of RULES) {
    const m = rule.re.exec(s);
    if (!m) continue;
    const text = t(rule.key, rule.params?.(m));
    // A key missing from the dictionaries comes back as the key itself.
    return text === rule.key ? raw : text;
  }
  return raw;
}
