// what this shows: a call that fails throws a plain Error carrying `kind` and
// `exitCode`, the tokens Python's and Node's errors carry. Route on `kind`,
// never on the message.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import init, { read, validate } from "@laterite/ags4-wasm";

await init({
  module_or_path: readFileSync(
    fileURLToPath(import.meta.resolve("@laterite/ags4-wasm/ags4_wasm_bg.wasm")),
  ),
});

// An empty file has no GROUP row, so it is not AGS4 to read.
const empty = new Uint8Array();

try {
  read(empty);
  assert.fail("an empty file is refused");
} catch (caught) {
  // A plain Error with two fields; `EngineError` is its type in the `.d.ts`.
  // There is no class of its own to test with `instanceof`.
  /** @type {import("@laterite/ags4-wasm").EngineError} */
  const e = caught;
  assert.ok(e instanceof Error);
  console.log(e.kind, e.exitCode);
}

// validate does not throw. The same two fields sit on `report.error`.
const report = validate(empty);
console.log(report.error.kind, report.error.exit_code);
