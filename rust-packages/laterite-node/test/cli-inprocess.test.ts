// The Node `lat` CLI — driven IN-PROCESS, calling `main(argv)` and `census()`
// from `ts/cli.ts` directly. This is the sibling of `test/cli.test.ts`, which
// spawns `bin.mjs` as a subprocess: that end-to-end check is the real proof the
// executable works, but v8's in-process coverage instrumentation cannot see a
// child process, so `cli.ts` reads as ~7% covered there. Here every verb runs in
// the test's own process so the coverage counter sees each branch it takes.
//
// The CLI's process side-effects are mocked and restored per test:
//   * `process.exit` (reached via `fail()`) throws a tagged error carrying the
//     exit code, so an error path becomes a catchable value instead of tearing
//     down the test runner.
//   * `process.stdout`/`process.stderr` `write` are captured into strings so the
//     verb's output can be asserted, exactly as `cli.test.ts` reads the child's
//     stdout/stderr.
import {
  copyFileSync,
  existsSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";

import { census, main } from "../ts/cli";
import { fromExcel, read, validate } from "../ts/index";
import { BadDictError, UnsupportedEditionError } from "../ts/errors";
import { BuildResult } from "../ts/build-result";
import { parseValue } from "../ts/ags-types";
import { ancestorChain, inheritedKeyNames } from "../ts/registry";

const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
/** The name the binary shows each value flag's value with, as the surface
 *  census records it (#1442): the launcher reads the same table through its
 *  binding, and the census is what holds it to the binary. */
const VALUE_NAMES: Record<string, string> = Object.fromEntries(
  Object.entries(
    (
      JSON.parse(
        readFileSync(
          resolve(pkgDir, "..", "..", "surface-census.json"),
          "utf8",
        ),
      ) as { surfaces: Record<string, { value_names: Record<string, string> }> }
    ).surfaces["cli-native"]!.value_names,
  ).map(([key, name]) => [key.split(" ")[1]!, name]),
);
const FIX = resolve(
  pkgDir,
  "..",
  "laterite-ags4-validator",
  "tests",
  "fixtures",
);
const CLEAN = join(FIX, "clean_minimal.ags");
const DIRTY = join(FIX, "rule2_no_data_rows.ags"); // a fixture with real findings
const MFIX = resolve(pkgDir, "..", "laterite-ags4-merge", "tests", "fixtures");
const MERGE_A = join(MFIX, "delivery_a.ags");
const MERGE_B = join(MFIX, "delivery_b.ags");

/** A group that reads, and one whose HEADING row names `LOCA_ID` twice. */
const PROJ =
  '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n"DATA","P1"\r\n';
const DUP =
  '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_GL","LOCA_ID"\r\n' +
  '"UNIT","","m",""\r\n"TYPE","ID","2DP","ID"\r\n"DATA","FIRST","1.00","SECOND"\r\n';
/** The Rust binary's words for each, which all three launchers print. */
const READ_REFUSAL =
  "error: group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it " +
  "cannot be read as a table: two columns would share one name. `lat fix " +
  "--risky` renames the repeat, and --recover-duplicate-headings reads the " +
  "group with the repeat suffixed __2; the other groups in this file read as " +
  "usual.\n";
const EXCEL_REFUSAL =
  "error: group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it " +
  "cannot be written as a worksheet: two columns would share one name. `lat " +
  "fix --risky` renames the repeat, and --recover-duplicate-headings writes " +
  "the workbook with the repeat suffixed __2.\n";

/** The rule labels `fix --only` / `--exclude` take, in the binary's order. */
const FIXABLE = "1, 2a, 4, 5, 6, 7, 8, 10a, 11a, 11b, 16";

/** A fresh temp dir for outputs — each verb that writes (`--out`, `fix`, `certify`,
 *  `merge`, `transport`, `excel`) needs somewhere off the fixtures tree. */
const tmp = (): string => mkdtempSync(join(tmpdir(), "lat-inproc-"));

interface CliResult {
  code: number;
  stdout: string;
  stderr: string;
}

/** Run `main(argv)` with the process side-effects mocked. Returns the exit code
 *  (the value `main` returns on a success path, or the code `fail()` handed
 *  `process.exit` on an error path) plus the captured stdout/stderr. */
function runCli(argv: string[]): CliResult {
  let stdout = "";
  let stderr = "";
  const outSpy = vi
    .spyOn(process.stdout, "write")
    .mockImplementation((chunk: unknown) => {
      stdout += String(chunk);
      return true;
    });
  const errSpy = vi
    .spyOn(process.stderr, "write")
    .mockImplementation((chunk: unknown) => {
      stderr += String(chunk);
      return true;
    });
  const exitSpy = vi.spyOn(process, "exit").mockImplementation(((
    code?: number,
  ) => {
    throw Object.assign(new Error("__cli_exit__"), { exitCode: code ?? 0 });
  }) as typeof process.exit);

  let code: number;
  try {
    code = main(argv);
  } catch (e) {
    // A thrown value really can be null/undefined, so keep the type nullable.
    const ex = e as { message?: string; exitCode?: number } | null | undefined;
    if (ex && ex.message === "__cli_exit__") code = ex.exitCode ?? 0;
    else throw e; // a real error, not a mocked exit — surface it
  } finally {
    outSpy.mockRestore();
    errSpy.mockRestore();
    exitSpy.mockRestore();
  }
  return { code, stdout, stderr };
}

/** Mint a certificate for `src` via the CLI and return the `.ags.idx` path it
 *  printed — reused by the `validate --index` cases rather than re-deriving the
 *  naming convention (the same trick `cli.test.ts` uses). */
function mintCert(src: string): string {
  const { stdout, code } = runCli(["certify", src]);
  expect(code).toBe(0);
  return stdout.trim().split(" ").pop() as string;
}

afterEach(() => {
  vi.restoreAllMocks();
});

// ---- census ----------------------------------------------------------------
describe("cli (in-process): census", () => {
  it("`census` verb prints the surface's tables as JSON", () => {
    const { code, stdout } = runCli(["census"]);
    expect(code).toBe(0);
    const c = JSON.parse(stdout);
    expect(c.surface).toBe("cli-npx");
    expect(c.authority).toBe(false);
    expect(c.documented_verbs).toContain("validate");
    expect(c.documented_verbs).toContain("merge");
  });

  it("census() reflects SPECS: per-verb args, positionals, editions, encodings", () => {
    const c = census() as {
      census_version: number;
      verbs: { verb: string; args: { name: string; takes_value: boolean }[] }[];
      global_args: { name: string }[];
      editions: string[];
      fallback_edition: string;
      encodings: Record<string, string | null>;
    };
    expect(c.census_version).toBeGreaterThan(0);
    // A valued flag reports takes_value:true; a positional reports as `<name>`.
    const validateVerb = c.verbs.find((v) => v.verb === "validate")!;
    const dictVersionArg = validateVerb.args.find(
      (a) => a.name === "--dict-version",
    )!;
    expect(dictVersionArg.takes_value).toBe(true);
    expect(validateVerb.args.some((a) => a.name === "<file>")).toBe(true);
    expect(c.global_args.some((a) => a.name === "--quiet")).toBe(true);
    expect(c.editions.length).toBeGreaterThan(0);
    expect(c.fallback_edition).toMatch(/^4\./);
    // `cp1252x` is a bogus label the wrapper must resolve to null (the wrapper-bug
    // regression laterite-dev#555 pins this).
    expect(c.encodings["cp1252x"]).toBeNull();
    expect(c.encodings["utf-8"]).not.toBeNull();
  });
});

// ---- read ------------------------------------------------------------------
describe("cli (in-process): read", () => {
  it("bare read lists the group codes", () => {
    const { code, stdout } = runCli(["read", CLEAN]);
    expect(code).toBe(0);
    expect(stdout).toContain("PROJ");
  });

  it("read refuses a duplicate heading, and --recover-duplicate-headings keeps both", () => {
    // Rows are keyed by heading name, so before the guard the second LOCA_ID
    // overwrote the first and this file read back as ["SECOND","1.00","SECOND"]
    // -- FIRST gone, SECOND duplicated into its column, silently. `read` runs no
    // rule engine, so Rule 7 never fired here.
    const dup = join(tmp(), "dup.ags");
    writeFileSync(
      dup,
      [
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID","LOCA_GL","LOCA_ID"',
        '"UNIT","","m",""',
        '"TYPE","ID","2DP","ID"',
        '"DATA","FIRST","1.00","SECOND"',
      ].join("\r\n") + "\r\n",
    );

    const refused = runCli(["read", dup, "LOCA", "--json"]);
    expect(refused.code).toBe(6);
    expect(refused.stderr).toBe(READ_REFUSAL);

    const { code, stdout } = runCli([
      "read",
      dup,
      "LOCA",
      "--json",
      "--recover-duplicate-headings",
    ]);
    expect(code).toBe(0);
    const body = JSON.stringify(JSON.parse(stdout));
    expect(body).toContain("LOCA_ID__2");
    // Both cells survive, in their own columns.
    expect(body).toContain("FIRST");
    expect(body).toContain("SECOND");
  });

  it("read lists every group of a file that repeats a heading, and prints the ones that read", () => {
    // One bad HEADING row failed the listing and every other group (#1296).
    const dir = tmp();
    const beside = join(dir, "beside.ags");
    const alone = join(dir, "proj.ags");
    writeFileSync(beside, `${PROJ}\r\n${DUP}`);
    writeFileSync(alone, PROJ);

    expect(runCli(["read", beside])).toMatchObject({
      code: 0,
      stdout: "PROJ\nLOCA\n",
    });
    expect(JSON.parse(runCli(["read", beside, "--json"]).stdout)).toEqual([
      "PROJ",
      "LOCA",
    ]);
    for (const mode of [[], ["--json"], ["--csv"]]) {
      // What the group reads as in a file of its own.
      const got = runCli(["read", beside, "PROJ", ...mode]);
      expect(got.code).toBe(0);
      expect(got.stdout).not.toBe("");
      expect(got.stdout).toBe(runCli(["read", alone, "PROJ", ...mode]).stdout);

      expect(runCli(["read", beside, "LOCA", ...mode])).toEqual({
        code: 6,
        stdout: "",
        stderr: READ_REFUSAL,
      });
    }
    const absent = runCli(["read", beside, "ZZZZ"]);
    expect(absent.code).toBe(4);
    expect(absent.stderr).toContain("(present: PROJ, LOCA)");
  });

  it("read refuses a row with more fields than headings, and --truncate-excess-fields discards them", () => {
    // PROJ_NAME was `"Acme, Bloggs and Co"` and lost its quotes, so AGS4 Rule 5's
    // separator split one authored value in two -- and the second half binds to
    // no heading. Before the guard it was dropped and the row came back looking
    // complete, which validate, certify and a re-emit all then believed.
    const ambiguous = join(tmp(), "ambiguous.ags");
    writeFileSync(
      ambiguous,
      [
        '"GROUP","PROJ"',
        '"HEADING","PROJ_ID","PROJ_NAME"',
        '"UNIT","",""',
        '"TYPE","ID","X"',
        '"DATA","P1",Acme, Bloggs and Co',
      ].join("\r\n") + "\r\n",
    );

    const refused = runCli(["read", ambiguous, "PROJ", "--json"]);
    expect(refused.code).not.toBe(0);
    expect(refused.stderr).toContain("belong to no heading");
    // The line is what a reader has to act on, so it must be named.
    expect(refused.stderr).toContain("line 5");

    const { code, stdout } = runCli([
      "read",
      ambiguous,
      "PROJ",
      "--json",
      "--truncate-excess-fields",
    ]);
    expect(code).toBe(0);
    // Stated rather than implied: `Bloggs and Co` is gone and the column reads
    // as a complete-looking `Acme`. That is what the opt-in costs.
    expect(JSON.parse(stdout)).toEqual([{ PROJ_ID: "P1", PROJ_NAME: "Acme" }]);
  });

  it("read --json lists the group order as a JSON array", () => {
    const { code, stdout } = runCli(["read", CLEAN, "--json"]);
    expect(code).toBe(0);
    expect(JSON.parse(stdout)).toContain("PROJ");
  });

  it("read <group> renders the human table", () => {
    const { code, stdout } = runCli(["read", CLEAN, "PROJ"]);
    expect(code).toBe(0);
    expect(stdout).toContain("PROJ_ID");
    expect(stdout).toContain("---"); // the table's separator row
  });

  it("read <group> --csv renders CSV (header first)", () => {
    const { code, stdout } = runCli(["read", CLEAN, "PROJ", "--csv"]);
    expect(code).toBe(0);
    expect(stdout.split("\n")[0]).toContain("PROJ_ID");
  });

  it("read <group> shows a short row's missing cells as blanks", () => {
    // A DATA row with fewer fields than the HEADING row is a real delivery
    // defect, and `read` is how someone looks at it. The cells that are not
    // there must read as empty — never as the word "undefined", and never by
    // sliding the next row's values left.
    const src = join(tmp(), "short-row.ags");
    writeFileSync(
      src,
      '"GROUP","LOCA"\r\n' +
        '"HEADING","LOCA_ID","LOCA_GL","LOCA_REM"\r\n' +
        '"UNIT","","m",""\r\n' +
        '"TYPE","ID","2DP","X"\r\n' +
        '"DATA","BH01","12.30","north pit"\r\n' +
        '"DATA","BH02"\r\n' +
        '"DATA","BH03","9.85","south pit"\r\n',
    );
    const csv = runCli(["read", src, "LOCA", "--csv"]);
    expect(csv.code).toBe(0);
    expect(csv.stdout.trimEnd().split("\n")).toEqual([
      "LOCA_ID,LOCA_GL,LOCA_REM",
      "BH01,12.30,north pit",
      "BH02,,",
      "BH03,9.85,south pit",
    ]);

    const human = runCli(["read", src, "LOCA"]);
    expect(human.code).toBe(0);
    expect(human.stdout).not.toContain("undefined");
    // Content, not layout: header, separator and one line per DATA row, with
    // BH02's line carrying no value from either neighbour.
    const lines = human.stdout.trimEnd().split("\n");
    expect(lines).toHaveLength(5);
    const bh02 = lines.find((l) => l.startsWith("BH02")) ?? "";
    expect(bh02.replaceAll(/[\s|]/g, "")).toBe("BH02");
  });

  it("read <group> --json renders the engine JSON body", () => {
    const { code, stdout } = runCli(["read", CLEAN, "PROJ", "--json"]);
    expect(code).toBe(0);
    expect(() => JSON.parse(stdout)).not.toThrow();
  });

  it("read --out <file> writes the body to disk and notes it", () => {
    const out = join(tmp(), "groups.txt");
    const { code, stderr } = runCli(["read", CLEAN, "--out", out]);
    expect(code).toBe(0);
    expect(existsSync(out)).toBe(true);
    expect(readFileSync(out, "utf8")).toContain("PROJ");
    // The other two launchers' line, prefix included.
    expect(stderr).toBe(`note: written to ${out}\n`);
  });

  it("read of a file with no GROUP row → exit 4, not AGS4 (#1376)", () => {
    // It printed a note and exited 0, where `lat validate` and the binary's
    // `lat read` refuse it as not AGS4.
    const empty = join(tmp(), "empty.ags");
    writeFileSync(empty, "");
    const { code, stdout, stderr } = runCli(["read", empty]);
    expect(code).toBe(4);
    expect(stdout).toBe("");
    expect(stderr).toBe(
      "error: not a parseable AGS4 file: no GROUP rows found\n",
    );
  });

  it("read with no file → exit 5", () => {
    expect(runCli(["read"]).code).toBe(5);
  });

  it("read of a missing file → exit 3", () => {
    expect(runCli(["read", "/no/such/file.ags"]).code).toBe(3);
  });

  it("read of an unknown group → exit 4, names the present groups", () => {
    const { code, stderr } = runCli(["read", CLEAN, "NOPE"]);
    expect(code).toBe(4);
    expect(stderr).toContain("present:");
  });

  it("read of non-UTF-8 bytes → exit 4, not AGS4 (#1374)", () => {
    // It exited 6; `lat validate` and the binary's `lat read` exit 4.
    const g = join(tmp(), "garbage.bin");
    writeFileSync(g, Buffer.from([0x00, 0x01, 0xff, 0xfe, 0x02]));
    const { code, stderr } = runCli(["read", g]);
    expect(code).toBe(4);
    expect(stderr).toBe("error: input is not valid UTF-8\n");
  });

  it("fix, diff and merge of non-UTF-8 bytes → exit 4, as read (#1382)", () => {
    // They read the byte as U+FFFD, and fix and merge wrote it into the file.
    const dir = tmp();
    const f = join(dir, "latin1.ags");
    const head =
      '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n';
    const clean = join(dir, "clean.ags");
    writeFileSync(clean, `${head}"DATA","P1"\r\n`);
    writeFileSync(f, Buffer.from(`${head}"DATA","café"\r\n`, "latin1"));
    const out = join(dir, "out.ags");
    for (const flags of [[], ["--encoding", "utf-8"]]) {
      for (const argv of [
        ["fix", f, "--fix-out", out],
        ["diff", clean, f],
        ["merge", clean, f, "--out", out],
      ]) {
        expect(runCli([...argv, ...flags]).code).toBe(4);
        expect(existsSync(out)).toBe(false);
      }
    }
    const named = runCli([
      "merge",
      clean,
      f,
      "--out",
      out,
      "--encoding",
      "windows-1252",
    ]);
    expect(named.code).toBe(0);
    expect(readFileSync(out, "utf8")).toContain("café");
  });

  it("certify of an AGS3 TRAN_AGS → unsupported edition, exit 4, as validate (#1394)", () => {
    // An AGS4-shaped file whose TRAN_AGS names AGS 3.1: it reads, and no
    // edition can judge it. The library threw a kindless Ags4Error.
    const ags3 = resolve(
      pkgDir,
      "..",
      "laterite-ags4-xcheck",
      "cases",
      "inputs",
      "refuse_tran_ags3.ags",
    );
    const dir = tmp();
    for (const mint of [
      () => read(ags3).certifyBytes(),
      () => read(ags3).certify(join(dir, "lib.ags.idx")),
    ]) {
      let thrown: unknown;
      try {
        mint();
      } catch (e) {
        thrown = e;
      }
      expect(thrown).toBeInstanceOf(UnsupportedEditionError);
      expect((thrown as UnsupportedEditionError).exitCode).toBe(4);
    }
    expect(runCli(["validate", ags3]).code).toBe(4);
    const out = join(dir, "o.ags.idx");
    const { code, stderr } = runCli(["certify", ags3, "--out", out]);
    expect(code).toBe(4);
    expect(stderr).not.toMatch(/cannot certify/);
    expect(existsSync(out)).toBe(false);
  });

  it("certify with a dictionary it cannot use → exit 5, as validate (#1389)", () => {
    const dir = tmp();
    const clean = join(dir, "clean.ags");
    copyFileSync(CLEAN, clean);
    const unparseable = join(dir, "bad.json");
    writeFileSync(unparseable, "this is not a dictionary\n");
    const notUtf8 = join(dir, "not_utf8.ags");
    writeFileSync(
      notUtf8,
      Buffer.from(
        '"GROUP","DICT"\r\n"HEADING","DICT_DESC"\r\n"DATA","\xb0"\r\n',
        "latin1",
      ),
    );
    // A data file with no DICT group: valid AGS4, not a dictionary.
    for (const dict of [unparseable, notUtf8, clean]) {
      expect(runCli(["validate", clean, "--dict", dict]).code).toBe(5);
      const out = join(dir, "o.idx");
      const { code, stderr } = runCli([
        "certify",
        clean,
        "--dict",
        dict,
        "--out",
        out,
      ]);
      expect(code).toBe(5);
      expect(stderr).not.toMatch(/cannot certify/);
      expect(existsSync(out)).toBe(false);
    }
    // The library raises the class `validate` does.
    expect(() => read(clean).certifyBytes({ dictionary: unparseable })).toThrow(
      BadDictError,
    );
  });

  it("certify of bytes read cannot decode → exit 1, as the binary", () => {
    // `read` refuses the byte (#1377), but certify validates: the mint
    // refuses over the Rule 1 errors, exit 1, not read's 4.
    const f = join(tmp(), "latin1.ags");
    writeFileSync(
      f,
      Buffer.from(
        '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"DATA","caf\xe9"\r\n',
        "latin1",
      ),
    );
    const { code, stderr } = runCli(["certify", f]);
    expect(code).toBe(1);
    expect(stderr).toMatch(/cannot certify/);
    expect(existsSync(`${f}.idx`)).toBe(false);
  });

  it("read of a file in AGS3's syntax → exit 4, as validate (#1374)", () => {
    const f = join(tmp(), "ags3.ags");
    writeFileSync(f, '"**PROJ"\r\n"*PROJ_ID"\r\n"P1"\r\n');
    for (const args of [
      ["read", f],
      ["read", f, "PROJ"],
    ]) {
      const { code, stdout, stderr } = runCli(args);
      expect(code).toBe(4);
      expect(stdout).toBe("");
      expect(stderr).toBe(
        'error: unsupported AGS edition "3.x (AGS3 format)"\n',
      );
    }
    expect(runCli(["validate", f]).code).toBe(4);
  });

  it("excel of a file that is not AGS4 refuses as read does, exit 4 (#1374)", () => {
    for (const body of [
      Buffer.alloc(0),
      Buffer.from('"**PROJ"\r\n"*PROJ_ID"\r\n"P1"\r\n'),
      Buffer.from([0x22, 0x47, 0x52, 0x4f, 0x55, 0x50, 0x22, 0x2c, 0xe9]),
    ]) {
      const dir = tmp();
      const f = join(dir, "unreadable.ags");
      const out = join(dir, "out.xlsx");
      writeFileSync(f, body);
      const exported = runCli(["excel", f, out]);
      const read = runCli(["read", f]);
      expect(exported.code).toBe(4);
      expect(exported.stderr).toBe(read.stderr);
      expect(existsSync(out)).toBe(false);
    }
  });

  it("read <group> on a file with no GROUP row → exit 4, not AGS4", () => {
    const empty = join(tmp(), "empty.ags");
    writeFileSync(empty, "");
    const { code, stderr } = runCli(["read", empty, "PROJ"]);
    expect(code).toBe(4);
    expect(stderr).toContain("no GROUP rows found");
  });
});

// ---- validate --------------------------------------------------------------
describe("cli (in-process): validate", () => {
  it("a clean file → exit 0, human summary says clean", () => {
    const { code, stdout } = runCli(["validate", CLEAN, "--no-warnings"]);
    expect(code).toBe(0);
    expect(stdout).toContain("clean");
  });

  it("bare `lat <file>` is shorthand for validate", () => {
    expect(runCli([CLEAN, "--no-warnings"]).code).toBe(0);
  });

  it("a file with findings → non-zero exit, lists the findings", () => {
    const { code, stdout } = runCli(["validate", DIRTY]);
    expect(code).toBe(1);
    expect(stdout).toContain("finding(s)");
  });

  it("--json emits the report JSON with a trailing newline", () => {
    const { code, stdout } = runCli(["validate", CLEAN, "--json"]);
    expect(code).toBe(0);
    expect(stdout.endsWith("\n")).toBe(true);
    expect(() => JSON.parse(stdout)).not.toThrow();
  });

  it("--ndjson emits ndjson", () => {
    const { code, stdout } = runCli(["validate", DIRTY, "--ndjson"]);
    expect(code).toBe(1);
    // ndjson is one JSON object per line — the first line parses on its own.
    expect(() => JSON.parse(stdout.trimEnd().split("\n")[0]!)).not.toThrow();
  });

  it("--json-out writes the JSON report to a file, and notes where", () => {
    const out = join(tmp(), "report.json");
    const { code, stderr } = runCli(["validate", CLEAN, "--json-out", out]);
    expect(code).toBe(0);
    expect(() => JSON.parse(readFileSync(out, "utf8"))).not.toThrow();
    expect(stderr).toBe(`note: JSON written to ${out}\n`);
  });

  it("--out writes the human summary to a file, and confirms on stdout", () => {
    // The line the other two launchers print, on their stream. This one said
    // `written to <path>` on stderr.
    const out = join(tmp(), "summary.txt");
    const clean = runCli(["validate", CLEAN, "--no-warnings", "--out", out]);
    expect(clean.code).toBe(0);
    expect(readFileSync(out, "utf8")).toContain("clean: no findings");
    expect(clean.stdout).toBe(`wrote 0 finding(s) to ${out}\n`);
    expect(clean.stderr).toBe("");

    const n = validate(DIRTY).count;
    expect(n).toBeGreaterThan(0);
    for (const mode of [[], ["--json"], ["--ndjson"]]) {
      const dirty = runCli(["validate", DIRTY, "--out", out, ...mode]);
      expect(dirty.code).toBe(1);
      expect(dirty.stdout).toBe(`wrote ${n} finding(s) to ${out}\n`);
    }
    // The count is the total, whatever the cap kept.
    const capped = runCli([
      "validate",
      DIRTY,
      "--out",
      out,
      "--max-findings-per-rule",
      "0",
    ]);
    expect(capped.stdout).toBe(`wrote ${n} finding(s) to ${out}\n`);
  });

  it("--dict-version auto is the no-pin sentinel (does not fail)", () => {
    expect(
      runCli(["validate", CLEAN, "--no-warnings", "--dict-version", "auto"])
        .code,
    ).toBe(0);
  });

  it("--json and --ndjson together → exit 5", () => {
    expect(runCli(["validate", CLEAN, "--json", "--ndjson"]).code).toBe(5);
  });

  it.each(["validate", "fix", "diff", "merge", "certify"])(
    "%s --encoding with a label nothing resolves → exit 5, in the binary's words",
    (verb) => {
      // Before anything is opened, so a missing file is not what is reported:
      // the binary settles its flags first.
      const { code, stderr } = runCli([
        verb,
        "/no/such/file.ags",
        "--encoding",
        "cp1252x",
      ]);
      expect(code).toBe(5);
      expect(stderr).toBe(
        'error: --encoding "cp1252x" not recognised (common: utf-8 / cp1252 / ' +
          "latin1 / iso-8859-1 / latin-9; any WHATWG encoding label is accepted)\n",
      );
    },
  );

  it("a --dict that cannot be read names the flag, as the other two do", () => {
    const { code, stderr } = runCli(["validate", CLEAN, "--dict", "no.ags"]);
    expect(code).toBe(5);
    expect(stderr.startsWith("error: cannot read --dict no.ags: ")).toBe(true);
  });

  it("an unknown flag is rejected → exit 5", () => {
    expect(runCli(["validate", CLEAN, "--bogus"]).code).toBe(5);
  });

  it("a bad --dict-version → exit 5", () => {
    expect(runCli(["validate", CLEAN, "--dict-version", "9.9"]).code).toBe(5);
  });

  it("a malformed --dict overlay → exit 5", () => {
    const bad = join(tmp(), "bad-dict.json");
    writeFileSync(bad, "{ not valid json ");
    expect(runCli(["validate", CLEAN, "--dict", bad]).code).toBe(5);
  });

  it("validate with no file → exit 5", () => {
    expect(runCli(["validate"]).code).toBe(5);
  });

  it("validate of a missing file → exit 3", () => {
    expect(runCli(["validate", "/no/such/file.ags"]).code).toBe(3);
  });

  it("validate of a non-AGS text file → exit 4 (not parseable)", () => {
    const g = join(tmp(), "notags.txt");
    writeFileSync(g, "this is plainly not an AGS4 file\n");
    expect(runCli(["validate", g]).code).toBe(4);
  });

  it("empty argv → 'a subcommand or input file is required' (exit 5)", () => {
    const { code, stderr } = runCli([]);
    expect(code).toBe(5);
    expect(stderr).toContain("required");
  });

  it("`--` ends option parsing; the rest are positionals", () => {
    // pickVerb hits its `--` break (no verb before it → validate), and parseArgs
    // pushes everything after `--` as positionals.
    expect(runCli(["--", CLEAN]).code).toBe(0);
  });

  it("`--flag=value` form parses (the '=' branch)", () => {
    expect(
      runCli(["validate", CLEAN, "--no-warnings", "--dict-version=auto"]).code,
    ).toBe(0);
  });

  it("a valued flag BEFORE the verb is skipped by pickVerb", () => {
    // `--dict-version auto` precedes the file; pickVerb must step over the value to
    // find that the first bare token (the path) is not a subcommand → validate.
    expect(
      runCli(["--dict-version", "auto", CLEAN, "--no-warnings"]).code,
    ).toBe(0);
  });
});

// ---- validate --index (certificate skip) -----------------------------------
describe("cli (in-process): validate --index", () => {
  it("a fresh cert SKIPS the rule engine", () => {
    const dir = tmp();
    const src = join(dir, "clean.ags");
    writeFileSync(src, readFileSync(CLEAN));
    const cert = mintCert(src);
    const { code, stderr } = runCli([
      "validate",
      src,
      "--index",
      cert,
      "--no-warnings",
    ]);
    expect(code).toBe(0);
    expect(stderr).toContain("rule engine skipped");
  });

  it("a stale cert is a NOTE, not an error — the file is still checked", () => {
    const dir = tmp();
    const src = join(dir, "clean.ags");
    writeFileSync(src, readFileSync(CLEAN));
    const cert = mintCert(src);
    // Break the file after minting: the cert is stale AND there are real findings.
    writeFileSync(src, `${readFileSync(CLEAN, "utf8")}\r\n"GROUP","EXTRA"\r\n`);
    const { code, stderr } = runCli(["validate", src, "--index", cert]);
    expect(code).toBe(1); // the engine ran and found the breakage
    expect(stderr).toContain("not used");
  });

  // A certificate that cannot be used costs a validation, never the run (#1275).
  // Both cases used to exit non-zero on a clean file: 3 with a raw ENOENT, and 6
  // with a bare sidecar parse error that never named the file it was about.
  it("a cert path that does not exist is a NOTE, and the full check runs", () => {
    const missing = join(tmp(), "no-such.ags.idx");
    const { code, stderr } = runCli(["validate", CLEAN, "--index", missing]);
    expect(code).toBe(0);
    // The whole note, because it is the Rust binary's and the wheel's too
    // (#1288): a missing certificate is "not found", not the ENOENT text.
    expect(stderr).toBe(
      `note: --index not used (cannot read certificate ${missing}: not found); running the full check\n`,
    );
  });

  it("a file that is not a certificate is a NOTE, and the full check runs", () => {
    const bogus = join(tmp(), "bogus.ags.idx");
    writeFileSync(bogus, "not a certificate\n");
    const { code, stderr } = runCli(["validate", CLEAN, "--index", bogus]);
    expect(code).toBe(0);
    expect(stderr).toContain(
      `note: --index not used (${bogus} is not a valid .ags.idx certificate`,
    );
    expect(stderr).toContain("running the full check");
  });

  it("the full check behind an unusable cert still decides the exit code", () => {
    // The note must not become a pass: the verdict is the engine's, on the file.
    const missing = join(tmp(), "no-such.ags.idx");
    const { code, stderr } = runCli(["validate", DIRTY, "--index", missing]);
    expect(code).toBe(1);
    expect(stderr).toContain("not used");
  });

  it("an unusable file is still an error, not a note about the cert", () => {
    // The cert is fine here; the SOURCE is not AGS4. Blaming the certificate for
    // a failure it did not cause would send the user to rebuild the wrong thing.
    const dir = tmp();
    const src = join(dir, "clean.ags");
    writeFileSync(src, readFileSync(CLEAN));
    const cert = mintCert(src);
    const notAgs = join(dir, "notes.txt");
    writeFileSync(notAgs, "this is not an AGS4 file at all\n");
    const { code, stderr } = runCli(["validate", notAgs, "--index", cert]);
    expect(code).not.toBe(0);
    expect(stderr).not.toContain("is not a valid .ags.idx certificate");
    expect(stderr).not.toContain("cannot read certificate");
  });
});

// ---- the text of a refused flag value (#1288) ------------------------------
// The three `lat` programs agreed these are exit 5 and each said so in its own
// parser's words. The lines below are the Rust binary's (clap's); its own
// `cli_verbs.rs` and the wheel's suite pin the same text.
describe("cli (in-process): a refused flag value, in the binary's words", () => {
  const TIP = "\n\nFor more information, try '--help'.\n";
  const OPERANDS: Record<string, number> = { pack: 2, lock: 2, validate: 1 };

  it.each([
    [
      "pack",
      "--level=abc",
      "invalid value 'abc' for '--level <LEVEL>': invalid digit found in string",
    ],
    [
      "pack",
      "--level=1.5",
      "invalid value '1.5' for '--level <LEVEL>': invalid digit found in string",
    ],
    [
      "pack",
      "--level=999",
      "invalid value '999' for '--level <LEVEL>': 999 is not in -131072..=22",
    ],
    [
      "pack",
      "--level=",
      "invalid value '' for '--level <LEVEL>': cannot parse integer from empty string",
    ],
    [
      "pack",
      "--level=99999999999999999999",
      "invalid value '99999999999999999999' for '--level <LEVEL>': number too large to fit in target type",
    ],
    [
      "pack",
      "--level=-99999999999999999999",
      "invalid value '-99999999999999999999' for '--level <LEVEL>': number too small to fit in target type",
    ],
    [
      "lock",
      "--log-n=abc",
      "invalid value 'abc' for '--log-n <N>': invalid digit found in string",
    ],
    [
      "lock",
      "--log-n=0",
      "invalid value '0' for '--log-n <N>': 0 is not in 1..=20",
    ],
    [
      "lock",
      "--log-n=21",
      "invalid value '21' for '--log-n <N>': 21 is not in 1..=20",
    ],
    [
      "lock",
      "--log-n=300",
      "invalid value '300' for '--log-n <N>': 300 is not in 1..=20",
    ],
    [
      "validate",
      "--max-findings-per-rule=-1",
      "invalid value '-1' for '--max-findings-per-rule <N>': invalid digit found in string",
    ],
    [
      "validate",
      "--max-findings-per-rule=99999999999999999999999",
      "invalid value '99999999999999999999999' for '--max-findings-per-rule <N>': number too large to fit in target type",
    ],
    // After a space a negative number is still the flag's value, on a flag no
    // negative is valid for too.
    [
      "lock",
      "--log-n -1",
      "invalid value '-1' for '--log-n <N>': -1 is not in 1..=20",
    ],
    [
      "validate",
      "--max-findings-per-rule -1",
      "invalid value '-1' for '--max-findings-per-rule <N>': invalid digit found in string",
    ],
  ])("%s %s", (verb, flag, first) => {
    const never = join(tmp(), "never");
    const operands = [CLEAN, never].slice(0, OPERANDS[verb]);
    const { code, stderr } = runCli([verb, ...operands, ...flag.split(" ")]);
    expect(code).toBe(5);
    expect(stderr).toBe(`error: ${first}${TIP}`);
    expect(existsSync(never)).toBe(false);
  });

  // Every (verb, flag) that takes a value, asked of the launcher's own table.
  const valueFlags = (
    census() as {
      verbs: { verb: string; args: { name: string; takes_value: boolean }[] }[];
    }
  ).verbs.flatMap((v) =>
    v.args
      .filter((a) => a.takes_value && a.name.startsWith("--"))
      .map((a): [string, string] => [v.verb, a.name]),
  );

  it("every value flag has the binary's value name", () => {
    // A flag added without one would be refused under a name clap never prints.
    expect([...new Set(valueFlags.map(([, flag]) => flag))].sort()).toEqual(
      Object.keys(VALUE_NAMES).sort(),
    );
  });

  // Each was read as a bare boolean and then ignored, so the command ran as if
  // the flag were absent: all but `--level` and `--log-n`, which exited 5.
  describe.each([
    ["last", []],
    ["before a flag", ["--quiet"]],
  ])("a value flag given no value, %s → exit 5", (_where, after) => {
    it.each(valueFlags)("%s %s", (verb, flag) => {
      const { code, stderr, stdout } = runCli([verb, flag, ...after]);
      expect(code).toBe(5);
      expect(stderr.split("\n")[0]).toBe(
        `error: a value is required for '${flag} <${VALUE_NAMES[flag]}>' but none was supplied`,
      );
      expect(stderr.endsWith(TIP)).toBe(true);
      expect(stdout).toBe("");
    });
  });

  it("the flag is refused before the verb runs: nothing is validated or written", () => {
    const dir = tmp();
    const src = join(dir, "clean.ags");
    copyFileSync(CLEAN, src);
    expect(runCli(["validate", src, "--max-findings-per-rule"]).code).toBe(5);
    expect(runCli(["fix", src, "--fix-out"]).code).toBe(5);
    expect(existsSync(join(dir, "clean.fixed.ags"))).toBe(false);
    expect(runCli(["certify", src, "--out"]).code).toBe(5);
    expect(existsSync(`${src}.idx`)).toBe(false);
  });

  it("a mode flag lists its modes under the line, and an edition does not", () => {
    // clap lists a closed set. `--dict-version` is text to clap, which leaves a
    // bad edition to the engine, so it lists nothing.
    expect(runCli(["merge", "--on-type-clash"]).stderr).toBe(
      `error: a value is required for '--on-type-clash <MODE>' but none was supplied\n  [possible values: error, promote, coerce, widen, round]${TIP}`,
    );
    expect(runCli(["validate", "--dict-version"]).stderr).toBe(
      `error: a value is required for '--dict-version <V>' but none was supplied${TIP}`,
    );
  });

  // ---- a value outside a closed set, and an empty value (#1296) -------------
  // Exit 5 on all three already, in three sets of words; an empty value was
  // worse, read as the flag being absent.

  // Every flag with a closed set, and the set in the order the binary lists it.
  const CLOSED_SETS: [string, string, string][] = [
    ["fix", "--exclude", FIXABLE],
    ["fix", "--on-code-case", "keep, standard"],
    ["fix", "--on-date-mismatch", "values, unit"],
    ["fix", "--only", FIXABLE],
    ["merge", "--dict-rows", "keep, prune"],
    ["merge", "--mode", "autofix, report, strict"],
    ["merge", "--on-code-case", "keep, standard"],
    ["merge", "--on-missing-tran", "reconcile, error"],
    ["merge", "--on-type-clash", "error, promote, coerce, widen, round"],
    ["merge", "--row-order", "input, key"],
  ];
  const listedFor = (verb: string, flag: string): string | undefined =>
    CLOSED_SETS.find(([v, f]) => v === verb && f === flag)?.[2];

  /** A command line for `verb` that would run, writing only `never`. */
  const runnable = (verb: string, never: string): string[] =>
    verb === "fix"
      ? ["fix", CLEAN, "--fix-out", never]
      : ["merge", CLEAN, CLEAN, "--out", never];

  it("every closed-set flag is pinned", () => {
    // A mode flag added to the table without a row above would go unpinned.
    // `--dict-version` carries no set there: it is text to clap.
    const withSet = (
      census() as {
        verbs: { verb: string; args: { name: string; values: string[] }[] }[];
      }
    ).verbs.flatMap((v) =>
      v.args.filter((a) => a.values.length > 0).map((a) => [v.verb, a.name]),
    );
    expect(withSet.sort()).toEqual(
      CLOSED_SETS.map(([verb, flag]) => [verb, flag]).sort(),
    );
  });

  describe.each(["bogus", "a b", "KEEP"])("the value %j", (value) => {
    it.each(CLOSED_SETS)("%s %s", (verb, flag, listed) => {
      const never = join(tmp(), "never.ags");
      const { code, stdout, stderr } = runCli([
        ...runnable(verb, never),
        flag,
        value,
      ]);
      expect(code).toBe(5);
      expect(stderr).toBe(
        `error: invalid value '${value}' for '${flag} <${VALUE_NAMES[flag]}>'\n  [possible values: ${listed}]${TIP}`,
      );
      expect(stdout).toBe("");
      expect(existsSync(never)).toBe(false);
    });
  });

  // clap names the closest mode when one is close enough. The measure is its
  // own (Jaro similarity above 0.7), so the tip appears for the same values.
  it.each([
    ["merge", "--on-type-clash", "erro", "error"],
    ["merge", "--on-type-clash", "promot", "promote"],
    ["merge", "--on-type-clash", "rond", "round"],
    ["merge", "--on-type-clash", "coerse", "coerce"],
    ["merge", "--on-missing-tran", "reconcil", "reconcile"],
    ["merge", "--row-order", "keys", "key"],
    ["merge", "--dict-rows", "prun", "prune"],
    ["fix", "--on-code-case", "standrad", "standard"],
    ["fix", "--on-date-mismatch", "value", "values"],
    ["fix", "--on-date-mismatch", "units", "unit"],
  ])(
    "a near miss gets the binary's tip: %s %s %s",
    (verb, flag, value, similar) => {
      const { code, stderr } = runCli([
        ...runnable(verb, join(tmp(), "never.ags")),
        flag,
        value,
      ]);
      expect(code).toBe(5);
      expect(stderr).toBe(
        `error: invalid value '${value}' for '${flag} <${VALUE_NAMES[flag]}>'\n  [possible values: ${listedFor(verb, flag)}]\n\n  tip: a similar value exists: '${similar}'${TIP}`,
      );
    },
  );

  // `--out=` and `--out ''`. clap refuses an empty path and an empty mode as a
  // value not supplied, and an empty number as not a number. It takes empty
  // text (`--encoding=`, `--tran-status=`), so those are not refused here.
  const INTEGER_FLAGS = new Set([
    "--level",
    "--log-n",
    "--max-findings-per-rule",
    "--max-rows-per-group",
  ]);
  // A list flag's empty value is an empty item, refused as a value not
  // supplied (#1310).
  const LIST_FLAGS = new Set(["--exclude", "--groups", "--only"]);
  /** The line clap refuses an empty value of `flag` with, or `undefined`
   *  where it takes one. */
  const emptyRefusal = (verb: string, flag: string): string | undefined => {
    const name = VALUE_NAMES[flag];
    if (INTEGER_FLAGS.has(flag))
      return `invalid value '' for '${flag} <${name}>': cannot parse integer from empty string`;
    if (
      name === "PATH" ||
      LIST_FLAGS.has(flag) ||
      listedFor(verb, flag) !== undefined
    )
      return `a value is required for '${flag} <${name}>' but none was supplied`;
    return undefined;
  };
  const refusedEmpty = valueFlags.filter(
    ([verb, flag]) => emptyRefusal(verb, flag) !== undefined,
  );
  const takenEmpty = valueFlags.filter(
    ([verb, flag]) => emptyRefusal(verb, flag) === undefined,
  );
  describe.each([
    ["--flag=", (flag: string) => [`${flag}=`]],
    ["--flag ''", (flag: string) => [flag, ""]],
  ])("an empty value, as %s", (_form, argvFor) => {
    it.each(refusedEmpty)("%s %s is refused", (verb, flag) => {
      // A number is read by the verb, after its operands, so it is given them.
      const operands = INTEGER_FLAGS.has(flag)
        ? [CLEAN, join(tmp(), "never")].slice(0, OPERANDS[verb])
        : [];
      const { code, stdout, stderr } = runCli([
        verb,
        ...operands,
        ...argvFor(flag),
      ]);
      const listed = listedFor(verb, flag);
      expect(code).toBe(5);
      expect(stderr).toBe(
        `error: ${emptyRefusal(verb, flag)}${listed === undefined ? "" : `\n  [possible values: ${listed}]`}${TIP}`,
      );
      expect(stdout).toBe("");
    });

    it.each(takenEmpty)("%s %s is a value", (verb, flag) => {
      const { stderr } = runCli([verb, ...argvFor(flag)]);
      expect(stderr).not.toContain("a value is required for '--");
    });
  });

  it("an empty path is refused before the verb runs", () => {
    // Each of these ran as if the flag were absent, or failed on the empty
    // path it was handed.
    const dir = tmp();
    const src = join(dir, "clean.ags");
    copyFileSync(CLEAN, src);
    for (const argv of [
      ["validate", src, "--index="],
      ["validate", src, "--out", ""],
      ["certify", src, "--out="],
      ["fix", src, "--fix-out="],
      ["read", src, "--out="],
    ]) {
      const { code, stdout } = runCli(argv);
      expect([argv, code, stdout]).toEqual([argv, 5, ""]);
    }
    expect(readdirSync(dir)).toEqual(["clean.ags"]);
  });

  it.each(["--dict-version=", "--encoding="])(
    "empty text is a value, as on the binary: %s",
    (flag) => {
      expect(runCli(["validate", CLEAN, flag]).code).toBe(0);
    },
  );

  it("an edition is refused in the engine's words, with the flag's name in front", () => {
    // Text to clap, so the engine refuses a bad one. `certify` exited 6 for it.
    const editions = (census() as { editions: string[] }).editions.join("|");
    for (const verb of ["validate", "certify", "fix"]) {
      const { code, stderr } = runCli([verb, CLEAN, "--dict-version", "bogus"]);
      expect(code).toBe(5);
      expect(stderr).toBe(
        `error: --dict-version: unknown edition "bogus"; expected auto|${editions}\n`,
      );
    }
    // The engine trims, so ` 4.1 ` is an edition.
    expect(runCli(["validate", CLEAN, "--dict-version", " 4.1 "]).code).toBe(0);
  });

  // Rust's integer parse takes a leading `+` and leading zeros, so the binary
  // does. Refusing them here had no words of the binary's to use.
  it.each(["--level=+5", "--level=007"])("pack %s is a level", (flag) => {
    expect(runCli(["pack", CLEAN, join(tmp(), "o.zst"), flag]).code).toBe(0);
  });

  it("--max-findings-per-rule +1 is a count", () => {
    const { code } = runCli(["validate", DIRTY, "--max-findings-per-rule=+1"]);
    expect(code).toBe(1);
  });
});

// ---- a flag given twice, and two flags that cannot be used together ---------
// The binary refused both, exit 5 (#1296). This launcher kept the last of a
// repeated flag and ran, and worded a refused pair its own way where it refused
// it at all. The text is the Rust binary's, pinned in the wheel's suite too and
// compared across the three by `tools/xcheck/check_cli_content.py`.
describe("cli (in-process): a repeated flag and a refused pair, in the binary's words", () => {
  const TIP = "\n\nFor more information, try '--help'.\n";
  // The operands of each verb as clap writes them in its usage line.
  const USAGE_OPERANDS: Record<string, string> = {
    certify: " <FILE>",
    diff: " <FILE> <OTHER>",
    excel: " <INPUT> <OUTPUT>",
    fix: " <FILE>",
    lock: " <INPUT> <OUTPUT>",
    merge: " --out <PATH> <FILES> <FILES>...",
    pack: " <INPUT> <OUTPUT>",
    read: " <FILE> [GROUP]",
    rules: "",
    unlock: " <INPUT> <OUTPUT>",
    unpack: " <INPUT> <OUTPUT>",
    validate: " <FILE>",
  };
  interface Arg {
    name: string;
    takes_value: boolean;
    values: string[];
  }
  const tables = census() as {
    verbs: { verb: string; args: Arg[] }[];
    global_args: Arg[];
  };
  // Every (verb, flag, a value it takes) the launcher's own table declares,
  // `--quiet` included: it is declared once and reaches every verb.
  const everyFlag = tables.verbs.flatMap((v) =>
    [...v.args, ...tables.global_args]
      .filter((a) => a.name.startsWith("--"))
      .map((a): [string, string, string | undefined] => [
        v.verb,
        a.name,
        a.takes_value ? (a.values[0] ?? "x") : undefined,
      ]),
  );

  it("every verb has its usage operands pinned", () => {
    expect(Object.keys(USAGE_OPERANDS).sort()).toEqual(
      tables.verbs.map((v) => v.verb).sort(),
    );
  });

  describe.each(["separate", "equals"])(
    "a flag given twice (%s) → exit 5",
    (form) => {
      it.each(everyFlag)("%s %s", (verb, flag, value) => {
        const once =
          value === undefined
            ? [flag]
            : form === "equals"
              ? [`${flag}=${value}`]
              : [flag, value];
        const { code, stderr, stdout } = runCli([verb, ...once, ...once]);
        expect(code).toBe(5);
        expect(stdout).toBe("");
        const name =
          value === undefined ? flag : `${flag} <${VALUE_NAMES[flag]}>`;
        expect(stderr).toBe(
          `error: the argument '${name}' cannot be used multiple times\n\nUsage: lat ${verb} [OPTIONS]${USAGE_OPERANDS[verb]}${TIP}`,
        );
      });
    },
  );

  it("a flag given twice does not run the verb", () => {
    // The case that was reported: the second `--out` was used, exit 1.
    const dir = tmp();
    const [a, b] = [join(dir, "a.json"), join(dir, "b.json")];
    const { code, stdout } = runCli([CLEAN, "--out", a, "--out", b]);
    expect(code).toBe(5);
    expect(stdout).toBe("");
    expect(existsSync(a)).toBe(false);
    expect(existsSync(b)).toBe(false);
  });

  it("--quiet ahead of a verb and after it is each given once, as on the binary", () => {
    expect(runCli(["--quiet", "validate", CLEAN, "--quiet"]).code).toBe(0);
    // Twice ahead of the verb is the root command's refusal.
    const twice = runCli(["--quiet", "--quiet", "validate", CLEAN]);
    expect(twice.code).toBe(5);
    expect(twice.stderr).toBe(
      `error: the argument '--quiet' cannot be used multiple times\n\nUsage: lat [OPTIONS] <COMMAND>${TIP}`,
    );
    // With no verb written, both are the default verb's.
    const bare = runCli(["--quiet", CLEAN, "--quiet"]);
    expect(bare.code).toBe(5);
    expect(bare.stderr).toContain("Usage: lat validate [OPTIONS] <FILE>");
  });

  // Every pair clap declares as unusable together, on a command line that
  // carries the pair among other flags, with the usage line the binary prints:
  // the line as written, less the second of the pair.
  const CONFLICTS: [string[], string, string][] = [
    [
      ["validate", "F", "--json", "--ndjson"],
      "'--json' cannot be used with '--ndjson'",
      "lat validate --json <FILE>",
    ],
    [
      ["validate", "--ndjson", "F", "--quiet", "--json"],
      "'--ndjson' cannot be used with '--json'",
      "lat validate --ndjson --quiet <FILE>",
    ],
    [
      ["--quiet", "validate", "F", "--json", "--ndjson"],
      "'--json' cannot be used with '--ndjson'",
      "lat validate --json <FILE>",
    ],
    [
      ["validate", "F", "--out=O", "--warnings-as-errors", "--no-warnings"],
      "'--warnings-as-errors' cannot be used with '--no-warnings'",
      "lat validate --out <PATH> --warnings-as-errors <FILE>",
    ],
    [
      [
        "validate",
        "F",
        "--no-warnings",
        "--warnings-as-errors",
        "--json",
        "--ndjson",
      ],
      "'--no-warnings' cannot be used with '--warnings-as-errors'",
      "lat validate --no-warnings --json --ndjson <FILE>",
    ],
    [
      ["read", "F", "--json", "--csv"],
      "'--json' cannot be used with '--csv'",
      "lat read --json <FILE> [GROUP]",
    ],
    [
      ["read", "F", "LOCA", "--csv", "--json", "--out", "O"],
      "'--csv' cannot be used with '--json'",
      "lat read --csv --out <PATH> <FILE> <GROUP>",
    ],
    [
      ["fix", "F", "--in-place", "--fix-out", "O"],
      "'--in-place' cannot be used with '--fix-out <PATH>'",
      "lat fix --in-place <FILE>",
    ],
    [
      [
        "fix",
        "F",
        "--fix-out",
        "O",
        "--in-place",
        "--risky",
        "--dict-version",
        "4.1",
      ],
      "'--fix-out <PATH>' cannot be used with '--in-place'",
      "lat fix --fix-out <PATH> --risky --dict-version <V> <FILE>",
    ],
    [
      ["excel", "F", "O", "--export", "--import"],
      "'--export' cannot be used with '--import'",
      "lat excel --export <INPUT> <OUTPUT>",
    ],
    [
      ["excel", "F", "O", "--import", "--export"],
      "'--import' cannot be used with '--export'",
      "lat excel --import <INPUT> <OUTPUT>",
    ],
  ];

  it.each(CONFLICTS)("%j → exit 5", (argv, first, usage) => {
    const dir = tmp();
    const src = join(dir, "in.ags");
    const never = join(dir, "never");
    copyFileSync(CLEAN, src);
    const line = argv.map((a) =>
      a === "F" ? src : a === "O" ? never : a.replace("=O", `=${never}`),
    );
    const { code, stderr, stdout } = runCli(line);
    expect(code).toBe(5);
    expect(stdout).toBe("");
    expect(stderr).toBe(
      `error: the argument ${first}\n\nUsage: ${usage}${TIP}`,
    );
    expect(existsSync(never)).toBe(false);
    expect(readFileSync(src)).toEqual(readFileSync(CLEAN));
  });
});

// ---- fix -------------------------------------------------------------------
describe("cli (in-process): fix", () => {
  it("writes a sibling .fixed file, and the RESULT goes to stdout (#542)", () => {
    const dir = tmp();
    const src = join(dir, "data.ags");
    copyFileSync(CLEAN, src);
    const { code, stdout, stderr } = runCli(["fix", src]);
    expect(code).toBe(0);
    expect(existsSync(join(dir, "data.fixed.ags"))).toBe(true);
    // The agent-first contract routes resolved-mode RESULTS to stdout —
    // `fix`'s applied/residual line is the result, not a progress note, and
    // the other two launchers already print it there. Piping
    // `npx laterite fix f.ags | ...` must see it.
    expect(stdout).toContain("→");
    expect(stderr).not.toContain("→");
  });

  it("a landed fix names its KINDS on the result line (#542)", () => {
    // The distinct fix kinds are a FACT the other two launchers state
    // (`applied 1 fix(es) [reformat_numeric] → …`); the content gate caught
    // this launcher omitting them. A zero-fix run states no kinds anywhere —
    // every launcher prints `no fixes applicable` — so the fact is asserted
    // where it exists: on a file with a mechanical repair.
    const dir = tmp();
    const src = join(dir, "data.ags");
    copyFileSync(join(FIX, "rule8_dp_wrong_precision.ags"), src);
    const { code, stdout } = runCli(["fix", src]);
    expect(code).toBe(1); // residual findings remain
    expect(stdout).toContain("[reformat_numeric]");
  });

  it("--fix-out writes to the named path", () => {
    const dir = tmp();
    const src = join(dir, "data.ags");
    copyFileSync(CLEAN, src);
    const out = join(dir, "custom.ags");
    const { code } = runCli(["fix", src, "--fix-out", out]);
    expect(code).toBe(0);
    expect(existsSync(out)).toBe(true);
  });

  it("--in-place rewrites the input", () => {
    const dir = tmp();
    const src = join(dir, "data.ags");
    copyFileSync(CLEAN, src);
    const { code } = runCli(["fix", src, "--in-place"]);
    expect(code).toBe(0);
    expect(existsSync(src)).toBe(true);
  });

  it("--json emits the machine-readable fix report", () => {
    const dir = tmp();
    const src = join(dir, "data.ags");
    copyFileSync(CLEAN, src);
    const { code, stdout } = runCli(["fix", src, "--json"]);
    expect(code).toBe(0);
    const report = JSON.parse(stdout);
    expect(report).toHaveProperty("file");
    expect(report).toHaveProperty("dest");
    expect(report).toHaveProperty("applied");
    expect(report).toHaveProperty("residual");
  });

  it("an extension-less file fixes to `<stem>.fixed`", () => {
    const dir = tmp();
    const src = join(dir, "data"); // no extension
    copyFileSync(CLEAN, src);
    expect(runCli(["fix", src]).code).toBe(0);
    expect(existsSync(join(dir, "data.fixed"))).toBe(true);
  });

  it("a fixable-but-not-clean file: applies a fix, leaves residual, exits 1", () => {
    const dir = tmp();
    const src = join(dir, "d.ags");
    copyFileSync(join(FIX, "rule8_dp_wrong_precision.ags"), src);
    // Non-JSON: residual findings remain, so the human path returns 1.
    expect(runCli(["fix", src]).code).toBe(1);
  });

  it("--json on a file with an applied fix and residual findings", () => {
    const dir = tmp();
    const src = join(dir, "d.ags");
    copyFileSync(join(FIX, "rule8_dp_wrong_precision.ags"), src);
    const { code, stdout } = runCli(["fix", src, "--json"]);
    expect(code).toBe(1); // residual > 0
    const report = JSON.parse(stdout);
    expect(report.applied.length).toBeGreaterThan(0); // the `applied` map ran
    expect(report.residual).toBeGreaterThan(0);
  });

  it("--json keeps `line` on a whole-file fix, as null", () => {
    // Stripping a byte-order mark repairs the FILE, not a line, so the entry
    // has no line number. `--json` is a wire format: a consumer reading
    // `applied[i].line` must find the key there and null, not find it missing
    // on exactly the fixes that have no line to give.
    const dir = tmp();
    const src = join(dir, "bom.ags");
    writeFileSync(
      src,
      Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), readFileSync(CLEAN)]),
    );
    const { code, stdout } = runCli(["fix", src, "--json"]);
    expect(code).toBe(0);
    const report = JSON.parse(stdout) as {
      applied: Record<string, unknown>[];
      residual: number;
    };
    expect(report.applied.map((a) => a.kind)).toEqual(["strip_bom"]);
    expect(report.applied[0]).toHaveProperty("line", null);
    expect(report.residual).toBe(0);
    // And the repair landed: the written file is the BOM-less original.
    expect(readFileSync(join(dir, "bom.fixed.ags"))).toEqual(
      readFileSync(CLEAN),
    );
  });

  it("fix with no file → exit 5", () => {
    expect(runCli(["fix"]).code).toBe(5);
  });

  it("fix of a missing file → exit 3", () => {
    expect(runCli(["fix", "/no/such/file.ags"]).code).toBe(3);
  });
});

