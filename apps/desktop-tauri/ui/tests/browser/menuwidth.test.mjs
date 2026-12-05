// Issue #48: the settings menu keeps its size and position whichever entry
// is highlighted. The active entry turns semibold; without room reserved for
// that, "Virtueller Drucker (Als PDF drucken)" widened the nav rail and
// pushed the settings body aside. Same check for the other tab strips whose
// active tab turns semibold (ribbon, document properties). Real markup and
// stylesheet in a headless browser (app-page.js). Run with
// `pnpm test:browser`; skipped when no Chromium is installed.

import test, { after, before } from "node:test";
import assert from "node:assert/strict";
import { findBrowser, startViewerPage } from "./harness.mjs";

const skip = findBrowser() ? false : "no Chromium (Edge or Chrome) found; set DOCURA_TEST_BROWSER";
let page;
before(async () => {
  if (!skip) page = await startViewerPage({ width: 1100, height: 700, page: "/tests/browser/app.html", ready: "appTestReady" });
});
after(async () => { await page?.close(); });

const ev = (body) => page.evaluate(body);
const frames = () => ev("await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))");
const viewport = async (width, height = 700) => {
  await page.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
  await frames();
};
const overlay = (id, open) => ev(`document.getElementById(${JSON.stringify(id)}).classList.toggle("hidden", ${!open})`);

/** Boxes [left, top, width, height] in CSS pixels of everything `selector` matches. */
const boxes = (selector) => ev(`
  const r = (el) => { const b = el.getBoundingClientRect(); return [b.left, b.top, b.width, b.height].map((v) => Math.round(v * 100) / 100); };
  return [...document.querySelectorAll(${JSON.stringify(selector)})].map(r);
`);
/** Marks entry `index` of `selector` active, the way chrome.ts / edit.ts / doc.ts do. */
const activate = async (selector, index) => {
  await ev(`document.querySelectorAll(${JSON.stringify(selector)}).forEach((n, i) => n.classList.toggle("active", i === ${index}))`);
  await frames();
};
const labels = (selector) => ev(`return [...document.querySelectorAll(${JSON.stringify(selector)})].map((n) => n.textContent)`);
const key = async (k, vk) => {
  await page.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key: k, code: k, windowsVirtualKeyCode: vk });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code: k, windowsVirtualKeyCode: vk });
  await frames();
};

const NAV_ITEMS = "#settingsNav .settingsNavItem";
// The rail, every entry and the body next to it.
const SETTINGS = `.settingsModal, #settingsNav, ${NAV_ITEMS}, #settingsBody`;
const VPRINTER = "Virtueller Drucker (Als PDF drucken)";

for (const width of [1100, 520]) {
  test(`settings menu, ${width} px window: same size and position whichever entry is active`, { skip }, async () => {
    await viewport(width);
    await overlay("settingsOverlay", true);
    try {
      const names = await labels(NAV_ITEMS);
      assert.ok(names.includes(VPRINTER), `nav entries: ${names.join(" | ")}`);
      await activate(NAV_ITEMS, 0);
      const ref = await boxes(SETTINGS);
      for (let i = 0; i < names.length; i++) {
        await activate(NAV_ITEMS, i);
        assert.equal(await ev(`return getComputedStyle(document.querySelectorAll(${JSON.stringify(NAV_ITEMS)})[${i}]).fontWeight`), "600", `"${names[i]}" active: semibold`);
        assert.deepEqual(await boxes(SETTINGS), ref, `"${names[i]}" active`);
      }
    } finally {
      await activate(NAV_ITEMS, 0);
      await overlay("settingsOverlay", false);
      await viewport(1100);
    }
  });

  test(`settings menu, ${width} px window: every entry shows its whole label on one line`, { skip }, async () => {
    await viewport(width);
    await overlay("settingsOverlay", true);
    try {
      const names = await labels(NAV_ITEMS);
      for (let i = 0; i < names.length; i++) {
        await activate(NAV_ITEMS, i);
        const r = await ev(`
          const n = document.querySelectorAll(${JSON.stringify(NAV_ITEMS)})[${i}];
          const range = document.createRange();
          range.selectNodeContents(n.firstChild);
          const lines = new Set([...range.getClientRects()].map((q) => Math.round(q.top)));
          const text = range.getBoundingClientRect();
          const box = n.getBoundingClientRect();
          const cs = getComputedStyle(n);
          return { lines: lines.size, textLeft: text.left, textRight: text.right,
                   left: box.left + parseFloat(cs.paddingLeft), right: box.right - parseFloat(cs.paddingRight),
                   overflow: n.scrollWidth > n.clientWidth, ellipsis: cs.textOverflow };
        `);
        assert.equal(r.lines, 1, `"${names[i]}" on one line`);
        assert.ok(r.textLeft >= r.left - 0.5 && r.textRight <= r.right + 0.5, `"${names[i]}" inside its entry: ${JSON.stringify(r)}`);
        assert.equal(r.overflow, false, `"${names[i]}" not clipped`);
        assert.notEqual(r.ellipsis, "ellipsis", `"${names[i]}" not cut with an ellipsis`);
      }
    } finally {
      await activate(NAV_ITEMS, 0);
      await overlay("settingsOverlay", false);
      await viewport(1100);
    }
  });
}

