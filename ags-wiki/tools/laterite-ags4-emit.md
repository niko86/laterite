---
type: tool
title: laterite-ags4-emit
status: drafted
tags: [tool, internal]
tool_kind: crate
language: rust
artifact: laterite-ags4-emit
ags_editions: []
repo_refs:
  root: "repo:rust-packages/laterite-ags4-emit"
  lib: "repo:rust-packages/laterite-ags4-emit/src/lib.rs"
  writer: "repo:rust-packages/laterite-ags4-emit/src/writer.rs"
  orchestrator: "repo:rust-packages/laterite-ags4-emit/src/emit.rs"
  with_group: "repo:rust-packages/laterite-ags4-emit/src/with_group.rs"
related: [crate-map, laterite-ags4-types, laterite-ags4-validator, laterite-ags4-parse, laterite-ags4-xcheck, dec-laterite-ags4-types-leaf, dec-emit-cell-representation, dec-emit-streamed-verdict]
sources: []
---
# laterite-ags4-emit

<!-- BEGIN GENERATED: crate-card — DO NOT EDIT BY HAND. Regenerate: uv run --no-project python tools/gen_crate_graph.py -->
> [!note] **Cleared for crates.io** — `laterite-ags4-emit` declares `publish = true`, so it is a public API under semver, not an internal detail. It is versioned on its own line.
> **Used by** — [[laterite]], [[laterite-ags4-excel]], [[laterite-ags4-hostopts]], [[laterite-ags4-merge]], [[laterite-ags4-perf]], [[laterite-ags4-wasm]], [[laterite-ags4-xcheck]], [[laterite-node]], [[laterite-py]].
<!-- END GENERATED: crate-card -->

> [!note] The published faces are the wheel's `build_ags4` ([[laterite]]),
> the Node binding's emit verb ([[laterite-node]]) and the browser's writer
> ([[laterite-ags4-wasm]]) — all three over this one crate.

## What it is

The AGS4 **producer**: typed or string cell data in, valid AGS4 plaintext out.
It is the write-side counterpart to the validator's reader, and the reason it is
its own crate is the wasm host — the byte writer used to live inside
`laterite-ags4-core`, whose age/zstd/calamine deps are wasm-hostile, so the
browser could parse AGS4 but not produce it. Extracting the writer (and, with
it, the shared orchestrator) let all four surfaces emit through *one*
implementation instead of one per host. Same leaf-extraction reasoning as
[[dec-laterite-ags4-types-leaf]].

Two layers, both public:

