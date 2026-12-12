// `readTyped` (#1443): an AGS4 file as the generated classes, from core's
// typed tree, which Python's `read_typed` builds from too.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  Ags4Error,
  AgsGroup,
  LBSG,
  LOCA,
  NoProjError,
  PREM,
  PROJ,
  SAMP,
  STND,
  buildAgs4,
  read,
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
      Record<string, unknown>[] | undefined;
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

  it("builds the other roots beside PROJ, each with its children", () => {
    // LBSG, PREM and STND have no parent in the dictionary, so they are roots,
    // never orphans; an LBST whose LBSG is missing is one (#1443).
    const path = join(inputs, "typed_roots.ags");
    expect(readTyped(path)).toBeInstanceOf(PROJ);
    const { root, report, roots } = readTyped(path, { withReport: true });
    expect(root.PROJ_ID).toBe("P1");
    expect(Object.keys(roots).sort()).toEqual(["LBSG", "PREM", "STND"]);
    const [sched1, sched2] = roots.LBSG as [LBSG, LBSG];
    expect([sched1.LBSG_REF, sched2.LBSG_REF]).toEqual(["SCHED1", "SCHED2"]);
    expect(sched1.lbsts.map((t) => t.LBST_TEST)).toEqual(["MC"]);
    expect(sched2.lbsts).toEqual([]);
    expect((roots.PREM as PREM[]).map((p) => p.PREM_COMP)).toEqual([
      "Desk study",
    ]);
    expect((roots.STND as STND[]).map((s) => s.STND_REF)).toEqual(["BS 5930"]);
    expect(report).toEqual({
      LBST: {
        headingsNotInDictionary: [],
        nulledCells: [],
        mergedRows: [],
        orphans: [37],
      },
    });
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

  it("hands a custom group's rows on to buildAgs4, as Python does", () => {
    // `buildAgs4` walked the registry's children only, so a custom group that
    // `readTyped` hung off LOCA never reached the output (#1443).
    const proj = readTyped(join(inputs, "typed_custom.ags"));
    const { text } = buildAgs4(proj, { mode: "report" });
    // The rows Python's `build_ags4(read_typed(...))` writes for this file.
    expect(text).toContain(
      '"DATA","BH01","R1","123.4","2024-03-01T00:00:00","first"',
    );
    expect(text).toContain(
      '"DATA","BH02","R2","5.0","2024-03-02T00:00:00","second"',
    );
    const back = read(undefined, { text });
    expect(back.groups).toEqual(["PROJ", "LOCA", "ZZTS"]);
    expect(back.headings("ZZTS")).toEqual([
      "LOCA_ID",
      "ZZTS_REF",
      "ZZTS_VAL",
      "ZZTS_WHEN",
      "ZZTS_NOTE",
    ]);
    expect(back.lineNumbers("ZZTS")).toHaveLength(2);
  });

  it("refuses a file with no PROJ row by name", () => {
    const path = join(inputs, "typed_no_proj.ags");
    expect(() => readTyped(path)).toThrow(NoProjError);
    expect(() => readTyped(path)).toThrow(
      expect.objectContaining({ exitCode: 6 }),
    );
  });

  it("refuses an excess-field row unless truncation is asked for", () => {
    const path = join(inputs, "excess_fields.ags");
    expect(() => readTyped(path)).toThrow(Ags4Error);
    expect(() => readTyped(path)).toThrow(/truncateExcessFields/);
    const proj = readTyped(path, { truncateExcessFields: true });
    expect(proj.locas.map((l) => l.LOCA_REM)).toEqual(["Acme", "plain"]);
  });
});
