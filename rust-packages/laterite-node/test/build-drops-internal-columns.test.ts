// A read handle's frames can carry internal `_`-prefixed columns (`_id` /
// `_parent_id` from { keys: true }, `_content_hash` from { contentHash: true }).
// Emit is byte-faithful to the DATA, so buildAgs4 must drop every one of them
// (#1404) — as Python build_ags4 does — and never write one as a heading.
import { describe, expect, it } from "vitest";
import { buildAgs4, buildAgs4Unchecked, read } from "../ts/index";

const AGS =
  '"GROUP","PROJ"\r\n' +
  '"HEADING","PROJ_ID","PROJ_NAME"\r\n' +
  '"UNIT","",""\r\n' +
  '"TYPE","ID","X"\r\n' +
  '"DATA","P100","Demo"\r\n' +
  '"GROUP","LOCA"\r\n' +
  '"HEADING","LOCA_ID","LOCA_NATE","LOCA_GL"\r\n' +
  '"UNIT","","","m"\r\n' +
  '"TYPE","ID","2DP","2DP"\r\n' +
  '"DATA","BH01","1.00","10.00"\r\n';

function frames(opts: { contentHash?: boolean; keys?: boolean }) {
  const ags = read(undefined, { text: AGS, contentHash: opts.contentHash });
  return new Map([
    ["PROJ", ags.table("PROJ", { keys: opts.keys })],
    ["LOCA", ags.table("LOCA", { keys: opts.keys })],
  ]);
}

it("the contentHash frame really carries _content_hash (precondition)", () => {
  const names = frames({ contentHash: true })
    .get("LOCA")!
    .schema.fields.map((x) => x.name);
  expect(names).toContain("_content_hash");
});

describe("buildAgs4 drops every internal column (#1404)", () => {
  for (const [name, opts] of [
    ["contentHash", { contentHash: true }],
    ["keys", { keys: true }],
    ["contentHash + keys", { contentHash: true, keys: true }],
  ] as const) {
    it(`buildAgs4 writes no _ heading from a ${name} frame`, () => {
      const f = frames(opts);
      const r = buildAgs4(f, { mode: "autofix" });
      expect(r.text).not.toMatch(/"_/);
      expect(r.text).toContain('"LOCA_GL"');
    });

    it(`buildAgs4Unchecked writes no _ heading from a ${name} frame`, () => {
      const raw = buildAgs4Unchecked(frames(opts));
      const text = Buffer.from(raw).toString("utf8");
      expect(text).not.toMatch(/"_/);
      expect(text).toContain('"LOCA_GL"');
    });
  }
});
