// laterite-dev#358 — Node Excel I/O. Binds the SAME `laterite-ags4-excel` converter Python's
// to_excel / from_excel use, so AGS4 ↔ XLSX round-trips through Node.
import { mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  FileNotFoundError,
  NotAgs4Error,
  UnsupportedEditionError,
  fromExcel,
  read,
  toExcel,
  validate,
} from "../ts/index";

const AGS =
  [
    '"GROUP","PROJ"',
    '"HEADING","PROJ_ID"',
    '"UNIT",""',
    '"TYPE","ID"',
    '"DATA","P1"',
    '"GROUP","LOCA"',
    '"HEADING","LOCA_ID","LOCA_GL"',
    '"UNIT","","m"',
    '"TYPE","ID","2DP"',
    '"DATA","BH01","10.00"',
    '"DATA","BH02","20.00"',
  ].join("\r\n") + "\r\n";

describe("Excel I/O (laterite-dev#358)", () => {
  it("round-trips AGS4 → xlsx → AGS4", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const ags = join(dir, "in.ags");
    const xlsx = join(dir, "out.xlsx");
    const back = join(dir, "back.ags");
    writeFileSync(ags, AGS);

    const toStats = toExcel(ags, xlsx);
    expect(toStats.sheetsWritten).toBeGreaterThanOrEqual(2); // PROJ + LOCA
    expect(toStats.rowsWritten).toBeGreaterThan(0);

    const fromStats = fromExcel(xlsx, back);
    expect(fromStats.sheetsWritten).toBeGreaterThanOrEqual(2);

    // the round-tripped AGS4 still parses and keeps its groups
    const file = read(back);
    expect(file.groups).toContain("PROJ");
    expect(file.groups).toContain("LOCA");
  });

  it("honours the group order passed to toExcel", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const ags = join(dir, "in.ags");
    writeFileSync(ags, AGS);
    const stats = toExcel(ags, join(dir, "o.xlsx"), {
      groups: ["LOCA", "PROJ"],
    });
    expect(stats.sheetsWritten).toBe(2);
    expect(stats.warnings).toEqual([]);
  });
});

// #391 — bytes ↔ bytes, no filesystem (the door the browser proved).
describe("Excel bytes forms (#391)", () => {
  const agsBytes = Buffer.from(AGS, "utf8");

  it("toExcel(bytes) with no path returns the .xlsx bytes", () => {
    const xlsx = toExcel(agsBytes);
    expect(Buffer.isBuffer(xlsx)).toBe(true);
    expect(xlsx.subarray(0, 2).toString("latin1")).toBe("PK"); // xlsx = zip
    // round-trips back through the bytes door
    const back = fromExcel(xlsx);
    expect(Buffer.isBuffer(back)).toBe(true);
    expect(read(back).groups).toContain("LOCA");
  });

  it("fromExcel(bytes) with a path writes AGS4 and returns stats", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const xlsx = toExcel(agsBytes); // Buffer
    const out = join(dir, "frombytes.ags");
    const stats = fromExcel(xlsx, out);
    expect(stats.sheetsWritten).toBeGreaterThanOrEqual(2);
    expect(read(readFileSync(out)).groups).toContain("PROJ");
  });

  it("Ags4File.toExcel() handle method — path writes, no path returns bytes", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const handle = read(agsBytes);
    // bytes form
    const xlsx = handle.toExcel();
    expect(Buffer.isBuffer(xlsx)).toBe(true);
    // file form
    const out = join(dir, "handle.xlsx");
    const stats = handle.toExcel(out);
    expect(stats.sheetsWritten).toBe(handle.groups.length);
  });

  it("bytes and path forms produce the same workbook groups (cross-form parity)", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const ags = join(dir, "in.ags");
    writeFileSync(ags, AGS);
    const viaPath = toExcel(ags); // path-in → bytes-out
    const viaBytes = toExcel(agsBytes); // bytes-in → bytes-out
    // both are valid workbooks that convert back to the same group set
    expect(read(fromExcel(viaPath)).groups.sort()).toEqual(
      read(fromExcel(viaBytes)).groups.sort(),
    );
  });
});

