// `diff` and `merge` under a custom dictionary (#1305), on the library and the
// Node `lat`. Two revisions of one bespoke `XTRA` test: only the dictionary gives
// XTRA a KEY, so without it the revised row reads as one removal and one
// addition (diff) or two rows (merge), and with it as one changed row. Every
// case runs both ways and asserts the results differ — these flags were once
// accepted and dropped, and a test that only saw a result come back could not
// tell.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { BadDictError, diff, merge, read } from "../ts/index";
import type { RevisionDelta } from "../ts/index";

const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const BIN = join(pkgDir, "bin.mjs");
const custom = resolve(
  pkgDir,
  "../laterite-ags4-validator/tests/fixtures/custom_dict",
);
const REV_A = join(custom, "xtra_rev_a.ags");
const REV_B = join(custom, "xtra_rev_b.ags");
const DICT_JSON = join(custom, "xtra.dict.json");
const DICT_AGS = join(custom, "xtra.dict.ags");

const cli = (...args: string[]) =>
  spawnSync("node", [BIN, ...args], { encoding: "utf8" });

const xtraDelta = (d: RevisionDelta) => {
  const g = d.groups.find((g) => g.code === "XTRA");
  if (!g) throw new Error("no XTRA group in the delta");
  return [g.keyed, g.added, g.removed, g.changed];
};

const xtraRows = (text: string): number => {
  const section = text.split('"GROUP"').find((s) => s.startsWith(',"XTRA"'));
  return section ? section.split('"DATA"').length - 1 : 0;
};

describe("diff / merge — a custom dictionary decides row identity (#1305)", () => {
  it("diff matches a user-defined group on the KEY the dictionary gives it", () => {
    expect(xtraDelta(diff(REV_A, REV_B))).toEqual([false, 1, 1, 0]);
    expect(xtraDelta(diff(REV_A, REV_B, { dictionary: DICT_JSON }))).toEqual([
      true,
      0,
      0,
      1,
    ]);
    const bytes = readFileSync(DICT_AGS);
    expect(xtraDelta(diff(REV_A, REV_B, { dictionary: bytes }))).toEqual([
      true,
      0,
      0,
      1,
    ]);
  });

  it("Ags4File.diff passes the dictionary on", () => {
    const handle = read(REV_A);
    expect(xtraDelta(handle.diff(REV_B))).toEqual([false, 1, 1, 0]);
    expect(xtraDelta(handle.diff(REV_B, { dictionary: DICT_JSON }))).toEqual([
      true,
      0,
      0,
      1,
    ]);
  });

  it("merge keeps one row where the dictionary keys the group", () => {
    const bare = merge([REV_A, REV_B]);
    expect(xtraRows(bare.text)).toBe(2);
    expect(bare.revisions.some((r) => r.group === "XTRA")).toBe(false);

    const withDict = merge([REV_A, REV_B], { dictionary: DICT_JSON });
    expect(xtraRows(withDict.text)).toBe(1);
    expect(withDict.revisions.some((r) => r.group === "XTRA")).toBe(true);
  });

  it("an unreadable dictionary throws BadDictError on both", () => {
    expect(() => diff(REV_A, REV_B, { dictionary: "nosuch.ags" })).toThrow(
      BadDictError,
    );
    expect(() => merge([REV_A, REV_B], { dictionary: "nosuch.ags" })).toThrow(
      BadDictError,
    );
  });
});

describe("lat node CLI — diff / merge --dict (#1305)", () => {
  it("diff --dict keys a user-defined group", () => {
    const bare = cli("diff", REV_A, REV_B, "--json");
    expect(bare.status).toBe(0);
    expect(xtraDelta(JSON.parse(bare.stdout))).toEqual([false, 1, 1, 0]);
    const withDict = cli("diff", REV_A, REV_B, "--json", "--dict", DICT_JSON);
    expect(withDict.status).toBe(0);
    expect(xtraDelta(JSON.parse(withDict.stdout))).toEqual([true, 0, 0, 1]);
  });

  it("merge --dict keeps one row where the dictionary keys the group", () => {
    const dir = mkdtempSync(join(tmpdir(), "laterite-dict-merge-"));
    const bare = join(dir, "bare.ags");
    const withDict = join(dir, "with.ags");
    expect(cli("merge", REV_A, REV_B, "--out", bare).status).toBe(0);
    expect(
      cli("merge", REV_A, REV_B, "--out", withDict, "--dict", DICT_JSON).status,
    ).toBe(0);
    expect(xtraRows(readFileSync(bare, "utf8"))).toBe(2);
    expect(xtraRows(readFileSync(withDict, "utf8"))).toBe(1);
  });

  it.each(["diff", "merge"])(
    "%s refuses an unreadable --dict (exit 5)",
    (verb) => {
      const dir = mkdtempSync(join(tmpdir(), "laterite-dict-bad-"));
      const args = [verb, REV_A, REV_B, "--dict", join(custom, "nope.json")];
      if (verb === "merge") args.push("--out", join(dir, "m.ags"));
      const r = cli(...args);
      expect(r.status).toBe(5);
      expect(r.stderr).toContain("nope.json");
    },
  );
});
