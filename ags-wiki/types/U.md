---
type: type
title: TYPE U
status: drafted
tags: [type]
type_code: U
parametric: false
subtypes: []
canonical_type: string
varies_between_editions: false
divergences: [O-63]
ags_editions: [4.0.3, 4.0.4, 4.1, 4.1.1, 4.2]
repo_refs:
  classifier: "repo:packages/laterite/python/laterite/ags_types.py::canonical_type"
  rule8_impl: "repo:rust-packages/laterite-ags4-validator/src/rules/typed_values.rs"
related: [rule-08-typed-values, heading-status-vocabulary, O-63]
sources: [AGS4-4.2-2025.pdf]
---
# TYPE U

## Definition
> [!quote] AGS4 TYPE `U` — `spec:AGS4-4.2-2025.pdf §3.3`
> Value with a variable format — for fields with differing accuracy (e.g. AGS 4.1/4.2 ELRG_RVAL).

## Canonical mapping
Maps to `CanonicalType.string` — cite `repo:packages/laterite/python/laterite/ags_types.py::canonical_type`.

**Why string, when the value is always a number.** A `U` value's written form
carries its accuracy: `12.50` and `12.5` are different statements about the same
quantity, and a float cannot tell them apart. `U` exists for exactly the fields
where that accuracy varies from row to row, so no fixed `nDP` could restore it on
the way back out. Text is the only representation that loses nothing — the same
byte-faithful reason [[XN]] stays text, though there the thing a float would lose
is a non-numeric token rather than a trailing zero.

**The opt-in.** `u="numeric"` (Python `read(..., u="numeric")`, Node and the
browser build `read(…, { u: "numeric" })`) gives the number instead: every
column the *file's TYPE row* declares `U` is built as `Float64`, and a value
that does not parse becomes null. The dictionary is not consulted, and a blank
TYPE cell reads as text. It is separate from `xn="numeric"` and independent of
it. It is a read-side view only: `save()` writes each cell as the source had
it, because write-back comes from the retained parse and never from the typed
column. One conversion serves every surface (#1255), the shared `ReadTyping`,
which reads a converted cell exactly as a `2DP` cell is read. Cite
`repo:rust-packages/laterite-ags4-types/src/lib.rs::ReadTyping`. The DuckDB
extension still reads `U` as text until it adopts the shared typing.

## Validation (Rule 8)
> [!quote] Variable-format value — Rule 8 enforces no fixed shape (no decimal-place or significant-figure count), but the value must be a finite number: a non-empty `U` cell that is not is a Rule 8 error. Used for differing-accuracy fields (e.g. ELRG_RVAL).

Verified against `repo:rust-packages/laterite-ags4-validator/src/rules/typed_values.rs`
(the `Check::U` arm: the trimmed value must parse as a float and that float must
be finite; empty cells are exempt, as for every type).

**Finite** is the part a float parser does not give for free. It reads `nan`,
`inf` and `infinity` as numbers, in any letter case and with either sign, and it
rounds a literal too large to represent (`1e999`) to infinity. All of those are
Rule 8 errors in a `U` column, as they already were under `nDP`, `nSF` and `nSCI`
(#1266). What still passes is everything finite: an exponent in either case
(`1e5`, `1E-3`), a leading sign, a bare leading or trailing point (`.5`, `5.`),
and surrounding spaces.

The `u="numeric"` read above agrees with this check on these cells: it gives
null for `nan`, `inf`, `infinity` and an overflowed literal, as for any cell that
is not a number. The read still reports nothing; validation is what does.

See [[rule-08-typed-values]] · [[parity-model]].

## Variations
> [!divergence] [[O-63]] — python-ags4 reports `nan` and an overflowed literal in a `U` column, as laterite does, and accepts `inf` and `infinity`, which laterite rejects.

## Related
[[rule-08-typed-values]] · [[heading-status-vocabulary]] · [[O-63]]
