// The browser doors #1311 and #1458 added, driven through the BUILT engines: the
// crate's own tests reach each door's core, but not the wasm-bindgen
// marshalling around it (an array of byte arrays into `merge_all`, the
// options object into `diff`, the bytes out of `ParsedDataset.bytes`).
//
// - `diff(a, b, { dictVersion })`: the edition the other surfaces take.
// - `merge_all(files, opts)`: any number of files, beside the two-file `merge`.
// - `ParsedDataset.text()` / `.bytes()`: a read file written back as AGS4.
// - `ParsedDataset.keys_json()` / `.content_hash_json()`: keys and content
//   hash without Arrow, so on the builds that lack `arrow_ipc`.
// - `ParsedDataset.nulled_cells()` (#1458): the cells read as null, as plain
//   objects across the boundary, on every build.
// - `ParsedDataset.rows_json()` (#1461): a DT cell read through its UNIT, on
//   every build.
//
// Self-skipping where an artifact is absent, as content-hash.test.ts gives.
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";
import { tableFromIPC } from "apache-arrow";

const here = path.dirname(fileURLToPath(import.meta.url));
const wasmRequired = process.env.LATERITE_REQUIRE_BUILT_WASM === "1";
const enc = new TextEncoder();

const inputs = path.join(
  here,
  "../../../rust-packages/laterite-ags4-xcheck/cases/inputs",
);
// A clean, canonically written file: it must come back byte for byte.
const THRICE = new Uint8Array(
  readFileSync(path.join(inputs, "repeated_heading_thrice.ags")),
);
const EXCESS = new Uint8Array(
  readFileSync(path.join(inputs, "excess_fields.ags")),
);

/** A two-group delivery whose LOCA rows are `[LOCA_ID, LOCA_NATE]` pairs. */
const loca = (...rows: [string, string][]): Uint8Array =>
  enc.encode(
    '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n' +
      '"DATA","P1"\r\n\r\n"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_NATE"\r\n' +
      '"UNIT","","m"\r\n"TYPE","ID","2DP"\r\n' +
      rows.map(([id, nate]) => `"DATA","${id}","${nate}"\r\n`).join(""),
  );

/** One DISC row whose `DISC_DIP` has no TYPE, so the edition supplies it:
 *  `0DP` in 4.0.3, `X` after. `045` against `45` is a change only as text. */
const disc = (dip: string): Uint8Array =>
  enc.encode(
    '"GROUP","DISC"\r\n' +
      '"HEADING","LOCA_ID","DISC_TOP","DISC_BASE","FRAC_SET","DISC_NUMB","DISC_DIP"\r\n' +
      '"UNIT","","m","m","","","deg"\r\n"TYPE","ID","2DP","2DP","X","X"\r\n' +
      `"DATA","BH01","1.00","2.00","S1","1","${dip}"\r\n`,
  );

const BUILDS = [
  { dir: "wasm", name: "ags4_wasm", full: false },
  { dir: "wasm-full", name: "ags4_wasm_full", full: true },
];

