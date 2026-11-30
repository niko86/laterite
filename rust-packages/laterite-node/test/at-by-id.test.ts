// `at()` never filters silently-nothing, and can key on row identity — the Node
// port of laterite-py's #1093 change. `at(group, values)` filters `{group}_ID`;
// a file in which no group carries that heading used to come back whole, so it
// throws. `{ by: "_id" }` keys on the synthetic identity instead: the group's own
// rows by `_id`, its direct children by `_parent_id`.
//
// A value that is simply absent used to select nothing and say nothing, so a
// mistyped hole ID came back as empty frames (#1246). `at()` now warns naming
// the values no group carrying the key has a row for, and `{ strict: true }`
// throws instead. The same cases as laterite-py's test_at_by_id.py.
import { afterEach, describe, expect, it, vi } from "vitest";
import { Ags4Error, type Ags4File, read } from "../ts/index";
import { Reading } from "../ts/native";

vi.setConfig({ testTimeout: 60_000 });

const q = (...cells: string[]) => cells.map((c) => `"${c}"`).join(",");

// SAMP_ID left blank (it is optional); LLPL, a DICT-declared XSMP and a
// DICT-declared keyless XNKY hang off SAMP; GEOL carries no GEOL_ID and is a
// child of LOCA, not SAMP. The same file as laterite-py's test_at_by_id.py.
const AGS = [
  q("GROUP", "PROJ"),
  q("HEADING", "PROJ_ID"),
  q("UNIT", ""),
  q("TYPE", "ID"),
  q("DATA", "P1"),
  "",
  q("GROUP", "DICT"),
  q(
    "HEADING",
    "DICT_TYPE",
    "DICT_GRP",
    "DICT_HDNG",
    "DICT_STAT",
    "DICT_DTYP",
    "DICT_DESC",
    "DICT_UNIT",
    "DICT_PGRP",
  ),
  q("UNIT", "", "", "", "", "", "", "", ""),
  q("TYPE", "X", "X", "X", "X", "X", "X", "X", "X"),
  q("DATA", "GROUP", "XSMP", "", "", "", "Bespoke sample child", "", "SAMP"),
  q("DATA", "HEADING", "XSMP", "LOCA_ID", "KEY", "ID", "", "", ""),
  q("DATA", "HEADING", "XSMP", "SAMP_TOP", "KEY", "2DP", "", "m", ""),
  q("DATA", "HEADING", "XSMP", "SAMP_REF", "KEY", "X", "", "", ""),
  q("DATA", "HEADING", "XSMP", "SAMP_TYPE", "KEY", "PA", "", "", ""),
  q("DATA", "HEADING", "XSMP", "SAMP_ID", "KEY", "ID", "", "", ""),
  q("DATA", "HEADING", "XSMP", "XSMP_REF", "KEY", "X", "", "", ""),
  q("DATA", "GROUP", "XNKY", "", "", "", "Keyless sample child", "", "SAMP"),
  q("DATA", "HEADING", "XNKY", "XNKY_TXT", "OTHER", "X", "", "", ""),
  "",
  q("GROUP", "LOCA"),
  q("HEADING", "LOCA_ID"),
  q("UNIT", ""),
  q("TYPE", "ID"),
  q("DATA", "BH01"),
  q("DATA", "BH02"),
  "",
  q("GROUP", "GEOL"),
  q("HEADING", "LOCA_ID", "GEOL_TOP", "GEOL_BASE"),
  q("UNIT", "", "m", "m"),
  q("TYPE", "ID", "2DP", "2DP"),
  q("DATA", "BH01", "0.00", "1.00"),
  q("DATA", "BH02", "0.00", "2.00"),
  "",
  q("GROUP", "SAMP"),
  q("HEADING", "LOCA_ID", "SAMP_TOP", "SAMP_REF", "SAMP_TYPE", "SAMP_ID"),
  q("UNIT", "", "m", "", "", ""),
  q("TYPE", "ID", "2DP", "X", "PA", "ID"),
  q("DATA", "BH01", "1.00", "1", "U", ""),
  q("DATA", "BH01", "2.00", "2", "U", ""),
  q("DATA", "BH02", "1.00", "1", "U", ""),
  "",
  q("GROUP", "LLPL"),
  q(
    "HEADING",
    "LOCA_ID",
    "SAMP_TOP",
    "SAMP_REF",
    "SAMP_TYPE",
    "SAMP_ID",
    "SPEC_REF",
    "SPEC_DPTH",
    "LLPL_LL",
  ),
  q("UNIT", "", "m", "", "", "", "", "m", "%"),
  q("TYPE", "ID", "2DP", "X", "PA", "ID", "X", "2DP", "0DP"),
  q("DATA", "BH01", "1.00", "1", "U", "", "A", "1.00", "45"),
  q("DATA", "BH01", "1.00", "1", "U", "", "B", "1.10", "46"),
  q("DATA", "BH01", "2.00", "2", "U", "", "A", "2.00", "47"),
  q("DATA", "BH02", "1.00", "1", "U", "", "A", "1.00", "48"),
  "",
  q("GROUP", "XSMP"),
  q(
    "HEADING",
    "LOCA_ID",
    "SAMP_TOP",
    "SAMP_REF",
    "SAMP_TYPE",
    "SAMP_ID",
    "XSMP_REF",
  ),
  q("UNIT", "", "m", "", "", "", ""),
  q("TYPE", "ID", "2DP", "X", "PA", "ID", "X"),
  q("DATA", "BH01", "1.00", "1", "U", "", "x1"),
  q("DATA", "BH02", "1.00", "1", "U", "", "x2"),
  "",
  q("GROUP", "XNKY"),
  q("HEADING", "XNKY_TXT"),
  q("UNIT", ""),
  q("TYPE", "X"),
  q("DATA", "no identity"),
  "",
].join("\r\n");