// ---- diff ------------------------------------------------------------------
describe("cli (in-process): diff", () => {
  it("identical files → the header and a zero total, not a bare shrug", () => {
    // 'no differences' used to be the whole output — fewer facts than the other
    // two launchers state (header + totals), a contract breach, not layout (#542).
    const { code, stdout } = runCli(["diff", CLEAN, CLEAN]);
    expect(code).toBe(0);
    expect(stdout).toContain(`${CLEAN} → ${CLEAN}`);
    expect(stdout).toContain("total: +0 -0 ~0");
  });

  it("differing files → header, per-group +/-/~ lines and the total (#542)", () => {
    const { code, stdout } = runCli(["diff", MERGE_A, MERGE_B]);
    expect(code).toBe(0);
    expect(stdout).toContain(`${MERGE_A} → ${MERGE_B}`);
    expect(stdout).toMatch(/[A-Z]{4}: \+\d+ -\d+ ~\d+/);
    expect(stdout).toMatch(/total: \+\d+ -\d+ ~\d+/);
  });

  it("--json emits the delta as JSON", () => {
    const { code, stdout } = runCli(["diff", CLEAN, CLEAN, "--json"]);
    expect(code).toBe(0);
    expect(JSON.parse(stdout)).toHaveProperty("groups");
  });

  it("diff with one file → exit 5", () => {
    expect(runCli(["diff", CLEAN]).code).toBe(5);
  });

  it("diff of a missing file → exit 3", () => {
    expect(runCli(["diff", CLEAN, "/no/such/file.ags"]).code).toBe(3);
  });

  it("diff against a file that is not AGS4 → exit 4, and no delta is printed", () => {
    // The file exists, so this is not the missing-file case above: the engine
    // refuses it, and the refusal must arrive as its own exit code with the
    // reason — not as an empty delta that reads like "nothing changed".
    const notAgs = join(tmp(), "notes.txt");
    writeFileSync(notAgs, "site visit notes, nothing to do with AGS4\n");
    const { code, stdout, stderr } = runCli(["diff", CLEAN, notAgs]);
    expect(code).toBe(4);
    expect(stderr).toContain("not a parseable AGS4 file");
    expect(stdout).toBe("");
  });

  it("diff with an edition that does not exist → exit 5, naming the real ones", () => {
    const { code, stdout, stderr } = runCli([
      "diff",
      CLEAN,
      CLEAN,
      "--dict-version",
      "9.9",
    ]);
    expect(code).toBe(5);
    expect(stderr).toContain("9.9");
    expect(stderr).toContain("4.2");
    expect(stdout).toBe("");
  });

  it("merge with a partial --tran-* stamp → exit 5, in the binary's words (#1417)", () => {
    const out = join(tmp(), "m.ags");
    const { code, stderr } = runCli([
      "merge",
      CLEAN,
      CLEAN,
      "--out",
      out,
      "--tran-issue",
      "1",
    ]);
    expect(code).toBe(5);
    expect(stderr).toBe(
      "error: incomplete TRAN: missing date, producer, recipient, status. All " +
        "five are REQUIRED headings (TRAN_ISNO/DATE/PROD/RECV/STAT), so a " +
        "partial stamp would emit a TRAN that fails Rule 10b. Supply all " +
        "five, or none to omit TRAN and let Rule 14 report the gap.\n" +
        "       flags: --tran-issue --tran-date --tran-producer " +
        "--tran-recipient --tran-status\n",
    );
    expect(existsSync(out)).toBe(false);
  });

  it("read of a DATA row before any GROUP → exit 4, as the binary (#1417)", () => {
    const f = resolve(
      pkgDir,
      "..",
      "laterite-ags4-xcheck",
      "cases",
      "inputs",
      "data_before_group.ags",
    );
    for (const argv of [
      ["read", f],
      ["read", f, "PROJ"],
    ]) {
      const { code, stdout, stderr } = runCli(argv);
      expect(code).toBe(4);
      expect(stdout).toBe("");
      expect(stderr).toBe("error: schema error: DATA row before any GROUP\n");
    }
  });

  it("diff and merge refuse excess fields, exit 6 naming the flag, unless truncated (#1423)", () => {
    const excess = resolve(
      pkgDir,
      "..",
      "laterite-ags4-xcheck",
      "cases",
      "inputs",
      "excess_fields.ags",
    );
    const out = join(tmp(), "m.ags");
    for (const argv of [
      ["diff", excess, excess],
      ["merge", excess, excess, "--out", out],
    ]) {
      const { code, stderr } = runCli(argv);
      expect(code).toBe(6);
      expect(stderr).toMatch(
        /^error: row at line 11 in group "LOCA" has 3 field\(s\) but "LOCA" declares 2 heading\(s\)/,
      );
      expect(stderr).toContain(
        "Re-read with --truncate-excess-fields to discard them deliberately.\n",
      );
      expect(runCli([...argv, "--truncate-excess-fields"]).code).toBe(0);
    }
  });
});

