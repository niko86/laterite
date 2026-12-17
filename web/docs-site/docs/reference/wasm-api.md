# Browser API (wasm)

`@laterite/ags4-wasm` is the engine compiled to WebAssembly: the same validator,
reader, repairer and emitter the [Python wheel](./api.md), the
[Node addon](./node-api.md) and the [DuckDB extension](./duckdb-functions.md)
run, in a page, with no server.

<!-- doc-code: skip — installs packages — a gate that ran it would rewrite its own environment -->
```bash
npm i @laterite/ags4-wasm
```

The [web app](../surfaces/browser.md) is built on this same crate, which makes it
a worked example rather than a demo: everything below is a practice taken from
its source, with the reason it is done that way. (It compiles the crate itself,
twice: a build without Arrow and Excel for the first load and a full build with every feature,
loaded only when a page needs it; see [what's in the package](#whats-in-the-package).)

## What's in the package

A browser downloads what you ship it, so the package carries the surfaces a page
actually needs and leaves the rest to a from-source build:

<!-- BEGIN GENERATED: wasm-package — from modality.json `docs_tables.wasm_package` and `wasm_exports`; regenerate with `uv run --no-project python tools/gen_modality.py` (DO NOT EDIT THE TABLE BY HAND) -->

| | in `@laterite/ags4-wasm` |
|---|---|
| `validate` · `read` · `build_ags4` · `build_ags4_unchecked` | ✅ |
| `compute_fixes` · `apply_fixes` | ✅ |
| `list_rules` · `dictionary` · `version` · `engine_version` · `engine_fingerprint` | ✅ |
| `arrow_ipc` (Arrow IPC for duckdb-wasm) · `build_ags4_ipc` | build from source |
| `ags4_to_xlsx` · `xlsx_to_ags4` | build from source |
| `certify` · `diff` · `merge` · `merge_all` · `censor` | build from source |

<!-- END GENERATED: wasm-package -->

The published package is **smaller on the wire** than the full from-source
build; the per-release figures are in the
[package README](https://www.npmjs.com/package/@laterite/ags4-wasm). The whole read → validate → **fix** → write
chain is present; nothing shipped breaks it in the middle.

Two of the omissions have a replacement rather than simply being absent:
`rows_json()` reads a group without Arrow (below), and `build_ags4` takes the
same data as JSON that `build_ags4_ipc` takes as Arrow.

### Building a bigger engine

The crate's cargo features are `excel`, `arrow`, `certify`, `diff`, `merge` and
`censor`, and they are **on by default**, so a source build gives you the full
engine, and the published package is the deliberately trimmed one:

<!-- doc-code: skip — a `wasm-pack` build of this repo, not something a reader runs -->
```bash
# everything
wasm-pack build rust-packages/laterite-ags4-wasm --target web --release

# the published shape, plus just the one you want back
wasm-pack build rust-packages/laterite-ags4-wasm --target web --release \
  -- --no-default-features --features arrow
```

Cargo flags go **after `--`**; wasm-pack forwards everything past it and exits
zero if they land in the wrong place, so check the artifact, not the exit code.

## Init once, and await that one promise

```js
--8<-- "wasm/ex01_init.mjs"
```

```text
--8<-- "wasm/ex01_init.out"
```

Two things here are easy to get wrong and expensive to debug.

**Pass `module_or_path` explicitly.** Omitted, the glue falls back to fetching
relative to `import.meta.url`, which breaks the moment your app is served from a
non-root `base`. The app hit exactly that.

**Init once, at module scope, and let everything await the same promise.** Every
export throws before instantiation, so the alternative is a live-before-ready
race that only shows up when a user acts fast. Awaiting a shared promise makes
early calls queue instead.

!!! note "The one difference between these examples and your app"
    Everything on this page runs under Node so it can be tested, and Node has no
    `fetch` for a file path, so `module_or_path` gets the bytes. In a bundler it
    gets an asset URL: `import wasmUrl from "@laterite/ags4-wasm/ags4_wasm_bg.wasm?url"`.
    The **call is the same**; only that argument differs.

## Validate, and read severity correctly

```js
--8<-- "wasm/ex02_validate.mjs"
```

```text
--8<-- "wasm/ex02_validate.out"
```

**An absent `severity` means `error`.** The engine omits the field rather than
spelling it out, so the default you write is load-bearing: put it in one
resolver that everything calls. The app once defaulted to `"warning"` at five
separate sites, silently reclassifying every error in the browser.

Note also `report.error` versus `report.findings`. A parseable file with problems
returns findings and a `null` error; only an input that is not AGS4 at all comes
back with `error` set.

## When a call fails

```js
--8<-- "wasm/ex06_errors.mjs"
```

```text
--8<-- "wasm/ex06_errors.out"
```

Every export that can fail throws a plain `Error` with two fields on it. `kind`
is the token Python's and Node's errors and the Rust crate's `ErrorKind` carry
for the same failure, and `exitCode` is the code `lat` exits with for it. The
`.d.ts` names the tokens as the `ErrorKind` union and the thrown shape as
`EngineError`. There is no class, so read the fields rather than testing with
`instanceof`, and route on `kind` rather than on the message, which is written
for people and can change.

| `kind` | `exitCode` | What it means |
|---|---|---|
| `not_ags4` | 4 | The bytes are not AGS4 to read: no GROUP row, or a byte the encoding does not decode. |
| `unsupported_edition` | 4 | The file declares an edition this build refuses, such as AGS3. |
| `bad_dict` | 5 | An edition no build carries, or a custom dictionary that will not load. |
| `invalid_argument` | 5 | An unknown option or encoding, a group the file does not hold, or a malformed input. |
| `type_conflict`, `unit_conflict`, `missing_tran`, `key_collision` | 6 | The four ways `merge` refuses, each needing a different fix. |
| `emit_error` | 6 | The data could not be written as AGS4, such as a line break inside a cell. |
| `error` | 6 | A refusal no other token names, such as a group whose rows cannot be read as a table. |

`io` and `world_check_requires_source` complete the union but are never thrown
here: the browser has no filesystem.

`validate` does not throw. Its refusals come back in `report.error` with the
same `kind`, as `exit_code`, beside the message.

## Take the types from the package

<!-- doc-snippet: skip — `import type` declares the wasm surface's types and calls nothing; there is no runtime behaviour here to execute, and the wasm `.d.ts` is generated by wasm-pack and untracked, so a type gate over it would skip in CI -->

```ts
import type {
  FindingDto,
  RuleGroup,
  ValidationReport,
} from "@laterite/ags4-wasm";
```

`import type` is erased at compile time, so this costs **no runtime import**: a
module that only needs the shapes stays free of the wasm entirely, which is what
lets the app share types between its main thread and its worker.

Do not hand-mirror them. The app used to re-declare these interfaces because
wasm-bindgen once typed the returns as `any`; the mirror was wrong about
`severity`, and a mirror can only ever be right by accident. Since 0.9.0 the
crate publishes every result shape and there is no `any` left in the `.d.ts`.

## Read: the dataset is a handle, not a copy

```js
--8<-- "wasm/ex03_read.mjs"
```

```text
--8<-- "wasm/ex03_read.out"
```

`read()` returns a `ParsedDataset` that lives in wasm memory. Each group is built
**lazily** on the call and dropped on return, so the dataset has to outlive every
pull (hold it rather than chaining off the call), and **free it before the next
parse**, or wasm memory holds two datasets at once. `using dataset = read(…)`
does that for you where `Symbol.dispose` is supported.

`meta()` and `rows_json()` are positional against each other: `headings[i]` names
`rows[r][i]`. Values arrive **typed**, off the file's own `TYPE` row and through
the same cast the Python wheel and the DuckDB extension apply: a `2DP` heading
is a JSON number, a `DT` a `"yyyy-mm-dd hh:mm:ss"` string, a blank cell `null`.
A `DT` cell reads through its `UNIT`: under `hh:mm` or `hh:mm:ss` it is the time
alone (`"12:30:00"`), under `yyyy` or `yyyy-mm` the period's start
(`"2026-03-01 00:00:00"` for `2026-03`), and a value that does not fit its
`UNIT` is `null`.

`XN` and `U` columns arrive as text by default. Pass `read()` the options `xn`
and `u`, each `"string"` or `"numeric"`, to read them as numbers:
`read(data, null, { xn: "numeric", u: "numeric" })`. A column converts when the
file's `TYPE` row declares it `XN` (or `U`); a value that is not a finite
number (`NP`, `<5`, `nan`, `inf`) becomes `null`. Both row doors honour the
options on every build, and `meta().sql_types` says `DOUBLE` for a converted
column. The cast is the one Python and Node use, so the three read the same
cells as the same numbers. `text()` still writes each cell as the file had it.
See [Read XN and U columns as numeric](../cookbook/read-xn-numeric.md).

`nulled_cells(code)` lists the cells of a group that held text and read as
`null`, because the text does not read as the column's type: `n/a` under `0DP`,
`1,5` under `2DP`, a date that does not fit its `UNIT`. Each is
`{ line, heading, value }`, in file order, and a blank cell is not listed. It
follows the `xn` and `u` options, and every build has it.

A group whose `HEADING` row names one heading twice cannot be a table: two
columns would share one name. `rows_json()` throws for that group, naming it and
the heading, as `arrow_ipc()` does and as the Python and Node tables do.
`read()` still opens the file, `group_codes()` and `meta()` still describe the
group, and the other groups read as usual. `meta().repeatedHeading` names the
heading, so a caller can leave the group out before asking for its rows; it is
`null` for a group nothing stops. `compute_fixes()` offers the rename as a
risky fix; apply it and the group reads.

To read such a group as it stands, pass `read()` the option
`recoverDuplicateHeadings`: `read(data, null, { recoverDuplicateHeadings: true })`.
The second and later uses of a name become `NAME__2`, `NAME__3` and so on, in
`meta()` and in both row doors, as `lat read --recover-duplicate-headings`
names them. These are
not AGS4 headings, so use this to get the data out of a broken file. If a new
name is already a heading of the group, the group is still refused, and
`meta().repeatedHeading` names the heading the recovery would repeat.

A `DATA` row with more fields than its group has headings cannot be read
faithfully: the extra values belong to no heading. `rows_json()` and
`arrow_ipc()` throw for that group, naming it and the line, in the words `lat
read` uses. `read()` still opens the file, `meta()` still describes the group,
and the other groups read as usual. To read the row without its extra values,
as `lat read --truncate-excess-fields` does, pass the option
`truncateExcessFields`: `read(data, null, { truncateExcessFields: true })`.
`meta().excessRowsTruncated` then counts the group's rows that lost values, so
a caller can say that something was dropped; it is `0` when none did, and
always `0` without the option. `ags4_to_xlsx()` (full engine only) refuses such a row and such a group too,
and takes the same two options in its options object:
`ags4_to_xlsx(data, { truncateExcessFields: true })`. The object also takes
`read`'s `encoding`, `"utf-8"` (the default) or `"windows-1252"`, as `lat excel
--encoding` does. It refuses a file `read` refuses, in `read`'s words, and a
byte the encoding does not decode is refused rather than replaced.

### Write a read file back

`text()` returns the dataset as AGS4 text, and `bytes()` returns that text as
UTF-8 bytes to save or download, as `.text` and `.bytes` do in Python and Node.
Every group is written in file order under the file's own headings, with the
values as the file had them, so a clean file comes back byte for byte. A name
`recoverDuplicateHeadings` gave a repeat is not written. A row with more fields
than its headings makes both throw, as the row doors do, unless `read()` was
given `truncateExcessFields`, which writes the row without its extra values.

### Keys and content hash without Arrow

`keys_json(code)` returns one group's content-addressed keys as a JSON string:
`{"_id": [...], "_parent_id": [...]}`, one entry per row of `rows_json(code)`.
They are the UUIDv8s the Python wheel, Node and the DuckDB extension give, so
`_parent_id` of a child row is the `_id` of its parent row. A group with no KEY
headings to build them from gives `null`. `content_hash_json(code)` returns
each row's `_content_hash`, a fingerprint of its typed values, so a reformatted
number or a new blank column does not change it. Both are on every build, and
refuse a group the row doors refuse.

### Arrow IPC, and why it isn't in the package

There is a second read door, `arrow_ipc()`, that frames a group as an Arrow IPC
stream for [duckdb-wasm](https://duckdb.org/docs/api/wasm/overview). With
`keys: true` it prepends the content-addressed `_id` / `_parent_id` columns (the
same UUIDv8s the wheel, Node and the DuckDB extension produce, from the one
shared keychain) so cross-group joins resolve. `keys_json()` and
`content_hash_json()` give the same values without Arrow.

It is **not in the published package**. Arrow is a large part of the compiled
engine and it exists to feed duckdb-wasm; a caller who is not doing that pays
for bytes they will only parse back. If you want it, build the
crate from source with the `arrow` feature (it is on by default; see
[Building a bigger engine](#building-a-bigger-engine)).

## Repair: propose, then apply

```js
--8<-- "wasm/ex04_fix.mjs"
```

```text
--8<-- "wasm/ex04_fix.out"
```

`compute_fixes` and `apply_fixes` are separate calls so you can show the user
what will change before anything is rewritten. Each fix carries its `kind`, the
`rule` it answers, the `line` and a `risk`. Each of its `edits` says in
`removes_line` whether applying it deletes its line, so a preview need not work
that out. And because `apply_fixes` takes the
ledger back, you can hand it a **subset**: whatever the user actually ticked.

`compute_fixes(bytes, { dictVersion?, encoding?, onCodeCase?, recode?, onDateMismatch?, dictionary?, dictReplace? })`
takes its settings as one options object. `dictionary` and `dictReplace` are
`validate`'s: pass the custom dictionary the report was validated with, and
the fixes are computed against it too. One that will not load throws.

A file `read` refuses throws here too, with `read`'s message: one with no GROUP
row (an empty file), one in AGS3's syntax, or a byte the encoding does not
decode. Name the file's encoding, such as `windows-1252`, to fix it. `apply_fixes`,
`diff`, `merge` and `merge_all` throw for such a byte as well. `censor` throws
for all three, and takes the same `encoding` option as `read`.

So does a `dictVersion` or `encoding` it does not know, and a file whose
`TRAN_AGS` names an edition `validate` refuses, such as an AGS3 one, as `lat
fix` refuses them. `validate` reports that last refusal in `report.error`
rather than throwing.

A custom `dictionary` is read in the call's `encoding`, on this door and every
other that takes one. A byte that encoding does not decode makes the
dictionary one that will not load.

`onCodeCase: "standard"` and `recode` ask for an ABBR code rewrite, with the same meaning as on `merge`. It comes back
as one safe `recode_abbreviation` fix. A set whose rewrite would give two rows
the same KEY is left as written.

`onDateMismatch` says which side moves when a date column does not follow the
UNIT it declares. The default, `"values"`, offers rewrites of the values into
the declared format. `"unit"` offers no value rewrite and, for a column whose
every value shares one form, one risky `rewrite_datetime_unit` fix that changes
the UNIT instead. [Fix a dirty file](../cookbook/fix-a-dirty-file.md#dates)
has the full table.

Notice what repair does _not_ do. Rule 4 is gone; Rules 13/14/15/16/17 remain,
because those are the mandatory catalogs this fragment never had and no repair
will invent them. "Fixed" means the defects a machine can settle are settled. It
does not mean valid.

## Produce AGS4

```js
--8<-- "wasm/ex05_build.mjs"
```

```text
--8<-- "wasm/ex05_build.out"
```

`synthesiseMetadata` derives `UNIT` and `TYPE` from your columns, and `ABBR` when
`PA` codes are used. It will not invent `PROJ`, `DICT` or `TRAN`, and that
asymmetry is deliberate: a stub `TRAN` reading `TBC` / `1900-01-01` still
_satisfies_ Rule 14, so a recipient could not tell an invented transmission
record from a real one and nothing downstream would flag it. Who produced a file,
for whom, when and at what status is knowable only to you: state it via
`tran`, or let Rule 14 report the gap.

`build_ags4_unchecked(groupsJson, { dictVersion? })` is the same build with the
verdict declined: it takes the judged door's own `groups_json` and returns a
`Uint8Array` byte-identical to the `mode: "report"` build's text, with no rule
engine run, no findings, and nothing downstream checking the bytes either.
`dictVersion` is the only option; passing `mode`, `synthesiseMetadata` or `tran`
is refused by name rather than silently ignored. You are choosing to ship
unchecked bytes: see the
[three-doors comparison](../learn/produce.md#three-write-doors-one-honest-difference).

## Compare and merge

`diff(a, b, opts)` and `merge(a, b, opts)` are in the from-source builds. Both
read the edition from the newer file's `TRAN_AGS` unless `dictVersion` names
one, as `lat diff` and `lat merge` do with `--dict-version`. With a custom
`dictionary`, `dictVersion` is its base. Both throw for a DATA row with more
fields than its group has headings, in the words `read` uses, unless
`truncateExcessFields` is set, which compares or merges the row without its
extra values.

`merge(a, b, opts)` merges two files. `merge_all(files, opts)` merges any
number, given as an array of byte arrays in order: a later file wins a KEY
conflict, and the edition comes from the last one. It takes the same options
and returns the same result, and needs at least two files.

Both take `mode`, as Python's and Node's `merge` do. `"report"`, the default,
writes every value as merge left it. `"autofix"` also applies the safe repairs,
which the result does not list; `compute_fixes` on the merged file does.
`"strict"` throws, with `kind` `emit_error`, rather than return a merged file
with an error.

## Keep it off the main thread

The engine is synchronous and uninterruptible once entered. A pathologically
dirty file (millions of findings) will hold the thread for tens of seconds, so
the app puts every wasm call in a worker and talks to it over a small request /
response protocol where each message carries a monotonic `id`.

The consequence is worth stating plainly: **"cancel" can only mean discard the
stale result**, never abort mid-rule. But because the work happens off the main
thread, a superseded run never blocks the next paint: the UI stays live and
simply ignores the answer when it arrives.

Transfer the file's `ArrayBuffer` to the worker rather than copying it; the
worker views it as bytes and the main thread does not need it back.

## Related

[Browser (web app)](../surfaces/browser.md) ·
[One engine, many doors](../concepts/one-engine-many-doors.md) ·
[Cross-surface parity](../concepts/cross-surface-parity.md)
