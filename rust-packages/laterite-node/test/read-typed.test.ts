// `readTyped` (#1443): an AGS4 file as the generated classes, from core's
// typed tree, which Python's `read_typed` builds from too.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  Ags4Error,
  AgsGroup,
  LOCA,
  NoProjError,
  PROJ,
  SAMP,
  readTyped,
} from "../ts/index";

const inputs = join(
  __dirname,
  "..",
  "..",
  "laterite-ags4-xcheck",
  "cases",
  "inputs",
);

describe("readTyped", () => {
  it("returns the generated PROJ, each group under its parent", () => {
    const proj = readTyped(join(inputs, "typed_standard.ags"));
    expect(proj).toBeInstanceOf(PROJ);
    expect(proj.PROJ_ID).toBe("P1");
    expect(proj.locas.map((l) => l.LOCA_ID)).toEqual(["BH01", "BH02"]);
    const [bh01] = proj.locas as [LOCA, LOCA];
    expect(bh01.LOCA_GL).toBe(12.5);
    expect(bh01.LOCA_STAR).toEqual(new Date("2024-03-01T00:00:00Z"));
    const [samp] = bh01.samps as [SAMP];
    expect(samp).toBeInstanceOf(SAMP);
    expect(samp.SAMP_UBLO).toBe(25);
    // A record link is text, as the dictionary's `RL` is on every surface.
    expect(samp.SAMP_LINK).toBe("SAMP|BH01|1.00");
    expect(bh01.ispts[0]?.ISPT_ROCK).toBe(false);
  });

  it("takes bytes and text as `read` does", () => {
    const bytes = readFileSync(join(inputs, "typed_standard.ags"));
    expect(readTyped(bytes).locas).toHaveLength(2);
    const text = bytes.toString("utf8");
    expect(readTyped(undefined, { text }).locas).toHaveLength(2);
  });

  it("gives a custom group as an AgsGroup under its LOCA", () => {
    const proj = readTyped(join(inputs, "typed_custom.ags"));
    const [bh01] = proj.locas as [LOCA, LOCA];
    const custom = (bh01 as unknown as Record<string, unknown>)["zztss"] as
      | Record<string, unknown>[]
      | undefined;
    // A custom group has no KEY the tree knows of, so it shares none with
    // LOCA and every row finds the first LOCA, as Python's read always did.
    expect(custom).toHaveLength(2);
    const [row] = custom as [Record<string, unknown>];
    expect(row).toBeInstanceOf(AgsGroup);
    expect((row.constructor as { code?: string }).code).toBe("ZZTS");
    // Typed by the file's TYPE row: there is no dictionary type to follow.
    expect(row["ZZTS_VAL"]).toBe(123.4);
    expect(row["ZZTS_WHEN"]).toEqual(new Date("2024-03-01T00:00:00Z"));
    expect(row["ZZTS_NOTE"]).toBe("first");
  });

  it("reports what the typed view leaves out", () => {
    const { root, report } = readTyped(join(inputs, "typed_orphans.ags"), {
      withReport: true,
    });
    expect(root.PROJ_ID).toBe("P1");
    expect(report).toEqual({
      PROJ: {
        headingsNotInDictionary: [],
        nulledCells: [],
        mergedRows: [],
        orphans: [6],
      },
      SAMP: {
        headingsNotInDictionary: [],
        nulledCells: [],
        mergedRows: [],
        orphans: [19],
      },
    });
  });

  it("refuses a file with no PROJ row by name", () => {
    expect(() => readTyped(join(inputs, "typed_no_proj.ags"))).toThrow(
      NoProjError,
    );
    try {
      readTyped(join(inputs, "typed_no_proj.ags"));
    } catch (e) {
      expect((e as NoProjError).exitCode).toBe(6);
    }
  });

  it("refuses an excess-field row unless truncation is asked for", () => {
    const path = join(inputs, "excess_fields.ags");
    expect(() => readTyped(path)).toThrow(Ags4Error);
    expect(() => readTyped(path)).toThrow(/truncateExcessFields/);
    const proj = readTyped(path, { truncateExcessFields: true });
    expect(proj.locas.map((l) => l.LOCA_REM)).toEqual(["Acme", "plain"]);
  });
});
