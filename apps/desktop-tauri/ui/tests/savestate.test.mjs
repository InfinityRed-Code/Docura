// Issue #40: saved / unsaved state of the open document. The backend
// reports a revision per state of the document's bytes (lib.rs,
// DocUndo::revision); the tracker compares it with the revision last
// written to the file.
import assert from "node:assert/strict";
import { test } from "node:test";
import { SaveTracker, describeSaveError } from "../src/savestate.ts";

const A = "doc-a";
const B = "doc-b";
let seq = 0;
/** A report as the backend sends it (seq rises with every change). */
const rev = (document, revision) => ({ document, revision, seq: ++seq });

test("no document: nothing to show, nothing unsaved", () => {
  const s = new SaveTracker();
  assert.equal(s.view, "none");
  assert.equal(s.dirty, false);
  assert.equal(s.beginSave(), null);
});

test("an opened file is saved; an edit makes it unsaved", () => {
  const s = new SaveTracker();
  s.open(A);
  assert.equal(s.view, "saved");
  assert.equal(s.report(rev(A, 7)), true);
  assert.equal(s.view, "unsaved");
  assert.equal(s.dirty, true);
});

test("save: saving while it runs, saved with the revision written", () => {
  const s = new SaveTracker();
  s.open(A);
  s.report(rev(A, 7));
  const tok = s.beginSave();
  assert.equal(s.view, "saving");
  assert.equal(s.dirty, true, "still unsaved while writing");
  s.saveSucceeded(tok, 7);
  assert.equal(s.view, "saved");
  assert.equal(s.dirty, false);
});

test("an edit during the save stays unsaved", () => {
  const s = new SaveTracker();
  s.open(A);
  s.report(rev(A, 7));
  const tok = s.beginSave();
  // The edit lands while the file is written; the backend wrote 7.
  s.report(rev(A, 8));
  s.saveSucceeded(tok, 7);
  assert.equal(s.view, "unsaved");
});

test("failed save: 'failed' with the reason, then a later save clears it", () => {
  const s = new SaveTracker();
  s.open(A);
  s.report(rev(A, 3));
  const tok = s.beginSave();
  s.saveFailed(tok, "No permission to write to this location.");
  assert.equal(s.view, "failed");
  assert.equal(s.error, "No permission to write to this location.");
  assert.equal(s.dirty, true);
  // Further edits: still failed (nothing was written yet).
  s.report(rev(A, 4));
  assert.equal(s.view, "failed");
  const tok2 = s.beginSave();
  assert.equal(s.view, "saving");
  s.saveSucceeded(tok2, 4);
  assert.equal(s.view, "saved");
  assert.equal(s.error, null);
});

test("failed 'Save as' of an unchanged document: its own file is intact", () => {
  const s = new SaveTracker();
  s.open(A);
  const tok = s.beginSave();
  s.saveFailed(tok, "The drive is write-protected.");
  assert.equal(s.view, "saved");
  assert.equal(s.error, "The drive is write-protected.");
  // The next edit shows the failure again: nothing of it is on disk.
  s.report(rev(A, 9));
  assert.equal(s.view, "failed");
});

test("undo back to the saved revision shows saved, redo unsaved again", () => {
  const s = new SaveTracker();
  s.open(A);
  s.report(rev(A, 1)); // edit 1
  s.report(rev(A, 2)); // edit 2
  s.saveSucceeded(s.beginSave(), 2);
  s.report(rev(A, 3)); // edit 3
  assert.equal(s.view, "unsaved");
  s.report(rev(A, 2)); // undo edit 3
  assert.equal(s.view, "saved");
  s.report(rev(A, 1)); // undo edit 2: before the save point
  assert.equal(s.view, "unsaved");
  s.report(rev(A, 2)); // redo
  assert.equal(s.view, "saved");
  s.report(rev(A, 3)); // redo
  assert.equal(s.view, "unsaved");
});

