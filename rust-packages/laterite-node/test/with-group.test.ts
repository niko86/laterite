// Ags4File.withGroup (#1244): replace one group, keep every other byte. The
// Node twin of packages/laterite/tests/test_with_group.py.
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { Ags4Error, read } from "../ts/index";

const ags = (...groups: string[][]): string =>
  `${groups.map((g) => g.join("\r\n")).join("\r\n\r\n")}\r\n`;

const PROJ = [
  '"GROUP","PROJ"',
  '"HEADING","PROJ_ID"',
  '"UNIT",""',
  '"TYPE","ID"',
  '"DATA","P1"',
];
const TRAN = [
  '"GROUP","TRAN"',
  '"HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON"',
  '"UNIT","","yyyy-mm-dd","","","","","",""',
  '"TYPE","X","DT","X","X","X","X","X","X"',
  '"DATA","1","2026-06-24","Producer","Draft","4.1.1","Recipient","|","+"',
];
const UNIT = [
  '"GROUP","UNIT"',
  '"HEADING","UNIT_UNIT","UNIT_DESC"',
  '"UNIT","",""',
  '"TYPE","X","X"',
  '"DATA","m","metres"',
  '"DATA","yyyy-mm-dd","date"',
];
const TYPE = [
  '"GROUP","TYPE"',
  '"HEADING","TYPE_TYPE","TYPE_DESC"',
  '"UNIT","",""',
  '"TYPE","X","X"',
  '"DATA","ID","Unique id"',
  '"DATA","X","Text"',
  '"DATA","PA","Abbreviation"',
  '"DATA","0DP","0 dp"',
  '"DATA","1DP","1 dp"',
  '"DATA","2DP","2 dp"',
  '"DATA","DT","Date"',
];
const ABBR = [
  '"GROUP","ABBR"',
  '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
  '"UNIT","","",""',
  '"TYPE","X","X","X"',
  '"DATA","LOCA_TYPE","CP","Cable percussion"',
];
// LOCA_GL second: the Rule 7 finding a re-emit would clear and a copy keeps.
const LOCA_OUT_OF_ORDER = [
  '"GROUP","LOCA"',
  '"HEADING","LOCA_ID","LOCA_GL","LOCA_TYPE"',
  '"UNIT","","m",""',
  '"TYPE","ID","1DP","PA"',
  '"DATA","BH01","23.7","CP"',
];
const LOCA = [
  '"GROUP","LOCA"',
  '"HEADING","LOCA_ID","LOCA_TYPE","LOCA_GL"',
  '"UNIT","","","m"',
  '"TYPE","ID","PA","1DP"',
  '"DATA","BH01","CP","23.7"',
];
// ISPT_NPEN's UNIT is blank: the build door fills it with `mm`.
const ISPT = [
  '"GROUP","ISPT"',
  '"HEADING","LOCA_ID","ISPT_TOP","ISPT_NPEN"',
  '"UNIT","","m",""',
  '"TYPE","ID","2DP","0DP"',
  '"DATA","BH01","1.50","300"',
];
const CLEAN = ags(PROJ, TRAN, UNIT, TYPE, ABBR, LOCA, ISPT);

const section = (text: string, group: string): string => {
  const start = text.indexOf(`"GROUP","${group}"`);
  const end = text.indexOf('"GROUP"', start + 1);
  return text.slice(start, end < 0 ? undefined : end);
};
const rules = (f: ReturnType<typeof read>): string[] =>
  Object.keys(f.validate().report?.byRule() ?? {});