test("settings menu, 520 px window: the PDF/A and printer buttons wrap instead of being cut off", { skip }, async () => {
  await viewport(520);
  await overlay("settingsOverlay", true);
  try {
    const r = await ev(`
      const body = document.getElementById("settingsBody").getBoundingClientRect();
      return [...document.querySelectorAll("#settingsBody .wmActions button")].filter((b) => b.offsetWidth > 0).map((b) => {
        const q = b.getBoundingClientRect();
        return { text: b.textContent, left: q.left, right: q.right, bodyLeft: body.left, bodyRight: body.right };
      });
    `);
    assert.ok(r.length >= 3, `${r.length} buttons`);
    for (const b of r) assert.ok(b.left >= b.bodyLeft && b.right <= b.bodyRight, `"${b.text}" inside the settings body: ${JSON.stringify(b)}`);
  } finally {
    await overlay("settingsOverlay", false);
    await viewport(1100);
  }
});

test("settings menu: mouse hover and keyboard focus do not move it", { skip }, async () => {
  await overlay("settingsOverlay", true);
  try {
    await activate(NAV_ITEMS, 0);
    const names = await labels(NAV_ITEMS);
    const ref = await boxes(SETTINGS);
    const items = await boxes(NAV_ITEMS);
    for (const [i, [x, y, w, h]] of items.entries()) {
      await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: x + w / 2, y: y + h / 2 });
      await frames();
      assert.equal(await ev(`return document.querySelectorAll(${JSON.stringify(NAV_ITEMS)})[${i}].matches(":hover")`), true);
      assert.deepEqual(await boxes(SETTINGS), ref, `hover on "${names[i]}"`);
    }
    await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 2, y: 690 });
    // Keyboard: Tab through the rail, Enter selects the focused entry.
    await ev(`document.querySelector(${JSON.stringify(NAV_ITEMS)}).focus()`);
    for (let i = 0; i < names.length; i++) {
      if (i > 0) await key("Tab", 9);
      assert.equal(await ev("return document.activeElement.textContent"), names[i]);
      // Enter clicks the button; mark it active as the click handler in chrome.ts does.
      await activate(NAV_ITEMS, i);
      assert.deepEqual(await boxes(SETTINGS), ref, `keyboard on "${names[i]}"`);
    }
  } finally {
    await activate(NAV_ITEMS, 0);
    await overlay("settingsOverlay", false);
  }
});

const STRIPS = [
  { name: "ribbon tabs", tabs: ".tabStrip .ribbonTab", overlay: null, width: 1100 },
  // Too narrow for all ribbon tabs on one line: they shrink and wrap.
  ...[520, 600, 680, 760].map((width) => ({ name: `ribbon tabs, ${width} px window`, tabs: ".tabStrip .ribbonTab", overlay: null, width })),
  { name: "document properties tabs", tabs: "#propsOverlay .propsTab", overlay: "propsOverlay", width: 1100 },
  { name: "signature dialog tabs", tabs: "#sigOverlay .ribbonTab", overlay: "sigOverlay", width: 1100 },
];
for (const strip of STRIPS) {
  test(`${strip.name}: no tab moves or changes size when another one is active`, { skip }, async () => {
    await viewport(strip.width);
    if (strip.overlay) await overlay(strip.overlay, true);
    try {
      const names = await labels(strip.tabs);
      assert.ok(names.length >= 2, `${strip.name}: ${names.length} tabs`);
      await activate(strip.tabs, 0);
      const ref = await boxes(strip.tabs);
      for (let i = 1; i < names.length; i++) {
        await activate(strip.tabs, i);
        assert.deepEqual(await boxes(strip.tabs), ref, `"${names[i]}" active`);
      }
    } finally {
      await activate(strip.tabs, 0);
      if (strip.overlay) await overlay(strip.overlay, false);
      await viewport(1100);
    }
  });
}

test("screen readers read each label once", { skip }, async () => {
  await overlay("settingsOverlay", true);
  await overlay("propsOverlay", true);
  try {
    await page.send("Accessibility.enable");
    const { result } = await page.send("Accessibility.getFullAXTree");
    const named = result.nodes.filter((n) => ["button", "tab"].includes(n.role?.value)).map((n) => n.name?.value);
    const expected = [...await labels(NAV_ITEMS), ...await labels(".tabStrip .ribbonTab"), ...await labels("#propsOverlay .propsTab")];
    for (const label of expected) assert.ok(named.includes(label), `accessible name "${label}" in ${JSON.stringify(named.filter((n) => n?.includes(label.slice(0, 5))))}`);
  } finally {
    await page.send("Accessibility.disable");
    await overlay("propsOverlay", false);
    await overlay("settingsOverlay", false);
  }
});
