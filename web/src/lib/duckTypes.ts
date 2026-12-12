// Shared types + cell coercion for the typed-data (Explore / Tools) path.
//
// The Rust `read()` (laterite-ags4-wasm) hands back one typed Arrow IPC stream per
// group plus a per-group `meta`. DuckDB-wasm ingests the IPC and queries it;
// the values it reads back need careful coercion before they touch the DOM
// (see formatCell). This module holds the contract so the worker, the
// DuckDB layer, and every grid agree on shapes — even before DuckDB lands
// (PR-2): in PR-1 only the worker/client use GroupMeta.

/** Per-group schema, as assembled from the wasm `ParsedDataset.meta(code)`
 *  (`{headings, units, types, sql_types}`) with its `code` attached. */
export interface GroupMeta {
  /** The 4-letter AGS group code (PROJ, LOCA, SAMP, …) — also the table
   *  name the group is ingested under in DuckDB. */
  code: string;
  headings: string[];
  units: string[];
  /** AGS TYPE codes from the file's TYPE row (e.g. "2DP", "DT", "ID"). */
  types: string[];
  /** The DuckDB column type each heading lands as ("DOUBLE", "BIGINT",
   *  "TIMESTAMP", "VARCHAR", …) — drives both the schema panel and the
   *  per-column cell formatting below. */
  sql_types: string[];
  /** DATA rows the engine read without their extra values: rows with more
   *  fields than the group has headings (#1416). */
  excessRowsTruncated: number;
  /** The heading the group's HEADING row names twice, which stops it being a
   *  table, or null: the engine's answer (#1440). */
  repeatedHeading: string | null;
}

/** Coerce a non-null scalar cell value to a display string. AGS cells are
 *  primitives; an unexpected object falls back to JSON so nothing reaches the
 *  DOM as "[object Object]". `null`/`undefined` → empty string. */
export function scalarText(value: unknown): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "string") return value;
  if (
    typeof value === "number" ||
    typeof value === "boolean" ||
    typeof value === "bigint"
  )
    return String(value);
  return JSON.stringify(value);
}

/** The decimal places an AGS TYPE declares — 2 for "2DP", 0 for "0DP" — or
 *  null for every type that declares none. */
export function declaredDecimals(agsType: string): number | null {
  const m = /^(\d+)DP$/.exec(agsType.trim().toUpperCase());
  return m ? Number(m[1]) : null;
}

/** A number shown to its column's declared decimal places. The column lands
 *  as a DOUBLE, and a DOUBLE has no trailing zeros, so "25.00" came back as
 *  "25" — the same number, but in AGS the zeros are part of what was
 *  reported. This PADS and never rounds: a value carrying MORE places than
 *  its type declares is a fault in the file, and rounding it for display
 *  would hide the very digits a reader needs to see. */
function padDecimals(value: number, dp: number): string {
  const plain = String(value);
  if (/e/i.test(plain)) return plain;
  const have = plain.includes(".") ? plain.length - plain.indexOf(".") - 1 : 0;
  return have >= dp ? plain : value.toFixed(dp);
}

/** Coerce one cell value (as Arrow JS / DuckDB-wasm hands it back) to a
 *  display string, driven by the column's DuckDB sql_type. Two values must
 *  never reach the DOM raw:
 *   - Int64 / BIGINT come back as a JS `bigint` (rendering one in JSX, or
 *     `JSON.stringify`-ing it, throws);
 *   - TIMESTAMP comes back as an integer count of MICROSECONDS since the
 *     epoch (not a `Date` — DuckDB-wasm issue #393), and TIME as micros
 *     since midnight.
 *  This is the single audited place those are normalised; every grid runs
 *  cells through it. `null`/`undefined` → empty string (an em-dash is
 *  applied at the view layer if a placeholder is wanted). */
export function formatCell(
  value: unknown,
  sqlType: string,
  agsType?: string,
): string {
  if (value === null || value === undefined) return "";
  const t = sqlType.toUpperCase();

  const dp = agsType === undefined ? null : declaredDecimals(agsType);
  if (dp !== null && typeof value === "number" && Number.isFinite(value))
    return padDecimals(value, dp);

  if (t.startsWith("TIMESTAMP") || t.startsWith("DATE")) {
    // micros-since-epoch (bigint or number), or already a Date.
    const micros =
      typeof value === "bigint"
        ? Number(value)
        : typeof value === "number"
          ? value
          : value instanceof Date
            ? value.getTime() * 1000
            : null;
    if (micros !== null && Number.isFinite(micros)) {
      // "YYYY-MM-DD HH:MM:SS" (drop the ISO 'T'/'Z' for a flatter look;
      // tz-naive, matching the Rust cast).
      return new Date(micros / 1000)
        .toISOString()
        .replace("T", " ")
        .replace(/\.\d+Z$/, "")
        .replace("Z", "");
    }
    return scalarText(value);
  }

  if (t === "TIME") {
    // A DT heading with a time-of-day UNIT (`hh:mm`) is typed TIME (#999):
    // MICROSECONDS since midnight, no date. Rendered as the TIMESTAMP branch
    // renders a time — HH:MM:SS — so it never shows as a 1970 instant.
    const micros =
      typeof value === "bigint"
        ? Number(value)
        : typeof value === "number"
          ? value
          : null;
    if (micros !== null && Number.isFinite(micros)) {
      return new Date(micros / 1000).toISOString().slice(11, 19);
    }
    return scalarText(value);
  }

  return scalarText(value);
}
