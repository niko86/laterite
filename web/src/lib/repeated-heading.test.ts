// A group whose HEADING row names one heading twice (AGS4 Rule 7) is refused
// by the browser engine the way Python and Node refuse it (#1286): every door
// onto its rows throws naming the group and the heading, the file still
// opens, and its other groups read.
//
// Driven through the BUILT engines, because what a caller meets is the thrown
// JS error, and the crate's own tests stop at the Rust core beneath it. Both
// builds, since they do not share a row door: `rows_json` is in each, and
// `arrow_ipc` and `ags4_to_xlsx` are in the full build only.
//
// Both wasm dirs are gitignored and built by `npm run build:wasm` /
// `build:wasm-full`, so each half self-skips where its artifact is absent,
// as `content-hash.test.ts` does. The wasm lane (vitest.wasm.config.ts) runs
// this file too, after the build, and sets `LATERITE_REQUIRE_BUILT_WASM`:
// there an absent artifact fails instead.
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";
import { tableFromIPC } from "apache-arrow";
import { repeatedHeadingExportFailure } from "./excelFailure";

const here = path.dirname(fileURLToPath(import.meta.url));
const wasmRequired = process.env.LATERITE_REQUIRE_BUILT_WASM === "1";

const TWICE =
  '"GROUP","PROJ"\r\n' +
  '"HEADING","PROJ_ID","PROJ_NAME"\r\n' +
  '"UNIT","",""\r\n' +
  '"TYPE","ID","X"\r\n' +
  '"DATA","P1","Demo"\r\n' +
  "\r\n" +
  '"GROUP","LOCA"\r\n' +
  '"HEADING","LOCA_ID","LOCA_ID","LOCA_FDEP"\r\n' +
  '"UNIT","","","m"\r\n' +
  '"TYPE","ID","ID","2DP"\r\n' +
  '"DATA","BH01","BH02","1.00"\r\n';
const BYTES = new TextEncoder().encode(TWICE);

// Python's and Node's words, but for the spelling of the fix.
const REFUSAL =
  "group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it cannot " +
  "be read as a table: two columns would share one name. Applying the risky " +
  "fix from compute_fixes() renames the repeat; the other groups in this " +
  "file read as usual.";
const EXPORT_REFUSAL =
  "group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it cannot " +
  "be read as a table: two columns would share one name. Applying the risky " +
  "fix from compute_fixes() renames the repeat.";

/** What `run` throws. */
const refusal = (run: () => unknown): unknown => {
  try {
    run();
  } catch (error) {
    return error;
  }
  throw new Error("expected a refusal");
};

const BUILDS = [
  { dir: "wasm", name: "ags4_wasm", full: false },
  { dir: "wasm-full", name: "ags4_wasm_full", full: true },
];