// ---- merge -----------------------------------------------------------------
describe("cli (in-process): merge", () => {
  it("--on-type-clash coerce merges → exit 0, writes the file, human summary", () => {
    const out = join(tmp(), "merged.ags");
    const { code, stdout } = runCli([
      "merge",
      MERGE_A,
      MERGE_B,
      "--out",
      out,
      "--on-type-clash",
      "coerce",
    ]);
    expect(code).toBe(0);
    expect(existsSync(out)).toBe(true);
    expect(stdout).toContain("merged");
  });

  it("--json uses the WIRE spelling `winner_file`", () => {
    const out = join(tmp(), "merged.ags");
    const { code, stdout } = runCli([
      "merge",
      MERGE_A,
      MERGE_B,
      "--out",
      out,
      "--on-type-clash",
      "coerce",
      "--json",
    ]);
    expect(code).toBe(0);
    const summary = JSON.parse(stdout);
    expect(summary.bytes).toBeGreaterThan(0);
    for (const r of summary.revisions) {
      expect(r).toHaveProperty("winner_file");
      expect(r).not.toHaveProperty("winnerFile");
    }
  });

  it("--tran-description / --tran-remarks reach the merged bytes", () => {
    // OTHER headings, so outside tranFromFlags' all-five-or-none rule and down a
    // different arm of it. The census pins that this launcher DECLARES the two
    // flags; this pins that it acts on them, by reading what it wrote.
    const out = join(tmp(), "stamped.ags");
    const { code } = runCli([
      "merge",
      MERGE_A,
      MERGE_B,
      "--out",
      out,
      "--on-type-clash",
      "coerce",
      "--tran-issue",
      "9",
      "--tran-date",
      "2024-06-01",
      "--tran-producer",
      "Merger",
      "--tran-recipient",
      "Client",
      "--tran-status",
      "Merged",
      "--tran-description",
      "Combined ground investigation",
      "--tran-remarks",
      "Supersedes the first issue",
    ]);
    expect(code).toBe(0);
    const merged = readFileSync(out, "utf8");
    expect(merged).toContain("Combined ground investigation");
    expect(merged).toContain("Supersedes the first issue");
  });

  it("a TYPE clash under the default (error) mode → exit 6", () => {
    const out = join(tmp(), "merged.ags");
    expect(runCli(["merge", MERGE_A, MERGE_B, "--out", out]).code).toBe(6);
  });

  // The fixtures type LOCA_NATE 2DP in A and X in B. Promote used to fall back
  // to X with a warning; it asked for numbers, so it now stops (#1276).
  it("--on-type-clash promote stops on a clash it cannot join → exit 6, nothing written", () => {
    const out = join(tmp(), "merged.ags");
    const { code, stderr } = runCli([
      "merge",
      MERGE_A,
      MERGE_B,
      "--out",
      out,
      "--on-type-clash",
      "promote",
    ]);
    expect(code).toBe(6);
    expect(stderr).toContain("on_type_clash=promote");
    expect(stderr).toContain("LOCA.LOCA_NATE");
    expect(existsSync(out)).toBe(false);
  });

  // #1332: once `u` is `U` the two samples differ only in 1.5 / 1.50, one
  // value to merge. The guard compared the KEY as text and wrote one sample.
  it("--on-code-case standard folding two samples by value → exit 6, nothing written", () => {
    const dir = tmp();
    const delivery = (top: string, code: string) =>
      [
        '"GROUP","ABBR"',
        '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
        '"UNIT","","",""',
        '"TYPE","X","X","X"',
        `"DATA","SAMP_TYPE","${code}","d"`,
        '"GROUP","SAMP"',
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID"',
        '"UNIT","","m","","",""',
        '"TYPE","ID","2DP","X","PA","ID"',
        `"DATA","BH1","${top}","1","${code}","S1"`,
        "",
      ].join("\r\n");
    const a = join(dir, "a.ags");
    const b = join(dir, "b.ags");
    const out = join(dir, "m.ags");
    writeFileSync(a, delivery("1.5", "u"));
    writeFileSync(b, delivery("1.50", "U"));
    const { code, stderr } = runCli([
      "merge",
      a,
      b,
      "--out",
      out,
      "--on-code-case",
      "standard",
    ]);
    expect(code).toBe(6);
    expect(stderr).toContain("key collision in SAMP");
    expect(existsSync(out)).toBe(false);
  });

  it("--on-type-clash round rounds an all-nDP clash and reports the count", () => {
    const dir = tmp();
    const gl = (ty: string, id: string, v: string): string =>
      [
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID","LOCA_GL"',
        '"UNIT","","m"',
        `"TYPE","ID","${ty}"`,
        `"DATA","${id}","${v}"`,
        "",
      ].join("\r\n");
    const a = join(dir, "a.ags");
    const b = join(dir, "b.ags");
    const out = join(dir, "m.ags");
    writeFileSync(a, gl("2DP", "BH1", "12.55"));
    writeFileSync(b, gl("1DP", "BH2", "8.5"));
    const { code, stdout } = runCli([
      "merge",
      a,
      b,
      "--out",
      out,
      "--on-type-clash",
      "round",
    ]);
    expect(code).toBe(0);
    expect(readFileSync(out, "utf8")).toContain('"DATA","BH1","12.6"');
    expect(stdout).toContain("type_rounded");
    expect(stdout).toContain("1 value(s) lost");
  });

  it("a typo'd mode is rejected → exit 5 (not treated as `error`)", () => {
    const out = join(tmp(), "merged.ags");
    expect(
      runCli([
        "merge",
        MERGE_A,
        MERGE_B,
        "--out",
        out,
        "--on-type-clash",
        "promot",
      ]).code,
    ).toBe(5);
  });

  it.each([
    ["--on-missing-tran", "recncile", "reconcile"],
    ["--dict-rows", "kep", "keep"],
  ])(
    "a typo'd %s is refused by name, with the modes it could have been",
    (flag, typo, real) => {
      // Each of these flags has a default, so a typo that fell through would
      // quietly run the merge under the default and write a file — the user
      // asked for one behaviour and got another with exit 0. The message is
      // what lets them fix it without opening the guide.
      const out = join(tmp(), "merged.ags");
      const { code, stderr } = runCli([
        "merge",
        MERGE_A,
        MERGE_B,
        "--out",
        out,
        "--on-type-clash",
        "coerce",
        flag,
        typo,
      ]);
      expect(code).toBe(5);
      expect(stderr).toContain(flag);
      expect(stderr).toContain(`'${typo}'`);
      expect(stderr).toContain(real);
      expect(existsSync(out)).toBe(false);
    },
  );

  it("a --recode file that is not there → exit 3, on merge and on fix alike", () => {
    // One reader serves both verbs so they cannot disagree. A missing map is
    // a missing FILE (3), not a malformed map (5) — and neither verb may go
    // on to write output as though no recode had been asked for.
    const dir = tmp();
    const recode = join(dir, "no-such-recode.json");
    const out = join(dir, "merged.ags");
    const merged = runCli([
      "merge",
      MERGE_A,
      MERGE_B,
      "--out",
      out,
      "--on-type-clash",
      "coerce",
      "--recode",
      recode,
    ]);
    expect(merged.code).toBe(3);
    expect(merged.stderr).toContain(recode);
    expect(existsSync(out)).toBe(false);

    const src = join(dir, "data.ags");
    copyFileSync(CLEAN, src);
    const fixed = runCli(["fix", src, "--recode", recode]);
    expect(fixed.code).toBe(3);
    expect(fixed.stderr).toContain(recode);
    expect(existsSync(join(dir, "data.fixed.ags"))).toBe(false);
  });

  it("a --recode file that is not JSON → exit 5, naming the flag and the file", () => {
    // The other half of the split above: the file is there, so this is a bad
    // ARGUMENT (5). A hand-edited map with a trailing comma is the likely way
    // here, and a bare parser message with no file in it does not say which
    // of the several inputs on the command line to open.
    const dir = tmp();
    const recode = join(dir, "recode.json");
    writeFileSync(recode, '{"SAMP_TYPE": {"u": "U",}}');
    const out = join(dir, "merged.ags");
    const { code, stderr } = runCli([
      "merge",
      MERGE_A,
      MERGE_B,
      "--out",
      out,
      "--on-type-clash",
      "coerce",
      "--recode",
      recode,
    ]);
    expect(code).toBe(5);
    expect(stderr).toContain(`--recode ${recode}`);
    expect(existsSync(out)).toBe(false);
  });

  it("an --out that cannot be written → exit 3, naming the path", () => {
    // The merge itself succeeded; only the write failed. Without the path in
    // the message the user sees a bare ENOENT after naming two inputs that do
    // exist, and goes looking at the wrong files.
    const out = join(tmp(), "no-such-dir", "merged.ags");
    const { code, stdout, stderr } = runCli([
      "merge",
      MERGE_A,
      MERGE_B,
      "--out",
      out,
      "--on-type-clash",
      "coerce",
    ]);
    expect(code).toBe(3);
    expect(stderr).toContain(`writing ${out}`);
    // No summary of a merge that was never delivered.
    expect(stdout).toBe("");
  });

  it("needs at least two files → exit 5", () => {
    const out = join(tmp(), "merged.ags");
    expect(runCli(["merge", MERGE_A, "--out", out]).code).toBe(5);
  });

  it("--out is required → exit 5", () => {
    expect(runCli(["merge", MERGE_A, MERGE_B]).code).toBe(5);
  });

  it("a missing input → exit 3", () => {
    const out = join(tmp(), "merged.ags");
    expect(
      runCli(["merge", MERGE_A, "/no/such/file.ags", "--out", out]).code,
    ).toBe(3);
  });
});

