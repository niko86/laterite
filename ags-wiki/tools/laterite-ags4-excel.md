---
type: tool
title: laterite-ags4-excel
status: drafted
tags: [tool, internal, compat]
tool_kind: crate
language: rust
artifact: laterite-ags4-excel
ags_editions: []
repo_refs:
  root: "repo:rust-packages/laterite-ags4-excel"
  lib: "repo:rust-packages/laterite-ags4-excel/src/lib.rs"
related: [crate-map, laterite-ags4-core, laterite-py, python-ags4, reliquary, core-perf-baseline]
sources: []
---
# laterite-ags4-excel

<!-- BEGIN GENERATED: crate-card — DO NOT EDIT BY HAND. Regenerate: uv run --no-project python tools/gen_crate_graph.py -->
> [!note] **Cleared for crates.io** — `laterite-ags4-excel` declares `publish = true`, so it is a public API under semver, not an internal detail. It is versioned on its own line.
> **Used by** — [[laterite]], [[laterite-ags4-wasm]], [[laterite-cli]], [[laterite-node]], [[laterite-py]].
<!-- END GENERATED: crate-card -->

> [!note] [[laterite-py]] exposes it as `laterite.compat.AGS4_to_excel` /
> `excel_to_AGS4`; the card above lists every consumer.

## What it is

AGS4 ↔ XLSX conversion: the Rust-backed Excel I/O behind the
[[python-ags4]] drop-in surface. Writing uses `rust_xlsxwriter`, reading uses
`calamine` — both pure Rust, so no Python dependency crosses the boundary even
though the behaviour mirrors python-ags4's openpyxl implementation.

Stage 2b of the python-ags4 parity arc.

## Why it is a separate crate

Extracted out of [[laterite-ags4-core]] (2026-06-18) so core stops dragging
`calamine` + `rust_xlsxwriter` — roughly **1.5 MB** — into every consumer that
never touches Excel: the DuckDB extension, `ags4-perf`, and the wasm builds.

The dependency edge is also load-bearing in the other direction. Excel depends on
core with `default-features = false`, which drops core's default-on `transport`
module (`age` + `zstd`). Pulling that in dragged `age` → `getrandom` into the
tree, which **blocks the wasm32 build** (laterite-dev#359). Consumers that genuinely want
transport enable it on their own core dependency instead.

> [!note] Excel sits **above** core in the layering: it consumes the parser,
> never the reverse. That direction is what keeps the leaf constraint honest.

## Output layout

Matches python-ags4's, deliberately — the point is a drop-in:

- one sheet per AGS4 group;
- the HEADING column first;
- UNIT / TYPE / DATA pseudo-rows preserved;
- column widths `min(max(13, max_str_len + 1), 75)`.

`apply_type_formatting` pads numeric cells to their AGS4 TYPE's decimal places
(a `3DP` value renders `5.100`), skipping blank specs and unparseable values
rather than guessing.

## Surface

`ags4_to_excel` / `ags4_bytes_to_xlsx` and `excel_to_ags4` /
`xlsx_bytes_to_ags4`, plus `ExcelStats` for the row/sheet counts the Python
surface reports back.

The read direction consumes `AgsGroup` from [[laterite-ags4-core]]'s
`read_ags4_bytes`, so it inherits that projection's string/trim semantics.
Since #900 the group lends cells through borrowing accessors over the parse
spans ([[dec-read-projection-representation]]) — the sheet walk iterates
`row_cells` rather than a keyed rows map — and the write direction builds its
own positional rows straight into the emitter instead of constructing an
`AgsGroup` (construction is private there now).

Import does not keep a sheet's column order. It writes through
[[laterite-ags4-emit]]'s `write_ags4_in_dictionary_order`, so each group's
headings, and every UNIT, TYPE and DATA cell with them, go in the order Rule 7
checks, as a build or merge writes them: standard headings in dictionary
order, then those the workbook's DICT sheet declares, in its order, then any
other in the order it came (#1394). Both import doors write a TYPE cell the
workbook left blank as blank, not `X` (#1416). Export still writes a file's own order.
`excel_to_ags4_in_sheet_order` is the exception, and `laterite.compat` is its
one caller: by owner ruling on #1394 the python-ags4 drop-in keeps
python-ags4's sheet order, even where that fails Rule 7.

## Status: flagged for rewrite

> [!warning] This is a **rough extraction**, not a designed library. The logic
> was lifted verbatim out of `laterite-ags4-core::excel` to shed the dependency
> weight, and has not been redesigned since (only adapted, as above, to #900).
>
> Today it is AGS4-specific (one sheet per group, AGS4 UNIT/TYPE pseudo-rows).
> The intent — and the reason for the general name — is to grow it into a proper
> general-purpose Excel library. Until that happens, treat the module boundary as
> aspirational and the contents as inherited.

Tracked in the relic register: [[reliquary]].

## Where it lives

`repo:rust-packages/laterite-ags4-excel` — a single `src/lib.rs`.

## Related

[[crate-map]] · [[laterite-ags4-core]] · [[laterite-py]] · [[python-ags4]] · [[reliquary]]
