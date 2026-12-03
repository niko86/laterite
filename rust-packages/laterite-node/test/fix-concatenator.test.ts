// #1243 — a PA value that fails Rule 16 only because no concatenator is
// declared. The same engine as Python's `test_rule16_concatenator.py` and the
// binary's `fix --risky`, so the same outcomes: an FYI naming the parts, and a
// risky fix that declares TRAN_DLIM and TRAN_RCON with their defaults.
import { mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { main } from "../ts/cli";
import { fix, read, validate } from "../ts/index";

const R16 = "AGS Format Rule 16";
const FYI16 = "FYI (Related to Rule 16)";

const tran = [
  '"GROUP","TRAN"',
  '"HEADING","TRAN_ISNO","TRAN_AGS"',
  '"UNIT","",""',
  '"TYPE","X","X"',
  '"DATA","1","4.1"',
  "",
];
const rest = [
  '"GROUP","ABBR"',
  '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
  '"UNIT","","",""',
  '"TYPE","X","X","X"',
  '"DATA","LOCA_TYPE","CP","Cable percussion"',
  '"DATA","LOCA_TYPE","RC","Rotary cored"',
  "",
  '"GROUP","LOCA"',
  '"HEADING","LOCA_ID","LOCA_TYPE"',
  '"UNIT","",""',
  '"TYPE","ID","PA"',
  '"DATA","BH1","CP+RC"',
  "",
];
/** The issue's file, with a TRAN group that lacks both columns. */
const withTran = [...tran, ...rest].join("\r\n");
const noTran = rest.join("\r\n");

const descs = (findings: { rule: string; desc: string }[], rule: string) =>
  findings.filter((f) => f.rule === rule).map((f) => f.desc);
const hints = (findings: { rule: string; desc: string }[]) =>
  descs(findings, FYI16).filter((d) => d.includes("default concatenator"));

afterEach(() => {
  vi.restoreAllMocks();
});

describe("Rule 16 with no concatenator declared", () => {
  it("keeps the error and adds an FYI naming the parts", () => {
    const rep = validate(undefined, { text: withTran, fyi: true });
    expect(descs(rep.findings, R16)).toEqual([
      'Abbreviation "CP+RC" under LOCA_TYPE is not defined in the ABBR group.',
    ]);
    expect(hints(rep.findings)).toEqual([
      '"CP+RC" under LOCA_TYPE would be defined as "CP" and "RC" if TRAN_RCON ' +
        'declared the default concatenator "+"; the file has no TRAN_RCON ' +
        "column, so the value is checked whole.",
    ]);
    expect(hints(validate(undefined, { text: withTran }).findings)).toEqual([]);
  });

  it("adds no column without risky, and both with it", () => {
    expect(fix(undefined, { text: withTran }).text).toBe(withTran);
    for (const res of [
      fix(undefined, { text: withTran, risky: true }),
      read(undefined, { text: withTran }).fix({ risky: true }).fixReport!,
    ]) {
      expect(res.applied.map((a) => [a.kind, a.rule, a.risk])).toEqual([
        ["insert_tran_rcon", R16, "risky"],
      ]);
      expect(res.text).toContain(
        '"HEADING","TRAN_ISNO","TRAN_AGS","TRAN_DLIM","TRAN_RCON"\r\n',
      );
      expect(res.text).toContain('"DATA","1","4.1","|","+"\r\n');
      expect(descs(res.findings, R16)).toEqual([]);
    }
  });

  it("inserts nothing into a file with no TRAN group", () => {
    expect(
      hints(validate(undefined, { text: noTran, fyi: true }).findings),
    ).toHaveLength(1);
    const res = fix(undefined, { text: noTran, risky: true });
    expect(res.applied.map((a) => a.kind)).not.toContain("insert_tran_rcon");
    expect(res.text).not.toContain("TRAN_RCON");
  });

  it("lat fix --risky declares the columns; lat fix does not", () => {
    const dir = mkdtempSync(join(tmpdir(), "lat-fix-concat-"));
    const src = join(dir, "a.ags");
    const out = join(dir, "out.ags");
    writeFileSync(src, withTran);
    vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    vi.spyOn(console, "log").mockImplementation(() => undefined);
    vi.spyOn(process, "exit").mockImplementation(((code?: number) => {
      throw Object.assign(new Error("__cli_exit__"), { exitCode: code ?? 0 });
    }) as typeof process.exit);
    const run = (extra: string[]): number => {
      try {
        return main(["fix", src, "--fix-out", out, ...extra]);
      } catch (e) {
        const ex = e as { message?: string; exitCode?: number };
        if (ex.message === "__cli_exit__") return ex.exitCode ?? 0;
        throw e;
      }
    };
    run([]);
    expect(readFileSync(out, "utf8")).not.toContain("TRAN_RCON");
    run(["--risky"]);
    expect(readFileSync(out, "utf8")).toContain('"DATA","1","4.1","|","+"');
  });
});
