// Page ranges typed by the user ("1-3, 5, 8-"). No DOM and no imports, so
// that Node can test it (tests/pagerange.test.mjs).

export type PageRangeError = { key: string; params?: Record<string, string | number> };

/** Zero-based pages in the order typed, or what is wrong with the input.
 * An open end means "to the last page" ("8-"), an open start "from the
 * first" ("-3"). */
export function parsePageRange(spec: string, pageCount: number): { pages: number[] } | { error: PageRangeError } {
  const pages: number[] = [];
  for (const raw of spec.split(/[,;]/)) {
    const part = raw.trim();
    if (!part) continue;
    const m = /^(\d*)(?:\s*([-–])\s*(\d*))?$/.exec(part);
    const bad = { error: { key: "err.badRange", params: { part } } };
    if (!m || (!m[1] && !m[3])) return bad;
    const from = m[1] ? Number(m[1]) : 1;
    const to = m[3] ? Number(m[3]) : m[2] ? pageCount : from;
    if (from > pageCount || to > pageCount) {
      return { error: { key: "err.rangeTooBig", params: { part, count: pageCount } } };
    }
    if (from < 1 || to < from) return bad;
    for (let p = from; p <= to; p++) pages.push(p - 1);
  }
  return pages.length ? { pages } : { error: { key: "err.noRanges" } };
}
