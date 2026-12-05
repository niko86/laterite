// #1309 — what the native layer already had, now reachable from Node: the
// diff row cap, `editions()`, `dictFor`, `fixableRules()`, merge's write mode
// and which merge refusal a `MergeConflictError` is. Python's twin is
// `packages/laterite/tests/test_native_passthroughs.py`.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  Ags4Error,
  BadDictError,
  type MergeConflictKind,
  MergeConflictError,
  UnsupportedEditionError,
  buildAgs4,
  dictFor,
  diff,
  editions,
  fixableRules,
  listRules,
  merge,
  read,
} from "../ts/index";

const ags = (...lines: string[]) => [...lines, ""].join("\r\n");

/** PROJ plus one LOCA_GL column under `type` / `unit`. */
const loca = (type: string, unit: string, ...rows: string[]) =>
  Buffer.from(
    ags(
      '"GROUP","PROJ"',
      '"HEADING","PROJ_ID"',
      '"UNIT",""',
      '"TYPE","ID"',
      '"DATA","P1"',
      '"GROUP","LOCA"',
      '"HEADING","LOCA_ID","LOCA_GL"',
      `"UNIT","","${unit}"`,
      `"TYPE","ID","${type}"`,
      ...rows,
    ),
  );

describe("editions()", () => {
  it("is the bundled dictionary's list, in order", () => {
    const dict = JSON.parse(
      readFileSync(
        new URL(
          "../../laterite-ags4-reference/data/ags_dictionary.json",
          import.meta.url,
        ),
        "utf8",
      ),
    ) as { editions: string[] };
    expect(editions()).toEqual(dict.editions);
  });
});

describe("fixableRules()", () => {
  it("is listRules() narrowed to the fixable entries", () => {
    const fixable = fixableRules();
    expect(fixable.length).toBeGreaterThan(0);
    expect(fixable).toEqual(listRules().filter((r) => r.fixable));
  });
});

describe("dictFor()", () => {
  const stamped = (tranAgs: string) =>
    ags(
      '"GROUP","PROJ"',
      '"HEADING","PROJ_ID"',
      '"UNIT",""',
      '"TYPE","ID"',
      '"DATA","P1"',
      '"GROUP","TRAN"',
      '"HEADING","TRAN_AGS"',
      '"UNIT",""',
      '"TYPE","X"',
      `"DATA","${tranAgs}"`,
    );

  it("names the edition and how it was chosen, as Python's dict_for does", () => {
    expect(dictFor(undefined, { text: stamped("4.1.1") })).toEqual([
      "4.1.1",
      "exact",
    ]);
    expect(dictFor(Buffer.from(stamped("4.1.5")))).toEqual([
      "4.1.1",
      "guessed",
    ]);
    expect(dictFor(loca("2DP", "m"))[1]).toBe("fallback");
  });

  it("refuses an AGS3 declaration with the error read gives for one", () => {
    expect(() => dictFor(undefined, { text: stamped("3.1") })).toThrow(
      UnsupportedEditionError,
    );
  });
});

describe("diff maxRowsPerGroup", () => {
  const base = loca(
    "2DP",
    "m",
    '"DATA","BH1","1.00"',
    '"DATA","BH2","2.00"',
    '"DATA","BH3","3.00"',
  );
  const rev = loca(
    "2DP",
    "m",
    '"DATA","BH1","1.50"',
    '"DATA","BH2","2.50"',
    '"DATA","BH3","3.50"',
  );
  const locaOf = (d: ReturnType<typeof diff>) =>
    d.groups.find((g) => g.code === "LOCA");

  it("bounds the rows and not the counts", () => {
    expect(locaOf(diff(base, rev))?.rows).toHaveLength(3);
    const capped = diff(base, rev, { maxRowsPerGroup: 1 });
    expect(locaOf(capped)?.rows).toHaveLength(1);
    expect(locaOf(capped)?.changed).toBe(3);
    expect(capped.total_changed).toBe(3);
    expect(locaOf(diff(base, rev, { maxRowsPerGroup: 0 }))?.rows).toEqual([]);
  });

  it("reaches the chained diff too", () => {
    expect(
      locaOf(read(base).diff(rev, { maxRowsPerGroup: 2 }))?.rows,
    ).toHaveLength(2);
  });

  it("refuses a value that is not a whole number, 0 or more", () => {
    for (const bad of [-1, 1.5, Number.NaN]) {
      expect(() => diff(base, rev, { maxRowsPerGroup: bad })).toThrow(
        RangeError,
      );
    }
  });
});

