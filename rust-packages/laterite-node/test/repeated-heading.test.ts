// A group whose HEADING row names one heading twice (AGS4 Rule 7), as Node
// reads it today. Pinned so the next change to it is a decision: Python
// refuses such a group in its own words on every accessor (#1267), and Node
// does not yet. It has no refusal of its own. `table()` hands the group back
// with two columns of one name, and the engine's own error is what stops
// `sql()` and a subset's `table()`.

import { describe, expect, it } from "vitest";
import { Ags4Error, read } from "../ts/index";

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
].join("\r\n");

// DuckDB's words, not laterite's.
const ENGINE_ERROR = /^Catalog Error: Column with name LOCA_ID already exists/;

const rejection = async (run: () => Promise<unknown>): Promise<Error> => {
  try {
    await run();
  } catch (error) {
    return error as Error;
  }
  throw new Error("expected a rejection");
};

describe("a group that repeats a heading", () => {
  it("opens, and reads its other groups", () => {
    using ags = read(undefined, { text: TWICE });
    expect(ags.groups).toEqual(["PROJ", "LOCA"]);
    expect(ags.headings("LOCA")).toEqual(["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]);
    expect(ags.table("PROJ").toArray()[0].toJSON()).toEqual({
      PROJ_ID: "P1",
      PROJ_NAME: "Demo",
    });
  });

  it("table() hands the group back with two columns of one name", () => {
    using ags = read(undefined, { text: TWICE });
    for (const keys of [false, true]) {
      const table = ags.table("LOCA", { keys });
      expect(table.numRows).toBe(1);
      expect(
        table.schema.fields
          .map((f) => f.name)
          .filter((n) => !n.startsWith("_")),
      ).toEqual(["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]);
    }
  });

  it("sql() fails on the engine's error, whichever group the query names", async () => {
    // Every group is loaded before a statement runs, so a query that names
    // only a sound group meets the same error.
    using ags = read(undefined, { text: TWICE });
    for (const query of ["SELECT * FROM LOCA", "SELECT * FROM PROJ"]) {
      const error = await rejection(() => ags.sql(query));
      expect(error.message).toMatch(ENGINE_ERROR);
      expect(error).not.toBeInstanceOf(Ags4Error);
    }
  });

  it("at() takes the group, and reading it from the subset fails the same way", async () => {
    using ags = read(undefined, { text: TWICE });
    const sub = ags.at("LOCA", ["BH01"], { strict: true });
    expect(sub.groups).toEqual(["LOCA"]);
    const error = await rejection(() => sub.table("LOCA"));
    expect(error.message).toMatch(ENGINE_ERROR);
    expect(error).not.toBeInstanceOf(Ags4Error);
    // A group the subset loads on its own still reads.
    expect(await sub.table("PROJ")).toEqual([
      { PROJ_ID: "P1", PROJ_NAME: "Demo" },
    ]);
  });

  it("validates and re-emits the file as written", () => {
    using ags = read(undefined, { text: TWICE });
    expect(ags.text).toContain(q("HEADING", "LOCA_ID", "LOCA_ID", "LOCA_FDEP"));
    const { findings } = ags.validate().report!;
    expect(
      findings.some(
        (f) => f.rule === "AGS Format Rule 7" && f.group === "LOCA",
      ),
    ).toBe(true);
  });
});