test("undo all the way back to the opened file shows saved", () => {
  const s = new SaveTracker();
  s.open(A);
  s.report(rev(A, 5));
  s.report(rev(A, 0));
  assert.equal(s.view, "saved");
});

test("a new or converted document is unsaved until written, even after undo", () => {
  const s = new SaveTracker();
  s.open(A, { neverSaved: true });
  assert.equal(s.view, "unsaved");
  assert.equal(s.neverSaved, true);
  s.report(rev(A, 4));
  s.report(rev(A, 0));
  assert.equal(s.view, "unsaved");
  s.saveSucceeded(s.beginSave(), 0);
  assert.equal(s.view, "saved");
  assert.equal(s.neverSaved, false);
});

test("protection changes stay unsaved through undo until a save", () => {
  const s = new SaveTracker();
  s.open(A);
  s.markChanged();
  assert.equal(s.view, "unsaved");
  s.report(rev(A, 0));
  assert.equal(s.view, "unsaved");
  s.saveSucceeded(s.beginSave(), 0);
  assert.equal(s.view, "saved");
});

test("a protection change during the save stays unsaved", () => {
  const s = new SaveTracker();
  s.open(A);
  const tok = s.beginSave();
  s.markChanged();
  s.saveSucceeded(tok, 0);
  assert.equal(s.view, "unsaved");
});

test("an older report never overrides a newer one", () => {
  const s = new SaveTracker();
  s.open(A);
  const older = rev(A, 1);
  const newer = rev(A, 2);
  s.report(newer);
  assert.equal(s.report(older), false);
  assert.equal(s.revision, 2);
  // The same report twice (event + undo_status): no change.
  assert.equal(s.report({ ...newer }), false);
});

test("several documents: reports and saves of another document are ignored", () => {
  const s = new SaveTracker();
  s.open(A);
  s.report(rev(A, 1));
  const tokA = s.beginSave();
  // Another document is opened while A's save is still running.
  s.open(B);
  assert.equal(s.view, "saved");
  s.report(rev(A, 2));
  assert.equal(s.view, "saved", "A's edit does not touch B");
  s.saveFailed(tokA, "late failure of A");
  assert.equal(s.view, "saved");
  assert.equal(s.error, null);
  s.report(rev(B, 10));
  assert.equal(s.view, "unsaved");
});

test("two windows: each tracker follows its own document", () => {
  // Each window runs its own UI with its own tracker; the backend events
  // reach every window.
  const w1 = new SaveTracker();
  const w2 = new SaveTracker();
  w1.open(A);
  w2.open(B);
  for (const r of [rev(A, 1), rev(B, 2), rev(B, 3)]) {
    w1.report(r);
    w2.report(r);
  }
  w2.saveSucceeded(w2.beginSave(), 3);
  assert.equal(w1.view, "unsaved");
  assert.equal(w2.view, "saved");
});

test("closing the document clears the state", () => {
  const s = new SaveTracker();
  s.open(A);
  s.report(rev(A, 1));
  s.close();
  assert.equal(s.view, "none");
  assert.equal(s.dirty, false);
});

test("save errors: plain-language reason and the OS detail", () => {
  const p = "C:\\Program Files\\x.pdf";
  assert.deepEqual(describeSaveError(`write ${p}: Zugriff verweigert (os error 5)`, p),
    { key: "save.why.denied", detail: "Zugriff verweigert (os error 5)" });
  assert.equal(describeSaveError("write C:\\a.pdf: Der Prozess kann nicht auf die Datei zugreifen, da sie von einem anderen Prozess verwendet wird. (os error 32)").key,
    "save.why.locked");
  assert.equal(describeSaveError("There is not enough space on the disk. (os error 112)").key, "save.why.full");
  assert.equal(describeSaveError("The media is write protected. (os error 19)").key, "save.why.readonly");
  assert.equal(describeSaveError("The system cannot find the path specified. (os error 3)").key, "save.why.missing");
  assert.equal(describeSaveError("Permission denied (os error 13)").key, "save.why.denied");
  assert.equal(describeSaveError("encrypt: something odd").key, "save.why.other");
});