describe("merge mode", () => {
  const a = loca("1DP", "m", '"DATA","BH01","8.555"');
  const b = loca("1DP", "m", '"DATA","BH02","12.55"');

  it("writes as given without a mode", () => {
    expect(merge([a, b]).text).toBe(merge([a, b], { mode: "report" }).text);
    expect(merge([a, b]).text).toContain('"BH01","8.555"');
  });

  it("autofix applies the safe repairs", () => {
    const { text } = merge([a, b], { mode: "autofix" });
    expect(text).toContain('"BH01","8.6"');
    expect(text).toContain('"BH02","12.6"');
  });

  it("strict refuses a file with an error, as an emit_error", () => {
    let caught: unknown;
    try {
      merge([a, b], { mode: "strict" });
    } catch (e) {
      caught = e;
    }
    expect(caught).toBeInstanceOf(MergeConflictError);
    expect((caught as MergeConflictError).kind).toBe("emit_error");
  });

  it("refuses an unknown mode", () => {
    expect(() =>
      merge([a, b], { mode: "bogus" as unknown as "report" }),
    ).toThrow(/unknown mode/);
  });

  // An empty mode read as `autofix`, so merge and buildAgs4 repaired values
  // the caller never asked them to; the launchers refuse an empty `--mode=`
  // (#1417).
  it("refuses an empty mode, on merge and on buildAgs4", () => {
    const empty = "" as unknown as "report";
    expect(() => merge([a, b], { mode: empty })).toThrow(/unknown mode ""/);
    const frames = new Map([["LOCA", read(a).table("LOCA")]]);
    expect(() => buildAgs4(frames, { mode: empty })).toThrow(/unknown mode ""/);
  });
});

describe("MergeConflictError.kind", () => {
  const tran = (isno: string) =>
    Buffer.concat([
      loca("2DP", "m"),
      Buffer.from(
        ags(
          '"GROUP","TRAN"',
          '"HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON"',
          '"UNIT","","yyyy-mm-dd","","","","","",""',
          '"TYPE","X","DT","X","X","X","X","X","X"',
          `"DATA","${isno}","2024-01-01","A","Draft","4.1.1","B","|","+"`,
        ),
      ),
    ]);
  /** SAMP keyed on SAMP_TYPE (PA), declared in ABBR, for a recode collision. */
  const samp = (sampType: string) =>
    Buffer.from(
      ags(
        '"GROUP","PROJ"',
        '"HEADING","PROJ_ID"',
        '"UNIT",""',
        '"TYPE","ID"',
        '"DATA","P1"',
        '"GROUP","ABBR"',
        '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
        '"UNIT","","",""',
        '"TYPE","X","X","X"',
        `"DATA","SAMP_TYPE","${sampType}","s"`,
        '"GROUP","SAMP"',
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID"',
        '"UNIT","","m","","",""',
        '"TYPE","ID","2DP","X","PA","ID"',
        `"DATA","BH1","1.00","1","${sampType}","S1"`,
      ),
    );
  const x = loca("1DP", "m", '"DATA","BH01","8.555"');
  const refusals: Record<MergeConflictKind, () => unknown> = {
    type_conflict: () => merge([loca("2DP", "m"), loca("X", "m")]),
    unit_conflict: () => merge([loca("2DP", "m"), loca("2DP", "mm")]),
    missing_tran: () =>
      merge([tran("1"), tran("2")], { onMissingTran: "error" }),
    key_collision: () =>
      merge([samp("U"), samp("u")], { recode: { SAMP_TYPE: { u: "U" } } }),
    emit_error: () => merge([x, x], { mode: "strict" }),
  };

  for (const [kind, run] of Object.entries(refusals)) {
    it(`${kind}: names its kind and is still the one MergeConflictError`, () => {
      let caught: unknown;
      try {
        run();
      } catch (e) {
        caught = e;
      }
      // Code written before `kind` existed catches the one class.
      expect(caught).toBeInstanceOf(MergeConflictError);
      expect(caught).toBeInstanceOf(Ags4Error);
      const err = caught as MergeConflictError;
      expect(err.kind).toBe(kind);
      expect(err.exitCode).toBe(6);
      expect(err.name).toBe("MergeConflictError");
    });
  }

  // #1332: once `u` is `U` the rows differ only in 1.5 / 1.50, one value to
  // merge. The guard compared the KEY as text and the merge wrote one row.
  it("a code rewrite folding two rows by value is a key_collision", () => {
    const top = (value: string, code: string) =>
      Buffer.from(
        ags(
          '"GROUP","ABBR"',
          '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
          '"UNIT","","",""',
          '"TYPE","X","X","X"',
          `"DATA","SAMP_TYPE","${code}","d"`,
          '"GROUP","SAMP"',
          '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID"',
          '"UNIT","","m","","",""',
          '"TYPE","ID","2DP","X","PA","ID"',
          `"DATA","BH1","${value}","1","${code}","S1"`,
        ),
      );
    let caught: unknown;
    try {
      merge([top("1.5", "u"), top("1.50", "U")], { onCodeCase: "standard" });
    } catch (e) {
      caught = e;
    }
    expect(caught).toBeInstanceOf(MergeConflictError);
    expect((caught as MergeConflictError).kind).toBe("key_collision");
  });

  it("a recode the inputs cannot honour is still a BadDictError", () => {
    expect(() =>
      merge([samp("U"), samp("D")], { recode: { SAMP_TYPE: { Q: "U" } } }),
    ).toThrow(BadDictError);
  });

  it("a hand-built one has no kind", () => {
    const e = new MergeConflictError("x");
    expect(e.kind).toBeUndefined();
    expect(e.exitCode).toBe(6);
  });
});