async function idOf(
  ags: Ags4File,
  group: string,
  where: string,
): Promise<string> {
  const rows = await ags.sql(`SELECT _id FROM ${group} WHERE ${where}`);
  expect(rows).toHaveLength(1);
  return rows[0]!._id as string;
}

const sampId = (ags: Ags4File, loca: string, top: number) =>
  idOf(ags, "SAMP", `LOCA_ID = '${loca}' AND SAMP_TOP = ${top}`);

// The SAMP group of `AGS`, to cut out for a file whose LLPL has no parent group.
const SAMP_BLOCK = AGS.slice(
  AGS.indexOf(q("GROUP", "SAMP")),
  AGS.indexOf(q("GROUP", "LLPL")),
);

// BH03 is in SAMP and LLPL but not LOCA, and the LLPL row at BH02 2.00 has no
// SAMP row above it: both are found only in a child of the group named.
const ORPHANS = [
  q("GROUP", "LOCA"),
  q("HEADING", "LOCA_ID"),
  q("UNIT", ""),
  q("TYPE", "ID"),
  q("DATA", "BH01"),
  q("DATA", "BH02"),
  "",
  q("GROUP", "SAMP"),
  q("HEADING", "LOCA_ID", "SAMP_TOP", "SAMP_REF", "SAMP_TYPE", "SAMP_ID"),
  q("UNIT", "", "m", "", "", ""),
  q("TYPE", "ID", "2DP", "X", "PA", "ID"),
  q("DATA", "BH01", "1.00", "1", "U", ""),
  q("DATA", "BH03", "1.00", "1", "U", ""),
  "",
  q("GROUP", "LLPL"),
  q(
    "HEADING",
    "LOCA_ID",
    "SAMP_TOP",
    "SAMP_REF",
    "SAMP_TYPE",
    "SAMP_ID",
    "SPEC_REF",
    "SPEC_DPTH",
    "LLPL_LL",
  ),
  q("UNIT", "", "m", "", "", "", "", "m", "%"),
  q("TYPE", "ID", "2DP", "X", "PA", "ID", "X", "2DP", "0DP"),
  q("DATA", "BH01", "1.00", "1", "U", "", "A", "1.00", "45"),
  q("DATA", "BH02", "2.00", "2", "U", "", "A", "2.00", "47"),
  "",
].join("\r\n");

/** The messages a spied `process.emitWarning` was called with, in order. */
const warned = (spy: { mock: { calls: unknown[][] } }): string[] =>
  spy.mock.calls.map((call) => String(call[0]));

const spyOnWarnings = () =>
  vi.spyOn(process, "emitWarning").mockImplementation(() => {});

