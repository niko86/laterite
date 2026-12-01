import type { Table } from "apache-arrow";
import type { Ags4File } from "./ags4-file";
import type { QueryOptions, Row } from "./duckdb";
import { quoteId } from "./duckdb";
import { Ags4Error } from "./errors";
import { dtMicrosForUnit } from "./native";

/** What an `at()` filter keys on: `undefined` (the default) is the group's
 * `{group}_ID` heading; `"_id"` is the synthetic row identity — the group's own
 * `_id`, its direct children's `_parent_id`. */
export type AtBy = "_id";

/** Options for `at()`. */
export interface AtOptions {
  /** `"_id"` keys on row identity, for a group whose `{group}_ID` is optional
   * (`SAMP_ID`) or absent (`GEOL`). */
  by?: AtBy;
  /** `true` throws `Ags4Error` for a value no row carries, instead of
   * warning — for a script that must not carry on past a missing hole. */
  strict?: boolean;
}

/** An `at()` filter, e.g. `["LOCA", undefined, ["BH01", "BH02"]]`. */
export type Filter = [group: string, by: AtBy | undefined, values: unknown[]];

/** How many not-found values an `at()` warning names before it counts the
 * rest: which ids are wrong is the point of the message, and a list of
 * thousands is not a message. */
const NAMES_SHOWN = 10;

/** A value as the message shows it: a string quoted, so a padded or empty id
 * is visible; anything else as it prints. */
const show = (value: unknown): string =>
  typeof value === "string" ? JSON.stringify(value) : String(value);

/** Text that reads as a plain decimal number, with or without an exponent. The
 * one pattern both sides of a text-against-number comparison use: here, on a
 * cell or a value, and in the filter's SQL, on the column. The engine's own
 * cast accepts more (`inf`, `nan`, digit separators), which JavaScript does
 * not read the same way; inside this pattern the two agree. */
const NUMBER = /^ *[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)? *$/;
const WHOLE = /^ *[+-]?[0-9]+ *$/;

/** What one `at()` value is compared as against a key column, and so what a
 * cell must equal for the value to be found. `micros` is a date or time, as
 * the microseconds the typed column holds. `engine` is a column type this
 * module has no rule for, which no AGS4 column is read as, left to the
 * engine's own comparison: there the check has only the cell as read to go
 * on, and can still disagree with what the engine selects. */
type Comparand =
  | { as: "text"; is: string }
  | { as: "double"; is: number }
  | { as: "bigint"; is: bigint }
  | { as: "boolean"; is: boolean }
  | { as: "micros"; is: bigint }
  | { as: "engine"; is: string | number | bigint | boolean };

/** How `value` is compared with a key column of `sqlType` declaring `unit`,
 * or `undefined` where it cannot be: it then matches no row.
 *
 * This is the one statement of what a value matches. `at()` is synchronous
 * and the engine is not, so the not-found check cannot ask the engine what the
 * filter will select. Instead the value is converted here, once, to the
 * column's own type; the check compares that with the cells, and the filter
 * hands the engine that and nothing else, so the engine only ever compares
 * like with like and has no conversion of its own to make, or to fail at.
 * laterite-py's `_comparand` is the same statement for Python, and one table
 * of cases (`at-cases.test.ts`) is run through both.
 *
 * - A text column compares text as text, and a number with each cell that
 *   reads as a number ({@link NUMBER}): `101` finds `"101"`.
 * - A `DOUBLE` or `BIGINT` column compares a number, or text that reads as
 *   one, as a number: `"7"` finds `7`. `7.5` is no whole number, so no
 *   `BIGINT` cell.
 * - A `BOOLEAN` column compares a boolean.
 * - A `TIMESTAMP` or `TIME` column (a `DT` heading) compares text read as a
 *   cell of that column is (`dtMicrosForUnit`, the one reading of a `DT`
 *   cell): `"2024-01-02T00:00"` finds a cell written `2024-01-02`, and
 *   `"10:30:15"` no cell written `10:30`. Text that does not read as one, or
 *   any other value, is no date or time.
 * - Anything that is not a string, number, bigint or boolean is no value the
 *   engine can be given at all. */