// ---- certify ---------------------------------------------------------------
describe("cli (in-process): certify", () => {
  it("mints a certificate and prints its path to stdout → exit 0", () => {
    const dir = tmp();
    const src = join(dir, "clean.ags");
    writeFileSync(src, readFileSync(CLEAN));
    const { code, stdout } = runCli(["certify", src]);
    expect(code).toBe(0);
    expect(stdout).toContain("certificate written to");
  });

  it("--out places the certificate at the named path", () => {
    const dir = tmp();
    const src = join(dir, "clean.ags");
    writeFileSync(src, readFileSync(CLEAN));
    const cert = join(dir, "custom.ags.idx");
    const { code } = runCli(["certify", src, "--out", cert]);
    expect(code).toBe(0);
    expect(existsSync(cert)).toBe(true);
  });

  it("a file with findings cannot be certified → exit 1", () => {
    const dir = tmp();
    const src = join(dir, "dirty.ags");
    writeFileSync(src, readFileSync(DIRTY));
    const { code, stderr } = runCli(["certify", src]);
    expect(code).toBe(1);
    expect(stderr).toContain("cannot certify");
  });

  it("certify of a non-AGS file → the engine error is mapped (exit 4)", () => {
    // Not a 'cannot certify' finding-count refusal — the file cannot be parsed at all,
    // so this exercises certify's OTHER catch arm (exitCodeFor → not_ags4 → 4).
    const g = join(tmp(), "notags.txt");
    writeFileSync(g, "this is not an AGS4 file\n");
    expect(runCli(["certify", g]).code).toBe(4);
  });

  it("certify with no file → exit 5", () => {
    expect(runCli(["certify"]).code).toBe(5);
  });

  it("certify of a missing file → exit 3", () => {
    expect(runCli(["certify", "/no/such/file.ags"]).code).toBe(3);
  });
});

