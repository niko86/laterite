// `read` trims the whitespace around a heading, as `lat read` does (#1416).
//
// A HEADING cell written `" LOCA_NATE "` read as a column named with its
// spaces, so no dictionary lookup found it, while `lat read` calls it
// `LOCA_NATE`. The names a group is read under are trimmed before anything
// tests them for a repeat, so a padded name and a plain one are one name, as
// they are to `lat read`. `text` still writes the file as it was, and
// `validate` still judges the headings as written.

import { describe, expect, it } from "vitest";
import { Ags4Error, read } from "../ts/index";

const PADDED =
  '"GROUP","LOCA"\r\n' +
  '"HEADING","LOCA_ID"," LOCA_NATE "\r\n' +
  '"UNIT","","m"\r\n' +
  '"TYPE","ID","2DP"\r\n' +
  '"DATA","BH1","1.00"\r\n';

const bytes = (s: string) => new TextEncoder().encode(s);

describe("a heading written with spaces around it", () => {
  it("reads under its name", () => {
    const ags = read(bytes(PADDED));
    expect(ags.headings("LOCA")).toEqual(["LOCA_ID", "LOCA_NATE"]);
    expect(ags.table("LOCA").schema.fields.map((f) => f.name)).toEqual([
      "LOCA_ID",
      "LOCA_NATE",
    ]);
  });

  it("is written as the file has it", () => {
    expect(read(bytes(PADDED)).text).toBe(PADDED);
  });

  it("is one name with the plain spelling", () => {
    const src = PADDED.replace('" LOCA_NATE "', '" LOCA_ID"').replace(
      '"1.00"',
      '"BH2"',
    );
    expect(() => read(bytes(src)).table("LOCA")).toThrow(Ags4Error);
    expect(() => read(bytes(src)).table("LOCA")).toThrow(
      "group 'LOCA' repeats the heading 'LOCA_ID'",
    );
    expect(
      read(bytes(src), { recoverDuplicateHeadings: true }).headings("LOCA"),
    ).toEqual(["LOCA_ID", "LOCA_ID__2"]);
  });
});