describe.each(BUILDS)("the #1311 doors ($dir)", ({ dir, name, full }) => {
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

    it("diff takes the edition by name", () => {
      const changed = (opts: object): number =>
        glue
          .diff(disc("45"), disc("045"), opts)
          .groups.find((g: { code: string }) => g.code === "DISC")?.changed ??
        0;
      expect(changed({})).toBe(1);
      expect(changed({ dictVersion: "4.0.3" })).toBe(0);
      expect(() =>
        glue.diff(disc("45"), disc("045"), { dictVersion: "4.9" }),
      ).toThrow();
    });

    it("merge_all merges every file, the last one winning", () => {
      const res = glue.merge_all(
        [
          loca(["BH01", "1.00"], ["BH02", "2.00"]),
          loca(["BH01", "5.00"]),
          loca(["BH01", "7.00"], ["BH03", "3.00"]),
        ],
        {},
      );
      const text = new TextDecoder().decode(res.bytes);
      res.free();
      expect(text).toContain('"DATA","BH01","7.00"');
      expect(text).toContain('"DATA","BH02","2.00"');
      expect(text).toContain('"DATA","BH03","3.00"');
      expect(() => glue.merge_all([loca(["BH01", "1.00"])])).toThrow(
        "merge needs at least two files",
      );
      // The two-file call is unchanged.
      const pair = glue.merge(loca(["BH01", "1.00"]), loca(["BH01", "5.00"]));
      expect(new TextDecoder().decode(pair.bytes)).toContain('"5.00"');
      pair.free();
    });

    it("text() and bytes() write a clean file back byte for byte", () => {
      const ds = glue.read(THRICE, "utf-8", { recoverDuplicateHeadings: true });
      // The recovered names are a reading; the file's own headings are written.
      expect(ds.meta("LOCA").headings).toContain("LOCA_REM__2");
      expect(ds.bytes()).toEqual(THRICE);
      expect(ds.text()).toBe(new TextDecoder().decode(THRICE));
      ds.free();
    });

    it("text() refuses a row wider than its headings unless truncated", () => {
      const ds = glue.read(EXCESS, "utf-8");
      expect(() => ds.text()).toThrow(/truncateExcessFields/);
      ds.free();
      const truncated = glue.read(EXCESS, "utf-8", {
        truncateExcessFields: true,
      });
      expect(truncated.text()).not.toContain("Bloggs and Co");
      truncated.free();
    });

    it("keys_json() and content_hash_json() need no Arrow", () => {
      const ds = glue.read(loca(["BH01", "1.00"], ["BH02", "2.00"]), "utf-8");
      const keys = JSON.parse(ds.keys_json("LOCA"));
      expect(keys._id).toHaveLength(2);
      expect(keys._parent_id).toHaveLength(2);
      const hashes = JSON.parse(ds.content_hash_json("LOCA"));
      expect(hashes).toHaveLength(2);
      ds.free();
    });

    it("nulled_cells() lists a number that does not parse, by line", () => {
      // LOCA's second DATA row is line 12 of the file `loca` writes.
      const ds = glue.read(loca(["BH01", "1.00"], ["BH02", "1,5"]), "utf-8");
      expect(ds.nulled_cells("LOCA")).toEqual([
        { line: 12, heading: "LOCA_NATE", value: "1,5" },
      ]);
      expect(ds.nulled_cells("PROJ")).toEqual([]);
      ds.free();
    });

    it("rows_json() reads a DT cell through its UNIT", () => {
      // #1461: a month under yyyy-mm, a time of day under hh:mm, and a full
      // date under each, which fits neither.
      const ds = glue.read(
        enc.encode(
          '"GROUP","PROJ"\r\n"HEADING","PROJ_ID","PROJ_MON","PROJ_TIME"\r\n' +
            '"UNIT","","yyyy-mm","hh:mm"\r\n"TYPE","ID","DT","DT"\r\n' +
            '"DATA","P1","2026-03","12:30"\r\n' +
            '"DATA","P2","2026-03-04","2026-03-04"\r\n',
        ),
        "utf-8",
      );
      expect(JSON.parse(ds.rows_json("PROJ"))).toEqual([
        ["P1", "2026-03-01 00:00:00", "12:30:00"],
        ["P2", null, null],
      ]);
      ds.free();
    });

    it.skipIf(!full)("they are the values the Arrow door frames", () => {
      const ds = glue.read(loca(["BH01", "1.00"], ["BH02", "2.00"]), "utf-8");
      const t = tableFromIPC(ds.arrow_ipc("LOCA", true, true));
      expect(t.getChild("_id")?.toArray()).toEqual(
        JSON.parse(ds.keys_json("LOCA"))._id,
      );
      expect(t.getChild("_content_hash")?.toArray()).toEqual(
        JSON.parse(ds.content_hash_json("LOCA")),
      );
      ds.free();
    });
  });
});
