# Node API reference

The `laterite` npm package. Import the free functions, or chain on the `Ags4File`
a `read()` returns. This is the full surface; for the guided tour, see the
[Node surface page](../node/index.md).

## Free functions

| Function    | Signature                                                 | Returns         |
| ----------- | --------------------------------------------------------- | --------------- |
| `read`      | `read(source?, opts?)`                                    | `Ags4File`      |
| `validate`  | `validate(source?, opts?)`                                | `Report`        |
| `buildAgs4` | `buildAgs4(groups, opts?)`                                | `BuildResult` (or `BuildSaved` with `out`) |
| `buildAgs4Unchecked` | `buildAgs4Unchecked(groups, opts?)`              | `Buffer` (or the `out` path) |
| `fix`       | `fix(source?, opts?)`                                     | `FixResult`     |
| `diff`      | `diff(a, b, opts?)`                                       | `RevisionDelta` |
| `merge`     | `merge(sources, opts?)`                                   | `MergeResult` (two or more sources) |
| `listRules` | `listRules()`                                             | `RuleMeta[]`    |
| `fixableRules` | `fixableRules()`                                       | `RuleMeta[]`: the entries `fix` can repair |
| `editions`  | `editions()`                                              | `string[]`: the bundled dictionary editions, oldest first |
| `dictFor`   | `dictFor(source?, { text? })`                             | `[edition, resolution]`: the edition `validate` would use, and how it was chosen |
| `toExcel`   | `toExcel(agsPath, xlsxPath, { groups?, recoverDuplicateHeadings?, truncateExcessFields? })` | `ExcelStats`    |
| `fromExcel` | `fromExcel(xlsxPath, agsPath, { formatNumericColumns? })` | `ExcelStats`    |
| `toDuckdb`  | `toDuckdb(source, output, { groups? })`                   | `Promise<DuckdbStats>` (needs the `@duckdb/node-api` peer) |

