// `read` and `toExcel` take the read recoveries `lat read` has (#1308).
//
// `lat read --recover-duplicate-headings` reads a group whose HEADING row
// names one heading twice with the repeats suffixed `__2`, `__3`, ….
// `read(…, { recoverDuplicateHeadings })` must name and fill the columns as the
// Rust binary does, so it is held to that binary's output for one synthetic
// file; `laterite-cli`'s `the_recovered_read_is_the_one_the_libraries_are_held_to`
// holds the file to the binary. `groups` keeps only the groups named, as the
// Rust crate's `Read::only`.
//
// Without the options nothing changes: repeated-heading.test.ts is the refusal
// they leave as it was.

import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { Ags4Error, read, toExcel } from "../ts/index";

const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const inputs = resolve(pkgDir, "../laterite-ags4-xcheck/cases/inputs");
const THRICE = join(inputs, "repeated_heading_thrice.ags");
// What `lat read <THRICE> LOCA --recover-duplicate-headings --json` prints.
const HELD = JSON.parse(
  readFileSync(join(inputs, "repeated_heading_thrice.LOCA.recovered.json"), {
    encoding: "utf8",
  }),
) as Record<string, string>[];

const TAKEN = readFileSync(THRICE, { encoding: "utf8" }).replace(
  "LOCA_STAT",
  "LOCA_REM__2",
);

const REFUSAL = /^group 'LOCA' repeats the heading 'LOCA_REM' \(AGS4 Rule 7\)/;
const SUFFIX_TAKEN =
  "group 'LOCA' cannot be read as a table even with recoverDuplicateHeadings: " +
  "the name it gives a repeated heading, 'LOCA_REM__2', is already a heading " +
  "of the group (AGS4 Rule 7). fix({ risky: true }) renames the repeat; the " +
  "other groups in this file read as usual.";

const thrown = (run: () => unknown): Ags4Error => {
  try {
    run();
  } catch (error) {
    expect(error).toBeInstanceOf(Ags4Error);
    return error as Ags4Error;
  }
  throw new Error("expected a refusal");
};

describe("read({ recoverDuplicateHeadings })", () => {
  it("is what lat read prints", () => {
    const ags = read(THRICE, { recoverDuplicateHeadings: true });
    // The names, in the binary's order.
    expect(ags.headings("LOCA")).toEqual(Object.keys(HELD[0]!));
    // Every cell under its heading. The columns are all text, so the typed
    // table's values are the binary's strings.
    const rows = ags
      .table("LOCA")
      .toArray()
      .map((row) => ({ ...row.toJSON() }));
    expect(rows).toEqual(HELD);
    for (const row of rows)
      expect(Object.keys(row)).toEqual(Object.keys(HELD[0]!));
  });

  it("reaches the keyed table and sql()", async () => {
    const ags = read(THRICE, { recoverDuplicateHeadings: true });
    try {
      const names = ags.headings("LOCA");
      expect(
        ags
          .table("LOCA", { keys: true })
          .schema.fields.map((f) => f.name)
          .slice(2),
      ).toEqual(names);
      const rows = await ags.sql("SELECT * FROM LOCA ORDER BY LOCA_ID");
      expect(Object.keys(rows[0]!).slice(2)).toEqual(names);
    } finally {
      ags.close();
    }
  });

  it("leaves the file itself as it is", () => {
    const ags = read(THRICE, { recoverDuplicateHeadings: true });
    expect(ags.text).toContain('"LOCA_REM","LOCA_REM"');
    const rules = ags.validate().report!.findings.map((f) => f.rule);
    expect(rules).toContain("AGS Format Rule 7");
  });

  it("refuses a group it cannot name apart, without offering itself", () => {
    const ags = read(undefined, {
      text: TAKEN,
      recoverDuplicateHeadings: true,
    });
    const error = thrown(() => ags.table("LOCA"));
    expect(error.message).toBe(SUFFIX_TAKEN);
    expect(error.exitCode).toBe(6);
    expect(ags.headings("LOCA").filter((h) => h === "LOCA_REM")).toHaveLength(
      3,
    );
    expect(ags.table("PROJ").numRows).toBe(1);
    expect(
      thrown(() => read(undefined, { text: TAKEN }).table("LOCA")).message,
    ).toMatch(REFUSAL);
  });
});

describe("read({ groups })", () => {
  it("keeps the groups named", () => {
    const ags = read(THRICE, {
      groups: ["LOCA", "ZZZZ"],
      recoverDuplicateHeadings: true,
    });
    expect(ags.groups).toEqual(["LOCA"]);
    expect(ags.has("PROJ")).toBe(false);
    expect(ags.text.startsWith('"GROUP","LOCA"')).toBe(true);
    expect(ags.text).not.toContain('"GROUP","PROJ"');
    // Judged as the whole source, not as the groups kept.
    expect(ags.validate().report!.findings).toEqual(
      read(THRICE).validate().report!.findings,
    );
  });

  it("a group left out does not stop the ones named", async () => {
    const ags = read(THRICE, { groups: ["PROJ"] });
    try {
      expect(await ags.sql("SELECT PROJ_ID FROM PROJ")).toEqual([
        { PROJ_ID: "P1" },
      ]);
      expect(ags._refusal()).toBeUndefined();
    } finally {
      ags.close();
    }
  });
});

describe("toExcel recovery options", () => {
  const DOORS: Record<
    string,
    (opts: Parameters<typeof toExcel>[2]) => Uint8Array
  > = {
    "Ags4File.toExcel()": (opts) => read(THRICE).toExcel(undefined, opts),
    "toExcel(path)": (opts) => toExcel(THRICE, undefined, opts),
    "toExcel(bytes)": (opts) => toExcel(readFileSync(THRICE), undefined, opts),
  };

  it.each(Object.keys(DOORS))("%s takes recoverDuplicateHeadings", (door) => {
    const book = DOORS[door]!({ recoverDuplicateHeadings: true });
    expect(Buffer.from(book.subarray(0, 2)).toString()).toBe("PK");
    expect(thrown(() => DOORS[door]!({})).message).toMatch(REFUSAL);
  });

  it("toExcel(path, xlsxPath) passes both options through", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-recovery-"));
    try {
      const out = join(dir, "out.xlsx");
      const stats = toExcel(THRICE, out, { recoverDuplicateHeadings: true });
      expect(stats.sheetsWritten).toBe(2);
      expect(existsSync(out)).toBe(true);

      const wide = join(dir, "wide.ags");
      writeFileSync(
        wide,
        '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n' +
          '"DATA","P1","extra"\r\n',
      );
      // The file's own bytes reach the converter, so the extra field is there
      // to refuse, whichever other option is given.
      expect(() =>
        toExcel(wide, join(dir, "wide.xlsx"), {
          recoverDuplicateHeadings: true,
        }),
      ).toThrow(/belong to no heading/);
      expect(existsSync(join(dir, "wide.xlsx"))).toBe(false);
      toExcel(wide, join(dir, "wide.xlsx"), { truncateExcessFields: true });
      expect(existsSync(join(dir, "wide.xlsx"))).toBe(true);

      const taken = join(dir, "taken.ags");
      writeFileSync(taken, TAKEN);
      expect(
        thrown(() =>
          toExcel(taken, join(dir, "taken.xlsx"), {
            recoverDuplicateHeadings: true,
          }),
        ).message,
      ).toBe(SUFFIX_TAKEN);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
