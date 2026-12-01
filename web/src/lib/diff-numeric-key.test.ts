// A KEY both files type as a number is paired by value in the browser engine's
// `diff`, as merge matches it (#1331): the SAMP sample at `1.5` under 1DP and
// at `1.50` under 2DP, with a different remark, is one changed row whose one
// changed cell is the remark. It was a removal and an addition. The rule is
// owned by the engine's `laterite-ags4-diff/tests/numeric_key.rs`; this holds
// both built engines to the same counts as the other surfaces.
//
// Driven through the BUILT engines, for the reasons repeated-heading.test.ts
// gives, and self-skipping where an artifact is absent in the same way.
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";

const here = path.dirname(fileURLToPath(import.meta.url));
const wasmRequired = process.env.LATERITE_REQUIRE_BUILT_WASM === "1";

const inputs = path.join(
  here,
  "../../../rust-packages/laterite-ags4-xcheck/cases/inputs",
);
const A = new Uint8Array(
  readFileSync(path.join(inputs, "merge_numeric_key_a.ags")),
);
const B = new Uint8Array(
  readFileSync(path.join(inputs, "merge_numeric_key_b.ags")),
);

const BUILDS = [
  { dir: "wasm", name: "ags4_wasm" },
  { dir: "wasm-full", name: "ags4_wasm_full" },
];

describe.each(BUILDS)(
  "diff pairs a numeric KEY by value ($dir)",
  ({ dir, name }) => {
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

      it("is one changed row, and the KEY's respelling is not a change", () => {
        const samp = glue
          .diff(A, B)
          .groups.find((g: { code: string }) => g.code === "SAMP");
        expect([samp.added, samp.removed, samp.changed]).toEqual([0, 0, 1]);
        expect(
          samp.rows[0].cells.map((c: { heading: string }) => c.heading),
        ).toEqual(["SAMP_REM"]);
      });
    });
  },
);
