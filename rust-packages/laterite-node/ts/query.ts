import type { Table } from "apache-arrow";
import type { Ags4File } from "./ags4-file";
import type { QueryOptions, Row } from "./duckdb";
import { Ags4Error } from "./errors";
import { querySentence } from "./native";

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

/** A refusal as the native rules give it. */
interface NativeRefusal {
  id?: string | null;
  sentence?: string | null;
  refused?: string | null;
  unknown?: string | null;
}

/** A statement and its parameters as the native rules build them. */
interface NativeStatement {
  sql?: string | null;
  params: { kind: string; value: string }[];
  error?: NativeRefusal | null;
}

/** The builder state as the native rules take it. */
export interface QueryState {
  filters: { group: string; by?: string; values: string[][] }[];
  base?: string;
  predicates: string[];
  projection?: string[];
}

/** A value as the message shows it: a string quoted, so a padded or empty id
 * is visible; anything else as it prints. */
const show = (value: unknown): string =>
  typeof value === "string" ? JSON.stringify(value) : String(value);

/** One `at()` value as it crosses to the native rules, as `[kind, text]`. A
 * `bigint` crosses as its digits, so one past 64 bits is read there, once, as
 * Python reads an `int` that size; a `number` that is not a safe integer
 * crosses as a float. */
function tagValue(value: unknown): string[] {
  if (value === null || value === undefined) return ["null", ""];
  if (typeof value === "boolean") return ["bool", String(value)];
  if (typeof value === "bigint") return ["int", value.toString()];
  if (typeof value === "number") {
    if (Number.isNaN(value)) return ["float", "nan"];
    if (!Number.isFinite(value)) return ["float", value > 0 ? "inf" : "-inf"];
    return Number.isSafeInteger(value)
      ? ["int", String(value)]
      : ["float", String(value)];
  }
  if (typeof value === "string") return ["text", value];
  return ["other", ""];
}

/** A parameter as `@duckdb/node-api` binds it. A number goes over as its text
 * and the statement casts it back: the client picks a parameter's type from a
 * number's size, and refuses a whole number past 64 bits. */
function bind(p: { kind: string; value: string }): unknown {
  switch (p.kind) {
    case "text":
    case "bigint":
    case "double":
    case "engine-text":
      return p.value;
    case "bool":
    case "engine-bool":
      return p.value === "true";
    case "engine-int": {
      const n = BigInt(p.value);
      return Number.isSafeInteger(Number(n)) ? Number(n) : n;
    }
    case "engine-float":
      return Number(p.value);
    default:
      return null;
  }
}

/** The sentences that refuse a call mixing the two modes, or a terminal with
 * nothing to run: a call the caller wrote wrong, not data that is wrong. */
const MISUSE = new Set(["mixed_modes", "no_base", "by_id_single_result"]);

/**
 * A lazy, chainable query over an `Ags4File`'s engine — the one type returned
 * by `Ags4File.at()` and `Ags4File.query()`. Nothing runs until a terminal.
 * Every chaining method returns a NEW `AgsQuery`. Two modes share the type,
 * as in laterite-py:
 *
 * **Multi-group fan-out** (from `at()`): key-filter several related groups at
 * once. `table(code)` reads one group with every `at()` filter that reaches
 * it, `frames()` every related group, `groups` lists them. `at()` filters
 * accumulate (AND); a group not carrying a filter's key column passes through
 * unfiltered, unless a `{ by: "_id" }` filter is present, when `table(code)`
 * rejects instead.
 *
 * **Single result** (from `query(sql)`): one result. `filter(predicate)` adds
 * a SQL `WHERE` fragment, `select(...columns)` projects, and any `at()`
 * filters narrow it; finish with `frame()` (rows) or `frame({ arrow: true })`
 * (an arrow-js `Table`).
 *
 * `filter()` / `select()` / `query()` build the single result and don't apply
 * to the fan-out accessors: mixing them throws `TypeError` rather than
 * silently drop a filter. The rules (what a value matches, which column a
 * filter narrows, the statements and every message) are the core's
 * `laterite_ags4_core::query`, the ones laterite-py's `AgsQuery` asks.
 */
