// A group whose HEADING row names one heading twice (AGS4 Rule 7) is refused,
// the same way by every accessor (#1271), as Python refuses it (#1267).
//
// Such a group cannot be a table: two columns would share a name. It used to
// depend on the door. `table()` handed the two same-named columns back, and
// the engine's own catalog error stopped a subset's `table()` and every
// `sql()` on the file, whichever group the statement named.
//
// The file still opens, its other groups read, and nothing that works on the
// file's text (validate, fix, save) is touched.

import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  type Ags4File,
  Ags4Error,
  fromExcel,
  read,
  toExcel,
} from "../ts/index";

const q = (...cells: string[]) => cells.map((c) => `"${c}"`).join(",");

const TWICE = [
  q("GROUP", "PROJ"),
  q("HEADING", "PROJ_ID", "PROJ_NAME"),
  q("UNIT", "", ""),
  q("TYPE", "ID", "X"),
  q("DATA", "P1", "Demo"),
  "",
  q("GROUP", "LOCA"),
  q("HEADING", "LOCA_ID", "LOCA_ID", "LOCA_FDEP"),
  q("UNIT", "", "", "m"),
  q("TYPE", "ID", "ID", "2DP"),
  q("DATA", "BH01", "BH02", "1.00"),
  "",
  q("GROUP", "TRAN"),
  q("HEADING", "TRAN_ISNO", "PROJ_ID"),
  q("UNIT", "", ""),
  q("TYPE", "X", "ID"),
  q("DATA", "1", "P1"),
  "",
].join("\r\n");

// Python's words, but for the spelling of the fix call.
const REFUSAL =
  "group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it cannot " +
  "be read as a table: two columns would share one name. fix({ risky: true }) " +
  "renames the repeat; the other groups in this file read as usual.";

/** What `run` throws or rejects with. */
const refusal = async (run: () => unknown): Promise<unknown> => {
  try {
    await run();
  } catch (error) {
    return error;
  }
  throw new Error("expected a refusal");
};

// Every door onto the group's rows.
const ACCESSORS: Record<string, (ags: Ags4File, dir: string) => unknown> = {
  "table()": (ags) => ags.table("LOCA"),
  "table({ keys: true })": (ags) => ags.table("LOCA", { keys: true }),
  "sql()": (ags) => ags.sql("SELECT * FROM LOCA"),
  "sql({ arrow: true })": (ags) =>
    ags.sql("SELECT * FROM LOCA", { arrow: true }),
  "sql() in another case": (ags) => ags.sql("select loca_id from loca"),
  "sql() with a schema": (ags) => ags.sql("SELECT * FROM main.LOCA"),
  "sql() joining a sound group": (ags) =>
    ags.sql("SELECT * FROM PROJ JOIN LOCA ON TRUE"),
  "sql() in a subquery": (ags) =>
    ags.sql("SELECT * FROM PROJ WHERE PROJ_ID IN (SELECT LOCA_ID FROM LOCA)"),
  "at()": (ags) => ags.at("LOCA", ["BH01"]),
  "at({ strict: true })": (ags) => ags.at("LOCA", ["BH01"], { strict: true }),
  'at({ by: "_id" })': (ags) => ags.at("LOCA", ["x"], { by: "_id" }),
  "at().table(), no value to check": (ags) => ags.at("LOCA", []).table("LOCA"),
  "another group's at().table()": (ags) => ags.at("PROJ", ["P1"]).table("LOCA"),
  "at().frames()": (ags) => ags.at("LOCA", []).frames(),
  connection: (ags) => ags.connection,
  "toDuckdb()": (ags, dir) => ags.toDuckdb(join(dir, "out.duckdb")),
};

