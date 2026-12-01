// A date column written month-first under a UNIT that declares another format
// (#1342): `compute_fixes` offers one risky fix for the whole column when every
// value's second number is above 12, so none could be day-first, and nothing
// at all when even one could be. The engine is the one `lat fix`, Python and
// Node run; this drives the BUILT engines, since the browser meets the fix
// list as JSON across the wasm boundary.
//
// Both wasm dirs are gitignored and built by `npm run build:wasm` /
// `build:wasm-full`, so each half self-skips where its artifact is absent, as
// `repeated-heading.test.ts` does. The wasm lane (vitest.wasm.config.ts) sets
// `LATERITE_REQUIRE_BUILT_WASM`: there an absent artifact fails instead.
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";

const here = path.dirname(fileURLToPath(import.meta.url));
const wasmRequired = process.env.LATERITE_REQUIRE_BUILT_WASM === "1";

/** LOCA with a `DT` column under an ISO UNIT. Invented IDs and dates. */
const dated = (values: string[]): Uint8Array =>
  new TextEncoder().encode(
    [
      '"GROUP","LOCA"',
      '"HEADING","LOCA_ID","LOCA_STAR"',
      '"UNIT","","yyyy-mm-dd"',
      '"TYPE","ID","DT"',
      ...values.map((v, i) => `"DATA","ZH00${i + 1}","${v}"`),
      "",
      '"GROUP","UNIT"',
      '"HEADING","UNIT_UNIT","UNIT_DESC"',
      '"UNIT","",""',
      '"TYPE","X","X"',
      '"DATA","yyyy-mm-dd","d"',
      "",
    ].join("\r\n"),
  );

type Fix = { kind: string; risk: string; label: string };
const dateFixes = (fixes: Fix[]): Fix[] =>
  fixes.filter((f) => f.kind === "canonicalize_datetime");

const BUILDS = [
  { dir: "wasm", name: "ags4_wasm" },
  { dir: "wasm-full", name: "ags4_wasm_full" },
];

describe.each(BUILDS)("a month-first date column ($dir)", ({ dir, name }) => {
  const wasmDir = path.join(here, "..", dir);
  const wasmBinPath = path.join(wasmDir, `${name}_bg.wasm`);
  const hasWasm = existsSync(wasmBinPath);

  describe.skipIf(!hasWasm && !wasmRequired)("built engine", () => {
    // Typed `any`, and a computed specifier, for the reasons
    // content-hash.test.ts gives: the glue is generated and may be absent.
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    let glue: any;

    beforeAll(async () => {
      if (!hasWasm) {
        throw new Error(
          `${wasmBinPath} is not built, and this lane requires it: run 'npm run build:wasm:all'`,
        );
      }
      const specifier = pathToFileURL(path.join(wasmDir, `${name}.js`)).href;
      glue = await import(/* @vite-ignore */ specifier);
      await glue.default({ module_or_path: readFileSync(wasmBinPath) });
    });

    it("is one risky fix when no value could be day-first", () => {
      const bytes = dated(["02/18/2009", "03/25/2009"]);
      const fixes = dateFixes(glue.compute_fixes(bytes, {}));
      expect(fixes.map((f) => [f.risk, f.label])).toEqual([
        [
          "risky",
          "Rewrite the 2 dates in LOCA.LOCA_STAR from mm/dd/yyyy to yyyy-mm-dd, reading each month-first (Rule 8)",
        ],
      ]);
      const text = new TextDecoder().decode(
        glue.apply_fixes(bytes, "utf-8", fixes),
      );
      expect(text).toContain('"ZH001","2009-02-18"');
      expect(text).toContain('"ZH002","2009-03-25"');
    });

    it("is nothing when one value could be day-first, or some follow the UNIT", () => {
      for (const values of [
        ["02/18/2009", "03/25/2009", "03/05/2009"],
        ["2009-03-01", "02/18/2009"],
      ]) {
        expect(dateFixes(glue.compute_fixes(dated(values), {}))).toEqual([]);
      }
    });
  });
});
