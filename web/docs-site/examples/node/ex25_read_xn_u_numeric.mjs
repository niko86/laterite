import { read } from "laterite";
import assert from "node:assert/strict";

// LLPL_PL is declared `XN` in this file's TYPE row, so it reads as text by default.
const plain = read("examples/sample_site.ags");
const ags = read("examples/sample_site.ags", { xn: "numeric" });

const llpl = ags.table("LLPL");
const dtype = (table, name) =>
  String(table.schema.fields.find((f) => f.name === name).type);
console.log({
  default: dtype(plain.table("LLPL"), "LLPL_PL"),
  numeric: dtype(llpl, "LLPL_PL"),
});
console.log("LLPL_PL[0] =", llpl.getChild("LLPL_PL").get(0));
console.log("sqlTypes:", ags.sqlTypes("LLPL")[8]);

assert.equal(dtype(llpl, "LLPL_PL"), "Float64");
assert.equal(ags.sqlTypes("LLPL")[8], "DOUBLE");
// Written back, every cell is the file's own text.
assert.equal(ags.text, plain.text);