afterEach(() => {
  vi.restoreAllMocks();
});

describe("at() — the default by: {group}_ID", () => {
  it("throws on a heading no group carries", () => {
    using ags = read(undefined, { text: AGS });
    expect(() => ags.at("GEOL", ["anything"])).toThrow(Ags4Error);
    expect(() => ags.at("GEOL", ["anything"])).toThrow(/GEOL_ID/);
  });

  it("throws on a heading unknown to the dictionary", () => {
    using ags = read(undefined, { text: AGS });
    expect(() => ags.at("NOPE", ["x"])).toThrow(/NOPE_ID/);
  });

  it("throws from a chain too", () => {
    using ags = read(undefined, { text: AGS });
    expect(() => ags.at("LOCA", ["BH01"]).at("GEOL", ["x"])).toThrow(/GEOL_ID/);
  });

  it("still filters on a heading some group carries", async () => {
    using ags = read(undefined, { text: AGS });
    const warn = vi.spyOn(process, "emitWarning").mockImplementation(() => {});
    const sub = ags.at("SAMP", ["S1"]); // SAMP_ID present (blank): matches nothing
    expect(warned(warn)).toEqual([expect.stringContaining('"S1"')]);
    expect(await sub.table("SAMP")).toEqual([]);
    expect(await sub.table("LLPL")).toEqual([]);
  });

  it("warns on a null value, toward by: _id", () => {
    using ags = read(undefined, { text: AGS });
    const warn = vi.spyOn(process, "emitWarning").mockImplementation(() => {});
    ags.at("SAMP", [null]);
    ags.at("LOCA", ["BH01"]).at("SAMP", [undefined]);
    expect(warn).toHaveBeenCalledTimes(2);
    expect(String(warn.mock.calls[0]![0])).toMatch(/by: "_id"/);
  });

  it("does not warn without a null value, or under by: _id", () => {
    using ags = read(undefined, { text: AGS });
    const warn = vi.spyOn(process, "emitWarning").mockImplementation(() => {});
    ags.at("LOCA", ["BH01"]);
    ags.at("SAMP", [null], { by: "_id" });
    expect(warn).not.toHaveBeenCalled();
  });

  it("passes unreached groups through when only heading filters are present", async () => {
    using ags = read(undefined, { text: AGS });
    expect(await ags.at("LOCA", ["BH01"]).table("PROJ")).toHaveLength(1);
  });
});

