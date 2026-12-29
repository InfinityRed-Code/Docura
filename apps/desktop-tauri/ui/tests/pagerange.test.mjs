// Page ranges of the print dialog.
import test from "node:test";
import assert from "node:assert/strict";
import { parsePageRange } from "../src/pagerange.ts";

test("single pages, ranges and open ends, in the order typed", () => {
  const pages = (spec) => parsePageRange(spec, 10).pages;
  assert.deepEqual(pages("3"), [2]);
  assert.deepEqual(pages("1-3, 5"), [0, 1, 2, 4]);
  assert.deepEqual(pages(" 5 ; 1 – 2,"), [4, 0, 1]);
  assert.deepEqual(pages("9-"), [8, 9]);
  assert.deepEqual(pages("-2"), [0, 1]);
  assert.deepEqual(pages("1-"), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
});

test("mistakes name the part that is wrong", () => {
  const error = (spec) => parsePageRange(spec, 10).error;
  assert.deepEqual(error("  "), { key: "err.noRanges" });
  assert.deepEqual(error("1, x"), { key: "err.badRange", params: { part: "x" } });
  for (const part of ["0", "0-3", "5-2", "-", "1-2-3", "1 2"]) {
    assert.deepEqual(error(part), { key: "err.badRange", params: { part } });
  }
  for (const part of ["11", "8-11", "11-", "99999999999"]) {
    assert.deepEqual(error(part), { key: "err.rangeTooBig", params: { part, count: 10 } });
  }
});
