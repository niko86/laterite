// A DATA row with more fields than its group has headings is refused, as
// `lat read` refuses it, unless `{ truncateExcessFields: true }` (#1308).
//
// The extra values belong to no heading (AGS4 Rules 4/5), so the row cannot be
// read faithfully. `read` used to drop them without a word, and `text` wrote
// the row back without them. Now the file still opens, as it does for a group
// that repeats a heading, and every door onto the group's rows, and every
// writer of it, throws `Ags4Error` with exit code 6 in `lat read`'s sentence
// naming this surface's option. With the option the row reads as `lat read
// --truncate-excess-fields` prints it: held to that binary's output for one
// synthetic file, which `laterite-cli`'s
// `the_truncated_read_is_the_one_the_libraries_are_held_to` holds to the
// binary. `validate` reports the row either way.

import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import {
  Ags4Error,
  diff,
  fromExcel,
  merge,
  read,
  toExcel,
  validate,
  type Ags4File,
} from "../ts/index";

const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const inputs = resolve(pkgDir, "../laterite-ags4-xcheck/cases/inputs");
const EXCESS = join(inputs, "excess_fields.ags");
// What `lat read <EXCESS> LOCA --truncate-excess-fields --json` prints.
const HELD = JSON.parse(
  readFileSync(join(inputs, "excess_fields.LOCA.truncated.json"), {
    encoding: "utf8",
  }),
) as Record<string, string>[];

// `lat read`'s sentence, with this surface's spelling of the option.
const REFUSAL =
  'row at line 11 in group "LOCA" has 3 field(s) but "LOCA" declares 2 ' +
  "heading(s) (AGS4 Rules 4/5) — the extra value(s) belong to no heading, so " +
  "this row cannot be read faithfully; the usual cause is a value containing " +
  "a comma that lost its quotes. Re-read with { truncateExcessFields: true } " +
  "to discard them deliberately.";

// The file as it reads truncated: the row without its extra value.
const FITTED = readFileSync(EXCESS, { encoding: "utf8" }).replace(
  ',"Bloggs and Co"',
  "",
);

const dir = mkdtempSync(join(tmpdir(), "lat-excess-"));
afterAll(() => {
  rmSync(dir, { recursive: true, force: true });
});

/** What `run` throws, held to `lat read`'s refusal. */
const refused = async (run: () => unknown): Promise<unknown> => {
  let error: unknown;
  try {
    await run();
  } catch (e) {
    error = e;
  }
  expect(error).toBeInstanceOf(Ags4Error);
  expect((error as Ags4Error).message).toBe(REFUSAL);
  expect((error as Ags4Error).exitCode).toBe(6);
  return error;
};

const rowsOf = (ags: Ags4File, code: string) =>
  ags
    .table(code)
    .toArray()
    .map((row) => ({ ...row.toJSON() }));

