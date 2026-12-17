---
type: tool
title: laterite-ags4-types
status: drafted
tags: [tool, internal]
tool_kind: crate
language: rust
artifact: laterite-ags4-types
ags_editions: []
repo_refs:
  root: "repo:rust-packages/laterite-ags4-types"
  lib: "repo:rust-packages/laterite-ags4-types/src/lib.rs"
related: [crate-map, laterite-ags4-core, laterite-ags4-wasm, dec-laterite-ags4-types-leaf, dec-ags4-merge-semantics, dec-emit-cell-representation]
sources: []
---
# laterite-ags4-types

<!-- BEGIN GENERATED: crate-card — DO NOT EDIT BY HAND. Regenerate: uv run --no-project python tools/gen_crate_graph.py -->
> [!note] **Cleared for crates.io** — `laterite-ags4-types` declares `publish = true`, so it is a public API under semver, not an internal detail. It is versioned on its own line.
> **Used by** — [[laterite]], [[laterite-ags4-censor]], [[laterite-ags4-core]], [[laterite-ags4-diff]], [[laterite-ags4-emit]], [[laterite-ags4-merge]], [[laterite-ags4-perf]], [[laterite-ags4-reference]], [[laterite-ags4-tokenizer-wasm]], [[laterite-ags4-validator]], [[laterite-ags4-wasm]], [[laterite-node]], [[laterite-py]].
<!-- END GENERATED: crate-card -->

> [!note] Python reaches it through the [[laterite]] wheel's
> `laterite.ags_types` re-export; Rust can depend on the crate itself.

## What it is

The AGS4 **type system** as a deliberately tiny, wasm-safe leaf crate:
the canonical-type taxonomy plus the permissive AGS4-string → typed-value
casting that both the native DuckDB engine and the browser data explorer
share. "DuckDB-free, wasm-safe" is the whole point — see the design
decision [[dec-laterite-ags4-types-leaf]] for *why* it was extracted out of
`laterite-ags4-core`, rather than restating it here.

