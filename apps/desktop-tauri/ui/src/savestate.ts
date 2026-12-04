// Saved / unsaved state of the open document (issue #40).
//
// The backend gives every state of a document's bytes a revision (see
// `DocUndo::revision` in lib.rs): each edit a fresh one, undo/redo the one
// the restored bytes had. The document is saved when its revision is the
// one last written to its file. Reports arrive as `doc-revision` events and
// from `undo_status`; `seq` orders them, because an event and a command
// reply can arrive in either order.
//
// Pure: no DOM, no Tauri, so the node tests drive it directly.

export type SaveView = "none" | "saved" | "unsaved" | "saving" | "failed";

export interface RevisionReport {
  document: string;
  revision: number;
  seq: number;
}

/** Handed out by `beginSave`, given back when the save ends. */
export interface SaveToken {
  doc: string;
  extra: number;
}

export class SaveTracker {
  doc: string | null = null;
  revision = 0;
  seq = 0;
  /** Revision last written to the document's own file; null = never
   * (a new or converted document that only lives in a temp file). */
  savedRevision: number | null = null;
  /** Changes outside the undo history (password protection): counted
   * here, cleared only by a save that started after them. */
  extra = 0;
  savedExtra = 0;
  saving = false;
  /** Why the last save failed; cleared by the next successful save or
   * another document. */
  error: string | null = null;

  /** A document was opened. A freshly opened file is revision 0 and
   * saved; `neverSaved` (merge result, conversions) is unsaved until it
   * is written to a file. */
  open(doc: string, opts: { neverSaved?: boolean } = {}): void {
    this.doc = doc;
    this.revision = 0;
    this.seq = 0;
    this.savedRevision = opts.neverSaved ? null : 0;
    this.extra = 0;
    this.savedExtra = 0;
    this.saving = false;
    this.error = null;
  }

  close(): void {
    this.doc = null;
    this.saving = false;
    this.error = null;
  }

  /** Takes a revision report. Returns whether anything changed. Reports
   * for other documents and older reports are ignored. */
  report(r: RevisionReport): boolean {
    if (r.document !== this.doc || r.seq < this.seq) return false;
    const changed = r.revision !== this.revision;
    this.revision = r.revision;
    this.seq = r.seq;
    return changed;
  }

  /** A change the revision does not cover (protection settings). Stays
   * unsaved until a save, even if undo brings the bytes back. */
  markChanged(): void {
    if (this.doc) this.extra++;
  }

  beginSave(): SaveToken | null {
    if (!this.doc) return null;
    this.saving = true;
    return { doc: this.doc, extra: this.extra };
  }

  /** `revision` is what the backend says it wrote. */
  saveSucceeded(token: SaveToken, revision: number): void {
    if (token.doc !== this.doc) return;
    this.saving = false;
    this.savedRevision = revision;
    this.savedExtra = token.extra;
    this.error = null;
  }

  saveFailed(token: SaveToken, reason: string): void {
    if (token.doc !== this.doc) return;
    this.saving = false;
    this.error = reason;
  }

  get neverSaved(): boolean {
    return this.savedRevision === null;
  }

  get dirty(): boolean {
    if (!this.doc) return false;
    return this.savedRevision === null || this.revision !== this.savedRevision ||
      this.extra !== this.savedExtra;
  }

  /** What the indicator shows. "failed" only while there is something
   * unsaved: a failed "Save as" of an unchanged document leaves its own
   * file intact, so that document is still "saved" (the message says
   * what failed). */
  get view(): SaveView {
    if (!this.doc) return "none";
    if (this.saving) return "saving";
    if (!this.dirty) return "saved";
    return this.error !== null ? "failed" : "unsaved";
  }
}

/** i18n key of the plain-language reason for a failed write, and the
 * technical detail to show below it. `raw` is the backend error
 * (`write <path>: <io error>`), `path` the target. */
export function describeSaveError(raw: string, path?: string): { key: string; detail: string } {
  let detail = raw.trim();
  if (path && detail.startsWith(`write ${path}: `)) detail = detail.slice(`write ${path}: `.length);
  // Error numbers are Windows ones (the app is Windows-first); other
  // systems are matched by their message.
  const os = /os error (\d+)/i.exec(detail);
  const code = os ? Number(os[1]) : null;
  const text = detail.toLowerCase();
  let key = "save.why.other";
  if (code === 5 || /access is denied|zugriff verweigert|permission denied/.test(text)) {
    key = "save.why.denied";
  } else if (code === 32 || code === 33 || /being used by another process|von einem anderen prozess verwendet/.test(text)) {
    key = "save.why.locked";
  } else if (code === 39 || code === 112 || /not enough space|no space left|nicht genügend speicherplatz/.test(text)) {
    key = "save.why.full";
  } else if (code === 19 || /write.protected|read-only file system|schreibgeschützt/.test(text)) {
    key = "save.why.readonly";
  } else if (code === 2 || code === 3 || /cannot find the path|pfad nicht finden|no such file/.test(text)) {
    key = "save.why.missing";
  }
  return { key, detail };
}