// ---- rules -----------------------------------------------------------------
describe("cli (in-process): rules", () => {
  it("the HUMAN view lists the rules", () => {
    const { code, stdout } = runCli(["rules"]);
    expect(code).toBe(0);
    expect(stdout).toContain("Rule");
    expect(stdout.trimEnd().split("\n").length).toBeGreaterThan(20);
  });

  it("--json emits the rules_meta catalogue", () => {
    const { code, stdout } = runCli(["rules", "--json"]);
    expect(code).toBe(0);
    expect(JSON.parse(stdout).rules.length).toBeGreaterThan(20);
  });
});

// ---- transport -------------------------------------------------------------
describe("cli (in-process): transport", () => {
  it("pack → unpack round-trips losslessly", () => {
    const dir = tmp();
    const packed = join(dir, "p.zst");
    const back = join(dir, "back.ags");
    expect(runCli(["pack", CLEAN, packed]).code).toBe(0);
    expect(runCli(["unpack", packed, back]).code).toBe(0);
    expect(readFileSync(back)).toEqual(readFileSync(CLEAN));
  });

  it("pack --level reaches the compressor, and any level still unpacks", () => {
    // A flag that is accepted and dropped looks exactly like one that works
    // until the output is compared — so compare it. The input is large and
    // repetitive enough that the lowest and highest levels cannot tie.
    const dir = tmp();
    const src = join(dir, "many-holes.ags");
    const rows = Array.from({ length: 400 }, (_, i) => {
      const id = `BH${String(i + 1).padStart(4, "0")}`;
      const gl = ((i * 37) % 1000) / 10;
      return `"DATA","${id}","${gl.toFixed(2)}","trial pit ${(i * 7) % 13} by the east fence"\r\n`;
    });
    writeFileSync(
      src,
      '"GROUP","LOCA"\r\n' +
        '"HEADING","LOCA_ID","LOCA_GL","LOCA_REM"\r\n' +
        '"UNIT","","m",""\r\n' +
        '"TYPE","ID","2DP","X"\r\n' +
        rows.join(""),
    );
    const fast = join(dir, "fast.zst");
    const small = join(dir, "small.zst");
    expect(runCli(["pack", src, fast, "--level", "1"]).code).toBe(0);
    expect(runCli(["pack", src, small, "--level", "19"]).code).toBe(0);
    expect(readFileSync(small).length).toBeLessThan(readFileSync(fast).length);

    for (const packed of [fast, small]) {
      const back = `${packed}.ags`;
      expect(runCli(["unpack", packed, back]).code).toBe(0);
      expect(readFileSync(back)).toEqual(readFileSync(src));
    }
  });

  it(
    "lock → unlock round-trips with a --password-file",
    { timeout: 60_000 },
    () => {
      const dir = tmp();
      const pw = join(dir, "pw.txt");
      writeFileSync(pw, "correct horse battery staple\n");
      const locked = join(dir, "l.age");
      const back = join(dir, "back.ags");
      // A low --log-n keeps scrypt fast for the test (unlock reads the stored params).
      expect(
        runCli(["lock", CLEAN, locked, "--password-file", pw, "--log-n", "10"])
          .code,
      ).toBe(0);
      expect(runCli(["unlock", locked, back, "--password-file", pw]).code).toBe(
        0,
      );
      expect(readFileSync(back)).toEqual(readFileSync(CLEAN));
    },
  );

  it(
    "lock reads the passphrase from $LAT_TRANSPORT_PASSWORD when no file is given",
    { timeout: 60_000 },
    () => {
      const dir = tmp();
      const locked = join(dir, "l.age");
      const prev = process.env.LAT_TRANSPORT_PASSWORD;
      process.env.LAT_TRANSPORT_PASSWORD = "env-secret";
      try {
        expect(runCli(["lock", CLEAN, locked, "--log-n", "10"]).code).toBe(0);
      } finally {
        if (prev === undefined) delete process.env.LAT_TRANSPORT_PASSWORD;
        else process.env.LAT_TRANSPORT_PASSWORD = prev;
      }
      expect(existsSync(locked)).toBe(true);
    },
  );

  it("lock with neither a file nor $LAT_TRANSPORT_PASSWORD fails", () => {
    // resolvePassword's fail(5) is the real branch under test. In the SUBPROCESS
    // (cli.test.ts, the exit-code authority) the real process.exit(5) halts there;
    // in-process the exit mock THROWS, and that throw is caught by runTransport's own
    // try/catch, which re-fails with 6 — a mock artifact, not the shipped behaviour.
    // So assert only that it fails (the fail branch is exercised either way).
    const dir = tmp();
    const prev = process.env.LAT_TRANSPORT_PASSWORD;
    delete process.env.LAT_TRANSPORT_PASSWORD;
    try {
      expect(runCli(["lock", CLEAN, join(dir, "l.age")]).code).toBeGreaterThan(
        0,
      );
    } finally {
      if (prev !== undefined) process.env.LAT_TRANSPORT_PASSWORD = prev;
    }
  });

  // `--level` and `--log-n` went through `Number(...)` unchecked (#1275): a typo
  // packed at the default and exited 0, so the caller believed the level took.
  it.each(["abc", "1.5", "-1.5", "23", "999", "-131073", ""])(
    "pack --level %j is refused → exit 5, and nothing is written",
    (level) => {
      const out = join(tmp(), "p.zst");
      const { code, stderr } = runCli(["pack", CLEAN, out, `--level=${level}`]);
      expect(code).toBe(5);
      expect(stderr).toContain("--level");
      expect(existsSync(out)).toBe(false);
    },
  );

  // Every level zstd has is accepted: both ends of its range, 0 (its own
  // default) and a negative (fast) level, in either spelling of the flag.
  it.each(["--level=22", "--level=0", "--level=-1", "--level -1"])(
    "pack %s is a level zstd has → 0, and it unpacks",
    (flag) => {
      const dir = tmp();
      const packed = join(dir, "p.zst");
      const back = join(dir, "back.ags");
      expect(runCli(["pack", CLEAN, packed, ...flag.split(" ")]).code).toBe(0);
      expect(runCli(["unpack", packed, back]).code).toBe(0);
      expect(readFileSync(back)).toEqual(readFileSync(CLEAN));
    },
  );

  it("pack --level at zstd's minimum is accepted", () => {
    const out = join(tmp(), "p.zst");
    expect(runCli(["pack", CLEAN, out, "--level=-131072"]).code).toBe(0);
  });

  // A whole number scrypt cannot use reached the library and exited 6, where
  // any other bad `--log-n` exited 5. A passphrase IS supplied here, so the
  // exit code can only come from the flag.
  it.each(["0", "21", "255"])(
    "lock --log-n %s is outside the usable range → exit 5, not 6",
    (logN) => {
      const dir = tmp();
      const pw = join(dir, "pw.txt");
      writeFileSync(pw, "hunter2\n");
      const out = join(dir, "l.age");
      const { code, stderr } = runCli([
        "lock",
        CLEAN,
        out,
        "--password-file",
        pw,
        `--log-n=${logN}`,
      ]);
      expect(code).toBe(5);
      expect(stderr).toContain("--log-n");
      expect(existsSync(out)).toBe(false);
    },
  );

  it.each(["abc", "1.5", "-1", "300", "", "0", "21"])(
    "lock --log-n %j is refused → exit 5, before a passphrase is asked for",
    (logN) => {
      // No passphrase is supplied at all: a bad value must be refused first, as
      // the binary's argument parser refuses it before it resolves one.
      const prev = process.env.LAT_TRANSPORT_PASSWORD;
      delete process.env.LAT_TRANSPORT_PASSWORD;
      try {
        const out = join(tmp(), "l.age");
        const { code, stderr } = runCli([
          "lock",
          CLEAN,
          out,
          `--log-n=${logN}`,
        ]);
        expect(code).toBe(5);
        expect(stderr).toContain("--log-n");
        expect(existsSync(out)).toBe(false);
      } finally {
        if (prev !== undefined) process.env.LAT_TRANSPORT_PASSWORD = prev;
      }
    },
  );

  it("lock --level out of range is refused → exit 5", () => {
    const { code, stderr } = runCli([
      "lock",
      CLEAN,
      join(tmp(), "l.age"),
      "--level",
      "999",
    ]);
    expect(code).toBe(5);
    expect(stderr).toContain("--level");
  });

  it("pack with a missing operand → exit 5", () => {
    expect(runCli(["pack", CLEAN]).code).toBe(5);
  });

  it("pack of a missing input → exit 3", () => {
    expect(
      runCli(["pack", "/no/such/file.ags", join(tmp(), "p.zst")]).code,
    ).toBe(3);
  });

  it("unpack of a non-archive → exit 6", () => {
    const dir = tmp();
    const notZst = join(dir, "notzst.bin");
    writeFileSync(notZst, "definitely not a zstd frame");
    expect(runCli(["unpack", notZst, join(dir, "out.ags")]).code).toBe(6);
  });
});

