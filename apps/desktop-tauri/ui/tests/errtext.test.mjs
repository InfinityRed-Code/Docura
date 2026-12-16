// Issue #63: backend error texts reach the user in the UI language
// (errtext.ts, applied to every {e} by t()).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { localizeError } from "../src/errtext.ts";

const i18n = readFileSync(new URL("../src/i18n.ts", import.meta.url), "utf8");
const errtext = readFileSync(new URL("../src/errtext.ts", import.meta.url), "utf8");
const rust = (rel) => readFileSync(new URL(`../../../../${rel}`, import.meta.url), "utf8");

function dict(name) {
  const start = i18n.indexOf(`const ${name}: Dict = {`);
  const end = i18n.indexOf("\n};", start);
  const out = new Map();
  for (const m of i18n.slice(start, end).matchAll(/"([A-Za-z0-9._-]+)":\s*"((?:[^"\\]|\\.)*)"/g)) out.set(m[1], m[2]);
  return out;
}
const dicts = { en: dict("en"), de: dict("de") };

/** t() of i18n.ts for one language, including the {e} pass. */
function translator(lang) {
  const t = (key, params) => {
    let s = dicts[lang].get(key) ?? dicts.en.get(key) ?? key;
    for (const [k, v] of Object.entries(params ?? {})) {
      const val = k === "e" ? localizeError(String(v), t) : String(v);
      s = s.replaceAll(`{${k}}`, val);
    }
    return s;
  };
  return t;
}
const de = (raw) => localizeError(raw, translator("de"));
const en = (raw) => localizeError(raw, translator("en"));

test("every key errtext.ts uses is in both dictionaries", () => {
  const keys = [...errtext.matchAll(/key: "([a-zA-Z0-9.]+)"/g)].map((m) => m[1]);
  assert.ok(keys.length > 40);
  for (const k of keys) {
    assert.ok(dicts.en.has(k), `${k} missing in English`);
    assert.ok(dicts.de.has(k), `${k} missing in German`);
  }
});

test("file errors keep the path and the (already localized) system message", () => {
  const p = "C:\\Users\\x\\a.pdf";
  assert.equal(de(`read ${p}: Das System kann die angegebene Datei nicht finden. (os error 2)`),
    `${p} konnte nicht gelesen werden: Das System kann die angegebene Datei nicht finden. (os error 2)`);
  assert.equal(en(`write ${p}: Access is denied. (os error 5)`), `Could not write ${p}: Access is denied. (os error 5)`);
  assert.equal(de(`mkdir C:\\out: Zugriff verweigert (os error 5)`), "Der Ordner C:\\out konnte nicht angelegt werden: Zugriff verweigert (os error 5)");
  assert.equal(de("temp write: kein Speicherplatz (os error 112)"), "Eine temporäre Datei konnte nicht geschrieben werden: kein Speicherplatz (os error 112)");
  assert.equal(de("write temp png: x"), "Eine temporäre Datei konnte nicht geschrieben werden: x");
  assert.equal(de(`${p}: file too large`), `Die Datei ${p} ist zu groß.`);
});

test("PDF, page range and signature errors read as sentences", () => {
  assert.equal(de("engine error: open: PdfiumLibraryInternalError(FormatError)"), "Die Datei ist kein PDF oder beschädigt.");
  assert.equal(de("cannot delete the only remaining page"), "Die letzte verbliebene Seite kann nicht gelöscht werden.");
  assert.equal(de("page 7 out of range (doc has 3 pages)"), "Diese Seite gibt es nicht (das Dokument hat 3 Seiten).");
  assert.equal(de("bad range: 3-x"), "„3-x“ ist kein gültiger Seitenbereich (Beispiel: 1-3, 5).");
  assert.equal(de("range 2-9 exceeds page count 4"), "Der Bereich „2-9“ geht über die letzte Seite (4) hinaus.");
  assert.equal(de("page 12 out of range"), "Seite 12 gibt es nicht.");
  assert.equal(de("pkcs12: key decrypt failed (wrong password?): mac mismatch"), "Das Passwort für die Zertifikatsdatei ist falsch.");
  assert.equal(en("pkcs12: no private key in .pfx"), "The certificate file contains no private key.");
  assert.equal(de("timestamp (RFC 3161): TSA request failed: timeout"),
    "Der Zeitstempel-Server war nicht erreichbar (timeout). Besteht eine Internetverbindung?");
  assert.equal(de("Error: user cancelled"), "Abgebrochen.");
});

test("unknown messages stay as they are", () => {
  for (const raw of ["rotate_pages: no pages given", "something odd happened", ""]) {
    assert.equal(de(raw), raw);
  }
});

test("the Rust messages errtext.ts expects still exist", () => {
  const app = ["lib", "vprinter", "ocr", "threed", "pdfa"].map((m) => rust(`apps/desktop-tauri/src-tauri/src/${m}.rs`)).join("\n");
  for (const s of ['format!("read {path}: {e}")', 'format!("write {path}: {e}")', 'format!("mkdir {out_dir}: {e}")',
    'format!("bad range: {part}")', 'format!("range {part} exceeds page count {page_count}")', 'format!("page {part} out of range")',
    'format!("too many files named \'{stem}\'")', '"invalid signature name"', 'format!("{path}: file too large")']) {
    assert.ok(app.includes(s), `Rust: ${s}`);
  }
  assert.match(app, /The built-in converter could not process this print job \(\{e\}\), and neither could Ghostscript: \{g\}/);
  assert.match(rust("crates/pdf_sign/src/error.rs"), /#\[error\("pkcs12: \{0\}"\)\]/);
  assert.match(rust("crates/pdf_sign/src/pkcs12.rs"), /\(wrong password\?\)/);
  assert.match(rust("crates/pdf_mutate/src/lib.rs"), /#\[error\("cannot delete the only remaining page"\)\]/);
  assert.match(rust("crates/pdf_core/src/error.rs"), /#\[error\("engine error: \{0\}"\)\]/);
});