describe.each(BUILDS)(
  "a group that repeats a heading ($dir)",
  ({ dir, name, full }) => {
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

      it("rows_json() refuses it, naming the group and the heading", () => {
        const ds = glue.read(BYTES, "utf-8");
        const error = refusal(() => ds.rows_json("LOCA"));
        // This surface has one error type: every failure is a plain Error.
        expect(error).toBeInstanceOf(Error);
        expect((error as Error).message).toBe(REFUSAL);
      });

      it("opens, lists every group, and reads the other ones", () => {
        const ds = glue.read(BYTES, "utf-8");
        expect(ds.group_codes()).toEqual(["PROJ", "LOCA"]);
        expect(ds.meta("LOCA").headings).toEqual([
          "LOCA_ID",
          "LOCA_ID",
          "LOCA_FDEP",
        ]);
        expect(JSON.parse(ds.rows_json("PROJ"))).toEqual([["P1", "Demo"]]);
        // A refusal leaves the handle as it was.
        expect(refusal(() => ds.rows_json("LOCA"))).toBeInstanceOf(Error);
        expect(JSON.parse(ds.rows_json("PROJ"))).toEqual([["P1", "Demo"]]);
      });

      it("meta() names the repeated heading, and null where there is none (#1440)", () => {
        const ds = glue.read(BYTES, "utf-8");
        expect(ds.meta("LOCA").repeatedHeading).toBe("LOCA_ID");
        expect(ds.meta("PROJ").repeatedHeading).toBeNull();
        // A padded repeat is the same name: the engine trims before it asks.
        const padded = new TextEncoder().encode(
          TWICE.replace('"LOCA_ID","LOCA_ID"', '"LOCA_ID"," LOCA_ID "'),
        );
        expect(glue.read(padded, "utf-8").meta("LOCA").repeatedHeading).toBe(
          "LOCA_ID",
        );
        // The recovery names the repeat apart, so nothing stops the group.
        const recovered = glue.read(BYTES, "utf-8", {
          recoverDuplicateHeadings: true,
        });
        expect(recovered.meta("LOCA").repeatedHeading).toBeNull();
      });

      it("validates the file as before", () => {
        const report = glue.validate(BYTES, {});
        expect(report.error).toBeNull();
        const rule7 = report.findings.find(
          (g: { rule: string }) => g.rule === "AGS Format Rule 7",
        );
        expect(
          rule7.items.filter(
            (f: { group: string; desc: string }) =>
              f.group === "LOCA" && f.desc.includes("LOCA_ID"),
          ).length,
        ).toBeGreaterThan(0);
      });

      it("the risky fix the refusal names makes the group readable", () => {
        const fixes = glue.compute_fixes(BYTES, {});
        expect(
          fixes.map((f: { kind: string; risk: string }) => [f.kind, f.risk]),
        ).toEqual([["rename_duplicate_heading", "risky"]]);
        const fixed = glue.read(glue.apply_fixes(BYTES, "utf-8", fixes));
        expect(fixed.meta("LOCA").headings).toEqual([
          "LOCA_ID",
          "LOCA_ID_1",
          "LOCA_FDEP",
        ]);
        expect(JSON.parse(fixed.rows_json("LOCA"))).toEqual([
          ["BH01", "BH02", 1],
        ]);
      });

      it.skipIf(!full)("arrow_ipc() refuses it in the same words", () => {
        const ds = glue.read(BYTES, "utf-8");
        for (const [keys, contentHash] of [
          [false, false],
          [true, false],
          [true, true],
        ]) {
          const error = refusal(() => ds.arrow_ipc("LOCA", keys, contentHash));
          expect(error).toBeInstanceOf(Error);
          expect((error as Error).message).toBe(REFUSAL);
        }
        const proj = tableFromIPC(ds.arrow_ipc("PROJ", false, false));
        expect(proj.schema.fields.map((f) => f.name)).toEqual([
          "PROJ_ID",
          "PROJ_NAME",
        ]);
      });

      it.skipIf(!full)("ags4_to_xlsx() refuses it in the same words", () => {
        const error = refusal(() => glue.ags4_to_xlsx(BYTES));
        expect(error).toBeInstanceOf(Error);
        // Up to what becomes of the rest of the file: the export refuses the
        // whole file, so it does not say the other groups read (#1420).
        expect((error as Error).message).toBe(EXPORT_REFUSAL);
        // The Excel tool meets it after the worker crossing (`String(err)`
        // there, `new Error(msg)` here) and says it in the app's words.
        const shown = repeatedHeadingExportFailure(new Error(String(error)));
        expect(shown).toBe(
          "Conversion failed: the HEADING row of LOCA names LOCA_ID twice (AGS4 Rule 7), so it cannot be written as a worksheet. The Fix tab offers a rename as a risky fix. Apply it, then export again.",
        );
        expect(shown).not.toContain("compute_fixes");
        // The recovery read is this surface's own, and still there.
        const recovered = glue.ags4_to_xlsx(BYTES, {
          recoverDuplicateHeadings: true,
        });
        expect(recovered.sheets).toBe(2);
        recovered.free();
      });
    });
  },
);