describe("at(…, { by: '_id' }) — the group's rows, then its direct children", () => {
  it("keeps the rows and their direct children", async () => {
    using ags = read(undefined, { text: AGS });
    const sub = ags.at("SAMP", [await sampId(ags, "BH01", 1)], { by: "_id" });
    const samp = await sub.table("SAMP");
    expect(samp.map((r) => [r.LOCA_ID, r.SAMP_TOP])).toEqual([["BH01", 1]]);
    expect((await sub.table("LLPL")).map((r) => r.SPEC_REF)).toEqual([
      "A",
      "B",
    ]);
  });

  it("reaches a DICT-declared child", async () => {
    using ags = read(undefined, { text: AGS });
    const sub = ags.at("SAMP", [await sampId(ags, "BH01", 1)], { by: "_id" });
    expect((await sub.table("XSMP")).map((r) => r.XSMP_REF)).toEqual(["x1"]);
  });

  it("lists the group and its keyed direct children", async () => {
    using ags = read(undefined, { text: AGS });
    const sub = ags.at("SAMP", [await sampId(ags, "BH01", 1)], { by: "_id" });
    expect(sub.groups).toEqual(["SAMP", "LLPL", "XSMP"]);
    expect(Object.keys(await sub.frames())).toEqual(["SAMP", "LLPL", "XSMP"]);
  });

  it("gives a keyless child, asked for by name, no rows", async () => {
    using ags = read(undefined, { text: AGS });
    const sub = ags.at("SAMP", [await sampId(ags, "BH01", 1)], { by: "_id" });
    expect(await sub.table("XNKY")).toEqual([]);
  });

  it("throws on a group no filter reaches", async () => {
    // LOCA is SAMP's parent, GEOL its sibling: either handed back whole would
    // mix every borehole into "the rows at this sample".
    using ags = read(undefined, { text: AGS });
    const sub = ags.at("SAMP", [await sampId(ags, "BH01", 1)], { by: "_id" });
    await expect(sub.table("LOCA")).rejects.toThrow(/LOCA/);
    await expect(sub.table("GEOL")).rejects.toThrow(/GEOL/);
  });

  it("does not reach grandchildren through the parent", async () => {
    using ags = read(undefined, { text: AGS });
    const bh01 = await idOf(ags, "LOCA", "LOCA_ID = 'BH01'");
    const sub = ags.at("LOCA", [bh01], { by: "_id" });
    expect(sub.groups).toEqual(["LOCA", "GEOL", "SAMP"]);
    expect(await sub.table("SAMP")).toHaveLength(2);
    await expect(sub.table("LLPL")).rejects.toThrow(/LLPL/);
  });

  it("chains with a heading filter", async () => {
    using ags = read(undefined, { text: AGS });
    const ids = [await sampId(ags, "BH01", 1), await sampId(ags, "BH02", 1)];
    const sub = ags.at("SAMP", ids, { by: "_id" }).at("LOCA", ["BH02"]);
    expect((await sub.table("LLPL")).map((r) => Number(r.LLPL_LL))).toEqual([
      48,
    ]);
    expect((await sub.table("LOCA")).map((r) => r.LOCA_ID)).toEqual(["BH02"]);
  });

  it("with a heading filter, reaches what either reaches", async () => {
    using ags = read(undefined, { text: AGS });
    const sub = ags
      .at("LOCA", ["BH01"])
      .at("SAMP", [await sampId(ags, "BH01", 1)], { by: "_id" });
    expect(await sub.table("GEOL")).toHaveLength(1);
    await expect(sub.table("PROJ")).rejects.toThrow(/PROJ/);
  });

  it("matches nothing on an empty value list", async () => {
    using ags = read(undefined, { text: AGS });
    const sub = ags.at("SAMP", [], { by: "_id" });
    expect(await sub.table("SAMP")).toEqual([]);
    expect(await sub.table("LLPL")).toEqual([]);
  });

  it("throws when neither the group nor a direct child is in the file", () => {
    using ags = read(undefined, { text: AGS });
    expect(() => ags.at("NOPE", ["x"], { by: "_id" })).toThrow(/NOPE/);
  });

  it("throws on an unknown by", () => {
    using ags = read(undefined, { text: AGS });
    // @ts-expect-error — an unknown `by` is a type error AND a runtime throw
    expect(() => ags.at("SAMP", ["x"], { by: "SAMP_REF" })).toThrow(/by/);
  });
});

