// Issue #62: settings are a draft until "Save"; closing without saving
// restores what was saved, previews included.
import assert from "node:assert/strict";
import { test } from "node:test";
import { SettingsForm } from "../src/settingsform.ts";

/** A field over a plain variable; records what was applied and previewed. */
function field(id, initial, opts = {}) {
  const f = {
    id,
    value: initial,
    applied: [],
    previews: [],
    read: () => f.value,
    write: (v) => { f.value = v; },
    apply: async (v) => {
      if (opts.fail) throw new Error("backend down");
      if (opts.decline) return false;
      f.applied.push(v);
      return opts.clamp ? opts.clamp(v) : undefined;
    },
  };
  if (opts.preview) f.preview = (v) => f.previews.push(v);
  return f;
}

test("nothing is applied before Save, and only what changed", async () => {
  const theme = field("theme", "light", { preview: true });
  const zoom = field("zoom", "page");
  const dirty = [];
  const form = new SettingsForm([theme, zoom], (d) => dirty.push(d));
  form.open();
  assert.equal(form.isDirty(), false);
  theme.value = "dark";
  form.changed("theme");
  assert.deepEqual(theme.previews, ["dark"], "the theme shows at once");
  assert.deepEqual(theme.applied, [], "but is not applied");
  assert.equal(form.isDirty(), true);
  assert.deepEqual(form.changedIds(), ["theme"]);
  const r = await form.save();
  assert.deepEqual(r, { ok: true, applied: ["theme"] });
  assert.deepEqual(theme.applied, ["dark"]);
  assert.deepEqual(zoom.applied, [], "unchanged fields are not applied");
  assert.equal(form.isDirty(), false);
  assert.deepEqual(dirty, [false, true, false]);
});

test("closing without saving restores controls and previews", () => {
  const theme = field("theme", "light", { preview: true });
  const cache = field("cache", "256");
  const form = new SettingsForm([theme, cache]);
  form.open();
  theme.value = "contrast";
  form.changed("theme");
  cache.value = "1024";
  form.changed("cache");
  form.discard();
  assert.equal(theme.value, "light");
  assert.equal(cache.value, "256");
  assert.deepEqual(theme.previews, ["contrast", "light"], "the saved theme shows again");
  assert.deepEqual(theme.applied, []);
  assert.equal(form.isDirty(), false);
  // Reopened: still the saved state.
  form.open();
  assert.equal(form.isDirty(), false);
});

test("a value back at the saved one is no change", () => {
  const box = field("autostart", false);
  const form = new SettingsForm([box]);
  form.open();
  box.value = true;
  form.changed("autostart");
  box.value = false;
  form.changed("autostart");
  assert.equal(form.isDirty(), false);
});

test("the backend's clamped value becomes the saved one", async () => {
  const cache = field("cache", "256", { clamp: () => "16" });
  const form = new SettingsForm([cache]);
  form.open();
  cache.value = "3";
  await form.save();
  assert.equal(cache.value, "16", "the control shows what was applied");
  assert.equal(form.savedValue("cache"), "16");
  assert.equal(form.isDirty(), false);
});

test("fields are applied in order; a failure or a declined question stops there", async () => {
  const a = field("a", "1");
  const b = field("b", "1", { fail: true });
  const c = field("c", "1");
  const form = new SettingsForm([a, b, c]);
  form.open();
  a.value = "2"; b.value = "2"; c.value = "2";
  const r = await form.save();
  assert.equal(r.ok, false);
  assert.equal(r.failed, "b");
  assert.deepEqual(r.applied, ["a"]);
  assert.deepEqual(c.applied, [], "later fields wait");
  assert.deepEqual(form.changedIds(), ["b", "c"], "the rest stays a draft");
  // The language asks whether to drop an unsaved document; "no" keeps the
  // dialog open with the change still a draft.
  const lang = field("lang", "de", { decline: true });
  const f2 = new SettingsForm([lang]);
  f2.open();
  lang.value = "en";
  const r2 = await f2.save();
  assert.deepEqual(r2, { ok: false, applied: [], failed: "lang" });
  assert.equal(f2.isDirty(), true);
});

test("a preview that changes another field is undone in field order", () => {
  // The PDF/A converter decides which levels are allowed: switching to
  // Ghostscript turns level 4 into 2b. Discarding restores both.
  const level = field("level", "4");
  const engine = field("engine", "builtin");
  engine.preview = (v) => { if (v === "ghostscript" && level.value === "4") level.value = "2b"; };
  const form = new SettingsForm([engine, level]);
  form.open();
  engine.value = "ghostscript";
  form.changed("engine");
  assert.equal(level.value, "2b");
  assert.deepEqual(form.changedIds(), ["engine", "level"]);
  form.discard();
  assert.deepEqual([engine.value, level.value], ["builtin", "4"]);
});
