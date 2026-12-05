// `text` writes a blank TYPE cell blank, as Python's `.text` does (#1423).
//
// The Node re-emit filled it with `X`, declaring a type the file never stated
// and hiding the very cell the Rule 2b check reports, so one file read on the
// two surfaces wrote back two different files. A TYPE row shorter than the
// headings is padded blank too, as Python pads it.

import { describe, expect, it } from "vitest";
import { read } from "../ts/index";

const BLANK_TYPE =
  '"GROUP","PROJ"\r\n' +
  '"HEADING","PROJ_ID","PROJ_NAME"\r\n' +
  '"UNIT","",""\r\n' +
  '"TYPE","ID",""\r\n' +
  '"DATA","P1","A site"\r\n';

const bytes = (s: string) => new TextEncoder().encode(s);

describe("a blank TYPE cell", () => {
  it("is written blank", () => {
    expect(read(bytes(BLANK_TYPE)).text).toBe(BLANK_TYPE);
  });

  it("is written blank where the TYPE row stops short", () => {
    const short = BLANK_TYPE.replace('"TYPE","ID",""', '"TYPE","ID"');
    expect(read(bytes(short)).text).toBe(BLANK_TYPE);
  });
});
