/**
 * The settings dialog as a form (issue #62): changes are a draft until
 * "Save"; closing without saving puts every field back to what was saved.
 *
 * Each setting is a field that knows how to read and write its control and
 * how to apply a value (the backend call or the stored preference). A field
 * may preview a value while it is only a draft (the theme does), and the
 * preview is taken back on discard. Fields are applied in the order given,
 * so a field that reloads the window (the language) comes last.
 *
 * No DOM access here: the controls are behind `read`/`write`, which keeps
 * the logic testable in Node (tests/settingsform.test.mjs).
 */

export type FieldValue = string | boolean;

export interface SettingField {
  id: string;
  /** The value the control shows now. */
  read(): FieldValue;
  /** Put a value into the control (no side effects beyond the control). */
  write(v: FieldValue): void;
  /**
   * Make the value the setting. May return the value that was actually
   * applied (the backend clamps the cache size); it becomes the saved one.
   * Returning `false` cancels the save of this and all later fields (the
   * user declined a follow-up question).
   */
  apply(v: FieldValue): Promise<FieldValue | void | false>;
  /** Show a draft value right away (and the saved one again on discard). */
  preview?(v: FieldValue): void;
}

export type SaveResult =
  | { ok: true; applied: string[] }
  | { ok: false; applied: string[]; failed: string; error?: unknown };

export class SettingsForm {
  private saved = new Map<string, FieldValue>();
  private readonly fields: SettingField[];
  /** Called whenever the form may have become dirty or clean. */
  private readonly onChange: (dirty: boolean) => void;

  // No parameter properties: Node's type stripping (tests) does not take them.
  constructor(fields: SettingField[], onChange: (dirty: boolean) => void = () => {}) {
    this.fields = fields;
    this.onChange = onChange;
  }

  /** Take what the controls show as the saved state (on opening). */
  open(): void {
    this.saved.clear();
    for (const f of this.fields) this.saved.set(f.id, f.read());
    this.onChange(false);
  }

  /** A control changed: preview it if the field does so. */
  changed(id: string): void {
    const f = this.fields.find((x) => x.id === id);
    f?.preview?.(f.read());
    this.onChange(this.isDirty());
  }

  /** Fields whose control differs from the saved value. */
  changedIds(): string[] {
    return this.fields.filter((f) => this.saved.has(f.id) && f.read() !== this.saved.get(f.id)).map((f) => f.id);
  }

  isDirty(): boolean {
    return this.changedIds().length > 0;
  }

  /**
   * Apply the changed fields in order. Stops at the first failure or
   * cancellation; fields applied so far count as saved, the rest stay a
   * draft.
   */
  async save(): Promise<SaveResult> {
    const applied: string[] = [];
    for (const id of this.changedIds()) {
      const f = this.fields.find((x) => x.id === id)!;
      const v = f.read();
      let r: FieldValue | void | false;
      try {
        r = await f.apply(v);
      } catch (error) {
        this.onChange(this.isDirty());
        return { ok: false, applied, failed: id, error };
      }
      if (r === false) {
        this.onChange(this.isDirty());
        return { ok: false, applied, failed: id };
      }
      const now = r === undefined ? v : r;
      if (now !== v) f.write(now);
      this.saved.set(id, now);
      applied.push(id);
    }
    this.onChange(false);
    return { ok: true, applied };
  }

  /** Put every control back to the saved value and undo previews. */
  discard(): void {
    for (const f of this.fields) {
      if (!this.saved.has(f.id)) continue;
      const v = this.saved.get(f.id)!;
      if (f.read() !== v) {
        f.write(v);
        f.preview?.(v);
      }
    }
    this.onChange(false);
  }

  /** The saved value of a field (for code outside the dialog). */
  savedValue(id: string): FieldValue | undefined {
    return this.saved.get(id);
  }
}