// ---- excel -----------------------------------------------------------------
describe("cli (in-process): excel", () => {
  it("export → import round-trips (direction inferred from the extension)", () => {
    const dir = tmp();
    const xlsx = join(dir, "out.xlsx");
    const back = join(dir, "back.ags");
    const exported = runCli(["excel", CLEAN, xlsx]);
    expect(exported.code).toBe(0);
    expect(exported.stderr).toBe(
      `exported ${CLEAN} → ${xlsx} (4 sheet(s), 6 row(s))\n`,
    );
    expect(existsSync(xlsx)).toBe(true);
    expect(runCli(["excel", xlsx, back]).code).toBe(0);
    expect(existsSync(back)).toBe(true);
  });

  it("--export forces the AGS4 → xlsx direction", () => {
    const dir = tmp();
    const out = join(dir, "forced.data"); // extension would otherwise be ambiguous
    const { code } = runCli(["excel", CLEAN, out, "--export"]);
    expect(code).toBe(0);
    expect(existsSync(out)).toBe(true);
  });

  it("an ambiguous output extension → exit 5", () => {
    expect(runCli(["excel", CLEAN, join(tmp(), "x.dat")]).code).toBe(5);
  });

  it("excel with a missing operand → exit 5", () => {
    expect(runCli(["excel", CLEAN]).code).toBe(5);
  });

  it("excel of a missing input → exit 3", () => {
    expect(
      runCli(["excel", "/no/such/file.ags", join(tmp(), "o.xlsx")]).code,
    ).toBe(3);
  });

  it("excel refuses a repeated heading, and the flag it names writes the workbook", () => {
    const dir = tmp();
    const beside = join(dir, "beside.ags");
    const xlsx = join(dir, "out.xlsx");
    writeFileSync(beside, `${PROJ}\r\n${DUP}`);

    const refused = runCli(["excel", beside, xlsx]);
    expect(refused.code).toBe(6);
    expect(refused.stderr).toBe(EXCEL_REFUSAL);
    expect(existsSync(xlsx)).toBe(false);

    const written = runCli([
      "excel",
      beside,
      xlsx,
      "--recover-duplicate-headings",
    ]);
    expect(written.code).toBe(0);
    // The converter's counts, as the binary prints them.
    expect(written.stderr).toBe(
      `exported ${beside} → ${xlsx} (2 sheet(s), 2 row(s))\n`,
    );
    // The import names the column it drops, here and nowhere else.
    const back2 = join(dir, "back.ags");
    expect(runCli(["excel", xlsx, back2]).stderr).toBe(
      `imported ${xlsx} → ${back2} (2 sheet(s), 2 row(s))\n` +
        "  warning: Column LOCA_ID__2 dropped as name does not conform to AGS4 Rule 19.\n",
    );
    // Both groups. The suffixed column is no AGS4 heading, so the import
    // names it as it drops it.
    using back = read(fromExcel(xlsx));
    expect(back.groups).toEqual(["PROJ", "LOCA"]);
    expect(back.headings("LOCA")).toEqual(["LOCA_ID", "LOCA_GL"]);
  });

  it("a refusal under the recovery flag does not offer that flag", () => {
    // The name the flag would give the second `LOCA_ID` is a heading already,
    // so the flag cannot read the group, and the refusal used to end by
    // offering it.
    const dir = tmp();
    const taken = join(dir, "taken.ags");
    const xlsx = join(dir, "out.xlsx");
    const flag = "--recover-duplicate-headings";
    writeFileSync(taken, `${PROJ}\r\n${DUP.replace("LOCA_GL", "LOCA_ID__2")}`);

    const readIt = runCli(["read", taken, "LOCA", flag]);
    expect(readIt.code).toBe(6);
    expect(readIt.stderr).toBe(
      `error: group 'LOCA' cannot be read as a table even with ${flag}: the ` +
        "name that flag gives a repeated heading, 'LOCA_ID__2', is already a " +
        "heading of the group (AGS4 Rule 7). `lat fix --risky` renames the " +
        "repeat; the other groups in this file read as usual.\n",
    );
    const write = runCli(["excel", taken, xlsx, flag]);
    expect(write.code).toBe(6);
    expect(write.stderr).toBe(
      `error: group 'LOCA' cannot be written as a worksheet even with ${flag}: ` +
        "the name that flag gives a repeated heading, 'LOCA_ID__2', is already " +
        "a heading of the group (AGS4 Rule 7). `lat fix --risky` renames the " +
        "repeat.\n",
    );
    expect(existsSync(xlsx)).toBe(false);
    // Without the flag the refusal is the usual one, which does offer it.
    expect(runCli(["read", taken, "LOCA"]).stderr).toBe(READ_REFUSAL);
    expect(runCli(["excel", taken, xlsx]).stderr).toBe(EXCEL_REFUSAL);
  });

  it("import of a file that is not a real workbook → exit 6", () => {
    // `--import` forces the .xlsx → .ags direction; fromExcel throws on the bogus
    // input, which the verb maps to 6 (the excel catch arm).
    const dir = tmp();
    const bogus = join(dir, "bogus.xlsx");
    writeFileSync(bogus, "not really a workbook");
    expect(
      runCli(["excel", bogus, join(dir, "out.ags"), "--import"]).code,
    ).toBe(6);
  });
});