function comparand(
  sqlType: string,
  value: unknown,
  unit: string,
): Comparand | undefined {
  if (
    typeof value !== "string" &&
    typeof value !== "number" &&
    typeof value !== "bigint" &&
    typeof value !== "boolean"
  )
    return undefined;
  const double = (n: number): Comparand | undefined =>
    Number.isFinite(n) ? { as: "double", is: n } : undefined;
  const bigint = (b: bigint): Comparand | undefined =>
    BigInt.asIntN(64, b) === b ? { as: "bigint", is: b } : undefined;
  switch (sqlType) {
    case "VARCHAR":
      if (typeof value === "string") return { as: "text", is: value };
      return typeof value === "boolean" ? undefined : double(Number(value));
    case "DOUBLE":
      if (typeof value === "boolean") return undefined;
      if (typeof value === "string")
        return NUMBER.test(value) ? double(Number(value)) : undefined;
      return double(Number(value));
    case "BIGINT": {
      if (typeof value === "boolean") return undefined;
      if (typeof value === "bigint") return bigint(value);
      // Digits alone are read exactly, however many; any other spelling goes
      // through a double, which is exact for every whole number it can spell.
      if (typeof value === "string" && WHOLE.test(value))
        return bigint(BigInt(value.trim()));
      if (typeof value === "string" && !NUMBER.test(value)) return undefined;
      const n = Number(value);
      return Number.isInteger(n) ? bigint(BigInt(n)) : undefined;
    }
    case "BOOLEAN":
      return typeof value === "boolean"
        ? { as: "boolean", is: value }
        : undefined;
    case "TIMESTAMP":
    case "TIME": {
      const micros =
        typeof value === "string" ? dtMicrosForUnit(value, unit) : null;
      return micros === null ? undefined : { as: "micros", is: micros };
    }
    default:
      return { as: "engine", is: value };
  }
}

/** The SQL test an `at()` narrows `key` (a column of `sqlType` declaring
 * `unit`) to `values` with, and its parameters: {@link comparand} for each
 * value, as the engine is to make it. A value with no comparand is left out,
 * and a list of none is `FALSE`.
 * @internal */
export function keyTest(
  key: string,
  sqlType: string,
  values: unknown[],
  unit: string,
): { sql: string; params: unknown[] } {
  const column = quoteId(key);
  const by = new Map<Comparand["as"], Comparand["is"][]>();
  for (const value of values) {
    const c = comparand(sqlType, value, unit);
    if (c === undefined) continue;
    const same = by.get(c.as);
    if (same === undefined) by.set(c.as, [c.is]);
    else same.push(c.is);
  }
  const tests: string[] = [];
  const params: unknown[] = [];
  for (const [as, same] of by) {
    const marks = (mark: string) => same.map(() => mark).join(", ");
    if (as === "text" || as === "boolean") {
      tests.push(`${column} IN (${marks("?")})`);
    } else if (as === "bigint") {
      tests.push(`${column} IN (${marks("CAST(? AS BIGINT)")})`);
    } else if (as === "micros") {
      tests.push(`epoch_us(${column}) IN (${marks("CAST(? AS BIGINT)")})`);
    } else if (as === "double" && sqlType === "DOUBLE") {
      tests.push(`${column} IN (${marks("CAST(? AS DOUBLE)")})`);
    } else if (as === "double") {
      // A text column: only a cell NUMBER passes is read as a number, which
      // is what the check reads too.
      tests.push(
        `(regexp_full_match(${column}, '${NUMBER.source}') AND ` +
          `TRY_CAST(${column} AS DOUBLE) IN (${marks("CAST(? AS DOUBLE)")}))`,
      );
    } else {
      // No rule of ours: the engine's own comparison, one value at a time
      // and guarded, so a value it cannot convert is no match, not an error.
      tests.push(...same.map(() => `TRY(${column} IN (?))`));
    }
    // A number goes over as its text and is cast back in the SQL above. The
    // client picks a parameter's type from the number's size and shape, and
    // refuses a whole number past 64 bits; its shortest text is read back as
    // the same double whatever the client would have made of it.
    params.push(
      ...(as === "double" || as === "bigint" || as === "micros"
        ? same.map(String)
        : same),
    );
  }
  return {
    sql: tests.length > 0 ? `(${tests.join(" OR ")})` : "FALSE",
    params,
  };
}

/** The distinct `vals` no row carries in any column an `at(group, …, { by })`
 * filter narrows on, in the order given, and how many distinct values were
 * asked for. It reads the file, never a subset's filters, so a chained call is
 * judged on what the file holds. A null is neither counted nor reported: under
 * the default `by` it has its own warning, which says why it matches nothing,
 * and a second one would only repeat it.
 *
 * One column of one group is read at a time, the group named first, and the
 * walk stops once every value is accounted for — so a list of valid ids costs
 * a single read, and only a value that is missing reaches every group
 * carrying the key. */