describe("at() — a value no group carrying the key has a row for (#1246)", () => {
  it("warns naming the value, and keeps the rest", async () => {
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    const sub = ags.at("LOCA", ["BH01", "BH99"]);
    expect(warned(warn)).toEqual([
      'at("LOCA", …): 1 of 2 values matched no row in any group carrying ' +
        'LOCA_ID: "BH99"',
    ]);
    expect((await sub.table("LOCA")).map((r) => r.LOCA_ID)).toEqual(["BH01"]);
    expect(await sub.table("SAMP")).toHaveLength(2);
  });

  it("throws under strict, naming the value", () => {
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    const strict = () => ags.at("LOCA", ["BH01", "BH99"], { strict: true });
    expect(strict).toThrow(Ags4Error);
    expect(strict).toThrow(/"BH99"/);
    expect(warn).not.toHaveBeenCalled();
  });

  it("throws under strict from a chain too", () => {
    using ags = read(undefined, { text: AGS });
    const sub = ags.at("LOCA", ["BH01"]);
    expect(() => sub.at("LOCA", ["BH99"], { strict: true })).toThrow(/"BH99"/);
  });

  it("says under strict what the warning says", () => {
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    ags.at("LOCA", ["BH01", "BH99"]);
    expect(() => ags.at("LOCA", ["BH01", "BH99"], { strict: true })).toThrow(
      new Ags4Error(warned(warn)[0]!),
    );
  });

  it("does not warn for a value only a child group carries", async () => {
    // The group named picks the key column; every group carrying it is
    // filtered, so a hole LOCA lacks and SAMP has still selects rows.
    using ags = read(undefined, { text: ORPHANS });
    const warn = spyOnWarnings();
    const sub = ags.at("LOCA", ["BH03"], { strict: true });
    expect(await sub.table("LOCA")).toEqual([]);
    expect((await sub.table("SAMP")).map((r) => r.LOCA_ID)).toEqual(["BH03"]);
    expect(warn).not.toHaveBeenCalled();
  });

  it("does not warn when every value is found", () => {
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    ags.at("LOCA", ["BH01", "BH02"]);
    ags.at("LOCA", ["BH01", "BH02"], { strict: true });
    expect(warn).not.toHaveBeenCalled();
  });

  it("does not warn on an empty selection", () => {
    // Documented as matching nothing: a deliberate "select nothing".
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    ags.at("LOCA", [], { strict: true });
    ags.at("SAMP", [], { by: "_id", strict: true });
    expect(warn).not.toHaveBeenCalled();
  });

  it("checks a chained call against the file, not the filtered result", async () => {
    // BH02 is in the file; that the first filter already dropped it is not a
    // value "not found".
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    const sub = ags.at("LOCA", ["BH01"]).at("LOCA", ["BH02"], { strict: true });
    expect(await sub.table("LOCA")).toEqual([]);
    expect(warn).not.toHaveBeenCalled();
  });

  it("reports a chained call's own values", () => {
    using ags = read(undefined, { text: AGS });
    const sub = ags.at("LOCA", ["BH01"]);
    const warn = spyOnWarnings();
    sub.at("LOCA", ["BH02", "BH99"]);
    expect(warned(warn)).toEqual([expect.stringMatching(/1 of 2 .*"BH99"$/)]);
  });

  it("names a repeated value once", () => {
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    ags.at("LOCA", ["BH99", "BH01", "BH99"]);
    const [message] = warned(warn);
    expect(message).toMatch(/1 of 2/);
    expect(message!.match(/"BH99"/g)).toHaveLength(1);
  });

  it("caps the values it names and counts the rest", () => {
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    const missing = Array.from(
      { length: 15 },
      (_, i) => `X${String(i).padStart(2, "0")}`,
    );
    ags.at("LOCA", ["BH01", ...missing]);
    const [message] = warned(warn);
    expect(message).toMatch(/15 of 16/);
    expect(message).toContain('"X00"');
    expect(message).toContain('"X09"');
    expect(message).not.toContain('"X10"');
    expect(message).toMatch(/, and 5 more$/);
  });

  it("does not find a value of another type", () => {
    // LOCA_ID reads as text, so no row can equal a number.
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    ags.at("LOCA", ["BH01", 5]);
    expect(warned(warn)).toEqual([
      expect.stringMatching(/1 of 2 values.*: 5$/),
    ]);
  });

  it("does not throw under strict for a null, and names only the rest", () => {
    // The null warning already says it matches no row; naming it again as a
    // value not found would be the same news twice.
    using ags = read(undefined, { text: AGS });
    const warn = spyOnWarnings();
    ags.at("LOCA", [null], { strict: true });
    ags.at("LOCA", [undefined], { strict: true });
    ags.at("SAMP", [null], { by: "_id", strict: true });
    expect(warned(warn).every((m) => m.startsWith("a null in"))).toBe(true);
    expect(() => ags.at("LOCA", [null, "BH99"], { strict: true })).toThrow(
      /1 of 1 values.*: "BH99"$/,
    );
  });

  it("checks a group that repeats the key heading on the first of the two", () => {
    // `at()` took such a file before the check existed, so the check must
    // not be what stops it. Nothing of laterite's refuses the group later
    // either: see repeated-heading.test.ts for what reading it does.
    const twice = [
      q("GROUP", "LOCA"),
      q("HEADING", "LOCA_ID", "LOCA_ID"),
      q("UNIT", "", ""),
      q("TYPE", "ID", "ID"),
      q("DATA", "BH01", "BH02"),
      "",
    ].join("\r\n");
    using ags = read(undefined, { text: twice });
    const warn = spyOnWarnings();
    ags.at("LOCA", ["BH01"], { strict: true });
    expect(warn).not.toHaveBeenCalled();
    expect(() => ags.at("LOCA", ["BH02"], { strict: true })).toThrow(/"BH02"/);
  });

  it("reads only the group named when it holds every value", () => {
    // The check is the one read `at()` forces, so it stops at the first group
    // that settles it and skips the row-identity pass.
    using ags = read(undefined, { text: AGS });
    const built = vi.spyOn(Reading.prototype, "tableIpc");
    ags.at("LOCA", ["BH01", "BH02"]);
    expect(built.mock.calls).toEqual([["LOCA", false, false]]);
  });

  it("reads on through the groups carrying the key for a missing value", () => {
    using ags = read(undefined, { text: AGS });
    spyOnWarnings();
    const built = vi.spyOn(Reading.prototype, "tableIpc");
    ags.at("LOCA", ["BH99"]);
    expect(built.mock.calls).toEqual(
      ["LOCA", "GEOL", "SAMP", "LLPL", "XSMP"].map((g) => [g, false, false]),
    );
  });
});

