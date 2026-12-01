// A DATA row with more fields than its group has headings (AGS4 Rules 4/5)
// is refused by the browser engine as `lat read` refuses it (#1308): both
// row doors throw naming the group and the line, the file still opens, and
// `read`'s `truncateExcessFields` option reads the row without its extra
// values, as `lat read --truncate-excess-fields` does.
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

// The fixture `laterite-cli` holds `lat read`'s output for.
const inputs = path.join(
  here,
  "../../../rust-packages/laterite-ags4-xcheck/cases/inputs",
);
const BYTES = new Uint8Array(
  readFileSync(path.join(inputs, "excess_fields.ags")),
);
const TRUNCATED: Record<string, unknown>[] = JSON.parse(
  readFileSync(path.join(inputs, "excess_fields.LOCA.truncated.json"), "utf8"),
);

// `lat read`'s sentence, naming this surface's spelling of the option.
const REFUSAL =
  'row at line 11 in group "LOCA" has 3 field(s) but "LOCA" declares 2 ' +
  "heading(s) (AGS4 Rules 4/5) — the extra value(s) belong to no heading, " +
  "so this row cannot be read faithfully; the usual cause is a value " +
  "containing a comma that lost its quotes. Re-read with " +
  "{ truncateExcessFields: true } to discard them deliberately.";

// The same sentence from `ags4_to_xlsx`, whose option is its third argument.
const XLSX_REFUSAL = REFUSAL.replace(
  "{ truncateExcessFields: true }",
  "truncate_excess_fields",
);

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
  "a row wider than its headings ($dir)",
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

      it("rows_json() refuses its group, and the file still opens", () => {
        const ds = glue.read(BYTES, "utf-8");
        const error = refusal(() => ds.rows_json("LOCA"));
        expect(error).toBeInstanceOf(Error);
        expect((error as Error).message).toBe(REFUSAL);
        expect(ds.group_codes()).toEqual(["PROJ", "LOCA"]);
        expect(ds.meta("LOCA").headings).toEqual(["LOCA_ID", "LOCA_REM"]);
        expect(JSON.parse(ds.rows_json("PROJ"))).toEqual([["P1", "Demo"]]);
      });

      it("truncateExcessFields reads it as lat read does", () => {
        const ds = glue.read(BYTES, "utf-8", { truncateExcessFields: true });
        const headings: string[] = ds.meta("LOCA").headings;
        const rows: unknown[][] = JSON.parse(ds.rows_json("LOCA"));
        expect(
          rows.map((row) =>
            Object.fromEntries(headings.map((h, i) => [h, row[i]])),
          ),
        ).toEqual(TRUNCATED);
      });

      it("refuses an option it does not know, by name", () => {
        const error = refusal(() =>
          glue.read(BYTES, "utf-8", { truncateExcessField: true }),
        );
        expect((error as Error).message).toMatch(
          /^read options: unknown option "truncateExcessField"/,
        );
      });

      it("validates the file as before", () => {
        const report = glue.validate(BYTES, {});
        expect(report.error).toBeNull();
        const rule4 = report.findings.find(
          (g: { rule: string }) => g.rule === "AGS Format Rule 4",
        );
        expect(
          rule4.items.filter((f: { line: number }) => f.line === 11).length,
        ).toBeGreaterThan(0);
      });

      it.skipIf(!full)("arrow_ipc() refuses it in the same words", () => {
        const ds = glue.read(BYTES, "utf-8");
        const error = refusal(() => ds.arrow_ipc("LOCA", true, true));
        expect(error).toBeInstanceOf(Error);
        expect((error as Error).message).toBe(REFUSAL);
        const truncated = glue.read(BYTES, "utf-8", {
          truncateExcessFields: true,
        });
        const loca = tableFromIPC(truncated.arrow_ipc("LOCA", false, false));
        expect(loca.toArray().map((r) => r.toJSON())).toEqual(TRUNCATED);
      });

      it.skipIf(!full)(
        "ags4_to_xlsx() refuses it, naming its own option",
        () => {
          const error = refusal(() => glue.ags4_to_xlsx(BYTES));
          expect(error).toBeInstanceOf(Error);
          expect((error as Error).message).toBe(XLSX_REFUSAL);
          const truncated = glue.ags4_to_xlsx(BYTES, false, true);
          expect(truncated.sheets).toBe(2);
          truncated.free();
        },
      );
    });
  },
);
