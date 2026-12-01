// `at()` matches the same rows, and reports the same values not found, in
// Node as in Python.
//
// The rule is stated twice, once per surface (`comparand` in `ts/subset.ts`,
// `_comparand` in laterite-py), because `at()` here is synchronous and cannot
// ask the engine. Two statements can drift, so one table of cases,
// laterite-py's `tests/fixtures/at_cases.json`, is run through both: this file
// is the Node half and laterite-py's `test_at_cases.py` the other.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type Ags4File, read } from "../ts/index";

vi.setConfig({ testTimeout: 60_000 });

interface Case {
  type: string;
  unit?: string;
  cells: string[];
  values?: unknown[];
  rows: number[];
  missing: number[];
}

const TABLE = JSON.parse(
  readFileSync(
    join(__dirname, "../../../packages/laterite/tests/fixtures/at_cases.json"),
    "utf8",
  ),
) as { values: unknown[]; cases: Case[] };

const q = (...cells: string[]) => cells.map((c) => `"${c}"`).join(",");

const keyed = (agsType: string, cells: string[], unit: string): string =>
  [
    q("GROUP", "LOCA"),
    q("HEADING", "LOCA_ID", "LOCA_FDEP"),
    q("UNIT", unit, "m"),
    q("TYPE", agsType, "2DP"),
    ...cells.map((cell, row) => q("DATA", cell, `${row}.00`)),
    "",
  ].join("\r\n");

afterEach(() => {
  vi.restoreAllMocks();
});

/** The rows `at("LOCA", values)` selects, and the warnings it gave. */
async function ask(
  ags: Ags4File,
  values: unknown[],
): Promise<{ rows: number[]; warned: string[] }> {
  const warn = vi.spyOn(process, "emitWarning").mockImplementation(() => {});
  const table = await ags.at("LOCA", values).table("LOCA");
  const warned = warn.mock.calls.map((call) => String(call[0]));
  warn.mockRestore();
  const rows = table
    .map((r) => Math.round(r.LOCA_FDEP as number))
    .sort((a, b) => a - b);
  return { rows, warned };
}

describe("at() answers as the table it shares with Python says", () => {
  it.each(
    TABLE.cases.map((c) => [c.type, JSON.stringify(c.cells), c] as const),
  )("a %s key column holding %s", async (_type, _cells, c) => {
    using ags = read(undefined, {
      text: keyed(c.type, c.cells, c.unit ?? ""),
    });
    const values = c.values ?? TABLE.values;
    const missing: number[] = [];
    for (const [position, value] of values.entries()) {
      const { rows, warned } = await ask(ags, [value]);
      // A value is reported not found exactly when it selects no row.
      expect([position, warned.length > 0]).toEqual([
        position,
        rows.length === 0,
      ]);
      if (warned.length > 0) missing.push(position);
    }
    expect(missing).toEqual(c.missing);
    const { rows, warned } = await ask(ags, values);
    expect(rows).toEqual(c.rows);
    const count = `: ${missing.length} of ${values.length} values matched no row`;
    expect(warned.map((m) => m.includes(count))).toEqual(
      missing.length > 0 ? [true] : [],
    );
  });
});