- **`write_ags4` / `write_ags4_matrix`** (`repo:rust-packages/laterite-ags4-emit/src/writer.rs`)
  — the byte-level writer. Emits `GROUP`/`HEADING`/`UNIT`/`TYPE`/`DATA` rows in
  AGS4 file order, every cell double-quote-wrapped with embedded `"` doubled
  (Rule 5), CRLF line ends (Rule 2a), a blank line between sections. UNIT and
  TYPE rows are padded to the heading count so the column count is stable, TYPE
  defaulting to `X`. `write_ags4_in_dictionary_order` (the Excel import's door)
  writes a blank TYPE cell blank instead, so an import never states a type the
  workbook did not (#1416). Beside them, `canonical_matrix_blocks(&ParsedFile)` builds
  the `(code, matrix)` block list the matrix writer serialises for the
  structured re-emit — one constructor shared by `laterite-py`'s
  `Reading::emit` and the xcheck reference leg, which carried byte-identical
  copies until #847.
- **`emit_ags4`** (`repo:rust-packages/laterite-ags4-emit/src/emit.rs`) — the
  host-agnostic orchestrator every surface actually calls: resolve UNIT/TYPE per
  heading (**hybrid** — the caller's explicit value wins, else the per-edition
  standard dictionary fills, else the build's own DICT row for the heading,
  else for a KEY the parent group defines the parent's, else `""` / `"X"`;
  the DICT steps run only when the build carries a DICT, #1205), format each cell
  (`laterite_ags4_types::ags4_str` for typed values, verbatim for strings), put
  each group's headings (and their cells) in the order Rule 7 checks (see
  below), optionally sort each group's rows by its KEY headings
  (`RowOrder::Key`, #1008; off by default), write the sections, then apply the
  chosen `EmitMode`.

**Heading order.** No producer can fail Rule 7 by column order (#993, #994):
the standard headings go in dictionary order, then the ones the build's DICT
declares, in DICT order (#1391), then any neither knows, in arrival order. The
order is the validator's own [[effective-dictionary]]
(`EffectiveDict::headings`), which the one-call doors read ahead of the
stream. An `ArrowEmitSession` orders by a DICT pushed before the group, or by
one handed to `look_ahead_dict`, as the browser's `build_ags4_ipc` does. A
group only the DICT defines is left as given when the DICT omits any of its
headings: those are usually the inherited keys that lead the row, and no
dictionary places them.

`write_ags4_in_dictionary_order` is the byte writer with that order applied
first, by the same function, and nothing else: it reads the DICT from the
groups it is given, takes the edition from their own `TRAN_AGS` as validation
would, and fills no UNIT or TYPE. [[laterite-ags4-excel]]'s import writes
through it (#1394), so a sheet's column order cannot fail Rule 7 either.

The pipeline **streams and judges its own writing**
([[dec-emit-streamed-verdict]]): each group's section is formatted, written
and dropped before the next formats — on both doors — so no whole-file
formatted slab exists, and metadata synthesis derives from accumulators
filled as the groups pass. The verdict is **writer-built**: the recording
writer notes every line and cell span as it writes, and the parse leaf's
`builder::ParsedFileBuilder` ([[laterite-ags4-parse]]) assembles the
validating-profile `ParsedFile` over the emitted bytes adopted as the
verdict's buffer — no `parse_bytes` runs on the happy path, and the bytes
leave zero-copy. Two permanent differentials enforce this: the recorded
section writer is pinned byte-identical to `write_ags4`, and the
constructed verdict is pinned equal to a real parse of the same bytes on
both definitions (findings equality, and field equality on the
read-inventory), with a corpus leg in `examples/verdict_differential.rs`.
Only `AutoFix`'s rare actual-fixes branch still parses — its own rewritten
output, a genuinely different document.

`EmitMode` is the crate's one policy knob: **Strict** refuses to emit output that
violates an error-severity rule, **Report** emits and hands back the findings, and
**AutoFix** (the default) applies the *safe* mechanical fixes and returns the
compliant-where-fixable bytes plus whatever findings remained. The fix machinery
is not new code — it is the validator's shipped `compute_fixes`/`apply_fixes`, the
same pair behind the web app's "fix all safe" button, so a fix means the same
thing wherever it is applied.

One caller narrows `AutoFix`: `emit_ags4_keeping` takes a `KeptCells` set, each
entry a group, heading and cell text, and prices no repair for a cell it names
(#1278). The cell's finding is still returned and every other repair still
runs. It exists for [[laterite-ags4-merge]], which reports a value it could not
pad as kept and must not have the emit it ends in shorten that value. Merge
emits under `Report` by default since #1302, so the set is read only when
merge's caller sets `AutoFix`. A cell is
named by text because emit reorders columns and may sort rows, so a position
the caller computed does not survive. `emit_ags4` is the same call with an
empty set.

The same set can switch off the UNIT/TYPE fill for a blank the caller gave
(`KeptCells::keep_blank_unit_type`, #1316): such a cell is written blank,
TYPE included, where the writer would otherwise write `X`. Unlike the cells,
it is read in every mode, because the fill runs in every mode. Merge sets it,
so a column every input left untyped is not judged against a TYPE no input
declared. Every other caller of `emit_ags4` (`build` on every surface, the
Arrow door) still fills.

**Replacing one group of a file** (`with_group`, #1244, behind `arrow`).
Python's `Ags4File.with_group` and Node's `withGroup` both call it. It takes
the source bytes and their encoding, parses them, and splices: every other
group, whatever precedes the first group, and the line breaks after each group
are copied from the source bytes; only the named group is written, through the
Arrow door's cell formatting and the heading order above, with the file's DICT
read ahead. Its UNIT and TYPE rows come from `Declarations`: the source's own
row by default (a blank kept blank, which is why the stream writes a blank
TYPE blank here), `Dictionary` to fill the blanks as a build fills them, or
`Set` to name headings by hand. A heading the source group lacks fills as
`Dictionary` would. The written group is encoded back into the source's
encoding, and a value it cannot hold is refused. Nothing is judged: the
result is the stream's unchecked finish. Refusals are a `WithGroupError`, its
own type so that `EmitError` gained no variant.

## Inputs / outputs

In, via two doors that join at the formatted group ([[dec-emit-cell-representation]]):
one `GroupInput` per group — code, headings, optional per-heading UNIT/TYPE
overrides, and rows of [[laterite-ags4-types]] `Cell` cells (typed values, or
strings from browser JSON — deliberately *not* a `serde_json::Value`); or,
behind the optional `arrow` feature, one `ArrowGroup` per group into
`emit_ags4_from_arrow`, which streams each `RecordBatch` cell straight off its
array into the formatted string — no row-major intermediate — shared by the
native, node and browser hosts rather than reimplemented per host. A
differential test holds the doors byte-identical where they should agree, and
pins the one intended divergence (a typed temporal renders at its heading's
declared UNIT precision; a caller's string emits verbatim).

Out: `EmitResult` — the AGS4 bytes plus any residual findings; or `EmitError`
(`Invalid` under Strict). Everything is UTF-8, and the findings are on the
very bytes returned: the verdict's buffer IS the output buffer
([[dec-emit-streamed-verdict]]), so what is judged is what is handed back —
byte for byte, with no re-read in between.

## Where it lives

`repo:rust-packages/laterite-ags4-emit`. Deps [[laterite-ags4-types]] (`ags4_str` +
the quoting primitive), [[laterite-ags4-validator]] (the per-edition
dictionary, `check_parsed`, the fix machinery) and [[laterite-ags4-parse]]
directly (the `builder` seam the writer-built verdict is assembled through),
plus `encoding_rs` — no `serde_json` (dropped with the `Cell` rewrite, #790,
and its absence is the ratchet), no DuckDB, no `laterite-ags4-core`, so it
stays wasm-clean. It re-exports the validator's `DictVersion` so a caller can
choose an edition without taking a validator dependency of its own.

Consumers: [[laterite-py]], [[laterite-node]], [[laterite-ags4-wasm]],
`laterite-ags4-excel`, `laterite-ags4-merge`, and [[laterite-ags4-xcheck]] — which
matters, because xcheck's authority leg drives *this* crate directly rather than
through a binding, making it the reference column every surface's emitted values
are held to.

## Relationship to other components

The full workspace graph is in [[crate-map]]; this crate's immediate edges:

```mermaid
flowchart LR
  types[laterite-ags4-types] --> emit[laterite-ags4-emit]
  val[laterite-ags4-validator] --> emit
  emit --> latpy[laterite-py]
  emit --> latnode[laterite-node]
  emit --> wasm[laterite-ags4-wasm]
  emit --> excel[laterite-ags4-excel]
  emit --> merge[laterite-ags4-merge]
  emit --> xcheck[laterite-ags4-xcheck]
```

## Related

[[crate-map]] · [[laterite-ags4-types]] · [[laterite-ags4-validator]] · [[laterite-ags4-xcheck]] · [[dec-laterite-ags4-types-leaf]]
