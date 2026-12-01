---
type: rule
title: Rule 8 — typed values
status: drafted
tags: [rule]
rule_number: 8
rule_sub: ""
rule_family: typed
varies_between_editions: false
divergences: [O-59, O-62, O-63]
ags_editions: [4.0.3, 4.0.4, 4.1, 4.1.1, 4.2]
repo_refs:
  impl: "repo:rust-packages/laterite-ags4-validator/src/rules/typed_values.rs"
  fixtures: "repo:rust-packages/laterite-ags4-validator/tests/fixtures/rule8_dp_wrong_precision.ags repo:rust-packages/laterite-ags4-validator/tests/fixtures/rule8_dt_bad.ags repo:rust-packages/laterite-ags4-validator/tests/fixtures/rule8_dt_empty_unit.ags repo:rust-packages/laterite-ags4-validator/tests/fixtures/rule8_dt_out_of_range.ags"
  regression: "repo:rust-packages/laterite-ags4-validator/tests/regression.rs::rule8_wrong_decimal_precision_flagged repo:rust-packages/laterite-ags4-validator/tests/regression.rs::rule8_invalid_date_flagged repo:rust-packages/laterite-ags4-validator/tests/regression.rs::rule8_empty_unit_dt_flags_like_python repo:rust-packages/laterite-ags4-validator/tests/regression.rs::rule8_date_out_of_pandas_range_flagged"
  spec: "spec:AGS4-4.2-2025.pdf §4.1.1 Rule 8"
related: [rule-families, traceability-chain, parity-model, dec-ags4-merge-semantics, O-49, O-50, O-59, O-62, O-63, numeric-type-count-uncapped-format-width, 0dp-integer-conversion-precision-loss]
sources: [spec-4.2]
---
# Rule 8 — typed values

## Statement
> [!quote] AGS4 Rule 08 — `spec:AGS4-4.2-2025.pdf §4.1.1 Rule 08`
> Data VARIABLEs shall be presented in the units of measurement and type that are described by the appropriate data field UNIT and data field TYPE defined at the start of the GROUP within the GROUP HEADER rows.

Rule **normative content is unchanged across AGS 4.0.3 → 4.2** — verified by reading §8.1 (4.0.3/4.0.4 prose) and §4.1.1 (4.1/4.1.1/4.2 table) of *all five* PDFs, not by trusting a foreword. The text is *not* byte-identical: 4.1 reorganised prose→table, dropped Section-cross-ref parentheticals (Rules 7/10c/11), and changed Rule 15's example `ERES_RUNI`→`ELRG_RUNI` tracking the dictionary's ERES→ELRG replacement. Cross-edition rule variation is thus a *presentation + interpretation/implementation* axis, not a normative-text axis — see [[ags4-rules-frozen-dictionary-evolves]] and [[rule15-example-tracks-eres-elrg-removal]].

## Rule family
`typed` — implemented in `repo:rust-packages/laterite-ags4-validator/src/rules/typed_values.rs`. See [[rule-families]].

## Implementation (this repo)
> [!quote] Implemented in `repo:rust-packages/laterite-ags4-validator/src/rules/typed_values.rs`

Value vs declared UNIT/TYPE. Structural per-char matcher + chrono semantic check; DT/datetime bounded to pandas Timestamp range (O-33); empty-UNIT DT flags (O-31); unrecognised UNIT lenient (O-12); ID-uniqueness is Rule 10a's job not 8's (O-11).

`laterite-ags4-merge`'s `promote` mode (the TYPE-clash lattice, [[dec-ags4-merge-semantics]]) is this rule's other consumer: promoting a heading's TYPE (e.g. `2DP`→`5DP`) without rewriting the values would yield a Rule-8-invalid merged file, which is exactly why `promote` rewrites a cell (zero-padding, string-only, never rounding). `coerce` pads the same way and leaves a value that is not a number for this rule to report; `round` (#1276) is the one mode that rounds.

The `n` in a parametric TYPE (`nDP`/`nSF`/`nSCI`) is read straight off the file's TYPE row with no upper bound and feeds a format width when this rule renders a value to its expected form — a crafted count was an OOM/DoS on both validators, hardened by a clamp; see [[O-49]] / [[numeric-type-count-uncapped-format-width]].

A separate, narrower issue lives one step further along the same `0DP` path: Rule 8's strict grammar check (`is_ndp(s, 0)`) already flags an out-of-range/fractional integer cell on both validators, but the *conversion* of that cell to a number diverged — laterite's pre-#611 `f as i64` saturated to a fabricated `i64::MAX` where python-ags4's `int(float(s))` preserves full precision. laterite-dev#611 range-guards the conversion to Null instead; see [[O-50]] / [[0dp-integer-conversion-precision-loss]].

