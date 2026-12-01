// #1241 — date repairs by column, and `onDateMismatch` on `fix` and `lat fix`.
// The same engine as Python's `test_fix_dates.py` and the binary's
// `fix --on-date-mismatch`, so the same outcomes.
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { main } from "../ts/cli";
import { BadDictError } from "../ts/errors";
import { fix, read, validate } from "../ts/index";
import { dateMismatchModes } from "../ts/native";

const RULE8 = "AGS Format Rule 8";
const FYI8 = "FYI (Related to Rule 8)";

/** LOCA with a `DT` column under `unit`, and a UNIT group listing that unit.
 *  Invented IDs and dates. */
function dated(unit: string, values: string[]): string {
  return [
    '"GROUP","LOCA"',
    '"HEADING","LOCA_ID","LOCA_STAR"',
    `"UNIT","","${unit}"`,
    '"TYPE","ID","DT"',
    ...values.map(
      (v, i) => `"DATA","ZH${String(i + 1).padStart(3, "0")}","${v}"`,
    ),
    "",
    '"GROUP","UNIT"',
    '"HEADING","UNIT_UNIT","UNIT_DESC"',
    '"UNIT","",""',
    '"TYPE","X","X"',
    `"DATA","${unit}","listed"`,
    "",
  ].join("\r\n");
}

const count = (findings: { rule: string }[], rule: string): number =>
  findings.filter((f) => f.rule === rule).length;

afterEach(() => {
  vi.restoreAllMocks();
});

describe("fix: dates by column", () => {
  it("rewrites ISO values under a day-first UNIT by plain fix", () => {
    // The issue's file.
    const res = fix(undefined, { text: dated("dd/mm/yyyy", ["2009-02-18"]) });
    expect(res.text).toContain('"ZH001","18/02/2009"');
    expect(res.applied.map((a) => [a.kind, a.risk])).toEqual([
      ["canonicalize_datetime", "safe"],
    ]);
    expect(count(res.findings, RULE8)).toBe(0);
  });

  it("rewrites a whole column of certain day-first dates in one safe fix", () => {
    const res = fix(undefined, {
      text: dated("yyyy-mm-dd", ["18/02/2009", "25/12/2010", "", "13/01/2011"]),
    });
    expect(res.applied.map((a) => a.label)).toEqual([
      "Rewrite the 3 dates in LOCA.LOCA_STAR from dd/mm/yyyy to yyyy-mm-dd (Rule 8)",
    ]);
    expect(res.text).toContain("2011-01-13");
    expect(count(res.findings, RULE8)).toBe(0);
  });

  it("leaves a lone odd date to risky", () => {
    const values = Array.from(
      { length: 40 },
      (_, i) => `2009-03-${String((i % 28) + 1).padStart(2, "0")}`,
    );
    values.splice(17, 0, "18/02/2009");
    const text = dated("yyyy-mm-dd", values);
    const plain = fix(undefined, { text });
    expect(plain.text).toBe(text);
    expect(plain.applied).toEqual([]);
    const risky = fix(undefined, { text, risky: true });
    expect(risky.text).toBe(text.replace("18/02/2009", "2009-02-18"));
    expect(risky.applied.map((a) => a.risk)).toEqual(["risky"]);
  });

  it("needs risky when no day is above 12, and never touches a non-date", () => {
    const unsure = dated("yyyy-mm-dd", ["05/06/2009", "01/02/2010"]);
    expect(fix(undefined, { text: unsure }).text).toBe(unsure);
    expect(fix(undefined, { text: unsure, risky: true }).text).toContain(
      "2009-06-05",
    );
    const bad = dated("yyyy-mm-dd", ["18/02/2009", "2009-18-02"]);
    for (const opts of [
      {},
      { risky: true },
      { risky: true, onDateMismatch: "unit" as const },
    ]) {
      expect(fix(undefined, { text: bad, ...opts }).text).toContain(
        '"2009-18-02"',
      );
    }
  });
});

describe("fix: a month-first column (#1342)", () => {
  it("is rewritten by one risky fix when no value could be day-first", () => {
    const text = dated("yyyy-mm-dd", ["02/18/2009", "", "03/25/2009"]);
    const plain = fix(undefined, { text });
    expect(plain.text).toBe(text);
    expect(plain.applied).toEqual([]);
    const risky = fix(undefined, { text, risky: true });
    expect(risky.applied.map((a) => [a.label, a.risk])).toEqual([
      [
        "Rewrite the 2 dates in LOCA.LOCA_STAR from mm/dd/yyyy to yyyy-mm-dd, reading each month-first (Rule 8)",
        "risky",
      ],
    ]);
    expect(risky.text).toBe(
      text
        .replace("02/18/2009", "2009-02-18")
        .replace("03/25/2009", "2009-03-25"),
    );
    expect(count(risky.findings, RULE8)).toBe(0);
  });

  it("is left at both tiers when one value could be day-first, or some follow the UNIT", () => {
    for (const values of [
      ["02/18/2009", "03/25/2009", "03/05/2009"],
      ["2009-03-01", "02/18/2009"],
    ]) {
      const text = dated("yyyy-mm-dd", values);
      for (const risky of [false, true]) {
        const res = fix(undefined, { text, risky });
        expect(res.text).toBe(text);
        expect(res.applied).toEqual([]);
      }
    }
  });
});