// A path that is not there. `read()` throws `FileNotFoundError` saying so; the
// Excel doors threw a plain `Error`, in the converter's words ("schema error …
// No such file") or Node's own `ENOENT` (#1296).
describe("an Excel door given a path that cannot be opened", () => {
  const thrownBy = (run: () => unknown): unknown => {
    try {
      run();
    } catch (e) {
      return e;
    }
    throw new Error("expected a throw");
  };

  const DOORS: Record<string, (src: string, out: string) => unknown> = {
    "toExcel(path)": (src) => toExcel(src),
    "toExcel(path, xlsxPath)": (src, out) => toExcel(src, out),
    "toExcel(path, xlsxPath, groups)": (src, out) =>
      toExcel(src, out, { groups: ["PROJ"] }),
    "fromExcel(path)": (src) => fromExcel(src),
    "fromExcel(path, agsPath)": (src, out) => fromExcel(src, out),
  };

  it.each(Object.keys(DOORS))("%s throws what read() throws", (door) => {
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const missing = join(dir, "missing-file");
    const fromRead = thrownBy(() => read(missing)) as FileNotFoundError;
    expect(fromRead).toBeInstanceOf(FileNotFoundError);

    const e = thrownBy(() => DOORS[door]!(missing, join(dir, "out")));
    expect(e).toBeInstanceOf(FileNotFoundError);
    expect((e as FileNotFoundError).name).toBe("FileNotFoundError");
    expect((e as FileNotFoundError).message).toBe(fromRead.message);
    expect((e as FileNotFoundError).message).toBe(`file not found: ${missing}`);
    expect((e as FileNotFoundError).exitCode).toBe(3);
    expect(readdirSync(dir)).toEqual([]);
  });

  it("a directory is refused as read() refuses it, by both doors", () => {
    // Any path read() cannot open, not only a missing one.
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const fromRead = thrownBy(() => read(dir)) as FileNotFoundError;
    for (const door of Object.values(DOORS)) {
      const e = thrownBy(() => door(dir, join(dir, "out")));
      expect(e).toBeInstanceOf(FileNotFoundError);
      expect((e as FileNotFoundError).message).toBe(fromRead.message);
    }
    expect(readdirSync(dir)).toEqual([]);
  });

  // A file that is not AGS4 to read at all: toExcel threw a plain `Error` in
  // the converter's words, where read() throws a typed refusal, exit 4 (#1374).
  it.each([
    ["an empty file", "", NotAgs4Error],
    [
      "AGS3 syntax",
      '"**PROJ"\r\n"*PROJ_ID"\r\n"P1"\r\n',
      UnsupportedEditionError,
    ],
  ] as const)("toExcel refuses %s as read() refuses it", (_what, body, cls) => {
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const src = join(dir, "unreadable.ags");
    writeFileSync(src, body);
    const fromRead = thrownBy(() => read(src)) as Error;
    expect(fromRead).toBeInstanceOf(cls);
    for (const run of [
      () => toExcel(src),
      () => toExcel(src, join(dir, "out.xlsx")),
      () => toExcel(Buffer.from(body)),
    ]) {
      const e = thrownBy(run) as NotAgs4Error;
      expect(e).toBeInstanceOf(cls);
      expect(e.message).toBe(fromRead.message);
      expect(e.exitCode).toBe(4);
    }
    expect(readdirSync(dir)).toEqual(["unreadable.ags"]);
  });

  it("fromExcel keeps the converter's error for a file that is not a workbook", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const junk = join(dir, "junk.xlsx");
    writeFileSync(junk, "not a workbook\n");
    // As bytes too: there is no path to ask `read` about.
    for (const source of [junk, Buffer.from("not a workbook\n")]) {
      for (const out of [undefined, join(dir, "out.ags")]) {
        const e = thrownBy(() => fromExcel(source, out as string)) as Error;
        expect(e).not.toBeInstanceOf(FileNotFoundError);
        expect(e.message).toMatch(/open xlsx/);
      }
    }
    expect(readdirSync(dir)).toEqual(["junk.xlsx"]);
  });
});

// #1394 — import wrote a sheet's columns in the sheet's order, so LOCA_GL ahead
// of LOCA_ID failed Rule 7. `toExcel` keeps a file's column order, so the
// workbook holds this file's.
describe("Excel import writes headings in the order Rule 7 checks (#1394)", () => {
  const OUT_OF_ORDER =
    [
      '"GROUP","PROJ"',
      '"HEADING","PROJ_ID"',
      '"UNIT",""',
      '"TYPE","ID"',
      '"DATA","P1"',
      "",
      '"GROUP","TRAN"',
      '"HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON"',
      '"UNIT","","yyyy-mm-dd","","","","","",""',
      '"TYPE","X","DT","X","X","X","X","X","X"',
      '"DATA","1","2026-12-02","Producer","Draft","4.1.1","Receiver","|","+"',
      "",
      '"GROUP","LOCA"',
      '"HEADING","LOCA_XTRB","LOCA_GL","LOCA_XTRA","LOCA_ID"',
      '"UNIT","","m","",""',
      '"TYPE","X","2DP","X","ID"',
      '"DATA","b1","12.50","a1","BH1"',
      '"DATA","b2","7.25","a2","BH2"',
      "",
      '"GROUP","DICT"',
      '"HEADING","DICT_TYPE","DICT_GRP","DICT_HDNG","DICT_STAT","DICT_DTYP","DICT_DESC","DICT_UNIT"',
      '"UNIT","","","","","","",""',
      '"TYPE","PA","X","X","X","X","X","X"',
      '"DATA","HEADING","LOCA","LOCA_XTRA","OTHER","X","First extra",""',
      '"DATA","HEADING","LOCA","LOCA_XTRB","OTHER","X","Second extra",""',
    ].join("\r\n") + "\r\n";

  it("standard headings in dictionary order, then the DICT's, cells moved with them", () => {
    const xlsx = toExcel(Buffer.from(OUT_OF_ORDER, "utf8"));
    const back = fromExcel(xlsx);
    expect(read(back).headings("LOCA")).toEqual([
      "LOCA_ID",
      "LOCA_GL",
      "LOCA_XTRA",
      "LOCA_XTRB",
    ]);
    const loca = back
      .toString("utf8")
      .split("\r\n\r\n")
      .find((b) => b.startsWith('"GROUP","LOCA"'))!;
    expect(loca.split("\r\n").slice(2)).toEqual([
      '"UNIT","","m","",""',
      '"TYPE","ID","2DP","X","X"',
      '"DATA","BH1","12.50","a1","b1"',
      '"DATA","BH2","7.25","a2","b2"',
    ]);
    // The path door writes the same bytes, and they pass Rule 7.
    const dir = mkdtempSync(join(tmpdir(), "lat-excel-"));
    const out = join(dir, "order.ags");
    fromExcel(xlsx, out);
    expect(readFileSync(out)).toEqual(back);
    expect(validate(out).byRule()).not.toHaveProperty(["AGS Format Rule 7"]);
  });
});
