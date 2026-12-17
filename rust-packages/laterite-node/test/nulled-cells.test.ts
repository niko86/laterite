// `Ags4File.nulledCells` (#1458): the cells `read` turned into null, by
// file line. The file is written out literally, so the expected line is
// counted off the text. Python's `nulled_cells` covers each cast; this holds
// Node to the same answer on the issue's case.
import { describe, expect, it } from "vitest";
import { read } from "../ts/index";

const AGS = [
  '"GROUP","PROJ"', // 1
  '"HEADING","PROJ_ID"', // 2
  '"UNIT",""', // 3
  '"TYPE","ID"', // 4
  '"DATA","P"', // 5
  "", // 6
  '"GROUP","LNMC"', // 7
  '"HEADING","LOCA_ID","LNMC_TEMP","LNMC_MC"', // 8
  '"UNIT","","DegC","%"', // 9
  '"TYPE","ID","0DP","2DP"', // 10
  '"DATA","BH1","20","1.5"', // 11
  '"DATA","BH1","n/a","1,5"', // 12
  '"DATA","BH1","",""', // 13
].join("\r\n");

describe("nulledCells", () => {
  it("lists the unparseable numbers by line and leaves the blanks out", () => {
    const ags = read(undefined, { text: AGS });
    expect(ags.nulledCells("LNMC")).toEqual([
      { line: 12, heading: "LNMC_TEMP", value: "n/a" },
      { line: 12, heading: "LNMC_MC", value: "1,5" },
    ]);
    expect(ags.nulledCells("PROJ")).toEqual([]);
  });

  it("throws for a group not in the file", () => {
    const ags = read(undefined, { text: AGS });
    expect(() => ags.nulledCells("SAMP")).toThrow('group "SAMP" not in file');
  });
});