describe("at(…, { by: '_id' }) — the same check on row identity", () => {
  it("warns naming the value, and keeps the rest", async () => {
    using ags = read(undefined, { text: AGS });
    const sid = await sampId(ags, "BH01", 1);
    const warn = spyOnWarnings();
    const sub = ags.at("SAMP", [sid, "not-an-id"], { by: "_id" });
    expect(warned(warn)).toEqual([
      'at("SAMP", …, { by: "_id" }): 1 of 2 values matched no row of SAMP or ' +
        'of a direct child of it: "not-an-id"',
    ]);
    expect(await sub.table("SAMP")).toHaveLength(1);
    expect(await sub.table("LLPL")).toHaveLength(2);
  });

  it("throws under strict, naming the value", async () => {
    using ags = read(undefined, { text: AGS });
    const sid = await sampId(ags, "BH01", 1);
    expect(() =>
      ags.at("SAMP", [sid, "not-an-id"], { by: "_id", strict: true }),
    ).toThrow(/"not-an-id"/);
  });

  it("does not warn when every value is found", async () => {
    using ags = read(undefined, { text: AGS });
    const ids = [await sampId(ags, "BH01", 1), await sampId(ags, "BH02", 1)];
    const warn = spyOnWarnings();
    ags.at("SAMP", ids, { by: "_id", strict: true });
    expect(warn).not.toHaveBeenCalled();
  });

  it("does not warn for a value only a child points at", async () => {
    // The LLPL row at BH02 2.00 has no SAMP row, so its `_parent_id` is no
    // SAMP `_id` — and the filter still keeps that LLPL row.
    using ags = read(undefined, { text: ORPHANS });
    const rows = await ags.sql(
      "SELECT _parent_id FROM LLPL WHERE LOCA_ID = 'BH02'",
    );
    const warn = spyOnWarnings();
    const sub = ags.at("SAMP", [rows[0]!._parent_id], {
      by: "_id",
      strict: true,
    });
    expect(await sub.table("SAMP")).toEqual([]);
    expect((await sub.table("LLPL")).map((r) => r.LOCA_ID)).toEqual(["BH02"]);
    expect(warn).not.toHaveBeenCalled();
  });

  it("finds a value in a child whose parent group is not in the file", async () => {
    using whole = read(undefined, { text: AGS });
    const sid = await sampId(whole, "BH01", 1);
    using ags = read(undefined, { text: AGS.replace(SAMP_BLOCK, "") });
    expect(ags.has("SAMP")).toBe(false);
    const warn = spyOnWarnings();
    const sub = ags.at("SAMP", [sid], { by: "_id", strict: true });
    expect(await sub.table("LLPL")).toHaveLength(2);
    expect(warn).not.toHaveBeenCalled();
  });

  it("reuses a table the handle already holds", () => {
    using ags = read(undefined, { text: AGS });
    ags.table("LOCA");
    const built = vi.spyOn(Reading.prototype, "tableIpc");
    ags.at("LOCA", ["BH01"], { strict: true });
    expect(built).not.toHaveBeenCalled();
  });

  it("checks a chained call against the file, not the filtered result", async () => {
    using ags = read(undefined, { text: AGS });
    const bh02 = await sampId(ags, "BH02", 1);
    const warn = spyOnWarnings();
    const sub = ags
      .at("LOCA", ["BH01"])
      .at("SAMP", [bh02], { by: "_id", strict: true });
    expect(await sub.table("SAMP")).toEqual([]);
    expect(warn).not.toHaveBeenCalled();
  });
});