`source` is a path (`string`) or `Uint8Array`; `read`/`validate` also take
`{ text }` in `opts` to read from an in-memory string. `read` also takes
`{ groups }` to keep only the groups named, and `{ recoverDuplicateHeadings }`
to read a group whose `HEADING` row names one heading twice, with the second
and later uses renamed `NAME__2`, `NAME__3` as `lat read
--recover-duplicate-headings` names them. A `DATA` row with more fields than
its group has headings refuses that group's rows, and any write that includes
them, with an `Ags4Error` (exit code `6`) naming the group and the line;
`{ truncateExcessFields }` reads and writes the row without its extra values,
as `lat read --truncate-excess-fields` does. `{ xn, u }`, each `"string"`
(the default) or `"numeric"`, read the columns the file's `TYPE` row declares
`XN` or `U` as numbers, a value that is not a finite number becoming `null`;
`sqlTypes` then says `DOUBLE` for them, and `text` and `save()` still write
each cell as the file had it (see
[Read XN and U columns as numeric](../cookbook/read-xn-numeric.md)). `validate`/`fix` accept
`{ warnings, fyi, checkFiles, encoding, dictVersion }`, and `validate` also takes
`{ maxFindingsPerRule }` (see [Validate a delivery](../cookbook/validate-a-delivery.md#cap-a-large-report)).
`diff` takes `{ maxRowsPerGroup }` to report at most that many row changes per
group, with each group's counts still the true totals. `diff` and `merge`
throw `Ags4Error` (exit code `6`) for a DATA row with more fields than its group
has headings, as `read` does, unless given `{ truncateExcessFields: true }`. `merge` takes `{ mode }`,
the write mode `buildAgs4` takes: `"report"` (the default for `merge`) writes
every value as merge left it, `"autofix"` also applies the safe repairs, and
`"strict"` refuses a merged file with an error.

When `merge` refuses, it throws `MergeConflictError`, and its `kind` says why:
`"type_conflict"`, `"unit_conflict"`, `"missing_tran"`, `"key_collision"` or
`"emit_error"`. Every kind is that one class with `exitCode` `6`, so a
`catch` that tests `instanceof MergeConflictError` still catches all of them.

`readTyped(source, options)` reads a file as the generated typed classes and
returns its `PROJ`, each group under its parent (`proj.locas`, a LOCA's
`samps`). It takes a path, bytes or `{ text }` as `read` does, plus
`encoding` and `truncateExcessFields`; `{ withReport: true }` returns
`{ root, report, roots }`. The report names per group what the graph leaves
out, and `roots` maps LBSG, PREM and STND, the groups with no parent beside
PROJ, to their rows, each with its children. Its
cells follow the dictionary's type for each heading, where `read` follows the
file's TYPE row. A group the dictionary does not know comes back as an
`AgsGroup`, and a file with no PROJ row throws `NoProjError` (`exitCode` `6`).

```js
import { read, validate, buildAgs4 } from "laterite";
```

`buildAgs4Unchecked` is `buildAgs4` with the verdict declined: byte-identical
output to `buildAgs4(groups, { mode: "report" })`, with no findings, no fixes
and no strict gate. It hands back a plain `Buffer` (or, with `out`, the same
staged atomic write minus the verdict gate in front of it, returning the path),
and takes `dictVersion` / `units` / `types` / `out` only; passing `mode`,
`synthesiseMetadata` or `tran` is refused rather than silently ignored. You are
choosing to ship unchecked bytes: see the
[three-doors comparison](../learn/produce.md#three-write-doors-one-honest-difference).

## `registry`

The read-only AGS dictionary, as a namespace: `import { registry } from "laterite"`.

| Member                                                         | Returns                                                       |
| -------------------------------------------------------------- | ------------------------------------------------------------- |
| `GROUPS`                                                       | every standard group across the bundled editions, by code     |
| `get(code)` · `childGroups(code)`                              | a `GroupDescriptor` · its direct children                     |
| `ancestorChain(code)` · `inheritedKeyNames(code)`              | the parent chain to the root · the KEYs taken from the parent |
| `dictionary(edition?)`                                         | `DictionarySnapshot`: one edition's standard groups and headings |
| `abbreviations(edition?, { shape? })`                          | `Abbreviation[]`: one edition's standard abbreviations as `{heading, code, description}` rows, ordered by heading then code. With `shape: "nested"`, a `Record<string, AbbreviationCode[]>` keyed by heading |

`edition` takes the same edition labels as `dictVersion`; omit it, or pass
`"auto"`, for the fallback edition. An unknown edition or shape throws.

## `Ags4File`

Returned by `read()`. The read handle is **fluent**: the
chained verbs return something you keep working on.

### Inspect

| Member                                                              | Returns          |                                       |
| ------------------------------------------------------------------- | ---------------- | ------------------------------------- |
| `groups`                                                            | `string[]`       | group codes present                   |
| `tranAgs`                                                           | `string \| null` | the declared edition                  |
| `has(code)`                                                         | `boolean`        | is a group present                    |
| `headings(code)` · `units(code)` · `types(code)` · `sqlTypes(code)` | `string[]`       | a group's column metadata             |
| `lineNumbers(code)`                                                 | `number[]`       | source lines of a group's rows        |
| `nulledCells(code)`                                                 | `NulledCell[]`   | cells that held text and read as null |

### Data

| Member                   | Returns                   |                                                       |
| ------------------------ | ------------------------- | ----------------------------------------------------- |
| `table(code, { keys? })` | arrow-js `Table`          | one group, born-typed columns                         |
| `text`                   | `string`                  | the AGS4 text                                         |
| `bytes`                  | `Buffer`                  | the AGS4 bytes                                        |
| `save(path)`             | `string`                  | write to disk                                         |
| `sql(query, { arrow? })` | `Promise<Row[] \| Table>` | SQL across groups (loads the `@duckdb/node-api` peer) |
| `at(group, values)`      | `AgsQuery`                | a group filtered to KEY values                        |
| `query(sql)`             | `AgsQuery`                | a lazy single-result query: `filter`, `select`, `frame` |
| `pipe(fn, ...args)`      | what `fn` returns         | your own step in a chain                              |
| `register(name, data)`   | `Promise<void>`           | your rows or Arrow `Table` as a table to join against |
| `toExcel(xlsxPath?, { groups?, recoverDuplicateHeadings?, truncateExcessFields? })` | `ExcelStats \| Buffer`   | one worksheet per group; omit the path for the `.xlsx` bytes |
| `toDuckdb(path, { groups? })` | `Promise<DuckdbStats>`  | one born-typed, keyed table per group (the peer again) |
| `close()`                | `void`                    | drop caches + close the DuckDB engine; `using f = read(…)` runs it automatically |

### Verbs (chained)

| Member               | Returns                  |                                                            |
| -------------------- | ------------------------ | ---------------------------------------------------------- |
| `validate(opts?)`    | `this`                   | run the engine; verdict on `.report`                       |
| `fix(opts?)`         | `Ags4File`               | a **new** repaired file; log on `.fixReport`               |
| `withGroup(code, data, { units?, types? })` | `Ags4File` | a **new** file with one group replaced, every other group copied as it was; see [Edit one group](../cookbook/edit-one-group.md) |
| `diff(other, opts?)` | `RevisionDelta`          | cell/row/group changes vs another file                     |
| `certify(path?)`     | `string`                 | mint the `.ags.idx` certificate (after a clean `validate`) |
| `certifyBytes(opts?)` | `Buffer`                | the certificate's bytes in memory: `certify`'s filesystem-free twin |
| `report`             | `Report \| undefined`    | the last `validate()` verdict                              |
| `fixReport`          | `FixResult \| undefined` | the last `fix()` log                                       |

```js
const file = read("delivery.ags").validate({ warnings: true });
if (!file.report.isValid) file.fix().save("clean.ags");
```

!!! note "Python-only"
    The `python-ags4` compat shim is the one Python-only surface. See the
    [capability matrix](../surfaces/index.md#what-each-door-can-do). Excel I/O
    (`toExcel` / `fromExcel`) landed on Node in laterite-dev#358.