export class AgsQuery {
  readonly #parent: Ags4File;
  readonly #filters: Filter[];
  readonly #base: string | undefined;
  readonly #predicates: string[];
  readonly #projection: string[] | undefined;

  /** @internal — start a query with `Ags4File.at()` or `Ags4File.query()`. */
  constructor(
    parent: Ags4File,
    state: {
      filters?: Filter[];
      base?: string;
      predicates?: string[];
      projection?: string[];
    } = {},
  ) {
    this.#parent = parent;
    this.#filters = state.filters ?? [];
    this.#base = state.base;
    this.#predicates = state.predicates ?? [];
    this.#projection = state.projection;
  }

  #with(changes: {
    filters?: Filter[];
    base?: string;
    predicates?: string[];
    projection?: string[];
  }): AgsQuery {
    return new AgsQuery(this.#parent, {
      filters: this.#filters,
      base: this.#base,
      predicates: this.#predicates,
      projection: this.#projection,
      ...changes,
    });
  }

  /** @internal — the builder state as the native rules take it. */
  _state(): QueryState {
    return {
      filters: this.#filters.map(([group, by, values]) => ({
        group,
        by,
        values: values.map(tagValue),
      })),
      base: this.#base,
      predicates: this.#predicates,
      projection: this.#projection,
    };
  }

  /**
   * Narrow further by an entity's key: `at("LOCA", ["BH01", "BH02"])` keeps
   * the rows whose `LOCA_ID` is one of the values, in every group carrying
   * `LOCA_ID`. Filters accumulate with AND. The values are bound as
   * parameters, unlike `filter()`'s SQL.
   *
   * A value is **not found** when no group carrying the key column has a row
   * with it: a mistyped, wrong-case or padded ID. It selects nothing, so it
   * warns (`process.emitWarning`), naming the values not found (the first
   * few, then a count of the rest); `{ strict: true }` throws instead. Found
   * is what the filter matches. A value is compared as the key column's own
   * type and matches a cell only when the two are equal; nothing is rounded.
   * Text matches a text key as written. A number matches a text cell written
   * as that number in plain decimal: `12.5` finds `"12.50"`, `13` does not,
   * and no number finds `inf` or `1_000`. Text written as a plain decimal
   * number matches a numeric key: `"7"` finds `7`. A value that cannot be
   * compared (`"abc"` against a numeric key, an object) matches no row and is
   * reported not found. Repeated values count once, and `1`, `1n`, `1.0` and
   * `true` are one value. The check reads the file, not this query, so a
   * value an earlier `at()` already filtered out is still found. An empty
   * `values` asks for nothing and stays silent, and a `null` warns that a
   * blank ID never matches. `at()` stays synchronous: the check never starts
   * the engine.
   *
   * @param group - The group code whose `_ID` key to filter on (`"SAMP"`
   *   becomes the `SAMP_ID` key column).
   * @param values - The ids to keep.
   * @param opts - `{ by: "_id" }` keys on row identity instead: `group`'s rows
   *   by `_id`, its direct children's by `_parent_id`. `{ strict: true }`
   *   throws for a value not found, instead of warning.
   * @returns A new `AgsQuery` carrying this filter plus all the existing ones.
   * @throws {Ags4Error} No group in the file carries `{group}_ID`; with
   *   `{ by: "_id" }`, neither `group` nor a direct child of it is in the
   *   file; with `{ strict: true }`, a value in `values` was not found.
   */
  at(group: string, values: Iterable<unknown>, opts: AtOptions = {}): AgsQuery {
    const p = this.#parent;
    const vals = [...values];
    // Widened on purpose: a caller outside the type checker can pass any
    // `by`, and the native check is what turns that into a message.
    const by: unknown = opts.by;
    const check = p._queryReading().queryAt(
      group,
      JSON.stringify(group),
      typeof by === "string" ? by : undefined,
      by !== undefined,
      // JSON.stringify gives undefined for undefined or a function, though
      // its type says string; the binding needs a string either way.
      // eslint-disable-next-line @typescript-eslint/no-unnecessary-condition
      JSON.stringify(by) ?? String(by),
      vals.map(tagValue),
      p._queryOptions(),
    );
    if (check.error) throw refusal(p, check.error);
    if (check.nullWarning) process.emitWarning(check.nullWarning);
    if (check.refused) throw p._groupRefusal(check.refused);
    // A value nothing in the file carries selects nothing and, unreported,
    // reads as an empty result rather than a mistyped ID (#1246).
    if (check.missing > 0) {
      const message = querySentence("not_found", [
        group,
        JSON.stringify(group),
        by === undefined ? "" : "_id",
        String(check.asked),
        String(check.missing),
        ...check.shown.map((i) => show(vals[i])),
      ]);
      if (opts.strict) throw new Ags4Error(message);
      process.emitWarning(message);
    }
    return this.#with({
      filters: [...this.#filters, [group, by as AtBy | undefined, vals]],
    });
  }

  /** Set (or replace) the SQL the single result reads from — e.g.
   * `query("SELECT * FROM LOCA JOIN SAMP USING (LOCA_ID)")`. */
  query(sql: string): AgsQuery {
    return this.#with({ base: sql });
  }

  /** Add a SQL `WHERE` fragment to the single result (e.g.
   * `filter("LOCA_GL > 100")`), AND-ed with any others. You write the SQL, so
   * don't interpolate untrusted values into it: `at()` binds its values. */
  filter(predicate: string): AgsQuery {
    return this.#with({ predicates: [...this.#predicates, predicate] });
  }

  /** Project the single result to `columns`. */
  select(...columns: string[]): AgsQuery {
    return this.#with({ projection: columns });
  }

  /** Apply `fn(this, ...args)` and return its result: slot your own step into
   * a chain without leaving it. */
  pipe<A extends unknown[], R>(
    fn: (query: AgsQuery, ...args: A) => R,
    ...args: A
  ): R {
    return fn(this, ...args);
  }

  /** The related groups — those at least one filter reaches with a column to
   * filter on (a `{ by: "_id" }` child that carries no ids is left out).
   * @throws {TypeError} The query carries `query()` / `filter()` /
   *   `select()`, which the fan-out accessors don't apply. */
  get groups(): string[] {
    const p = this.#parent;
    const out = p._queryReading().queryGroups(this._state(), p._queryOptions());
    if (out.error) throw refusal(p, out.error);
    return out.groups;
  }

  /**
   * `code` filtered by every applicable key, as JS-native row objects by
   * default — or a born-typed arrow-js `Table` with `{ arrow: true }`. A group
   * carrying none of the keys passes through unfiltered, unless a
   * `{ by: "_id" }` filter is present.
   *
   * @param code - The group to read (its clean name).
   * @param opts - `{ arrow: true }` switches the return to an arrow-js `Table`.
   * @returns The filtered rows as `Row[]`, or a `Table` when arrow output is
   *   requested.
   * @throws {Ags4Error} A `{ by: "_id" }` filter is present and no filter
   *   reaches `code` (a parent, sibling or grandchild of the filtered group).
   * @throws {TypeError} The query carries `query()` / `filter()` / `select()`.
   * @throws If `{ arrow: true }` is set but DuckDB's `arrow` community
   *   extension can't be installed/loaded (offline or air-gapped).
   */
  table(code: string): Promise<Row[]>;
  table(code: string, opts: { arrow: true }): Promise<Table>;
  table(code: string, opts?: QueryOptions): Promise<Row[] | Table>;
  async table(code: string, opts: QueryOptions = {}): Promise<Row[] | Table> {
    const p = this.#parent;
    const built = p
      ._queryReading()
      .queryFanout(code, this._state(), p._queryOptions());
    return p._runQuery(statement(p, built), [code], opts);
  }

  /**
   * `{group: rows}` for every related group, each filtered — a location's
   * whole related record set in one call. Returns arrow-js `Table`s with
   * `{ arrow: true }`, JS-native row objects otherwise.
   *
   * @param opts - `{ arrow: true }` makes each value a `Table`.
   * @returns A map from group code to its filtered rows (or `Table`).
   * @throws If `{ arrow: true }` is set but DuckDB's `arrow` community
   *   extension can't be installed/loaded (offline or air-gapped).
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

  /**
   * The single result, as row objects — or a born-typed arrow-js `Table` with
   * `{ arrow: true }`. The base is `query(sql)`'s; `at()` filters on a column
   * the base has, and `filter()` predicates, narrow it; `select()` projects.
   * Only the groups the base and the predicates name are loaded.
   *
   * @param opts - `{ arrow: true }` returns an arrow-js `Table`.
   * @returns The rows, or a `Table` when arrow output is requested.
   * @throws {TypeError} No base was set with `query(sql)`, or an `at()` filter
   *   keys `{ by: "_id" }`, which a base names no group to resolve.
   * @throws {Ags4Error} The statement reads a group that cannot be a table.
   * @throws If `{ arrow: true }` is set but DuckDB's `arrow` community
   *   extension can't be installed/loaded (offline or air-gapped).
   */
  frame(): Promise<Row[]>;
  frame(opts: { arrow: true }): Promise<Table>;
  frame(opts?: QueryOptions): Promise<Row[] | Table>;
  async frame(opts: QueryOptions = {}): Promise<Row[] | Table> {
    const p = this.#parent;
    const reading = p._queryReading();
    const state = this._state();
    const tables = reading.queryTables(state);
    if (tables.error) throw refusal(p, tables.error);
    // The groups come from the base and the predicates only: the `at()`
    // clause names no table, and its `?` marks would make the client's
    // table-name extraction refuse the statement and load every group.
    const columns = await p._baseColumns(
      tables.sql as string,
      this.#base as string,
    );
    const built = reading.querySingle(state, columns, p._queryOptions());
    // Every group the base reads is loaded already.
    return p._runQuery(statement(p, built), [], opts);
  }

  /** A compact summary of the query, for logs and the REPL. */
  toString(): string {
    const bits: string[] = [];
    if (this.#filters.length > 0)
      bits.push(
        `at[${this.#filters
          .map(([g, by, v]) =>
            by === undefined
              ? `${g}_ID in ${JSON.stringify(v.map(show))}`
              : `${g}.${by} in ${JSON.stringify(v.map(show))}`,
          )
          .join(", ")}]`,
      );
    if (this.#base !== undefined)
      bits.push(`query=${JSON.stringify(this.#base)}`);
    if (this.#predicates.length > 0)
      bits.push(`filter[${this.#predicates.join(" AND ")}]`);
    if (this.#projection !== undefined)
      bits.push(`select${JSON.stringify(this.#projection)}`);
    return `<AgsQuery ${bits.join(" ") || "empty"}>`;
  }
}

/**
 * @deprecated `at()` now returns an {@link AgsQuery}, which also builds the
 * single-result query. `AgsSubset` is the same class under its old name.
 */
export const AgsSubset = AgsQuery;
/** @deprecated Use {@link AgsQuery}. */
export type AgsSubset = AgsQuery;

/** The error a native refusal stands for: a misused call is a `TypeError`,
 * a group the file does not hold or cannot read raises what every accessor
 * of it raises, and any other refusal is an `Ags4Error`. */
function refusal(parent: Ags4File, r: NativeRefusal): Error {
  if (r.unknown) return parent._groupRefusal(r.unknown);
  if (r.refused) return parent._groupRefusal(r.refused);
  const sentence = r.sentence ?? "";
  return MISUSE.has(r.id ?? "")
    ? new TypeError(sentence)
    : new Ags4Error(sentence);
}

/** A built statement, or its refusal thrown. */
function statement(
  parent: Ags4File,
  built: NativeStatement,
): { sql: string; params: unknown[] } {
  if (built.error) throw refusal(parent, built.error);
  return { sql: built.sql as string, params: built.params.map(bind) };
}