describe("Ags4File.withGroup", () => {
  it("copies the untouched groups as the source has them", () => {
    const src = read(undefined, {
      text: ags(PROJ, TRAN, UNIT, TYPE, ABBR, LOCA_OUT_OF_ORDER, ISPT),
    });
    const edited = src.withGroup("ISPT", [
      { LOCA_ID: "BH01", ISPT_TOP: 1.5, ISPT_NPEN: 301 },
    ]);
    for (const g of src.groups.filter((code) => code !== "ISPT")) {
      expect(section(edited.text, g)).toBe(section(src.text, g));
    }
    expect(edited.headings("LOCA")).toEqual([
      "LOCA_ID",
      "LOCA_GL",
      "LOCA_TYPE",
    ]);
    expect(rules(edited)).toContain("AGS Format Rule 7");
  });

  it("writes the edited group in dictionary order", () => {
    const src = read(undefined, {
      text: ags(PROJ, TRAN, UNIT, TYPE, ABBR, LOCA_OUT_OF_ORDER, ISPT),
    });
    const edited = src.withGroup("LOCA", src.table("LOCA"));
    expect(section(edited.text, "LOCA")).toBe(
      [
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID","LOCA_TYPE","LOCA_GL"',
        '"UNIT","","","m"',
        '"TYPE","ID","PA","1DP"',
        '"DATA","BH01","CP","23.7"',
        "",
        "",
      ].join("\r\n"),
    );
    expect(rules(edited)).not.toContain("AGS Format Rule 7");
  });

  it("keeps a blank unit blank, fills it from the dictionary, or sets it", () => {
    const src = read(undefined, { text: CLEAN });
    const ispt = src.table("ISPT");
    expect(src.withGroup("ISPT", ispt).units("ISPT")).toEqual(["", "m", ""]);
    expect(
      src.withGroup("ISPT", ispt, { units: "dictionary" }).units("ISPT"),
    ).toEqual(["", "m", "mm"]);
    const byHand = src.withGroup("ISPT", ispt, {
      units: { ISPT_NPEN: "blows" },
      types: { ISPT_TOP: "1DP" },
    });
    expect(byHand.units("ISPT")).toEqual(["", "m", "blows"]);
    expect(byHand.types("ISPT")).toEqual(["ID", "1DP", "0DP"]);
    expect(byHand.text).toContain('"DATA","BH01","1.5","300"');
  });

  it("reads back and validates", () => {
    const src = read(undefined, { text: CLEAN });
    const edited = src.withGroup("LOCA", [
      { LOCA_ID: "BH01", LOCA_TYPE: "CP", LOCA_GL: 24.7 },
    ]);
    const report = edited.validate().report;
    expect(report?.isValid).toBe(true);
    expect(report?.count).toBe(0);
    expect(edited.text).toContain('"DATA","BH01","CP","24.7"');
  });

  it("refuses a group the file does not have, and bad options", () => {
    const src = read(undefined, { text: CLEAN });
    expect(() => src.withGroup("SAMP", src.table("LOCA"))).toThrow(Ags4Error);
    expect(() => src.withGroup("SAMP", src.table("LOCA"))).toThrow(
      /no group "SAMP"/,
    );
    expect(() =>
      src.withGroup("ISPT", src.table("ISPT"), { units: { ISPT_NOPE: "m" } }),
    ).toThrow(/no heading "ISPT_NOPE"/);
    expect(() =>
      // @ts-expect-error -- a JS caller's typo, refused rather than ignored
      src.withGroup("ISPT", src.table("ISPT"), { types: "source" }),
    ).toThrow(Ags4Error);
  });

  it("agrees across path, bytes and text sources", () => {
    const dir = mkdtempSync(join(tmpdir(), "with-group-"));
    const path = join(dir, "f.ags");
    writeFileSync(path, CLEAN);
    const outs = [
      read(path),
      read(Buffer.from(CLEAN)),
      read(undefined, { text: CLEAN }),
    ].map(
      (f) => f.withGroup("ISPT", f.table("ISPT"), { units: "dictionary" }).text,
    );
    expect(outs[1]).toBe(outs[0]);
    expect(outs[2]).toBe(outs[0]);
  });

  it("keeps a cp1252 file cp1252", () => {
    const text = CLEAN.replace('"Producer"', '"Café Ltd"');
    const bytes = Buffer.from(text, "latin1"); // é is the same byte in cp1252
    const src = read(bytes, { encoding: "cp1252" });
    const edited = src.withGroup("ABBR", [
      {
        ABBR_HDNG: "LOCA_TYPE",
        ABBR_CODE: "CP",
        ABBR_DESC: "Percussion à câble",
      },
    ]);
    // Read back in cp1252: both the copied and the written é decode as é.
    expect(edited.text).toContain('"Café Ltd"');
    expect(edited.text).toContain('"Percussion à câble"');
    expect(() =>
      src.withGroup("ABBR", [
        { ABBR_HDNG: "LOCA_TYPE", ABBR_CODE: "CP", ABBR_DESC: "一" },
      ]),
    ).toThrow(/encoding/);
  });
});
