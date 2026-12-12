# One engine, every stack

laterite is **one AGS4 engine** with several doors onto it. The rule
engine, the dictionary, and the born-typed decode are identical across all of
them, so you pick the surface that fits your workflow, not a different
validator.

## Pick your door

| Surface                                                  | Install                                | Best for                                                  |
| -------------------------------------------------------- | -------------------------------------- | --------------------------------------------------------- |
| **[Python](python.md)** &nbsp;(`laterite`, PyPI)         | `pip install laterite`                 | data pipelines, notebooks, the python-ags4 drop-in        |
| **[Node](../node/index.md)** &nbsp;(`laterite`, npm)     | `npm install laterite`                 | JS/TS tooling, servers, born-typed Arrow                  |
| **[DuckDB](../duckdb/index.md)** &nbsp;(`laterite_ags4`) | `INSTALL laterite_ags4 FROM community` | SQL-native analytics, querying files in place             |
| **[CLI](cli.md)** &nbsp;(`lat`)                          | the shipped binary                     | CI gates, shell one-liners, `fix` in place                |
| **[Browser](../reference/wasm-api.md)** &nbsp;(`@laterite/ags4-wasm`, npm) | `npm i @laterite/ags4-wasm`            | validate / read / fix inside the page (nothing uploaded)  |

Every one of these is **[in beta](../reference/support.md)**, and so is the
**Rust crate** (`cargo add laterite`), which joined the product line at 0.12.0.
It reads, validates, fixes, builds, merges, diffs, certifies, packs and locks,
converts to and from Excel, and reads into typed group structs behind its
`typed` feature. Its main gaps against Python and Node are SQL query and Arrow
output. It is a library for Rust
programs rather than a door you pick from this table, so the tour below sticks
to the five above.

The **[web app](browser.md)** is built on the same crate as the browser package,
compiled from source with more of its features, so it is a worked example of that
door rather than a sixth one. Go and use it, but you don't install it.

## What each door can do

The surfaces aren't equal. They're **different shapes**. Python is the fullest
library; Node mirrors it; DuckDB is a SQL idiom; the CLI is a CI tool; the
browser package runs the engine in the page. This grid is the honest map:

<!-- BEGIN GENERATED: surfaces-grid — from modality.json `docs_tables.surfaces_grid`; regenerate with `uv run --no-project python tools/gen_modality.py` (DO NOT EDIT THE TABLE BY HAND) -->

| Capability                   | Python | Node | DuckDB | CLI | Browser |
| ---------------------------- | :----: | :--: | :----: | :-: | :-----: |
| **validate**                 |   ✅   |  ✅  |   –    | ✅  |   ✅    |
| **read** a group's rows      |   ✅   |  ✅  |   ✅   | ✅  |   ✅    |
| **query** across groups      |   ✅   |  ✅  |   ✅   |  –  |    –    |
| **build / emit** AGS4        |   ✅   |  ✅  |   –    |  –  |   ✅    |
| **fix**                      |   ✅   |  ✅  |   –    | ✅  |   ✅    |
| **edit one group** of a file |   ✅   |  ✅  |   –    |  –  |    ○    |
| **diff** revisions           |   ✅   |  ✅  |   –    | ✅  |   ✅¹   |
| **certify** (`.ags.idx`)     |   ✅   |  ✅  |   –    | ✅  |   ✅¹   |
| **Excel** ↔ AGS4             |   ✅   |  ✅  |   –    | ✅  |   ✅¹   |
| **transport** (pack / lock)  |   ✅   |  ✅  |   –    | ✅  |    –    |
| **python-ags4 compat**       |   ✅   |  –   |   –    |  –  |    –    |

**✅ supported&nbsp;&nbsp;·&nbsp;&nbsp;✅¹ not in the npm package, only in a build from source&nbsp;&nbsp;·&nbsp;&nbsp;○ planned&nbsp;&nbsp;·&nbsp;&nbsp;– by design**

<!-- END GENERATED: surfaces-grid -->

Every capability is supported (`✅`), supported in a browser build from source
(`✅¹`), or a deliberate by-design blank (`–`). The npm browser package
validates, reads, fixes and builds AGS4. Diff, `certify` and Excel are in the
crate but not in the package; to get them,
[build it from source](../reference/wasm-api.md#building-a-bigger-engine). _By
design (`–`):_ the browser package has no query; it hands a group's rows to the
page, and a build from source can frame them as Arrow IPC for duckdb-wasm.
Transport stays out of the browser package because the age
envelope needs `getrandom`, which does not build for wasm (the
[web app](browser.md) packs and unpacks in a Web Worker instead, with
independent JS libraries that speak the same envelope, so a `.zst.age` made
there opens with `lat unlock`); the CLI is a validator + inspect/repair tool
(no query/build); DuckDB is
a **read-only** SQL reader that queries and joins but doesn't validate, certify,
or mutate (see [DuckDB](../duckdb/index.md)); the `python-ags4` compat shim
is a Python-only concern.

## The shared vocabulary

Every surface that _can_ do a task uses the same verb, so knowledge transfers:

| Verb                        | What it does                                                                     |
| --------------------------- | -------------------------------------------------------------------------------- |
| `read`                      | load an AGS4 file → a handle whose groups are born-typed                         |
| `validate`                  | run the numbered-rules engine → a report (edition self-selected from `TRAN_AGS`) |
| `build_ags4` / `buildAgs4`  | produce byte-faithful AGS4 from data frames or a typed graph                     |
| `save` · `.text` · `.bytes` | write it out                                                                     |

See **[Validate a delivery](../cookbook/validate-a-delivery.md)** for the same
operation side-by-side across Python, Node, DuckDB and the CLI, with synced tabs.
The browser package does it too; its worked examples live in the
[browser API reference](../reference/wasm-api.md).

## Not re-implementations: one core, proven

The surfaces don't each re-implement AGS4; they wrap the same Rust core. A
cross-surface **compliance harness** holds every read surface to
**byte-identical findings** over a real corpus, as a per-PR gate plus
a full-matrix report run on-demand. See
[Cross-surface parity](../concepts/cross-surface-parity.md).
<!-- cadence: compliance -->
<!-- cadence: compliance-report -->
