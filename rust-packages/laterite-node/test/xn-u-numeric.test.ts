// `read(…, { xn, u })` (#1255 part a): columns the TYPE row declares `XN` or
// `U` read as numbers when asked, through the shared typing Python and the
// browser build use. The Node twin of packages/laterite/tests/test_xn_numeric.py
// and test_u_numeric.py.
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Table } from "apache-arrow";
import { describe, expect, it, vi } from "vitest";

import { Ags4Error, read } from "../ts/index";

// sql() stands up DuckDB, as in duckdb-typing.test.ts.
vi.setConfig({ testTimeout: 60_000 });

const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const inputs = resolve(pkgDir, "../laterite-ags4-xcheck/cases/inputs");

// FRAC_FI is XN in the dictionary; LOCA_FDEP is declared U here though the
// dictionary says 2DP; LOCA_REM's TYPE cell is blank.
const AGS =
  '"GROUP","LOCA"\r\n' +
  '"HEADING","LOCA_ID","LOCA_FDEP","LOCA_XN","LOCA_REM"\r\n' +
  '"UNIT","","m","",""\r\n' +
  '"TYPE","ID","U","XN",""\r\n' +
  '"DATA","BH01","12.50","NP","7"\r\n' +
  '"DATA","BH02","1e5","<5","8"\r\n' +
  '"DATA","BH03","inf"," +5 ","9"\r\n';

const column = (t: Table, name: string): unknown[] => [...t.getChild(name)!];
const typeOf = (t: Table, name: string): string =>
  String(t.schema.fields.find((f) => f.name === name)!.type);

describe("read(…, { xn, u })", () => {
  it("keeps XN and U as text by default", () => {
    using ags = read(undefined, { text: AGS });
    const t = ags.table("LOCA");
    expect(typeOf(t, "LOCA_XN")).toBe("Utf8");
    expect(column(t, "LOCA_FDEP")).toEqual(["12.50", "1e5", "inf"]);
    expect(ags.sqlTypes("LOCA")).toEqual([
      "VARCHAR",
      "VARCHAR",
      "VARCHAR",
      "VARCHAR",
    ]);
  });

  it("reads each as a number only under its own option", () => {
    using both = read(undefined, { text: AGS, xn: "numeric", u: "numeric" });
    const t = both.table("LOCA");
    expect(column(t, "LOCA_XN")).toEqual([null, null, 5]);
    // `inf` is not a finite number: null, as a qualifier is.
    expect(column(t, "LOCA_FDEP")).toEqual([12.5, 100000, null]);
    // A blank TYPE cell reads as text whatever the options say.
    expect(typeOf(t, "LOCA_REM")).toBe("Utf8");
    expect(both.sqlTypes("LOCA")).toEqual([
      "VARCHAR",
      "DOUBLE",
      "DOUBLE",
      "VARCHAR",
    ]);

    using onlyXn = read(undefined, { text: AGS, xn: "numeric" });
    expect(typeOf(onlyXn.table("LOCA"), "LOCA_XN")).toBe("Float64");
    expect(typeOf(onlyXn.table("LOCA"), "LOCA_FDEP")).toBe("Utf8");
  });

  it("creates the DuckDB column as DOUBLE", async () => {
    using ags = read(undefined, { text: AGS, xn: "numeric" });
    const rows = await ags.sql(
      "SELECT typeof(any_value(LOCA_XN)) AS t, sum(LOCA_XN) AS s FROM LOCA",
    );
    expect(rows[0]!.t).toBe("DOUBLE");
    expect(rows[0]!.s).toBe(5);
  });

  it("writes each cell back as the source had it", () => {
    using plain = read(undefined, { text: AGS });
    using numeric = read(undefined, { text: AGS, xn: "numeric", u: "numeric" });
    expect(numeric.text).toBe(plain.text);
    expect(numeric.bytes.equals(plain.bytes)).toBe(true);
    expect(numeric.text).toContain('"12.50"');
  });

  it("carries the options to a handle made from this one", () => {
    using ags = read(undefined, { text: AGS, xn: "numeric" });
    using fixed = ags.fix();
    expect(typeOf(fixed.table("LOCA"), "LOCA_XN")).toBe("Float64");
  });

  it("reads the awkward cells as every surface is held to read them", () => {
    // The agreement case: the fixture and held answer Python
    // (test_xn_numeric.py) and the browser build are held to as well.
    const source = readFileSync(join(inputs, "xn_u_awkward.ags"));
    const held = JSON.parse(
      readFileSync(join(inputs, "xn_u_awkward.LOCA.numeric.json"), "utf8"),
    ) as Record<string, unknown>[];
    using ags = read(new Uint8Array(source), { xn: "numeric", u: "numeric" });
    const t = ags.table("LOCA");
    const rows = t
      .toArray()
      .map((r: { toJSON(): Record<string, unknown> }) => r.toJSON());
    // toEqual tells -0 from 0, so the `-0` cell's sign is held too.
    expect(rows).toEqual(held);
    expect(ags.bytes.equals(source)).toBe(true);
  });

  it("refuses a mode it does not know", () => {
    expect(() =>
      // @ts-expect-error a JS caller can pass anything
      read(undefined, { text: AGS, xn: "float" }),
    ).toThrow(Ags4Error);
  });
});