// ---- the flags #1310 added --------------------------------------------------
// The binary's tests (`cli_verbs.rs`) pin the same outcomes, and the content
// gate holds the three launchers' words equal.
describe("the flags #1310 added", () => {
  const INPUTS = resolve(
    pkgDir,
    "..",
    "laterite-ags4-xcheck",
    "cases",
    "inputs",
  );
  const CP1252 = join(INPUTS, "cp1252_cell.ags");
  const RULE8 = join(FIX, "rule8_dp_wrong_precision.ags");

  it("read --encoding reads a file the default refuses", () => {
    // Not AGS4 to read, exit 4, as `lat validate` refuses it (#1374).
    const refused = runCli(["read", CP1252, "PROJ", "--csv"]);
    expect([refused.code, refused.stderr]).toEqual([
      4,
      "error: input is not valid UTF-8\n",
    ]);
    const r = runCli(["read", CP1252, "PROJ", "--csv", "--encoding", "cp1252"]);
    expect([r.code, r.stdout]).toEqual([
      0,
      "PROJ_ID,PROJ_NAME\nP1,Café at 5°\n",
    ]);
  });

  it("excel --groups writes only the named groups, in their order", () => {
    const dir = tmp();
    const xlsx = join(dir, "out.xlsx");
    const r = runCli([
      "excel",
      join(INPUTS, "diff_base.ags"),
      xlsx,
      "--groups",
      "LOCA,NOPE,PROJ",
    ]);
    expect(r.code).toBe(0);
    expect(r.stderr).toContain(
      "(2 sheet(s), 3 row(s))\n  warning: skip NOPE: not in parsed AGS4 input\n",
    );
    const back = join(dir, "back.ags");
    expect(runCli(["excel", xlsx, back]).code).toBe(0);
    const body = readFileSync(back, "utf8");
    expect(body.indexOf('"LOCA"')).toBeLessThan(body.indexOf('"PROJ"'));
  });

  it("excel --groups refuses only a named group that repeats a heading", () => {
    const xlsx = join(tmp(), "out.xlsx");
    const twice = join(INPUTS, "repeated_heading.ags");
    expect(runCli(["excel", twice, xlsx, "--groups", "PROJ,SAMP"]).code).toBe(
      0,
    );
    const r = runCli(["excel", twice, xlsx, "--groups", "SAMP,LOCA"]);
    expect(r.code).toBe(6);
    expect(r.stderr).toMatch(
      /^error: group 'LOCA' repeats the heading 'LOCA_ID'/,
    );
  });

  it("excel --encoding decodes the source before export", () => {
    const dir = tmp();
    const xlsx = join(dir, "out.xlsx");
    expect(runCli(["excel", CP1252, xlsx]).code).toBe(4);
    expect(runCli(["excel", CP1252, xlsx, "--encoding", "cp1252"]).code).toBe(
      0,
    );
    const back = join(dir, "back.ags");
    expect(runCli(["excel", xlsx, back]).code).toBe(0);
    const body = readFileSync(back, "utf8");
    expect(body).toContain("Café at 5°");
    expect(body).toContain("½ m below");
  });

  it.each([
    ["--groups", "LOCA"],
    ["--encoding", "cp1252"],
  ])("excel refuses %s on an import", (flag, value) => {
    const never = join(tmp(), "never.ags");
    const r = runCli(["excel", CLEAN, never, flag, value]);
    expect([r.code, r.stdout, r.stderr]).toEqual([
      5,
      "",
      `error: ${flag} applies only to an export (→ .xlsx), and this is an import (→ .ags)\n`,
    ]);
    expect(existsSync(never)).toBe(false);
  });

  it.each([
    [[], 1],
    [["--only", "8"], 1],
    [["--only", "4,16"], 0],
    [["--exclude", "8"], 0],
    [["--exclude", "4"], 1],
  ])("fix %j applies %i fix(es)", (selection, applied) => {
    const out = join(tmp(), "out.ags");
    const r = runCli(["fix", RULE8, "--fix-out", out, "--json", ...selection]);
    expect(r.code).toBe(1);
    const report = JSON.parse(r.stdout) as { applied: unknown[] };
    expect(report.applied).toHaveLength(applied);
  });

  it("fix refuses a repair its selection leaves out", () => {
    const dir = tmp();
    const src = join(dir, "dirty.ags");
    copyFileSync(RULE8, src);
    const recode = runCli([
      "fix",
      src,
      "--only",
      "8",
      "--on-code-case",
      "standard",
    ]);
    expect([recode.code, recode.stderr]).toEqual([
      5,
      "error: --recode / --on-code-case standard ask for an ABBR code rewrite, " +
        'which is a rule "16" repair, but --only / --exclude leave rule "16" out\n',
    ]);
    const unit = ["fix", src, "--exclude", "8", "--on-date-mismatch", "unit"];
    const r = runCli([...unit, "--risky"]);
    expect([r.code, r.stderr]).toEqual([
      5,
      'error: --on-date-mismatch unit is a rule "8" repair, but --only / ' +
        '--exclude leave rule "8" out\n',
    ]);
    // Without --risky the engine's refusal comes first, as on the binary.
    const first = runCli(unit);
    expect(first.code).toBe(5);
    expect(first.stderr).toContain("ask for the risky fixes as well");
    expect(readdirSync(dir)).toEqual(["dirty.ags"]);
  });

  it("fix --only names the item outside the set", () => {
    const r = runCli(["fix", CLEAN, "--only", "8,9"]);
    expect([r.code, r.stderr]).toEqual([
      5,
      `error: invalid value '9' for '--only <RULES>'\n  [possible values: ${FIXABLE}]\n\nFor more information, try '--help'.\n`,
    ]);
  });

  it("diff --max-rows-per-group caps the rows listed, not the counts", () => {
    const a = join(INPUTS, "diff_base.ags");
    const b = join(INPUTS, "diff_rev_facts.ags");
    type Group = Record<string, unknown> & { code: string; rows: unknown[] };
    const loca = (...extra: string[]): Group => {
      const r = runCli(["diff", a, b, "--json", ...extra]);
      expect(r.code).toBe(0);
      const { groups } = JSON.parse(r.stdout) as { groups: Group[] };
      const g = groups.find((x) => x.code === "LOCA");
      if (g === undefined) throw new Error("no LOCA delta");
      return g;
    };
    const whole = loca();
    expect(whole.rows).toHaveLength(3);
    for (const [cap, listed] of [
      ["1", 1],
      ["0", 0],
    ] as const) {
      const capped = loca("--max-rows-per-group", cap);
      expect(capped.rows).toHaveLength(listed);
      for (const count of ["added", "removed", "changed"])
        expect(capped[count]).toBe(whole[count]);
    }
  });
});

// ---- the Node `lat` says what the binary says (#1418) -----------------------
describe("cli (in-process): the binary's words (#1418)", () => {
  const INPUTS = resolve(
    pkgDir,
    "..",
    "laterite-ags4-xcheck",
    "cases",
    "inputs",
  );
  const TIP = "\n\nFor more information, try '--help'.\n";

  it.each([
    [["--json"], "lat [OPTIONS] <COMMAND>"],
    [["--quiet", "--json"], "lat --quiet <COMMAND>"],
  ])("a verb's flag before the verb is refused: %j", (lead, usage) => {
    const { code, stdout, stderr } = runCli([...lead, "validate", CLEAN]);
    expect([code, stdout]).toEqual([5, ""]);
    expect(stderr).toBe(
      "error: unexpected argument '--json' found\n\n" +
        "  tip: 'validate --json' exists\n\n" +
        `Usage: ${usage}${TIP}`,
    );
    expect(runCli(["--quiet", "validate", CLEAN]).code).toBe(0);
  });

  it.each(["validate", "merge"])(
    "%s: --dict-replace with a forced base is refused in the flags' spelling",
    (verb) => {
      const operands =
        verb === "merge"
          ? [CLEAN, CLEAN, "--out", join(tmp(), "m.ags")]
          : [CLEAN];
      const { code, stderr } = runCli([
        verb,
        ...operands,
        "--dict",
        join(FIX, "custom_dict", "xtra.dict.json"),
        "--dict-replace",
        "--dict-version",
        "4.1",
      ]);
      expect([code, stderr]).toEqual([
        5,
        "error: --dict-replace cannot be combined with --dict-version " +
          "(a forced base contradicts a full replacement)\n",
      ]);
    },
  );

  it("cannot certify is one error line with the hint", () => {
    const src = join(tmp(), "dirty.ags");
    copyFileSync(DIRTY, src);
    const { code, stderr } = runCli(["certify", src]);
    expect(code).toBe(1);
    expect(stderr).toMatch(/^error: cannot certify/);
    expect(stderr).toMatch(/ \(run `lat validate dirty\.ags` to see them\)\n$/);
    expect(stderr.split("\n")).toHaveLength(2);
  });

  it("read's excess-field refusal names the flag", () => {
    const f = join(tmp(), "excess.ags");
    writeFileSync(
      f,
      '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_FDEP"\r\n"UNIT","","m"\r\n' +
        '"TYPE","ID","2DP"\r\n"DATA","BH01","1.00","extra"\r\n',
    );
    const { code, stderr } = runCli(["read", f, "LOCA"]);
    expect(code).toBe(6);
    expect(stderr).toContain("--truncate-excess-fields");
    expect(stderr).not.toContain("truncateExcessFields");
  });

  it("unpack and unlock say unpacked and unlocked", { timeout: 60_000 }, () => {
    const dir = tmp();
    const pw = join(dir, "pw.txt");
    writeFileSync(pw, "pw\n");
    const packed = join(dir, "p.zst");
    const locked = join(dir, "l.age");
    const back = join(dir, "back.ags");
    expect(runCli(["pack", CLEAN, packed]).code).toBe(0);
    expect(runCli(["unpack", packed, back]).stderr).toBe(
      `unpacked ${packed} → ${back}\n`,
    );
    const lock = [
      "lock",
      CLEAN,
      locked,
      "--password-file",
      pw,
      "--log-n",
      "10",
    ];
    expect(runCli(lock).code).toBe(0);
    const unlock = ["unlock", locked, back, "--password-file", pw];
    expect(runCli(unlock).stderr).toBe(`unlocked ${locked} → ${back}\n`);
  });

  it("validate refuses a bad flag value before it looks for the file", () => {
    const { code, stderr } = runCli([
      "validate",
      "no-such.ags",
      "--max-findings-per-rule",
      "x",
    ]);
    expect(code).toBe(5);
    expect(stderr).toMatch(
      /^error: invalid value 'x' for '--max-findings-per-rule <N>'/,
    );
  });

  it("an excel import refuses the recovery flag", () => {
    const out = join(tmp(), "o.ags");
    const { code, stderr } = runCli([
      "excel",
      CLEAN,
      out,
      "--recover-duplicate-headings",
    ]);
    expect([code, stderr]).toEqual([
      5,
      "error: --recover-duplicate-headings applies only to an export (→ .xlsx), " +
        "and this is an import (→ .ags)\n",
    ]);
    expect(existsSync(out)).toBe(false);
  });

  it("the certificate notes are the binary's", () => {
    const src = join(tmp(), "c.ags");
    copyFileSync(CLEAN, src);
    const cert = mintCert(src);
    const v = JSON.parse(readFileSync(cert, "utf8")).validation;
    let r = runCli(["validate", src, "--index", cert]);
    expect(r.code).toBe(0);
    expect(r.stderr).toBe(
      `note: certified clean by ${v.validator} at ${v.checked_at}: rule engine skipped\n`,
    );
    r = runCli(["validate", src, "--index", cert, "--check-files"]);
    expect(r.stderr).toMatch(
      /rule engine skipped \(the on-disk FILE\/ check still ran: a certificate cannot vouch for it\)\n$/,
    );
    writeFileSync(src, `${readFileSync(CLEAN, "utf8")}\r\n`);
    r = runCli(["validate", src, "--index", cert]);
    expect(r.code).toBe(0);
    expect(r.stderr).toBe(
      "note: --index not used (the certificate is stale: the file changed " +
        "since it was minted); running the full check\n",
    );
  });

  it("merge prints a KEY of several headings as the binary's {:?} does", () => {
    const { code, stdout } = runCli([
      "merge",
      join(INPUTS, "merge_numeric_key_a.ags"),
      join(INPUTS, "merge_numeric_key_b.ags"),
      "--out",
      join(tmp(), "m.ags"),
      "--on-type-clash",
      "promote",
    ]);
    expect(code).toBe(0);
    expect(stdout).toContain(
      '    SAMP ["BH01", "1.50", "1", "B", "S1"]: changed ["SAMP_REM"] (from file[1])\n',
    );
  });
});