The declared TYPE row is this rule's authority, and nothing here compares it with the dictionary. `declared_type` (same module, run beside this rule) names each standard heading whose declared type differs from the resolved edition's dictionary type, and each heading the edition does not define for its group whose declared type differs from the file's own DICT row for it (`DICT_DTYP`, #1209): on a join key (a heading KEY in its group and in at least one other group of the dictionary in effect) as `Warning (Related to Rule 8)`, shown by default, because that is where a child's TYPE row comes to differ from its parent's and python-ags4's Rule 10c then rejects the child on its TYPE line ([[O-52]]); on any other heading as `FYI (Related to Rule 8)`, with FYIs on. The file is valid either way — values typed one way fail this rule once combined with a file typed the other — and neither tier changes the verdict; see [[O-59]].

A `DT` value is judged one cell at a time here, and the column it sits in is read as a whole one step over, in `repo:rust-packages/laterite-ags4-validator/src/rules/date_columns.rs`: with FYIs on, each `DT` column that departs from its declared UNIT gets one `FYI (Related to Rule 8)` saying whether every value shares one other form, whether day and month can be told apart, whether the column looks month-first, or how many values are off. The date repairs in `fix` are decided by that same reading, towards whatever format the UNIT declares. This rule's errors are unchanged, one per value; see [[O-62]].

A `U` value has no fixed shape, but it must be a finite number: `nan`, `inf` and `infinity` in any letter case, and a literal that overflows to infinity, are errors here as they are under `nDP`, `nSF` and `nSCI` (#1266). python-ags4 agrees on `nan` and on the overflow and accepts the spellings of infinity; see [[O-63]] and [[U]].

*Clean-room: rule logic derived from the spec; python-ags4 (LGPL) read only for behavioural parity, never copied (see the module header).*

## Traceability chain

```mermaid
flowchart LR
  R["Rule 8"] --> I["typed_values.rs"] --> F["4 fixture(s)"] --> T["4 test(s)"] --> O["O-N (linked at Ingest)"]
```

- Fixtures: `rule8_dp_wrong_precision.ags`, `rule8_dt_bad.ags`, `rule8_dt_empty_unit.ags`, `rule8_dt_out_of_range.ags`
- Regression: `rule8_wrong_decimal_precision_flagged`, `rule8_invalid_date_flagged`, `rule8_empty_unit_dt_flags_like_python`, `rule8_date_out_of_pandas_range_flagged`

## Variations
> [!note] **Rule prose is frozen across editions.** The 4.2 Foreword states the AGS 4 Rules are unchanged and live in §4.1.1 (`spec:AGS4-4.2-2025.pdf §4.1.1`). So a rule's *spec text* does not vary 4.0.3→4.2 — cross-edition variation enters via the **Data Dictionary** (groups/types this rule operates over) and via **implementation/interpretation** (the Rust↔python axis, wired from Phase B/C as `[[O-NN]]`).

```mermaid
timeline
  title Rule text across editions (constant)
  4.0.3 : Rule 08 (same)
  4.0.4 : Rule 08 (same)
  4.1   : Rule 08 (same)
  4.1.1 : Rule 08 (same)
  4.2   : Rule 08 (same)
```

- Edition deltas (spec text): **none** — see [[ags4-rules-frozen-dictionary-evolves]].
- Divergence (Rust↔python): none on pandas-range dates — dogfood-confirmed by [[strat-rule8-pandas-range]] (both flag Rule 8 on pre-1678/post-2262 dates). A separate DT/`yyyy-mm` precision bug was tracked and fixed — see [[rule8-dt-yyyy-mm-false-positive]] (refuted/resolved).
- Divergence (Rust↔python): [[O-59]] — laterite adds an FYI when a standard heading's declared TYPE differs from the dictionary edition's type, or a user-defined heading's from its own DICT row, a WARNING when that heading is a join key; python-ags4 has no equivalent.
- Divergence (Rust↔python): [[O-62]] — laterite adds one FYI per `DT` column that departs from its declared UNIT, beside the per-value errors both engines raise; python-ags4 has no equivalent.
- Divergence (Rust↔python): [[O-63]] — laterite rejects `inf` and `infinity` in a `U` column, where python-ags4 accepts them. Both reject `nan`.

## Related
[[rule-families]] · [[traceability-chain]] · [[parity-model]] · [[ags-4.2]] · [[dec-ags4-merge-semantics]] · [[O-49]] · [[O-50]] · [[O-59]] · [[O-62]] · [[O-63]] · [[numeric-type-count-uncapped-format-width]] · [[0dp-integer-conversion-precision-loss]]
