// what this shows: the lazy AgsQuery builder, query() → filter() → select() → frame(), as in Python.
// Needs the optional @duckdb/node-api peer (npm i @duckdb/node-api) — read/validate/fix don't.
import { read } from "laterite";
import assert from "node:assert/strict";

const ags = read("examples/sample_site.ags");

// Build a query lazily: each call returns a new AgsQuery, and nothing runs
// until frame(). The dtype IS the AGS type, so `LOCA_GL > 28` compares
// numbers, not strings.
const q = ags
  .query("SELECT * FROM LOCA")
  .filter("LOCA_GL > 28")
  .select("LOCA_ID", "LOCA_TYPE", "LOCA_GL");

const rows = await q.frame(); // row objects; frame({ arrow: true }) gives an Arrow Table
console.log(rows);
ags.close();

assert.equal(rows.length, 7);
assert.deepEqual(Object.keys(rows[0]), ["LOCA_ID", "LOCA_TYPE", "LOCA_GL"]);
assert.ok(rows.every((r) => r.LOCA_GL > 28)); // numeric compare, not lexical