// ---- the last launcher gaps (#1417) ----------------------------------------
describe("cli (in-process): the binary's words, the last gaps", () => {
  it("excel names its truncate flag, takes it, and refuses it on an import", () => {
    const excess = join(FIX, "rule4_field_count.ags");
    const book = join(tmp(), "o.xlsx");
    let r = runCli(["excel", excess, book]);
    expect(r.code).toBe(6);
    expect(r.stderr).toMatch(
      /Re-read with --truncate-excess-fields to discard them deliberately\.\n$/,
    );
    r = runCli(["excel", excess, book, "--truncate-excess-fields"]);
    expect([r.code, existsSync(book)]).toEqual([0, true]);
    r = runCli([
      "excel",
      CLEAN,
      join(tmp(), "o.ags"),
      "--truncate-excess-fields",
    ]);
    expect([r.code, r.stderr]).toEqual([
      5,
      "error: --truncate-excess-fields applies only to an export (→ .xlsx), " +
        "and this is an import (→ .ags)\n",
    ]);
  });

  it("a certificate that cannot answer is noted with why", () => {
    const src = join(tmp(), "c.ags");
    copyFileSync(CLEAN, src);
    const cert = `${src}.idx`;
    const certify = ["certify", src, "--out", cert, "--dict-version", "4.1"];
    expect(runCli(certify).code).toBe(0);
    const r = runCli(["validate", src, "--index", cert]);
    expect(r.code).toBe(0);
    expect(r.stderr).toBe(
      "note: --index not used (the certificate judged the file against a " +
        "different dictionary than this request asks for (--dict-version)); " +
        "running the full check\n",
    );
  });

  it("--dict-replace without --dict names the flags", () => {
    const r = runCli(["validate", CLEAN, "--dict-replace"]);
    expect([r.code, r.stderr]).toEqual([
      5,
      "error: --dict-replace needs --dict (a full replacement needs a " +
        "dictionary to replace the edition with)\n",
    ]);
  });

  it("a transport failure carries the binary's schema error label", () => {
    const r = runCli(["unpack", CLEAN, join(tmp(), "o.ags")]);
    expect(r.code).toBe(6);
    expect(r.stderr).toMatch(/^error: schema error: zstd decode: /);
  });

  it("a --password-file that is not there exits 3 in the binary's words", () => {
    const pw = join(tmp(), "no-such.pw");
    for (const verb of ["lock", "unlock"]) {
      const r = runCli([
        verb,
        CLEAN,
        join(tmp(), "o.out"),
        "--password-file",
        pw,
      ]);
      expect(r.code).toBe(3);
      expect(r.stderr).toBe(
        `error: --password-file ${pw}: No such file or directory (os error 2)\n`,
      );
    }
  });

  it("a valued flag before the verb reads as the binary reads it", () => {
    const x = join(tmp(), "x");
    const r = runCli(["--out", x, "validate", CLEAN]);
    expect([r.code, r.stdout]).toEqual([5, ""]);
    expect(r.stderr).toBe(
      `error: unexpected argument '${CLEAN}' found\n\n` +
        "Usage: lat validate [OPTIONS] <FILE>\n\n" +
        "For more information, try '--help'.\n",
    );
    expect(existsSync(x)).toBe(false);
  });

  it("an operand past the ones a verb takes is refused, not dropped", () => {
    const r = runCli(["validate", CLEAN, DIRTY]);
    expect(r.code).toBe(5);
    expect(r.stderr).toMatch(
      /^error: unexpected argument '.*rule2_no_data_rows\.ags' found\n\nUsage: lat validate \[OPTIONS\] <FILE>\n/,
    );
  });
});

// ---- merge --mode (#1419) --------------------------------------------------
describe("cli (in-process): merge --mode", () => {
  const INPUTS = resolve(
    pkgDir,
    "..",
    "laterite-ags4-xcheck",
    "cases",
    "inputs",
  );
  const A = join(INPUTS, "merge_mode_a.ags");
  const B = join(INPUTS, "merge_mode_b.ags");

  it("is the library's mode, with its default", () => {
    const dir = tmp();
    const written = (...mode: string[]): string => {
      const out = join(dir, `${mode.join("-") || "default"}.ags`);
      const r = runCli(["merge", A, B, "--out", out, ...mode]);
      // The stderr rides along so a refusal shows its words in the diff.
      expect({ code: r.code, stderr: r.stderr }).toMatchObject({ code: 0 });
      return readFileSync(out, "utf8");
    };
    const report = written("--mode", "report");
    expect(report).toContain('"BH03","300.0"\r\n');
    expect(written()).toBe(report);
    expect(written("--mode", "autofix")).toContain('"BH03","300.00"\r\n');
    const out = join(dir, "strict.ags");
    const r = runCli(["merge", A, B, "--out", out, "--mode", "strict"]);
    expect(r.code).toBe(6);
    expect(r.stderr).toMatch(
      /^error: emitting merged file: ags4 emit: strict mode rejected output/,
    );
    expect(existsSync(out)).toBe(false);
  });
});

// ---- small wrapper gaps (non-cli) ------------------------------------------
// Focused asserts to lift the branch axis on the tiny helper modules whose
// error / format branches the surface tests miss.
describe("wrapper helper gaps", () => {
  it("Report.toString and .file (report.ts)", () => {
    const report = validate(CLEAN);
    expect(report.file).toBe(CLEAN);
    expect(report.toString()).toContain("Report");
    // A file WITH findings takes toString's other arm ("N finding(s)", not "valid").
    expect(validate(DIRTY).toString()).toContain("finding(s)");
  });

  it("BuildResult.save / .text / .toString (build-result.ts)", () => {
    const r = new BuildResult(Buffer.from("hello world"), [], [], 0);
    const out = join(tmp(), "built.ags");
    expect(r.save(out)).toBe(out);
    expect(readFileSync(out, "utf8")).toBe("hello world");
    expect(r.text).toBe("hello world");
    expect(r.toString()).toContain("BuildResult");
  });

  it("parseValue stringifies a non-primitive input (ags-types.ts)", () => {
    // An object is neither string/number/boolean/bigint, so scalarString takes the
    // JSON.stringify fallback; an unknown type code passes the string through.
    expect(parseValue({ a: 1 }, "ZZZ")).toBe('{"a":1}');
  });

  it("ancestorChain / inheritedKeyNames reject an unknown code (registry.ts)", () => {
    expect(() => ancestorChain("ZZZZ")).toThrow();
    expect(() => inheritedKeyNames("ZZZZ")).toThrow();
  });
});

// A missing operand, one file to `merge`, a value given to a flag that takes
// none, and `--quiet` with no verb: clap's own refusals, in its words (#1442).
// Each was a line of this launcher's own, and `read f --json=1` ran the verb.
// The same table is pinned in the wheel's suite; `{F}` is a file that exists
// and `{T}/` a fresh directory.
describe("cli (in-process): clap's own refusals, in its words", () => {
  const TIP = "\n\nFor more information, try '--help'.\n";
  const MISSING =
    "error: the following required arguments were not provided:\n";
  const TOO_FEW =
    "error: 2 values required by '<FILES> <FILES>...'; only 1 was provided\n\n" +
    "Usage: lat merge [OPTIONS] --out <PATH> <FILES> <FILES>...";
  const value = (v: string, flag: string): string =>
    `error: unexpected value '${v}' for '${flag}' found; no more were expected\n\n`;
  const CASES: [string[], string][] = [
    [
      ["pack", "{F}"],
      `${MISSING}  <OUTPUT>\n\nUsage: lat pack <INPUT> <OUTPUT>`,
    ],
    [
      ["pack"],
      `${MISSING}  <INPUT>\n  <OUTPUT>\n\nUsage: lat pack <INPUT> <OUTPUT>`,
    ],
    [["read"], `${MISSING}  <FILE>\n\nUsage: lat read <FILE> [GROUP]`],
    [
      ["validate", "--json", "--quiet"],
      `${MISSING}  <FILE>\n\nUsage: lat validate --json --quiet <FILE>`,
    ],
    [
      ["--quiet", "validate", "--json"],
      `${MISSING}  <FILE>\n\nUsage: lat validate --json <FILE>`,
    ],
    [
      ["read", "--out", "x", "--csv"],
      `${MISSING}  <FILE>\n\nUsage: lat read --out <PATH> --csv <FILE> [GROUP]`,
    ],
    [
      ["diff", "--json", "{F}"],
      `${MISSING}  <OTHER>\n\nUsage: lat diff --json <FILE> <OTHER>`,
    ],
    [
      ["merge"],
      `${MISSING}  --out <PATH>\n  <FILES> <FILES>...\n\n` +
        "Usage: lat merge --out <PATH> <FILES> <FILES>...",
    ],
    [
      ["merge", "--tran-issue", "1", "--json"],
      `${MISSING}  --out <PATH>\n  <FILES> <FILES>...\n\n` +
        "Usage: lat merge --out <PATH> --tran-issue <ISNO> --json <FILES> <FILES>...",
    ],
    [
      ["merge", "--json", "--out", "{T}/o.ags", "--mode", "strict"],
      `${MISSING}  <FILES> <FILES>...\n\n` +
        "Usage: lat merge --out <PATH> --json --mode <MODE> <FILES> <FILES>...",
    ],
    [
      ["lock", "--password-file", "p", "--level", "3"],
      `${MISSING}  <INPUT>\n  <OUTPUT>\n\n` +
        "Usage: lat lock --password-file <PATH> --level <LEVEL> <INPUT> <OUTPUT>",
    ],
    [
      ["excel", "--groups", "LOCA", "--import"],
      `${MISSING}  <INPUT>\n  <OUTPUT>\n\n` +
        "Usage: lat excel --groups <CODES> --import <INPUT> <OUTPUT>",
    ],
    [
      ["validate", "--json", "--ndjson"],
      "error: the argument '--json' cannot be used with '--ndjson'\n\n" +
        "Usage: lat validate --json <FILE>",
    ],
    [["merge", "{F}", "--out", "{T}/o.ags"], TOO_FEW],
    [["merge", "{F}"], TOO_FEW],
    [
      ["read", "{F}", "--json=1"],
      `${value("1", "--json")}Usage: lat read --json <FILE> [GROUP]`,
    ],
    [
      ["read", "{F}", "--json="],
      `${value("", "--json")}Usage: lat read --json <FILE> [GROUP]`,
    ],
    [
      ["read", "--quiet", "{F}", "--json=1"],
      `${value("1", "--json")}Usage: lat read --quiet --json <FILE> [GROUP]`,
    ],
    [
      ["validate", "--out", "{T}/o.txt", "{F}", "--json=1"],
      `${value("1", "--json")}Usage: lat validate --out <PATH> --json <FILE>`,
    ],
    [
      ["validate", "{F}", "--out", "{T}/o.txt", "--json=1"],
      `${value("1", "--json")}Usage: lat validate --json <FILE>`,
    ],
    [
      ["validate", "{F}", "--json", "--json=1"],
      `${value("1", "--json")}Usage: lat validate --json <FILE>`,
    ],
    [
      ["validate", "{F}", "--quiet=1"],
      `${value("1", "--quiet")}Usage: lat validate --quiet <FILE>`,
    ],
    [["rules", "--json=1"], `${value("1", "--json")}Usage: lat rules --json`],
    [
      ["--quiet=1", "validate", "{F}"],
      `${value("1", "--quiet")}Usage: lat --quiet <COMMAND>`,
    ],
    [["--quiet=1"], `${value("1", "--quiet")}Usage: lat --quiet <COMMAND>`],
    [
      ["--quiet"],
      "error: 'lat' requires a subcommand but one was not provided\n" +
        "  [subcommands: validate, read, fix, diff, merge, certify, rules, census, " +
        "pack, unpack, lock, unlock, excel, help]\n\n" +
        "Usage: lat [OPTIONS] <COMMAND>",
    ],
    [
      ["--quiet", "--quiet"],
      "error: the argument '--quiet' cannot be used multiple times\n\n" +
        "Usage: lat [OPTIONS] <COMMAND>",
    ],
    [
      ["--json"],
      "error: unexpected argument '--json' found\n\nUsage: lat [OPTIONS] <COMMAND>",
    ],
    [
      ["--quiet", "--json"],
      "error: unexpected argument '--json' found\n\nUsage: lat --quiet <COMMAND>",
    ],
    // The binary declares no argument group, so its usage line lists the
    // flags read, never `<FILE|GROUP|--json|...>` (#1442).
    [
      ["read", "--csv", "{F}", "--json=1"],
      `${value("1", "--json")}Usage: lat read --csv --json <FILE> [GROUP]`,
    ],
    [
      ["fix", "{F}", "--in-place", "--risky=1"],
      `${value("1", "--risky")}Usage: lat fix --in-place --risky <FILE>`,
    ],
    [
      ["validate", "--dict", "d", "{F}", "--json=1"],
      `${value("1", "--json")}Usage: lat validate --dict <PATH> --json <FILE>`,
    ],
    [
      ["pack", "{F}", "{T}/o.zst", "--level", "3", "--quiet=1"],
      `${value("1", "--quiet")}Usage: lat pack --quiet <INPUT> <OUTPUT>`,
    ],
    [
      ["--quiet", "validate", "{F}", "--json", "--ndjson"],
      "error: the argument '--json' cannot be used with '--ndjson'\n\n" +
        "Usage: lat validate --json <FILE>",
    ],
    // Each run of files between flags is two or more.
    [["merge", "{F}", "--json", "{F}"], TOO_FEW],
    [["merge", "{F}", "{F}", "--json", "{F}", "--out", "{T}/o.ags"], TOO_FEW],
    // A short flag is a flag, never a file: clap refuses one the verb does
    // not know, under the verb's general usage, or the root's ahead of a verb.
    [
      ["validate", "-x"],
      "error: unexpected argument '-x' found\n\n" +
        "  tip: to pass '-x' as a value, use '-- -x'\n\n" +
        "Usage: lat validate [OPTIONS] <FILE>",
    ],
    [
      ["validate", "--json", "-x"],
      "error: unexpected argument '-x' found\n\n" +
        "  tip: to pass '-x' as a value, use '-- -x'\n\n" +
        "Usage: lat validate [OPTIONS] <FILE>",
    ],
    [
      ["merge", "{F}", "-x"],
      "error: unexpected argument '-x' found\n\n" +
        "  tip: to pass '-x' as a value, use '-- -x'\n\n" +
        "Usage: lat merge [OPTIONS] --out <PATH> <FILES> <FILES>...",
    ],
    [
      ["-x"],
      "error: unexpected argument '-x' found\n\nUsage: lat [OPTIONS] <COMMAND>",
    ],
    [
      ["-x", "validate", "{F}"],
      "error: unexpected argument '-x' found\n\nUsage: lat [OPTIONS] <COMMAND>",
    ],
  ];

  it.each(CASES)("lat %j", (argv, said) => {
    const dir = tmp();
    const r = runCli(
      argv.map((a) => a.replace("{F}", CLEAN).replace("{T}", dir)),
    );
    expect(r).toEqual({ code: 5, stdout: "", stderr: said + TIP });
    expect(readdirSync(dir)).toEqual([]);
  });

  // clap takes `merge`'s files in runs between flags, each two or more, and
  // merges them all.
  it("merges files given in two runs, as the binary does", () => {
    const out = join(tmp(), "m.ags");
    const r = runCli([
      "merge",
      CLEAN,
      CLEAN,
      "--json",
      CLEAN,
      CLEAN,
      "--out",
      out,
    ]);
    expect(r.code).toBe(0);
    expect(existsSync(out)).toBe(true);
  });
});
