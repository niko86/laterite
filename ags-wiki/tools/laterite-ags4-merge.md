---
type: tool
title: laterite-ags4-merge
status: drafted
tags: [tool, internal]
tool_kind: crate
language: rust
artifact: laterite-ags4-merge
ags_editions: []
repo_refs:
  root: "repo:rust-packages/laterite-ags4-merge"
  lib: "repo:rust-packages/laterite-ags4-merge/src/lib.rs"
related: [crate-map, crate-dependency-graph, laterite-ags4-parse, laterite-ags4-reference, laterite-ags4-emit, laterite-ags4-types, laterite-ags4-diff, dec-ags4-merge-semantics, laterite-cli]
sources: []
---
# laterite-ags4-merge

<!-- BEGIN GENERATED: crate-card — DO NOT EDIT BY HAND. Regenerate: uv run --no-project python tools/gen_crate_graph.py -->
> [!note] **Cleared for crates.io** — `laterite-ags4-merge` declares `publish = true`, so it is a public API under semver, not an internal detail. It is versioned on its own line.
> **Used by** — [[laterite]], [[laterite-ags4-wasm]], [[laterite-cli]], [[laterite-node]], [[laterite-py]].
<!-- END GENERATED: crate-card -->

> [!note] It ships as the `lat merge` verb ([[laterite-cli]]) and the merge
> surface on the bindings. The *semantics* are the decision
> [[dec-ags4-merge-semantics]]; this page is the crate.

## What it is

Reconcile **N deliveries** of one project into a single file. Real geotechnical
delivery is incremental — each AGS4 file carries only the groups/rows captured
that round — and merge folds them, **in caller-given argument order**, into one.
Three load-bearing decisions (the full rationale is
[[dec-ags4-merge-semantics]]):

- **Union, never intersection.** A row or group absent from a later file is
  *silence*, not a deletion — a producer simply expressed no opinion this round.
  Merge only ever *adds*; nothing a later file omits is dropped. (There is
  deliberately no delete/supersede primitive, so a KEY-value correction reads as a
  new row — a documented limit of KEY-based identity, not a silent mishandling.)
- **Argument order is authority; `TRAN_DATE` only cross-checks.** When two files
  carry the same KEY with different content, the later-argument file wins. If its
  file-level `TRAN_DATE` predates an earlier file's, that contradiction is
  *warned* (advisory), never blocking — `TRAN_DATE` is the only machine-orderable
  transmission field, and even it is file-level, blind to a per-row regression.
- **Type disagreement is settled by a ladder with no hidden fallback (#1276).**
  A heading two files typed differently is settled by `TypeClashMode`: `Error`
  refuses (the default); `Promote` joins `nDP` types at the greatest precision
  and zero-pads; `Coerce` also lets a column declared `X` join the typed one;
  `Widen` always finishes (`U` when every type is a number type, `X`
  otherwise) and rewrites no value; `Round` takes the coarsest `nDP` precision
  and rounds half away from zero. `Promote`, `Coerce` and `Round` stop with one
  `MergeError::TypeUnsettled` naming every column they will not settle. Padding
  is `pad_decimals` and rounding is decimal text arithmetic — neither goes via
  `f64`. The table is in [[dec-ags4-merge-semantics]].
- **ABBR codes differing only by letter case are warned, and rewritten only on
  request (#1010).** Every such set raises an `abbr_code_case` warning carrying
  the spellings, the inputs that used each, and the single standard match.
  `MergeOpts::recode` (caller-named) and `CodeCaseMode::Standard` (a single
  standard match only) rewrite the ABBR rows and every `PA` cell under the
  heading before reconciliation, through the shared plan in
  [[laterite-ags4-reference]]'s `recode` module; a rewrite giving two rows one
  KEY, a number KEY compared by value (#1332), is `MergeError::KeyCollision`.

Row identity comes from the ONE shared definition
(`laterite_ags4_reference::keychain::key_heading_names`) that
[[laterite-ags4-diff]] also consumes — merge never re-derives "what identifies a
row". A KEY every input types as a number is matched by exact value (#1317),
by the rule `row_order = key` sorts with and [[laterite-ags4-diff]] pairs rows
with (#1331); see [[dec-ags4-merge-semantics]].

## Inputs / outputs

In: a slice of `ParsedFile`s (argument order = authority) and `MergeOpts`
(including the `TypeClashMode`, and the `CodeCaseMode` + `Recode` re-exported
from [[laterite-ags4-reference]]). Out: a `MergeResult` (merged bytes +
`MergeWarning`s + `RevisionNote`s) or a `MergeError`. The merged bytes are written
through [[laterite-ags4-emit]] under `EmitMode::Report`, which repairs nothing
(#1302): every value merge was not asked to change is written as its input had
it, and the rule that covers a value that does not fit reports it on the merged
file. Until #1302 the default was `AutoFix`. A caller of the crate can still set
`MergeOpts::emit_mode` to `AutoFix` (`EmitMode` is re-exported here, #1419); a value a `*_value_kept_verbatim` warning
reports as kept is spared even then, because merge names those cells to emit
(`emit_ags4_keeping`, #1278). The list of what merge writes as given and what
it changes is in [[dec-ags4-merge-semantics]].

## Where it lives

`repo:rust-packages/laterite-ags4-merge`. Deps [[laterite-ags4-parse]],
[[laterite-ags4-reference]] (the keychain), [[laterite-ags4-emit]] (the writer),
and [[laterite-ags4-types]] (`pad_decimals`), plus `serde_json`. DuckDB-free.
Consumers: [[laterite-cli]] and the bindings.

## Relationship to other components

The full workspace graph is in [[crate-map]] (dependency form in
[[crate-dependency-graph]]):

```mermaid
flowchart LR
  parse[laterite-ags4-parse] --> merge[laterite-ags4-merge]
  ref[laterite-ags4-reference] --> merge
  types[laterite-ags4-types] --> merge
  merge --> emit[laterite-ags4-emit]
  merge --> check["laterite-cli<br/>(lat merge)"]
```

## Related

[[crate-map]] · [[crate-dependency-graph]] · [[laterite-ags4-parse]] · [[laterite-ags4-reference]] · [[laterite-ags4-emit]] · [[laterite-ags4-types]] · [[laterite-ags4-diff]] · [[dec-ags4-merge-semantics]] · [[laterite-cli]]
