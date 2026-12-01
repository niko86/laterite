// A KEY both files type as a number is paired by value, as merge matches it
// (#1331): the SAMP sample at `1.5` under 1DP and at `1.50` under 2DP, with a
// different remark, is one changed row whose one changed cell is the remark.
// It was a removal and an addition. The engine test
// (`laterite-ags4-diff/tests/numeric_key.rs`) owns the rule; this holds the
// Node library to the same counts.

import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { diff } from "../ts/index";

const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const inputs = resolve(pkgDir, "../laterite-ags4-xcheck/cases/inputs");
const A = join(inputs, "merge_numeric_key_a.ags");
const B = join(inputs, "merge_numeric_key_b.ags");

describe("diff — a numeric KEY is paired by value (#1331)", () => {
  it("is one changed row, and the KEY's respelling is not a change", () => {
    const samp = diff(A, B).groups.find((g) => g.code === "SAMP");
    if (!samp) throw new Error("no SAMP group in the delta");
    expect([samp.added, samp.removed, samp.changed]).toEqual([0, 0, 1]);
    expect(samp.rows.map((r) => r.cells.map((c) => c.heading))).toEqual([
      ["SAMP_REM"],
    ]);
  });
});
