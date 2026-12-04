// `read(…, { xn, u })` in the browser engine (#1255): columns the TYPE row
// declares `XN` or `U` read as numbers when asked, in BOTH row doors and in
// every build, slim included. Held to the same fixture and answer as Python
// (test_xn_numeric.py) and Node (xn-u-numeric.test.ts), so the three agree.
//
// Driven through the BUILT engines, for the reasons repeated-heading.test.ts
// gives, and self-skipping where an artifact is absent in the same way.
import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";
import { tableFromIPC } from "apache-arrow";

const here = path.dirname(fileURLToPath(import.meta.url));
const wasmRequired = process.env.LATERITE_REQUIRE_BUILT_WASM === "1";

const inputs = path.join(
  here,
  "../../../rust-packages/laterite-ags4-xcheck/cases/inputs",
);
const BYTES = new Uint8Array(
  readFileSync(path.join(inputs, "xn_u_awkward.ags")),
);
const HELD: Record<string, unknown>[] = JSON.parse(
  readFileSync(path.join(inputs, "xn_u_awkward.LOCA.numeric.json"), "utf8"),
);
const NUMERIC = { xn: "numeric", u: "numeric" };

const BUILDS = [
  { dir: "wasm", name: "ags4_wasm", full: false },
  { dir: "wasm-full", name: "ags4_wasm_full", full: true },
];

describe.each(BUILDS)("numeric XN and U ($dir)", ({ dir, name, full }) => {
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

    it("rows_json() reads the awkward cells as the held answer", () => {
      const ds = glue.read(BYTES, "utf-8", NUMERIC);
      const headings: string[] = ds.meta("LOCA").headings;
      const rows: unknown[][] = JSON.parse(ds.rows_json("LOCA"));
      // toEqual tells -0 from 0, so the `-0` cell's sign is held too.
      expect(
        rows.map((row) =>
          Object.fromEntries(headings.map((h, i) => [h, row[i]])),
        ),
      ).toEqual(HELD);
      expect(ds.meta("LOCA").sql_types).toEqual([
        "VARCHAR",
        "DOUBLE",
        "DOUBLE",
      ]);
      // Written back, the file is the source byte for byte.
      expect(new Uint8Array(ds.bytes())).toEqual(BYTES);
    });

    it("keeps the text by default", () => {
      const ds = glue.read(BYTES, "utf-8");
      expect(ds.meta("LOCA").sql_types).toEqual([
        "VARCHAR",
        "VARCHAR",
        "VARCHAR",
      ]);
      expect(JSON.parse(ds.rows_json("LOCA"))[1]).toEqual(["R02", "NP", "NP"]);
    });

    it("refuses a mode it does not know", () => {
      expect(() => glue.read(BYTES, "utf-8", { xn: "float" })).toThrow(
        /xn must be "string" or "numeric"/,
      );
    });

    it.skipIf(!full)("arrow_ipc() reads them as the held answer", () => {
      const ds = glue.read(BYTES, "utf-8", NUMERIC);
      const loca = tableFromIPC(ds.arrow_ipc("LOCA", false, false));
      expect(loca.toArray().map((r) => r.toJSON())).toEqual(HELD);
    });
  });
});