describe("fix onDateMismatch", () => {
  const text = dated("yyyy-mm-dd", ["18/02/2009", "05/06/2010"]);

  it("unit rewrites the UNIT cell and lists the new unit", () => {
    const res = fix(undefined, { text, risky: true, onDateMismatch: "unit" });
    expect(res.applied.map((a) => [a.kind, a.risk])).toEqual([
      ["rewrite_datetime_unit", "risky"],
    ]);
    expect(res.text).toBe(
      text.replace('"UNIT","","yyyy-mm-dd"', '"UNIT","","dd/mm/yyyy"') +
        '"DATA","dd/mm/yyyy","Day month year"\r\n',
    );
    expect(count(res.findings, RULE8)).toBe(0);
    expect(count(res.findings, "AGS Format Rule 15")).toBe(0);
    // The handle takes the same option.
    expect(
      read(Buffer.from(text)).fix({ risky: true, onDateMismatch: "unit" }).text,
    ).toBe(res.text);
  });

  it("unit offers nothing on a mixed column", () => {
    const mixed = dated("yyyy-mm-dd", ["2009-02-17", "18/02/2009"]);
    const res = fix(undefined, {
      text: mixed,
      risky: true,
      onDateMismatch: "unit",
    });
    expect(res.text).toBe(mixed);
    expect(res.applied).toEqual([]);
  });

  it("refuses unit without risky, without rule 8, and an unknown mode", () => {
    expect(() => fix(undefined, { text, onDateMismatch: "unit" })).toThrow(
      /risky: true/,
    );
    expect(() =>
      fix(undefined, {
        text,
        risky: true,
        onDateMismatch: "unit",
        only: ["2a"],
      }),
    ).toThrow(/rule "8"/);
    expect(() =>
      fix(undefined, {
        text,
        risky: true,
        onDateMismatch: "unit",
        exclude: ["8"],
      }),
    ).toThrow(TypeError);
    expect(() =>
      fix(undefined, {
        text,
        risky: true,
        onDateMismatch: "flip" as unknown as "unit",
      }),
    ).toThrow(BadDictError);
    expect(dateMismatchModes()).toEqual(["values", "unit"]);
  });

  it("lat fix --on-date-mismatch", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-fix-dates-"));
    const src = join(dir, "a.ags");
    const out = join(dir, "out.ags");
    writeFileSync(src, text);
    let stdout = "";
    vi.spyOn(process.stdout, "write").mockImplementation((chunk: unknown) => {
      stdout += String(chunk);
      return true;
    });
    let stderr = "";
    vi.spyOn(process.stderr, "write").mockImplementation((chunk: unknown) => {
      stderr += String(chunk);
      return true;
    });
    vi.spyOn(console, "log").mockImplementation((...a: unknown[]) => {
      stdout += a.join(" ") + "\n";
    });
    vi.spyOn(process, "exit").mockImplementation(((code?: number) => {
      throw Object.assign(new Error("__cli_exit__"), { exitCode: code ?? 0 });
    }) as typeof process.exit);
    const run = (extra: string[]): number => {
      stdout = "";
      stderr = "";
      try {
        return main(["fix", src, "--fix-out", out, ...extra]);
      } catch (e) {
        const ex = e as { message?: string; exitCode?: number };
        if (ex.message === "__cli_exit__") return ex.exitCode ?? 0;
        throw e;
      }
    };

    run(["--json", "--risky", "--on-date-mismatch", "unit"]);
    expect(JSON.parse(stdout).applied[0].kind).toBe("rewrite_datetime_unit");
    expect(readFileSync(out, "utf8")).toContain('"UNIT","","dd/mm/yyyy"');

    expect(run(["--on-date-mismatch", "unit"])).toBe(5);
    expect(stderr).toContain("risky");
    expect(run(["--on-date-mismatch", "flip"])).toBe(5);
    expect(stderr).toContain("--on-date-mismatch");
  });
});

describe("validate: the date column note", () => {
  const notes = (values: string[]): string[] =>
    validate(Buffer.from(dated("yyyy-mm-dd", values)), { fyi: true })
      .findings.filter((f) => f.rule === FYI8)
      .map((f) => f.desc);

  it("appears once per column in each case and never on a clean one", () => {
    expect(notes(["2009-02-18", "", "2010-12-25"])).toEqual([]);
    const a = notes(["18/02/2009", "25/12/2010"]);
    expect(a).toHaveLength(1);
    expect(a[0]).toContain("all 2 values are written as dd/mm/yyyy");
    const b = notes(["05/06/2009", "18/02/2010"]);
    expect(b).toHaveLength(1);
    expect(b[0]).toContain("day and month cannot be told apart in 1 of them");
    const c = notes(["2009-02-18", "18/02/2009", "2009-18-02"]);
    expect(c).toHaveLength(1);
    expect(c[0]).toContain("2 of 3 values do not follow");
  });

  it("says a column looks month-first, and moves no Rule 8 error", () => {
    const text = Buffer.from(dated("yyyy-mm-dd", ["02/18/2009", "03/25/2009"]));
    const loud = validate(text, { fyi: true }).findings;
    expect(count(loud, RULE8)).toBe(2);
    expect(count(validate(text).findings, RULE8)).toBe(2);
    const d = notes(["02/18/2009", "03/25/2009"]);
    expect(d).toHaveLength(1);
    expect(d[0]).toContain(
      "The column looks month-first: no value can be read day-first.",
    );
    expect(notes(["02/18/2009", "03/05/2009"])[0]).toContain(
      "looks month-first, but 1 of them could be read day-first",
    );
  });
});
