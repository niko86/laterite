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
divergences: []
ags_editions: [4.0.3, 4.0.4, 4.1, 4.1.1, 4.2]
repo_refs:
  classifier: "repo:packages/laterite/python/laterite/ags_types.py::canonical_type"
  rule8_impl: "repo:rust-packages/laterite-ags4-validator/src/rules/typed_values.rs"
related: [rule-08-typed-values, heading-status-vocabulary]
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

**The opt-in.** Python `read(..., u="numeric")` gives the number instead: every
column the *file's TYPE row* declares `U` is cast to `Float64` across the handle,
and a value that does not parse becomes null. It is separate from `xn="numeric"`
and independent of it. It is a read-side view only — `save()` writes each cell as
the source had it, because write-back comes from the retained parse and never
from the cast column. Cite `repo:packages/laterite/python/laterite/__init__.py::Ags4File._u_select`.
Python only; the other surfaces read `U` as text (#1255).

## Validation (Rule 8)
> [!quote] Variable-format value — Rule 8 enforces no fixed shape (no decimal-place or significant-figure count), but the value must still parse as a number: a non-empty `U` cell that does not is a Rule 8 error. Used for differing-accuracy fields (e.g. ELRG_RVAL).

Verified against `repo:rust-packages/laterite-ags4-validator/src/rules/typed_values.rs`
(the `Check::U` arm: the trimmed value must parse as a float; empty cells are
exempt, as for every type).

See [[rule-08-typed-values]] · [[parity-model]].

## Variations
> [!todo] Ingest: range/format edge cases + Rust↔python-ags4 divergence (`> [!divergence]` [[O-12]]/[[O-31]]/[[O-33]] for DT, else "none").

## Related
[[rule-08-typed-values]] · [[heading-status-vocabulary]]
