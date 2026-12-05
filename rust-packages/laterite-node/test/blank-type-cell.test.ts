// A blank TYPE cell is an error naming the heading (#1412, O-65). The Node twin
// of packages/laterite/tests/test_blank_type_cell.py.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import { validate } from "../ts/index";

const LABEL = "Error (Related to Rule 2b)";
const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const CLEAN = readFileSync(
  resolve(
    pkgDir,
    "..",
    "laterite-ags4-validator",
    "tests",
    "fixtures",
    "clean_minimal.ags",
  ),
  "utf8",
);
// PROJ_NAME's TYPE cell, on line 4, blanked; the rest of the file is clean.
const BLANK = CLEAN.replace('"TYPE","ID","X"', '"TYPE","ID",""');

describe("a blank TYPE cell", () => {
  it("leaves a clean file clean", () => {
    const r = validate(undefined, { text: CLEAN });
    expect(r.isValid).toBe(true);
    expect(r.byRule()[LABEL]).toBeUndefined();
  });

  it("fails the file, once, on the TYPE line", () => {
    const r = validate(undefined, { text: BLANK });
    expect(r.isValid).toBe(false);
    expect(Object.keys(r.byRule())).toEqual([LABEL]);
    const [f] = r.byRule()[LABEL] ?? [];
    expect([f?.line, f?.group]).toEqual([4, "PROJ"]);
    expect(f?.desc).toMatch(/^PROJ_NAME has a blank TYPE cell\./);
  });
});