Key API (`repo:rust-packages/laterite-ags4-types/src/lib.rs`): `CanonicalType`
(the 8-member target taxonomy + its `as_str` / `sql_type` mappings),
`canonical_type` (AGS code → canonical type), `parse_value` (raw string →
`serde_json::Value`, `Null` on unparseable), `parse_datetime`, and
`sql_type`. `decimal_places(code) -> Option<usize>` and `pad_decimals(raw, n)
-> Option<String>` are a narrower pair added for
`laterite-ags4-merge`'s `promote` TYPE-clash mode: `decimal_places` matches
only the `nDP` family — deliberately finer-grained than `canonical_type`,
which buckets `2DP`/`3SF`/`2SCI` together — and `pad_decimals` zero-pads a raw
string to `n` places *without* going through `f64` (an f64 round-trip can
perturb a value past 2^53; `pad_decimals` instead returns `None`, "cannot pad
losslessly", for anything it won't touch). See [[dec-ags4-merge-semantics]].
`is_numeric_key_type`, `numeric_key_value` and `ExactDecimal`
(`repo:rust-packages/laterite-ags4-types/src/numeric_key.rs`) are the one rule
for whether two KEY cells are the same number: emit's `row_order = key` sorts
by it, merge matches rows by it and [[laterite-ags4-diff]] pairs rows by it.
They moved here from `laterite-ags4-emit`, which still exports the first two
under their old names, so diff could share them without depending on emit
(#1331).
`ReadTyping` (with `ReadMode`) is the read options that change what a column
types as: `xn` and `u`, each `String` (the default, the typing everything
above gives) or `Numeric`, which reads a column whose TYPE cell is exactly `XN`
(or `U`) as a `Decimal` one. Its `parse_value` / `canonical_type` /
`sql_type_for_unit` methods and the Arrow builders' `_with` entries
(`arrow_cols::build_column_with`, `build_record_batch_with`,
`ipc::build_group_ipc_with`) take it; the old entries are the default typing.
Python, Node and the browser build all read `XN` / `U` through it, so the
surfaces agree by construction (#1255).
Its `reads_as_null` / `nulled_cells` methods answer which cells a typed
column holds as null although they held text, the **nulled cells** that each
surface's `read` handle lists (#1458). They mirror `build_column_with` arm for
arm, and Python's `nulled_cells` test holds the two together.
Its `parse_value_for_unit` is `parse_value` with the heading's UNIT, which a
`DT` cell needs: a time-of-day UNIT gives the time alone and a year or month
UNIT the period's start, a null exactly where `build_column_with`'s column
holds one, and the strings are those the DuckDB extension writes. The browser
build's `rows_json` reads through it (#1461).
`field_type` (#1443), beside `canonical_type`, is the one table of the type a
typed group class gives each AGS type, per generator: the Rust crate's
structs, the Python binding's `#[pyclass]` fields, the `.pyi` stubs and the
Node classes all read it, so `RL` is text on all four
([[dec-shared-typed-read]]).
Read-side casting has a write-side mirror: `ags4_str` (typed value → AGS4
wire form, laterite-dev#528) — since #790 it takes this crate's own `Cell`
enum (`Null | Text | Int | Float | Bool`, the emit-side cell representation;
[[dec-emit-cell-representation]] holds why that is not a
`serde_json::Value`) — and — since laterite-dev#533, part of the laterite-dev#527 convergence arc —
`write_quoted_field<W: Write>`/`quote_field` (wrap a raw value in `"…"`,
doubling an embedded `"`; the streaming form is the field primitive
`laterite-ags4-emit`'s byte-faithful writer streams every cell through).
`quote_field` is also this crate's browser face: the new tiny
`laterite-ags4-tokenizer-wasm` crate wraps it (alongside
`laterite-ags4-parse::scan::scan_line`) for the browser's inline line
editor/preview, retiring the hand-written TS copy that used to live in
`web/src/lib/agsline.ts`. See [[dec-laterite-ags4-types-leaf]] for the
home-of-the-quoter decision (Option C: beside `ags4_str`, zero new
dependency edges).

## Inputs / outputs

In: an AGS type code and a raw AGS4 string. The code spans the plain
string/numeric-or-text types [[ID]], [[X]], [[XN]], [[T]], [[U]] and
[[DMS]], the record-link type [[RL]], and the parametric decimal/
significant-figure/scientific-notation families [[nDP]] (`0DP`…`6DP`),
[[nSF]] and [[nSCI]] — plus the pick-list types (`PA`/`PT`/`PU`, see
[[pa-not-case-sensitive-pt-pu-are]]). Out: a `CanonicalType` and a typed
`serde_json::Value` (scalar shapes only — no Maps). Unknown codes fall
through to string storage; unparseable values return `Value::Null`
(mirrors the original Python `_types` module semantics).

## Where it lives

`repo:rust-packages/laterite-ags4-types` — a true dependency **leaf**: chrono
(no-clock, no-wasmbind) + `serde` + `serde_json`, plus `arrow` behind the optional
`arrow` feature (the `arrow_cols` / `ipc` modules), and none of `laterite-ags4-core`'s
wasm-hostile deps (age / zstd / calamine / rpassword / csv). Re-exported
by `laterite-ags4-core` as `laterite_ags4_core::ags_types`
(`repo:rust-packages/laterite-ags4-core/src/lib.rs`), and depended on directly by
[[laterite-ags4-wasm]] so the browser casts a file *identically* to a `.ags5db`.

## Where it fits

The full workspace graph is in [[crate-map]]; this crate's immediate
edges:

```mermaid
flowchart LR
  types[laterite-ags4-types] --> core[laterite-ags4-core]
  types --> wasm[laterite-ags4-wasm]
  types --> tokwasm[laterite-ags4-tokenizer-wasm]
```

## Related

[[crate-map]] · [[laterite-ags4-core]] · [[laterite-ags4-wasm]] · [[dec-laterite-ags4-types-leaf]] · [[dec-ags4-merge-semantics]]