function notFound(
  parent: Ags4File,
  group: string,
  by: AtBy | undefined,
  vals: unknown[],
): { asked: number; missing: unknown[] } {
  const distinct = [
    ...new Set<unknown>(vals.filter((v) => v !== null && v !== undefined)),
  ];
  const open = new Set(distinct);
  let sources: [code: string, column: string][];
  if (by === undefined) {
    const key = `${group}_ID`;
    const carrying = parent.groups.filter((g) =>
      parent.headings(g).includes(key),
    );
    sources = [
      ...carrying.filter((g) => g === group),
      ...carrying.filter((g) => g !== group),
    ].map((g) => [g, key]);
  } else {
    sources = [
      ...(parent.has(group) ? [[group, "_id"] as [string, string]] : []),
      ...parent.groups
        .filter((g) => parent._parentOf(g) === group)
        .map((g): [string, string] => [g, "_parent_id"]),
    ];
  }
  for (const [code, column] of sources) {
    if (open.size === 0) break;
    const sqlType = parent._sqlType(code, column);
    const unit = parent._unit(code, column);
    // The values still open, under what a cell must equal to be one of them.
    const sought = new Map<Comparand["is"], unknown[]>();
    let numbers = false;
    for (const value of open) {
      const c = comparand(sqlType, value, unit);
      if (c === undefined) continue;
      numbers ||= c.as === "double";
      const same = sought.get(c.is);
      if (same === undefined) sought.set(c.is, [value]);
      else same.push(value);
    }
    if (sought.size === 0) continue;
    const text = sqlType === "VARCHAR";
    for (const cell of parent._cells(code, column, by !== undefined)) {
      for (const value of sought.get(cell as Comparand["is"]) ?? [])
        open.delete(value);
      // A text cell is also the number it reads as, for a value that is one.
      if (text && numbers && typeof cell === "string" && NUMBER.test(cell))
        for (const value of sought.get(Number(cell)) ?? []) open.delete(value);
      if (open.size === 0) break;
    }
  }
  return {
    asked: distinct.length,
    missing: distinct.filter((v) => open.has(v)),
  };
}

/** Validate one `at()` call against the file and build its filter. Both public
 * `at()`s come through here, so the two can't drift apart.
 * @internal */
export function atFilter(
  parent: Ags4File,
  group: string,
  values: Iterable<unknown>,
  opts: AtOptions,
): Filter {
  const vals = [...values];
  // Widened on purpose: a caller outside the type checker can pass any `by`,
  // and the last branch below is what turns that into a message.
  const by: string | undefined = opts.by;
  const call =
    by === undefined
      ? `at(${JSON.stringify(group)}, …)`
      : `at(${JSON.stringify(group)}, …, { by: "_id" })`;
  let where: string;
  if (by === undefined) {
    const key = `${group}_ID`;
    where = `in any group carrying ${key}`;
    if (!parent.groups.some((g) => parent.headings(g).includes(key))) {
      throw new Ags4Error(
        `no group in this file carries ${key}, so at(${JSON.stringify(group)}, …) ` +
          `would filter nothing — check has(${JSON.stringify(group)}) first, or key ` +
          `on row identity with { by: "_id" }`,
      );
    }
    // A blank ID reads as null, which IN never matches: the rows exist, this
    // filter cannot reach them.
    if (vals.some((v) => v === null || v === undefined)) {
      process.emitWarning(
        `a null in at(${JSON.stringify(group)}, …) matches no row: a blank ${key} ` +
          `reads as null, which IN never matches — key on row identity with ` +
          `{ by: "_id" } to reach those rows`,
      );
    }
  } else if (by === "_id") {
    where = `of ${group} or of a direct child of it`;
    if (
      !parent.groups.some((g) => g === group || parent._parentOf(g) === group)
    ) {
      throw new Ags4Error(
        `neither ${group} nor any direct child of it is in this file, so ` +
          `${call} would filter nothing`,
      );
    }
  } else {
    throw new Ags4Error(
      `at() by takes "_id" or undefined (got ${JSON.stringify(by)})`,
    );
  }
  // A value nothing in the file carries selects nothing and, unreported, reads
  // as an empty result rather than a mistyped ID (#1246).
  const { asked, missing } = notFound(parent, group, by, vals);
  if (missing.length > 0) {
    let named = missing.slice(0, NAMES_SHOWN).map(show).join(", ");
    if (missing.length > NAMES_SHOWN)
      named += `, and ${missing.length - NAMES_SHOWN} more`;
    const message =
      `${call}: ${missing.length} of ${asked} values matched no row ${where}: ` +
      named;
    if (opts.strict) throw new Ags4Error(message);
    process.emitWarning(message);
  }
  return [group, by, vals];
}

/** The column one filter narrows `code` on, or `undefined` where it passes
 * through. A `by: "_id"` filter reaches `code` by parentage, not by the columns
 * present: a related group that carries no ids (a keyless declared group) is
 * still reached, and none of its rows can be "at" an id.
 * @internal */
export function keyColumn(
  parent: Ags4File,
  [group, by]: Filter,
  code: string,
  cols: ReadonlySet<string>,
): string | undefined {
  if (by === undefined) {
    const key = `${group}_ID`;
    return cols.has(key) ? key : undefined;
  }
  if (code === group) return "_id";
  if (parent._parentOf(code) === group) return "_parent_id";
  return undefined;
}

