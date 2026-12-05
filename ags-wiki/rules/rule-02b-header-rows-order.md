---
type: rule
title: Rule 2b — header rows order
status: drafted
tags: [rule]
rule_number: 2
rule_sub: b
rule_family: structure
varies_between_editions: false
divergences: [O-65]
ags_editions: [4.0.3, 4.0.4, 4.1, 4.1.1, 4.2]
repo_refs:
  impl: "repo:rust-packages/laterite-ags4-validator/src/rules/structure.rs"
  fixtures: "repo:rust-packages/laterite-ags4-validator/tests/fixtures/rule2b_unit_missing.ags"
  regression: "repo:rust-packages/laterite-ags4-validator/tests/regression.rs::rule2b_missing_unit_flagged"
  spec: "spec:AGS4-4.2-2025.pdf §4.1.1 Rule 2b"
related: [rule-families, traceability-chain, parity-model, O-65]
sources: [spec-4.2]
---
# Rule 2b — header rows order

## Statement
> [!quote] AGS4 Rule 02b — `spec:AGS4-4.2-2025.pdf §4.1.1 Rule 02b`
> The GROUP HEADER rows fully define the data presented within the DATA rows for that group (Rule 8). As a minimum, the GROUP HEADER rows comprise GROUP, HEADING, UNIT and TYPE rows presented in that order.

Rule **normative content is unchanged across AGS 4.0.3 → 4.2** — verified by reading §8.1 (4.0.3/4.0.4 prose) and §4.1.1 (4.1/4.1.1/4.2 table) of *all five* PDFs, not by trusting a foreword. The text is *not* byte-identical: 4.1 reorganised prose→table, dropped Section-cross-ref parentheticals (Rules 7/10c/11), and changed Rule 15's example `ERES_RUNI`→`ELRG_RUNI` tracking the dictionary's ERES→ELRG replacement. Cross-edition rule variation is thus a *presentation + interpretation/implementation* axis, not a normative-text axis — see [[ags4-rules-frozen-dictionary-evolves]] and [[rule15-example-tracks-eres-elrg-removal]].

## Rule family
`structure` — implemented in `repo:rust-packages/laterite-ags4-validator/src/rules/structure.rs`. See [[rule-families]].

## Implementation (this repo)
> [!quote] Implemented in `repo:rust-packages/laterite-ags4-validator/src/rules/structure.rs`

GROUP HEADER = GROUP,HEADING,UNIT,TYPE in order; a missing HEADING row is attributed to Rule 4 not 2b, matching python (O-4).

A heading whose TYPE cell is blank or whitespace-only is an error on its own label, `Error (Related to Rule 2b)`, one per cell on the TYPE line, naming the heading (`rule_2b_blank_type`). `laterite.compat` withholds it; python-ags4 reports the same cell under Rule 17. See [[O-65]].

*Clean-room: rule logic derived from the spec; python-ags4 (LGPL) read only for behavioural parity, never copied (see the module header).*

## Traceability chain

```mermaid
flowchart LR
  R["Rule 2b"] --> I["structure.rs"] --> F["1 fixture(s)"] --> T["1 test(s)"] --> O["O-N (linked at Ingest)"]
```

- Fixtures: `rule2b_unit_missing.ags`
- Regression: `rule2b_missing_unit_flagged`

## Variations
> [!note] **Rule prose is frozen across editions.** The 4.2 Foreword states the AGS 4 Rules are unchanged and live in §4.1.1 (`spec:AGS4-4.2-2025.pdf §4.1.1`). So a rule's *spec text* does not vary 4.0.3→4.2 — cross-edition variation enters via the **Data Dictionary** (groups/types this rule operates over) and via **implementation/interpretation** (the Rust↔python axis, wired from Phase B/C as `[[O-NN]]`).

```mermaid
timeline
  title Rule text across editions (constant)
  4.0.3 : Rule 02b (same)
  4.0.4 : Rule 02b (same)
  4.1   : Rule 02b (same)
  4.1.1 : Rule 02b (same)
  4.2   : Rule 02b (same)
```

- Edition deltas (spec text): **none** — see [[ags4-rules-frozen-dictionary-evolves]].
- Divergence (Rust↔python): [[O-65]], the blank TYPE cell.

## Related
[[rule-families]] · [[traceability-chain]] · [[parity-model]] · [[ags-4.2]] · [[O-65]]
