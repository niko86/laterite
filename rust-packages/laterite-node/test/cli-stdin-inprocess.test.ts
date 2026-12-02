// `lat -` in-process (#1310): `main(argv)` with stdin handed over through a
// mocked `readFileSync(0)`, so the coverage instrument sees the stdin branches
// of `ts/cli.ts`. A file of its own because the mock is the whole module's:
// `cli-inprocess.test.ts` reads real files through the same import.
// `cli.test.ts` pipes real stdin into the built `bin.mjs`.
import { existsSync, mkdtempSync, readFileSync as realRead } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";

const piped = vi.hoisted(() => ({ bytes: Buffer.alloc(0) }));

vi.mock("node:fs", async (importOriginal) => {
  const fs = await importOriginal<typeof import("node:fs")>();
  return {
    ...fs,
    // fd 0 is stdin; every other read is the real one.
    readFileSync: ((path: unknown, ...rest: unknown[]) =>
      path === 0
        ? piped.bytes
        : (fs.readFileSync as (...a: unknown[]) => unknown)(
            path,
            ...rest,
          )) as typeof fs.readFileSync,
  };
});

import { main } from "../ts/cli";

const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const FIX = resolve(
  pkgDir,
  "..",
  "laterite-ags4-validator",
  "tests",
  "fixtures",
);
const CLEAN = join(FIX, "clean_minimal.ags");
const RULE8 = join(FIX, "rule8_dp_wrong_precision.ags");
const CP1252 = resolve(
  pkgDir,
  "..",
  "laterite-ags4-xcheck",
  "cases",
  "inputs",
  "cp1252_cell.ags",
);

/** `main(argv)` with `input` on stdin and the process side-effects mocked, as
 *  `cli-inprocess.test.ts` runs it. */
function runPiped(
  argv: string[],
  input: string,
): { code: number; stdout: string; stderr: string } {
  piped.bytes = realRead(input);
  let stdout = "";
  let stderr = "";
  vi.spyOn(process.stdout, "write").mockImplementation((chunk: unknown) => {
    stdout += String(chunk);
    return true;
  });
  vi.spyOn(process.stderr, "write").mockImplementation((chunk: unknown) => {
    stderr += String(chunk);
    return true;
  });
  vi.spyOn(process, "exit").mockImplementation(((code?: number) => {
    throw Object.assign(new Error("__cli_exit__"), { exitCode: code ?? 0 });
  }) as typeof process.exit);
  let code: number;
  try {
    code = main(argv);
  } catch (e) {
    const ex = e as { message?: string; exitCode?: number };
    if (ex.message !== "__cli_exit__") throw e;
    code = ex.exitCode ?? 0;
  } finally {
    vi.restoreAllMocks();
  }
  return { code, stdout, stderr };
}

const tmp = (): string => mkdtempSync(join(tmpdir(), "lat-stdin-inproc-"));

afterEach(() => {
  vi.restoreAllMocks();
});

describe("lat - (in-process)", () => {
  it("validate names stdin <stdin> in every form", () => {
    const json = runPiped(["validate", "-", "--json"], RULE8);
    expect(json.code).toBe(1);
    expect((JSON.parse(json.stdout) as { file: string }).file).toBe("<stdin>");
    const plain = runPiped(["-"], RULE8);
    expect(plain.code).toBe(1);
    expect(plain.stdout.startsWith("<stdin> — ")).toBe(true);
    const out = join(tmp(), "r.json");
    const tee = runPiped(["validate", "-", "--json-out", out], CLEAN);
    expect(tee.code).toBe(0);
    expect(realRead(out, "utf8").startsWith('{\n  "file": "<stdin>"')).toBe(
      true,
    );
  });

  it("validate --index checks a certificate against stdin's bytes", () => {
    const cert = join(tmp(), "c.ags.idx");
    expect(runPiped(["certify", "-", "--out", cert], CLEAN).code).toBe(0);
    const vouched = runPiped(["validate", "-", "--index", cert], CLEAN);
    expect(vouched.code).toBe(0);
    expect(vouched.stderr).toContain("rule engine skipped");
    const stale = runPiped(["validate", "-", "--index", cert], RULE8);
    expect(stale.code).toBe(1);
    expect(stale.stderr).toContain("note: --index not used");
  });

  it("read decodes stdin and names it in a refusal", () => {
    const csv = runPiped(
      ["read", "-", "PROJ", "--csv", "--encoding", "cp1252"],
      CP1252,
    );
    expect([csv.code, csv.stdout]).toEqual([
      0,
      "PROJ_ID,PROJ_NAME\nP1,Café at 5°\n",
    ]);
    const missing = runPiped(["read", "-", "NOPE"], CLEAN);
    expect(missing.code).toBe(4);
    expect(missing.stderr).toContain("not found in <stdin> (present: ");
  });

  it("fix writes stdin's repair to --fix-out", () => {
    const dest = join(tmp(), "out.ags");
    const json = runPiped(["fix", "-", "--fix-out", dest, "--json"], RULE8);
    expect(json.code).toBe(1);
    expect((JSON.parse(json.stdout) as { file: string }).file).toBe("<stdin>");
    const human = runPiped(["fix", "-", "--fix-out", dest], RULE8);
    expect(human.code).toBe(1);
    expect(human.stdout).toContain(`→ ${dest}`);
  });

  it("fix refuses stdin bytes read refuses, exit 4, nothing written (#1382)", () => {
    const dest = join(tmp(), "out.ags");
    for (const flags of [[], ["--encoding", "utf-8"]]) {
      const r = runPiped(["fix", "-", "--fix-out", dest, ...flags], CP1252);
      expect(r.code).toBe(4);
      expect(existsSync(dest)).toBe(false);
    }
    const named = runPiped(
      ["fix", "-", "--fix-out", dest, "--encoding", "cp1252"],
      CP1252,
    );
    expect(named.code).not.toBe(4);
    expect(realRead(dest, "utf8")).toContain("Café at 5°");
  });

  it.each([
    [["validate", "-", "--check-files"], "--check-files cannot be used"],
    [["fix", "-"], "fix needs --fix-out <PATH> to read '-'"],
    [["fix", "-", "--in-place"], "--in-place cannot be used with '-'"],
    [["certify", "-"], "certify needs --out <PATH> to read '-'"],
    [["diff", "-", CLEAN], "diff needs a file path"],
  ])("refuses %j, exit 5", (argv, why) => {
    const r = runPiped(argv, CLEAN);
    expect(r.code).toBe(5);
    expect(r.stderr.startsWith("error: ")).toBe(true);
    expect(r.stderr).toContain(why);
  });
});