describe("a row wider than its headings", () => {
  // Every door the handle reads a group's rows through, and every writer.
  const DOORS: Record<string, (ags: Ags4File) => unknown> = {
    table: (ags) => ags.table("LOCA"),
    "table({ keys })": (ags) => ags.table("LOCA", { keys: true }),
    sql: (ags) => ags.sql("SELECT * FROM LOCA"),
    connection: (ags) => ags.connection,
    at: (ags) => ags.at("LOCA", ["BH01"]).table("LOCA"),
    toDuckdb: (ags) => ags.toDuckdb(join(dir, `${Math.random()}.duckdb`)),
    text: (ags) => ags.text,
    bytes: (ags) => ags.bytes,
    save: (ags) => ags.save(join(dir, "out.ags")),
    toExcel: (ags) => ags.toExcel(),
    "toExcel({ groups })": (ags) =>
      ags.toExcel(undefined, { groups: ["LOCA"] }),
    diff: (ags) => diff(ags, ags),
  };

  it.each(Object.keys(DOORS))("%s refuses it", async (door) => {
    const ags = read(EXCESS);
    try {
      expect(await refused(() => DOORS[door]!(ags))).toBeInstanceOf(Ags4Error);
    } finally {
      ags.close();
    }
  });

  it.each([
    ["read(path)", () => read(EXCESS)],
    ["read(bytes)", () => read(readFileSync(EXCESS))],
    [
      "read({ text })",
      () => read(undefined, { text: readFileSync(EXCESS, "utf8") }),
    ],
  ])("%s opens the file and reads its other groups", async (_, open) => {
    const ags = open();
    try {
      expect(ags.groups).toEqual(["PROJ", "LOCA"]);
      expect(ags.headings("LOCA")).toEqual(["LOCA_ID", "LOCA_REM"]);
      expect(rowsOf(ags, "PROJ")).toEqual([
        { PROJ_ID: "P1", PROJ_NAME: "Demo" },
      ]);
      await refused(() => ags.table("LOCA"));
      // A statement naming only the sound group runs.
      expect(await ags.sql("SELECT PROJ_ID FROM PROJ")).toEqual([
        { PROJ_ID: "P1" },
      ]);
    } finally {
      ags.close();
    }
  });

  it("a handle keeping only the sound group writes it", () => {
    const ags = read(EXCESS, { groups: ["PROJ"] });
    expect(ags.text.startsWith('"GROUP","PROJ"')).toBe(true);
    expect(Buffer.from(ags.toExcel().subarray(0, 2)).toString()).toBe("PK");
  });

  it("truncateExcessFields reads it as lat read does", async () => {
    const ags = read(EXCESS, { truncateExcessFields: true });
    try {
      expect(ags.headings("LOCA")).toEqual(Object.keys(HELD[0]!));
      expect(rowsOf(ags, "LOCA")).toEqual(HELD);
      expect(await ags.sql("SELECT LOCA_ID, LOCA_REM FROM LOCA")).toEqual(HELD);
    } finally {
      ags.close();
    }
  });

  it("a truncated handle writes the row without its extra value", () => {
    const ags = read(EXCESS, { truncateExcessFields: true });
    expect(ags.text).toBe(read(undefined, { text: FITTED }).text);
    const out = ags.save(join(dir, "fitted.ags"));
    expect(readFileSync(out)).toEqual(ags.bytes);
    const back = join(dir, "back.ags");
    const xlsx = join(dir, "fitted.xlsx");
    ags.toExcel(xlsx);
    fromExcel(xlsx, back);
    expect(rowsOf(read(back), "LOCA")).toEqual(HELD);
  });

  describe("toExcel", () => {
    const DOORS: Record<
      string,
      (opts: Parameters<typeof toExcel>[2]) => Uint8Array
    > = {
      "Ags4File.toExcel()": (opts) => read(EXCESS).toExcel(undefined, opts),
      "toExcel(path)": (opts) => toExcel(EXCESS, undefined, opts),
      "toExcel(bytes)": (opts) =>
        toExcel(readFileSync(EXCESS), undefined, opts),
    };

    it.each(Object.keys(DOORS))(
      "%s refuses it unless told to truncate",
      async (door) => {
        await refused(() => DOORS[door]!({}));
        const book = DOORS[door]!({ truncateExcessFields: true });
        expect(Buffer.from(book.subarray(0, 2)).toString()).toBe("PK");
      },
    );

    it("toExcel(path, xlsxPath) refuses it in the handle's words", async () => {
      const out = join(dir, "free.xlsx");
      await refused(() => toExcel(EXCESS, out));
      // The free verb refuses it in a group not asked for too, as `lat` does.
      await refused(() => toExcel(EXCESS, out, { groups: ["PROJ"] }));
      expect(existsSync(out)).toBe(false);
      toExcel(EXCESS, out, { truncateExcessFields: true });
      const back = join(dir, "free-back.ags");
      fromExcel(out, back);
      expect(rowsOf(read(back), "LOCA")).toEqual(HELD);
    });
  });

  it("validate still reports the row and refuses nothing", () => {
    for (const report of [
      validate(EXCESS),
      read(EXCESS).validate().report!,
      read(EXCESS, { truncateExcessFields: true }).validate().report!,
    ]) {
      expect(report.isValid).toBe(false);
      expect(
        report.findings.some(
          (f) => f.rule === "AGS Format Rule 4" && f.line === 11,
        ),
      ).toBe(true);
    }
  });

  it("certify still refuses the file for its findings", () => {
    expect(() =>
      read(EXCESS, { truncateExcessFields: true }).certify(
        join(dir, "x.ags.idx"),
      ),
    ).toThrow(/cannot certify/);
  });

  // The free doors given a path or bytes parsed the file themselves, and
  // compared or merged the row without its extra value (#1416). They refuse it
  // as `read` does, and `truncateExcessFields` does as `read`'s option does.
  const fitted = new TextEncoder().encode(FITTED);
  const excessBytes = readFileSync(EXCESS);
  const FREE: Record<
    string,
    (o: { truncateExcessFields?: boolean }) => unknown
  > = {
    "diff(path)": (o) => diff(EXCESS, EXCESS, o),
    "diff(bytes)": (o) => diff(excessBytes, fitted, o),
    "merge(path)": (o) => merge([EXCESS, EXCESS], o),
    "merge(bytes)": (o) => merge([fitted, excessBytes], o),
  };
  for (const [name, door] of Object.entries(FREE)) {
    it(`free ${name} refuses it unless told to truncate`, async () => {
      await refused(() => door({}));
      expect(() => door({ truncateExcessFields: true })).not.toThrow();
    });
  }

  it("a truncated diff compares the file as a truncated read has it", () => {
    expect(
      diff(EXCESS, fitted, { truncateExcessFields: true }).total_changed,
    ).toBe(0);
  });

  it("the launcher's diff and merge refuse it as the binary does", () => {
    // The binary is the launchers' reference, and its `lat diff` / `lat merge`
    // refuse the row unless told to truncate it (#1423), as the library does.
    const bin = join(pkgDir, "bin.mjs");
    const run = (...args: string[]) =>
      spawnSync("node", [bin, ...args], { encoding: "utf8" });
    const out = join(dir, "merged.ags");
    for (const argv of [
      ["diff", EXCESS, EXCESS],
      ["merge", EXCESS, EXCESS, "--out", out],
    ]) {
      expect(run(...argv).status).toBe(6);
      expect(run(...argv, "--truncate-excess-fields").status).toBe(0);
    }
  });
});