describe("a group that repeats a heading", () => {
  it.each(Object.keys(ACCESSORS))(
    "%s refuses it in the same words",
    async (accessor) => {
      const dir = mkdtempSync(join(tmpdir(), "lat-twice-"));
      try {
        using ags = read(undefined, { text: TWICE });
        const error = await refusal(() => ACCESSORS[accessor]!(ags, dir));
        expect(error).toBeInstanceOf(Ags4Error);
        // Not a subclass, and nothing of the engine's chained behind it.
        expect((error as Ags4Error).name).toBe("Ags4Error");
        expect((error as Ags4Error).cause).toBeUndefined();
        expect((error as Ags4Error).message).toBe(REFUSAL);
        // The class the engine's own read codec gives a duplicate heading.
        expect((error as Ags4Error).exitCode).toBe(6);
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );

  it("opens, and reads its other groups", async () => {
    using ags = read(undefined, { text: TWICE });
    expect(ags.groups).toEqual(["PROJ", "LOCA", "TRAN"]);
    expect(ags.has("LOCA")).toBe(true);
    expect(ags.headings("LOCA")).toEqual(["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]);
    expect(ags.units("LOCA")).toEqual(["", "", "m"]);
    expect(ags.types("LOCA")).toEqual(["ID", "ID", "2DP"]);
    expect(ags.table("PROJ").toArray()[0].toJSON()).toEqual({
      PROJ_ID: "P1",
      PROJ_NAME: "Demo",
    });
    expect(ags.table("PROJ", { keys: true }).numRows).toBe(1);
    const sub = ags.at("PROJ", ["P1"], { strict: true });
    expect(sub.groups).toEqual(["PROJ", "TRAN"]);
    expect(await sub.table("PROJ")).toEqual([
      { PROJ_ID: "P1", PROJ_NAME: "Demo" },
    ]);
    expect(Object.keys(await sub.frames())).toEqual(["PROJ", "TRAN"]);
  });

  it("sql() runs a statement that names only sound groups", async () => {
    using ags = read(undefined, { text: TWICE });
    expect(
      await ags.sql("SELECT * EXCLUDE (_id, _parent_id) FROM PROJ"),
    ).toEqual([{ PROJ_ID: "P1", PROJ_NAME: "Demo" }]);
    expect(
      await ags.sql(
        "SELECT PROJ_NAME, TRAN_ISNO FROM PROJ JOIN TRAN USING (PROJ_ID)",
      ),
    ).toEqual([{ PROJ_NAME: "Demo", TRAN_ISNO: "1" }]);
  });

  it("a refusal does not spoil the handle", async () => {
    using ags = read(undefined, { text: TWICE });
    expect(await refusal(() => ags.sql("SELECT * FROM LOCA"))).toBeInstanceOf(
      Ags4Error,
    );
    expect(await refusal(() => ags.connection)).toBeInstanceOf(Ags4Error);
    expect(await ags.sql("SELECT PROJ_ID FROM PROJ")).toEqual([
      { PROJ_ID: "P1" },
    ]);
    // Refused again, not answered from a table an earlier call left behind.
    expect(await refusal(() => ags.sql("SELECT * FROM LOCA"))).toBeInstanceOf(
      Ags4Error,
    );
  });

  it("sql() leaves the engine's other errors as the engine's", async () => {
    // Only a table the engine lacks because the group was refused is
    // laterite's to explain.
    using ags = read(undefined, { text: TWICE });
    const missing = (await refusal(() =>
      ags.sql("SELECT * FROM NOPE"),
    )) as Error;
    expect(missing).not.toBeInstanceOf(Ags4Error);
    expect(missing.message).toMatch(/Table with name NOPE does not exist/);
    const syntax = (await refusal(() => ags.sql("SELEKT 1"))) as Error;
    expect(syntax).not.toBeInstanceOf(Ags4Error);
    expect(syntax.message).toMatch(/^Parser Error/);
  });

  it("toDuckdb() writes the groups asked for", async () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-twice-"));
    try {
      using ags = read(undefined, { text: TWICE });
      const stats = await ags.toDuckdb(join(dir, "proj.duckdb"), {
        groups: ["PROJ"],
      });
      expect(stats.tables_written).toBe(1);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  // The workbook is written by the engine's read codec, which refused the
  // file in words of its own, as a plain Error, and pointed at a recovery
  // mode toExcel() does not offer (#1286).
  const EXCEL: Record<string, (path: string, dir: string) => unknown> = {
    "Ags4File.toExcel()": () => read(undefined, { text: TWICE }).toExcel(),
    "Ags4File.toExcel(path)": (_, dir) =>
      read(undefined, { text: TWICE }).toExcel(join(dir, "out.xlsx")),
    "Ags4File.toExcel(), the group asked for": () =>
      read(undefined, { text: TWICE }).toExcel(undefined, {
        groups: ["PROJ", "LOCA"],
      }),
    "toExcel(path, xlsxPath), the group asked for": (path, dir) =>
      toExcel(path, join(dir, "out.xlsx"), { groups: ["LOCA"] }),
    "a handle read from a path": (path) => read(path).toExcel(),
    "toExcel(path)": (path) => toExcel(path),
    "toExcel(path, xlsxPath)": (path, dir) =>
      toExcel(path, join(dir, "out.xlsx")),
    "toExcel(bytes)": () => toExcel(Buffer.from(TWICE, "utf8")),
    "toExcel(bytes, xlsxPath)": (_, dir) =>
      toExcel(Buffer.from(TWICE, "utf8"), join(dir, "out.xlsx")),
  };

  it.each(Object.keys(EXCEL))(
    "%s refuses the file in the same words",
    async (door) => {
      const dir = mkdtempSync(join(tmpdir(), "lat-twice-"));
      try {
        const path = join(dir, "twice.ags");
        writeFileSync(path, TWICE);
        const error = await refusal(() => EXCEL[door]!(path, dir));
        expect(error).toBeInstanceOf(Ags4Error);
        expect((error as Ags4Error).name).toBe("Ags4Error");
        expect((error as Ags4Error).cause).toBeUndefined();
        expect((error as Ags4Error).message).toBe(REFUSAL);
        expect((error as Ags4Error).exitCode).toBe(6);
        // Refused before anything is written.
        expect(existsSync(join(dir, "out.xlsx"))).toBe(false);
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );

  // TWICE without the group that repeats a heading.
  const SOUND = TWICE.replace(
    TWICE.slice(
      TWICE.indexOf(q("GROUP", "LOCA")),
      TWICE.indexOf(q("GROUP", "TRAN")),
    ),
    "",
  );

  // Every door that takes `groups`. Each returns the workbook's bytes.
  const GROUPS: Record<
    string,
    (text: string, path: string, dir: string, groups: string[]) => Uint8Array
  > = {
    "Ags4File.toExcel({ groups })": (text, _, __, groups) =>
      read(undefined, { text }).toExcel(undefined, { groups }),
    "Ags4File.toExcel(path, { groups })": (text, _, dir, groups) => {
      read(undefined, { text }).toExcel(join(dir, "out.xlsx"), { groups });
      return readFileSync(join(dir, "out.xlsx"));
    },
    "a handle read from a path": (_, path, __, groups) =>
      read(path).toExcel(undefined, { groups }),
    "toExcel(path, { groups })": (_, path, __, groups) =>
      toExcel(path, undefined, { groups }),
    "toExcel(path, xlsxPath, { groups })": (_, path, dir, groups) => {
      toExcel(path, join(dir, "out.xlsx"), { groups });
      return readFileSync(join(dir, "out.xlsx"));
    },
    "toExcel(bytes, { groups })": (text, _, __, groups) =>
      toExcel(Buffer.from(text, "utf8"), undefined, { groups }),
    "toExcel(bytes, xlsxPath, { groups })": (text, _, dir, groups) => {
      toExcel(Buffer.from(text, "utf8"), join(dir, "out.xlsx"), { groups });
      return readFileSync(join(dir, "out.xlsx"));
    },
  };

  it.each(Object.keys(GROUPS))(
    "%s writes the sound groups asked for",
    (door) => {
      // The group that repeats a heading refused the export whichever groups
      // were asked for (#1296). Left out, it is nothing the export reads.
      const top = mkdtempSync(join(tmpdir(), "lat-twice-"));
      try {
        const workbook = (text: string, name: string): string => {
          const dir = join(top, name);
          mkdirSync(dir);
          const path = join(dir, "in.ags");
          writeFileSync(path, text);
          using back = read(
            fromExcel(GROUPS[door]!(text, path, dir, ["TRAN", "PROJ"])),
          );
          // Exactly the groups asked for, in the order asked for.
          expect(back.groups).toEqual(["TRAN", "PROJ"]);
          return back.text;
        };
        // Cell for cell what they are without the bad group beside them.
        const written = workbook(TWICE, "twice");
        expect(written).toBe(workbook(SOUND, "sound"));
        expect(written).toContain(q("DATA", "P1", "Demo"));
      } finally {
        rmSync(top, { recursive: true, force: true });
      }
    },
  );

  it.each(Object.keys(GROUPS))(
    "%s refuses the group when it is asked for",
    async (door) => {
      const dir = mkdtempSync(join(tmpdir(), "lat-twice-"));
      try {
        const path = join(dir, "twice.ags");
        writeFileSync(path, TWICE);
        const error = await refusal(() =>
          GROUPS[door]!(TWICE, path, dir, ["PROJ", "LOCA"]),
        );
        expect(error).toBeInstanceOf(Ags4Error);
        expect((error as Ags4Error).message).toBe(REFUSAL);
        expect((error as Ags4Error).exitCode).toBe(6);
        expect(existsSync(join(dir, "out.xlsx"))).toBe(false);
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );

  it("toExcel() leaves the converter's other errors as they were", () => {
    // A file read() opens and the converter refuses for another reason: a
    // workbook it cannot write. (A DATA row with more fields than headings
    // was this example until #1308 made it the handle's refusal too.)
    const dir = mkdtempSync(join(tmpdir(), "lat-twice-"));
    try {
      const sound = join(dir, "sound.ags");
      writeFileSync(
        sound,
        [
          q("GROUP", "PROJ"),
          q("HEADING", "PROJ_ID"),
          q("UNIT", ""),
          q("TYPE", "ID"),
          q("DATA", "P1"),
          "",
        ].join("\r\n"),
      );
      let thrown: unknown;
      try {
        toExcel(sound, join(dir, "missing", "never.xlsx"));
      } catch (error) {
        thrown = error;
      }
      expect(thrown).toBeInstanceOf(Error);
      expect(thrown).not.toBeInstanceOf(Ags4Error);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("the risky fix makes the file a workbook", () => {
    using ags = read(undefined, { text: TWICE });
    using fixed = ags.fix({ risky: true });
    expect(fixed.toExcel().subarray(0, 2).toString("latin1")).toBe("PK");
  });

  it("validates and re-emits the file as written", () => {
    using ags = read(undefined, { text: TWICE });
    expect(ags.text).toContain(q("HEADING", "LOCA_ID", "LOCA_ID", "LOCA_FDEP"));
    expect(ags.bytes.toString("utf8")).toBe(ags.text);
    const rule7 = ags
      .validate()
      .report!.findings.filter(
        (f) => f.rule === "AGS Format Rule 7" && f.group === "LOCA",
      );
    expect(rule7).toHaveLength(1);
    expect(rule7[0]!.desc).toContain("LOCA_ID");
  });

  it("the safe fix leaves the repeat, and the risky fix makes it readable", async () => {
    using ags = read(undefined, { text: TWICE });
    using safe = ags.fix();
    expect(safe.headings("LOCA")).toEqual(["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]);
    expect(safe.fixReport!.applied).toEqual([]);

    // What the refusal points the caller at.
    using fixed = ags.fix({ risky: true });
    expect(fixed.fixReport!.applied.map((a) => a.kind)).toEqual([
      "rename_duplicate_heading",
    ]);
    expect(fixed.table("LOCA").toArray()[0].toJSON()).toEqual({
      LOCA_ID: "BH01",
      LOCA_ID_1: "BH02",
      LOCA_FDEP: 1,
    });
    expect(await fixed.sql("SELECT LOCA_ID_1 FROM LOCA")).toEqual([
      { LOCA_ID_1: "BH02" },
    ]);
    expect(
      await fixed.at("LOCA", ["BH01"], { strict: true }).table("LOCA"),
    ).toHaveLength(1);
  });
});
