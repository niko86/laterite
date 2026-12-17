# laterite — WebAssembly

The **browser / edge** surface of the [laterite](https://github.com/niko86/laterite)
AGS4 engine. Same Rust core as the Python wheel, the Node addon, the `lat` CLI and
the DuckDB extension — same numbered rules, same findings, same emitted bytes.

Everything runs in the caller's process. Nothing is uploaded, and there is no
server to run.

> **laterite is in beta** — a statement about how much real-world use it has had, not
> how much testing. The API can still change; what it runs on is the steadier promise.
> [What that means](https://docs.laterite.dev/reference/support/) ·
> [tell us how it goes](https://docs.laterite.dev/feedback/).

## Read this first — what's different from the native surfaces

WebAssembly is not just "the library, compiled". Five things change:

| | native (Python / Node / CLI) | wasm |
|---|---|---|
| Startup | import and go | **`await init()` first** — every export throws before it |
| Input | a file path, or bytes | **bytes only** (`Uint8Array`) — no filesystem |
| Cross-group SQL | built in (`ags.sql(…)`) | **you** supply duckdb-wasm; laterite hands you Arrow IPC |
| Transport (`pack` / `lock`) | ✅ | not available — zstd + age don't cross the wasm boundary |
| Errors | an `Ags4Error` subclass per kind, caught by class | a plain `Error` with `kind` (the same token, e.g. `"not_ags4"`) and `exitCode` (`lat`'s code) set on it; route on `kind`, never on the message |

Validate, read-as-typed, build and fix are all present and behave identically.
Six more surfaces are **not in this package** — see below.

## What's in the package

A browser downloads what you ship it, so this package carries the surfaces a page
actually needs and leaves the rest to a from-source build:

| | here |
|---|---|
| `validate` — the full numbered-rule engine | ✅ |
| `read` → `group_codes` · `meta` · `rows_json` · `nulled_cells` · `keys_json` · `content_hash_json` · `text` · `bytes` | ✅ |
| `build_ags4` — data → valid AGS4 | ✅ |
| `compute_fixes` · `apply_fixes` | ✅ |
| `list_rules` · `dictionary` | ✅ |
| `version` · `engine_version` · `engine_fingerprint` | ✅ |
| `arrow_ipc` · `build_ags4_ipc` — Arrow IPC for duckdb-wasm | [build from source](#building-a-bigger-engine) |
| `ags4_to_xlsx` · `xlsx_to_ags4` | [build from source](#building-a-bigger-engine) |
| `certify` · `diff` · `merge` · `merge_all` · `censor` | [build from source](#building-a-bigger-engine) |

The whole read → validate → **fix** → write chain is here; nothing is missing
from the middle of it. Two of the omissions have a replacement rather than being
simply absent: `rows_json()` reads a group without Arrow, and `build_ags4` takes
as JSON what `build_ags4_ipc` takes as Arrow.

If you were using 0.10.x or earlier, note that `read` is where this bites: that
build returned Arrow IPC via `arrow_ipc()`, and this one returns JSON via
`rows_json()`. **It is not a drop-in for that call.** The values are the same —
same cast, same types — only the framing differs.

## Size

| | raw | gzip | brotli |
|---|---:|---:|---:|
| **this package** | **1.8 MiB** | **749 KiB** | **573 KiB** |
| everything, from source | 5.1 MiB | 1.71 MiB | 1.24 MiB |

Roughly 2.3× smaller on the wire than the full engine. Load it lazily either
way — the module is only needed once a user actually opens a file, so keep it
off the critical path with a dynamic `import()`.

Two wasm modules are built from this repo: this one and
`laterite-ags4-tokenizer-wasm`, a much smaller leaf that only tokenises lines —
enough for syntax highlighting in an editor without paying for the engine at all.

## Install it

```bash
npm i @laterite/ags4-wasm
```

An ES module built with `--target web`: `ags4_wasm.js` with a generated
`ags4_wasm.d.ts` beside it.

### Building a bigger engine

The six omitted surfaces are cargo features, and they are **on by default** — so
a plain source build gives you everything, and the published package is the
deliberately trimmed one:

```bash
cargo install wasm-pack

# everything: excel, arrow, certify, diff, merge, censor
wasm-pack build rust-packages/laterite-ags4-wasm --target web --release --out-dir pkg

# this package's shape, plus just the one you want back
wasm-pack build rust-packages/laterite-ags4-wasm --target web --release --out-dir pkg \
  -- --no-default-features --features arrow
```

Cargo flags go **after `--`**. wasm-pack forwards everything past it and exits
**zero** when they land in the wrong place, so check that the artifact appeared
rather than trusting the exit code.

`--target web` emits an ES module for browsers; `--target bundler` suits
webpack/rollup/vite, `--target nodejs` a CommonJS host. wasm-pack writes a
complete `.d.ts` next to the module — **that file is the authoritative API
reference**, generated from the Rust signatures, so it can't drift from what
you're calling, and it lists exactly the features you built with.

## Use it

```ts
import init, { validate, read, version } from "@laterite/ags4-wasm";

await init();                       // required, once, before anything else
version();                          // the package version

const bytes = new Uint8Array(await file.arrayBuffer());

// Validate — same findings as every other surface, shaped for a UI.
// Every option is named and optional; `warnings` defaults ON, `fyi` OFF.
const report = validate(bytes);

// …or with options. An unrecognised key is REFUSED by name (with a suggestion),
// rather than silently taking its default:
const report = validate(bytes, {
  dictVersion: "4.1.1",   // "auto" (or omitted) reads the file's TRAN_AGS
  fyi: true,
  maxFindingsPerRule: 1000, // the ENGINE keeps 1000 per rule; totals stay true
});

report.ok;                 // the verdict: no error and no findings
report.dict_version;       // the edition judged against, e.g. "4.1.1"
report.finding_count;      // the TRUE total, never clipped
report.findings;           // grouped by rule: [{ rule, total, items: [{ line, group, desc, … }] }]
report.truncated;          // { "<rule>": { shown, total } } for each rule that is short of its total
report.error;              // { kind, exit_code, message } when the input wasn't validatable at all
```

The **findings** are the same on every surface; the **envelope** is not. This
report is shaped for a UI — findings pre-grouped by rule, with counts — where
`lat validate --json` emits `{ file, findings: { "<rule>": [...] } }`. Don't
write a parser expecting one to be the other.

Two things to get right. **`error` is not a finding** — it means the input wasn't
validatable (wrong format, unsupported edition), no rules ran, and every other
field is empty; branch on it before reading `findings`. And when you pass
`maxFindingsPerRule`, each rule group's `items` is clipped but its `total` is not,
so render "showing N of `total`" rather than reporting the clipped length.

### Reading typed data

`read` is permissive on purpose — it builds typed columns from whatever parsed, so
an explorer still works on a file with findings. Only genuinely-unparseable input
throws.

```ts
const ds = read(bytes, undefined);        // ParsedDataset
ds.group_codes();                          // ["PROJ", "LOCA", "SAMP", …]
ds.meta("LOCA");                           // { headings, units, types, sql_types }

// One group's rows, values already correctly typed
const rows = JSON.parse(ds.rows_json("LOCA"));
// [["BH01", 451105.75], ["BH02", 451235.21], …]

ds.free();                                 // before the next parse
```

`meta` and `rows_json` are **positional against each other** — `headings[i]`
names `rows[r][i]` — and a short DATA row pads with `null` rather than coming
back narrow, so the two always zip.

Values are born typed, off the file's own `TYPE` row and through the same cast
the Python wheel and the DuckDB extension apply: a `2DP` heading is a JSON
number, a `DT` a `"yyyy-mm-dd hh:mm:ss"` string, a blank or unparseable cell
`null`. A `DT` cell reads through its `UNIT`: under `hh:mm` or `hh:mm:ss` it is
the time alone (`"12:30:00"`), under `yyyy` or `yyyy-mm` the period's start
(`"2026-03-01 00:00:00"` for `2026-03`), and a value that does not fit its
`UNIT` is `null`. It is a JSON *string* rather than an array because one
`JSON.parse` beats building a boxed value per cell across the wasm boundary.

`rows_json` materialises **one group at a time** and drops it on return, so peak
memory is a single group rather than the whole file. The dataset is a handle into
wasm memory: hold it while you pull, and `free()` it before the next parse.

A group whose `HEADING` row names one heading twice cannot be a table: two
columns would share one name. `rows_json` throws for that group, naming it and
the heading (as `arrow_ipc` does, where it is built). `read` still opens the
file, `group_codes` and `meta` still describe the group, and the other groups
read as usual. `compute_fixes` offers the rename as a risky fix; apply it and
the group reads.

To read such a group as it stands, pass `read` the option
`recoverDuplicateHeadings` (`read(bytes, undefined, { recoverDuplicateHeadings:
true })`): the second and
later uses of a name become `NAME__2`, `NAME__3`, …, in `meta` and in both row
doors, as `lat read --recover-duplicate-headings` names them. They are not AGS4
headings, so this is for getting the data out of a broken file. A group whose
new name is already one of its headings is still refused.

A `DATA` row with more fields than its group has headings cannot be read
faithfully: the extra values belong to no heading. Both row doors throw for
that group, naming it and the line, in the words `lat read` uses; `read` still
opens the file and `meta` still describes the group. Pass the option
`truncateExcessFields` (`read(bytes, undefined, { truncateExcessFields: true
})`) to read the row without its extra values, as `lat read
--truncate-excess-fields` does.

`XN` and `U` columns read as text by default. The options `xn` and `u`, each
`"string"` or `"numeric"` (`read(bytes, undefined, { xn: "numeric", u:
"numeric" })`), read the columns the file's `TYPE` row declares `XN` or `U` as
numbers in both row doors, a value that is not a finite number becoming `null`,
and `meta().sql_types` says `DOUBLE` for them. Python and Node use the same
conversion, so the three agree. `text` still writes each cell as the file had
it.

`nulled_cells("LOCA")` lists the cells that held text and read as `null`,
because the text does not read as the column's type (`n/a` under `0DP`, `1,5`
under `2DP`): each `{ line, heading, value }`, in file order. A blank cell is
not listed, and the list follows `xn` and `u`.

### Writing it back, and keys without Arrow

```ts
ds.text();                       // the file as AGS4 text, under its own headings
ds.bytes();                      // that text as UTF-8 bytes, to save or download
JSON.parse(ds.keys_json("LOCA")); // { _id: [...], _parent_id: [...] }, or null
JSON.parse(ds.content_hash_json("LOCA")); // one _content_hash per row
```

`text` and `bytes` are Python's and Node's `.text` and `.bytes`: every group in
file order, the values as the file had them, so a clean file comes back byte for
byte. A name `recoverDuplicateHeadings` gave a repeat is not written, and a row
with more fields than its headings throws unless `read` was given
`truncateExcessFields`.

`keys_json` and `content_hash_json` give the `_id` / `_parent_id` and
`_content_hash` values `arrow_ipc` frames, without Arrow, one entry per row of
`rows_json`. `keys_json` is `null` for a group with no KEY headings to mint from.

### Round-tripping into `build_ags4`

`meta` and `rows_json` together are exactly `build_ags4`'s input shape, so
read → edit → write needs no adapter:

```ts
const groups = ds.group_codes().map((code) => {
  const { headings, units, types } = ds.meta(code);
  return { code, headings, units, types, rows: JSON.parse(ds.rows_json(code)) };
});
const out = build_ags4(JSON.stringify(groups), { mode: "autofix" });
```

### Cross-group SQL, via duckdb-wasm

laterite doesn't embed a query engine in the browser — you bring
[duckdb-wasm](https://duckdb.org/docs/api/wasm/overview.html) and laterite feeds
it Arrow. That path needs the `arrow` feature, so
[build from source](#building-a-bigger-engine) for it; `arrow_ipc(code, keys)`
then prepends the content-addressed `_id` / `_parent_id` columns, which are **the
same UUIDv8s** the wheel, Node and the DuckDB extension mint, so joins resolve
across surfaces:

```ts
for (const code of ds.group_codes()) {
  await conn.insertArrowFromIPCStream(ds.arrow_ipc(code, true, false), {
    name: code,
    create: true,
  });
}
await conn.query(`
  SELECT l.LOCA_ID, s.SAMP_REF
  FROM LOCA l JOIN SAMP s ON s._parent_id = l._id
`);
```

It is not in this package because Arrow is roughly a third of the compiled
engine, and a caller who is not driving duckdb-wasm would pay half a megabyte for
bytes they only parse back.

### Building AGS4

```ts
import { build_ags4, build_ags4_ipc } from "@laterite/ags4-wasm";

// an ARRAY of groups, columnar — `units` / `types` are optional per-heading
// overrides, and the dictionary fills in whatever you leave out
const res = build_ags4(JSON.stringify([
  {
    code: "PROJ",
    headings: ["PROJ_ID", "PROJ_NAME"],
    rows: [["P1", "Demo"]],
  },
  {
    code: "LOCA",
    headings: ["LOCA_ID", "LOCA_GL"],
    rows: [["BH01", 12.3], ["BH02", 9.87]],
  },
]), { dictVersion: "4.1.1", mode: "autofix" });

res.text;             // the AGS4 document (UTF-8, CRLF) — wrap in a Blob
res.findings;
res.fixes_applied;
```

The engine formats every cell from the heading's declared AGS4 TYPE — a `2DP`
column emits `12.30`, a `3SF` column `1.23e4`, a `DT` a spec-shaped timestamp — so
pass raw JSON numbers and dates and let it render. A cell you pass as a **string**
is written through verbatim; don't pre-format.

`mode` is `"autofix"` (default) · `"report"` · `"strict"`. Note that `autofix`
repairs what the input contains but does **not** mint the mandatory UNIT / TYPE /
ABBR catalogues — a data-only build reports Rules 14/15/17 rather than silently
inventing metadata. Opt in with `synthesiseMetadata`:

```ts
build_ags4(groupsJson, { synthesiseMetadata: true });
```

`TRAN` is **never** synthesised, even with that on: only you know who sent what
to whom, and a placeholder that *satisfies* Rule 14 asserts a transmission that
never happened. State it instead — all five are REQUIRED headings, so they are
required together:

```ts
build_ags4(groupsJson, {
  synthesiseMetadata: true,
  tran: {
    issue: "1",
    date: "2026-07-30",
    producer: "Your Firm",
    recipient: "The Client",
    status: "FINAL",
  },
});
```

Omit `tran` and no `TRAN` is written; Rule 14 reports the gap.

For large, already-columnar data (a duckdb-wasm result), `build_ags4_ipc` takes
`[{ code, ipc }]` and skips the per-cell JSON round-trip entirely — with the
`arrow` feature, [from source](#building-a-bigger-engine).

### Also exported

`compute_fixes` / `apply_fixes` · `list_rules` · `dictionary` · `version` /
`engine_version` / `engine_fingerprint`.

With the matching feature, [from source](#building-a-bigger-engine): `certify` ·
`diff` · `merge` · `merge_all` · `censor` · `ags4_to_xlsx` / `xlsx_to_ags4`.

`merge(a, b, opts)` merges two files; `merge_all([a, b, c], opts)` any number,
a later file winning a KEY conflict, with the same options and result. Both, and
`diff`, take `dictVersion` to force the edition.

### Two calling conventions, and which is which

The surface is **mid-migration**, so read this before guessing (the gated exports
are listed too — the convention travels with the export, not with the build):

| Export | Shape |
|---|---|
| `validate` · `certify` · `build_ags4` · `build_ags4_ipc` · `merge` · `merge_all` · `diff` · `censor` · `compute_fixes` | `(inputs…, opts?)` — **named options**, unknown keys refused |
| `apply_fixes` · `read` · `ags4_to_xlsx` · `xlsx_to_ags4` | still **positional** |

The migrated exports call the text-encoding option `encoding`, matching Python,
Node and the CLI. The positional ones still name it `encoding_label` — the
browser was the only surface ever carrying that `_label` suffix, and the name
moves with each export rather than being changed underneath a signature that
hasn't.

## Performance

Synthetic, spec-valid AGS4 from [`ags4-forge`](https://github.com/niko86/laterite-forge) — the `wide` scaffold: **123
groups**, realistic type mix, zero findings. Median of 10 warm in-process
runs on macOS arm64, executed under Node's V8 — a browser engine will differ,
so treat these as indicative rather than promised. The JS→wasm boundary copy
of the input rides inside every number, because a browser pays it for real.

| File (123 groups) | `validate` | read → Arrow IPC | `build_ags4_ipc` |
|------------------:|-----------:|-----------------:|-----------------:|
| 4.9 MB | 49 ms · 100 MB/s | 19 ms · 254 MB/s | 75 ms · 65 MB/s |
| 25.0 MB | 226 ms · 111 MB/s | 89 ms · 282 MB/s | 355 ms · 71 MB/s |
| 103.0 MB | 998 ms · 103 MB/s | 353 ms · 291 MB/s | 1.6 s · 64 MB/s |
| 276.5 MB | 2.4 s · 116 MB/s | 923 ms · 299 MB/s | 3.6 s · 76 MB/s |

`validate` is this package as shipped. The two Arrow ops need the `arrow`
feature ([build from source](#building-a-bigger-engine)) — the engine bytes
are the same; the exports are simply absent from the trimmed artifact.

Peak **wasm linear memory** — a fresh instantiation per cell, read after one
end-to-end op (linear memory only grows, so the size at exit is the peak).
This is a different instrument from the native surfaces' process RSS; don't
compare the two kinds of column across READMEs:

| File | `validate` | read → Arrow IPC | `build_ags4_ipc` |
|-----:|-----------:|-----------------:|-----------------:|
| 4.9 MB | 24 MB | 21 MB | 39 MB |
| 25.0 MB | 110 MB | 99 MB | 124 MB |
| 103.0 MB | 438 MB | 396 MB | 396 MB |
| 276.5 MB | 1274 MB | 1165 MB | 1702 MB |

A `build_ags4_ipc` cell's peak includes preparing its input through the read
door — you cannot write what you do not hold — so attribute it against the
same rung's read cell.

Reproduce in the repo: `uv run python tools/perf-ladder.py`,
`npm run build:wasm-full`, then `npm run bench:matrix` from `web/` — fixtures
are pinned by SHA-256, so a generator change cannot move the numbers
unnoticed.

## See it running

<https://app.laterite.dev/> is this engine — a full AGS4 validator and data
explorer, entirely client-side. It compiles the crate itself with every feature
on, so it shows the Excel, diff, merge and duckdb-wasm paths this package leaves
out. Its source is in
[`web/`](https://github.com/niko86/laterite/tree/main/web) and is the reference
integration: lazy module load, duckdb-wasm wiring, and one group at a time.

📖 [Documentation](https://docs.laterite.dev/) · [Browser guide](https://docs.laterite.dev/surfaces/browser/)

## License

MIT
