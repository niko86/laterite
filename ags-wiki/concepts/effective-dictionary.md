---
type: concept
title: effective dictionary
status: drafted
tags: [concept]
ags_editions: []
repo_refs:
  shared_module: "repo:rust-packages/laterite-ags4-reference/src/effective_dict.rs"
  core_reexport: "repo:rust-packages/laterite-ags4-core/src/effective_dict.rs"
  rules_7_9: "repo:rust-packages/laterite-ags4-validator/src/rules/dictionary.rs"
  rules_10a_c: "repo:rust-packages/laterite-ags4-validator/src/rules/relational.rs"
  rule_19b_dict_aware: "repo:rust-packages/laterite-ags4-validator/src/rules/references.rs"
  rule_19b_lexical: "repo:rust-packages/laterite-ags4-validator/src/rules/naming.rs"
related: [start-here]
sources: []
---
# effective dictionary

## Definition
> [!quote] `spec:AGS4-4.2-2025.pdf`

Validation uses the standard AGS dictionary (§3.6) MERGED with any in-file DICT group (Rule 18/18a) — user-defined groups/headings. The 'effective dictionary' is standard ∪ DICT; Rule 9 keys off this union, Rule 7 orders off the DICT sequence, and Rule 19b resolves a borrowed heading's prefix against the union's *membership* rather than its order.

## Why it matters
Rules 7/9/10a-c/19b never validate against the bundled standard dictionary alone — they validate against standard ∪ the file's own DICT group (Rule 18/18a). Mis-merge the DICT overlay and you get false Rule 9s on legitimate user-defined headings (this is exactly the class of false-positive the corpus dogfood guards against).

**One implementation, since #777**: the union is built by the shared `effective_dict` module in `repo:rust-packages/laterite-ags4-reference/src/effective_dict.rs` — `FileDict` reads the file's own DICT group tolerantly (all of `DICT_GRP`/`DICT_HDNG`/`DICT_STAT`/`DICT_DTYP`/`DICT_UNIT`, plus `DICT_PGRP` from `GROUP`-type rows; malformed content contributes nothing, because reporting it is Rule 18's job), and `EffectiveDict` layers it over the resolved standard edition. It replaced two private copies inside the validator (`collect_file_dict` and `relational.rs`'s own `EffectiveDict` — O-25/O-29 record that arc), neither of which read the type or unit columns a reader needs.

**Where each rule reads the union**, because one of them is easy to miss: Rules 7 and 9 in `repo:rust-packages/laterite-ags4-validator/src/rules/dictionary.rs`, Rules 10a-c in `repo:rust-packages/laterite-ags4-validator/src/rules/relational.rs`, and Rule 19b in `repo:rust-packages/laterite-ags4-validator/src/rules/references.rs` — all through the shared module. Rule 19b's *other* half lives in `repo:rust-packages/laterite-ags4-validator/src/rules/naming.rs` and consults no dictionary at all — it is a purely lexical shape check. Reading only the naming module is how a reader concludes 19b does not belong on this list. It does; the dictionary-aware half is one module over.

**Read-only consumers** reach the same union without the rule engine: `repo:rust-packages/laterite-ags4-core/src/effective_dict.rs` re-exports the module (the `registry` move, repeated) and adds the adapter for core's own read codec, so a reader that depends on `laterite-ags4-core` alone can bind a file-declared group's columns. Since #815 the union is also the READ side's **identity** authority: the keychain's `group_row_ids_effective` mints a file-declared group's `_id`/`_parent_id` from its declared KEY tuple (`FileDict::key_headings`, the same `DICT_STAT` predicate Rule 10a keys off) and its declared parent — a registry group keeps its spec keys untouched, so identity never forks per delivery file, and a group declaring no KEY headings mints nothing rather than stamping every row with the empty-chain id. The **write side** reads it too: the emitter ([[laterite-ags4-emit]]) layers the build's own DICT over the edition and writes each group's columns in `EffectiveDict::headings` order, so what every build and merge writes is in the order Rule 7 then checks (#1391). The strict cousin is the [[dec-custom-dict-overlay]] `--dict` path (`parse_dict`): that one ingests a *standalone* dictionary file and refuses a bad one — a bad DICT group inside a delivery file is a finding on the file, never a refusal to read it.

## Diagram

```mermaid
flowchart LR
  STD[bundled standard dict<br/>per resolved edition] --> EFF[Effective Dictionary]
  DICTG[file DICT group<br/>Rule 18/18a order] --> EFF
  EFF --> R7[Rule 7 order]
  EFF --> R9[Rule 9 membership]
  EFF --> R10[Rule 10a-c status/parent]
  EFF --> R19B[Rule 19b borrowed-heading prefix]
```

## Where it shows up
Load-bearing across the rule families that depend on it — followed end-to-end by the [[traceability-chain]] and surfaced as deltas in [[parity-model]].

## Related
[[start-here]] · [[parity-model]] · [[rule-families]]