/**
 * A key-filtered view over an `Ags4File`'s engine — the Node port of laterite-py's
 * `AgsQuery` fan-out, returned by `Ags4File.at()`. Filters ACCUMULATE by chaining
 * (`at("LOCA", […]).at("SAMP", […])` keeps both): `table(code)` applies every
 * filter that reaches `code`. A group no filter reaches passes through
 * unfiltered — unless a `{ by: "_id" }` filter is present, when `table(code)`
 * rejects instead. Async, because the engine is promise-based
 * (`@duckdb/node-api`).
 */
export class AgsSubset {
  readonly #parent: Ags4File;
  readonly #filters: Filter[];

  constructor(parent: Ags4File, filters: Filter[]) {
    this.#parent = parent;
    this.#filters = filters;
  }

  /**
   * Narrow further by another entity's id (e.g. add a SAMP filter on top of a
   * LOCA one). Returns a fresh subset — filters accumulate, they never mutate.
   *
   * @param group - The group code whose `_ID` key to filter on (`"SAMP"` becomes
   *   the `SAMP_ID` key column).
   * @param values - The ids to keep; a row survives when its `<group>_ID` is one
   *   of these.
   * @param opts - `{ by: "_id" }` keys on row identity instead: `group`'s rows by
   *   `_id`, its direct children's by `_parent_id`. `{ strict: true }` throws
   *   for a value not found, instead of warning; the check reads the file, not
   *   this subset, so a value an earlier `at()` filtered out is still found.
   * @returns A new `AgsSubset` carrying this filter plus all the existing ones.
   * @throws {Ags4Error} No group in the file carries `{group}_ID`; with
   *   `{ by: "_id" }`, neither `group` nor a direct child of it is in the file;
   *   with `{ strict: true }`, a value in `values` was not found.
   */
  at(
    group: string,
    values: Iterable<unknown>,
    opts: AtOptions = {},
  ): AgsSubset {
    return new AgsSubset(this.#parent, [
      ...this.#filters,
      atFilter(this.#parent, group, values, opts),
    ]);
  }

  /** The related groups — those at least one filter reaches with a column to
   * filter on (a `{ by: "_id" }` child that carries no ids is left out). */
  get groups(): string[] {
    const p = this.#parent;
    return p.groups.filter((g) => {
      if (!p.has(g)) return false;
      const headings = new Set(p.headings(g));
      return this.#filters.some((f) => {
        const key = keyColumn(p, f, g, headings);
        return (
          key !== undefined && (f[1] === undefined || p._columns(g).has(key))
        );
      });
    });
  }

  /**
   * `code` filtered by every applicable key, as JS-native row objects by
   * default — or a born-typed arrow-js `Table` with `{ arrow: true }`. A group
   * carrying none of the keys passes through unfiltered, unless a
   * `{ by: "_id" }` filter is present.
   *
   * @param code - The group to read (its clean name).
   * @param opts - Query options; `{ arrow: true }` switches the return to an
   *   arrow-js `Table`.
   * @returns The filtered rows as `Row[]`, or a `Table` when arrow output is
   *   requested.
   * @throws {Ags4Error} A `{ by: "_id" }` filter is present and no filter reaches
   *   `code` (a parent, sibling or grandchild of the filtered group).
   * @throws If `{ arrow: true }` is set but DuckDB's `arrow` community extension
   *   can't be installed/loaded (offline or air-gapped).
   */
  table(code: string): Promise<Row[]>;
  table(code: string, opts: { arrow: true }): Promise<Table>;
  table(code: string, opts?: QueryOptions): Promise<Row[] | Table>;
  table(code: string, opts?: QueryOptions): Promise<Row[] | Table> {
    // `_filteredRows` is the Ags4File internal that owns the engine + SQL.
    return this.#parent._filteredRows(code, this.#filters, opts);
  }

  /**
   * `{group: rows}` for every related group, each filtered — a location's whole
   * related record set in one call. Returns arrow-js `Table`s with
   * `{ arrow: true }`, JS-native row objects otherwise.
   *
   * @param opts - Query options; `{ arrow: true }` makes each value a `Table`.
   * @returns A map from group code to its filtered rows (or `Table`).
   * @throws If `{ arrow: true }` is set but DuckDB's `arrow` community extension
   *   can't be installed/loaded (offline or air-gapped).
   */
  frames(): Promise<Record<string, Row[]>>;
  frames(opts: { arrow: true }): Promise<Record<string, Table>>;
  frames(opts?: QueryOptions): Promise<Record<string, Row[] | Table>>;
  async frames(
    opts: QueryOptions = {},
  ): Promise<Record<string, Row[] | Table>> {
    const out: Record<string, Row[] | Table> = {};
    for (const g of this.groups) out[g] = await this.table(g, opts);
    return out;
  }
}
