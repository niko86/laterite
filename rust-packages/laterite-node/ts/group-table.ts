// Row objects → an arrow-js Table, apart from index.ts so the handle's
// `withGroup` (ags4-file.ts) takes rows exactly as `buildAgs4` does.
import { type Table, tableFromArrays } from "apache-arrow";

/** Transpose row objects → an arrow-js Table (column types inferred from the
 * JS values — number→Float64, string→Utf8, …; the native producer then
 * canonicalises each cell to its AGS4 type). */
export function rowsToTable(rows: Array<Record<string, unknown>>): Table {
  const columns = new Map<string, unknown[]>();
  for (const row of rows) {
    for (const key of Object.keys(row)) {
      if (!columns.has(key)) columns.set(key, []);
    }
  }
  for (const row of rows) {
    for (const [key, values] of columns) values.push(row[key] ?? null);
  }
  const obj: Record<string, unknown[]> = {};
  for (const [key, values] of columns) obj[key] = values;
  return tableFromArrays(obj);
}
