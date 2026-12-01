---
type: tool
title: laterite-cli
status: reviewed
tags: [tool]
tool_kind: cli
language: rust
artifact: lat
ags_editions: []
repo_refs:
  root: "repo:rust-packages/laterite-cli"
related: [parity-model, laterite-cli, edition-resolution, surface-census, data-single-source-audit, dec-ags-idx-certificate, cert-trust-v2]
sources: []
---
# laterite-cli

<!-- BEGIN GENERATED: crate-card — DO NOT EDIT BY HAND. Regenerate: uv run --no-project python tools/gen_crate_graph.py -->
> [!note] **Not published** — `laterite-cli` is a workspace crate, internal to this repo, versioned on its own line.
> **Used by** — nothing else in this workspace.
<!-- END GENERATED: crate-card -->

## What it is
> [!quote] The clean-room Rust AGS4 validator CLI crate; ships the `lat` binary (bin-only — `autobins = false`, no lib target; the rule engine is its `laterite-ags4-validator` dependency). Implements Rules 1–20 from the spec PDF (clean-room: python-ags4 LGPL read only for behavioural parity, never copied). Edition auto-resolved from TRAN_AGS (`laterite_ags4_hostopts::edition`, called from `commands/common.rs`).

## Commands

`lat` is a subcommand tool — a bare `lat <file.ags>` is shorthand for `lat validate`. Each verb owns its flags (`lat <verb> --help`); the table below is generated from the shipped guide (`lat --readme`) so it can't drift from the tool:

**Both of those sentences were true of THIS binary and of no other launcher, until
#509.** `README-cli.md` is `include_str!`d here, and the wheel ships its own copy
that `_print_readme()` reads from the installed package — a copy every gate was
blind to, because `repo:tests/test_cli_readme_flags.py` and
`repo:tools/gen_wiki_cli.py` both read the crate's. It had last moved in a bulk
tree sync while the authority went on without it, so `pip install laterite`
documented `--check-files` under `## certify` — the flag `certify` gave up in
[[cert-trust-v2]], and the exact line that gate exists to prevent — and never
mentioned `--warnings-as-errors` at all. `repo:tools/gen_cli_readme.py` generates
every mirror from the one authority now and `repo:tests/test_cli_readme_mirrors.py`
holds them byte-identical, which is what makes the flags gate's reach real: what
it proves about the authority is true of every launcher rather than of one file.
Scoped `--help` followed, since the guide promises it and only this binary
delivered — the launchers slice the verb's own `## <verb>` section plus
`## Global options` rather than writing help prose, because a fourth description
of the same flags is the defect one level up. See [[surface-census]] for the
declaration-level half of the same question.

<!-- generated:cli-verbs — DO NOT EDIT; source repo:rust-packages/laterite-cli/README-cli.md (== `lat --readme`); regenerate: uv run --no-sync python tools/gen_wiki_cli.py -->
| Verb | Arguments | What it does |
|---|---|---|
| `validate` | `<file>` | run the numbered AGS Format Rules and report (the default) |
| `read` | `<file> [grp]` | dump a group's rows (table / --csv / --json), or list codes |
| `fix` | `<file>` | mechanically repair the file (safe fixes; --risky for more) |
| `diff` | `<a> <b>` | KEY-aware / type-aware revision delta between two files |
| `merge` | `<files...>` | reconcile 2+ deliveries of one project into one file (--out) |
| `certify` | `<file>` | mint the .ags.idx validity certificate for a clean file |
| `rules` | — | print the AGS4 rule catalogue (no input file needed) |
| `pack` | `<in> <out>` | zstd-compress any file for transport (unpack reverses it) |
| `unpack` | `<in> <out>` | restore a packed file |
| `lock` | `<in> <out>` | zstd + age passphrase-encrypt (unlock reverses it) |
| `unlock` | `<in> <out>` | decrypt + decompress a locked file |
| `excel` | `<in> <out>` | convert AGS4 ↔ Excel (direction from the output extension) |
<!-- /generated:cli-verbs -->

Only `--quiet` is global (valid before or after the verb); `--json` / `--ndjson` (machine-readable findings) are declared per-verb, on the verbs that emit findings — `cli.rs`'s own module doc records the split. `pack`/`unpack`/`lock`/`unlock` (transport) and `excel` are on by default and compile out under `--no-default-features`.

## Inputs / outputs
> [!quote] In: an `.ags` path plus per-verb flags — the dictionary edition (`--dict-version auto|4.0.3…4.2`, resolved from `TRAN_AGS` by default) and source `--encoding`. Out: `validate` prints a findings table (Rule·Line·Group·Description) or `--json`/`--ndjson`, with typed exit codes (0 passed · 1 failed · 3 not-found · 4 not-AGS4 · 5 bad-args · 6 schema). Since #203 errors AND WARNINGs show by default (like a compiler); `--no-warnings` is errors-only, `--show-fyi` adds the FYI tier. Since #321 those are **display** dials only — what the run CONCLUDES is decided by errors alone, so exit 0 no longer means "no findings", and `--warnings-as-errors` (the compiler's `-Werror`, contradicting `--no-warnings`) is what makes a warning fatal. Every launcher reads one `laterite_ags4_validator::verdict::Verdict` for that answer rather than each deriving its own.

`-` as the input reads stdin on `validate`, `read`, `fix` and `certify` (#1310), and a report names that input `<stdin>`. Stdin has no folder beside it and no name to write next to, so each verb that needs one refuses what stdin cannot give, exit 5: `fix -` without `--fix-out` or with `--in-place`, `certify -` without `--out`, `validate - --check-files`. Every other verb refuses a `-` operand, exit 5. `cli.rs`'s `STDIN_VERBS` is the list `main.rs::stdin_refused` refuses by, and [[surface-census]]'s stdin table holds the other two launchers to it; `repo:tools/xcheck/check_cli_content.py` pipes a file to each launcher to hold what they print equal.

`certify` mints the `.ags.idx` validity certificate for an error-clean file (`laterite_ags4_trust::mint`, which runs the validation itself and refuses a file that still has errors). It is the only opt-in cert-*minting* layer besides Python `.certify()`; the DuckDB extension is read-only (#446) and only *consumes* an `.ags.idx` (autodiscovery), never mints one.

`--dict-version`'s accepted set (`commands/common.rs::apply_dict_args`) asks the generated `DictVersion::from_edition`, not a hand-written `match` (fixed 2026-07-14) — until then its rejection *message* was generated from `DictVersion::ALL` while its match *arms* were not, so a newly bundled edition would have shipped a `lat` that rejects that edition with a message advertising it as valid. See [[edition-resolution]].

`--encoding`'s `resolve_encoding` (`commands/common.rs`) is now a one-line call to the shared parse leaf (`laterite_ags4_parse::resolve_encoding`, fixed 2026-07-14) — it used to keep a **private** label table wider than the leaf's (it alone accepted `latin9`/`latin-9`, so that flag worked on `lat` and was rejected by the Python library). [[surface-census]] gained a third table (`encodings`) that diffs each launcher's own resolver on a fixed probe list to prove one label means one thing everywhere. See [[data-single-source-audit]].

This binary is the census's **authority** (`census.rs::arg_json`) — every other launcher's per-verb flag table is diffed against clap's own. Its first cut asked clap for `get_num_args()`, which is `None` unless an explicit arity was set, so every valued flag (`--dict-version`, `--encoding`, `--index`, …) reported `takes_value: false` — a wrong authority answer that would have made every launcher look agreed-and-wrong rather than caught. Fixed 2026-07-14 to ask the **action** (`ArgAction::Set | Append`) instead, pinned by `census_knows_which_flags_take_a_value`.

The same census run found a divergence in this binary's own `--index` handling — `commands/cert.rs::try_certified_skip` skipped the rule engine on cert freshness + checker identity + profile coverage alone, regardless of `--no-warnings`/`--show-fyi`, where the Python/Node library refused to skip on a warnings/FYI request at all. It was invisible to a declaration-level census (both launchers declare `--index` identically), and it turned out to be the visible edge of **five** hand-written trust conjunctions, four of which could report a file clean that was not. **Closed 2026-07-14**: `try_certified_skip` is deleted and this binary calls `laterite-ags4-trust::check` like every other surface — a certificate may stand in for a tier iff it MEASURED that tier and found it EMPTY. `certify` lost `--check-files` (a certificate is a statement about bytes; the directory beside them is not one) and no longer needs a prior validate — it runs one. See [[cert-trust-v2]].

## Where it lives
`repo:rust-packages/laterite-cli`

## Relationship to other components
```mermaid
flowchart LR
  crawl[laterite-ags4-corpus-qa] --> ags4check[lat]
  crawl --> py[py-ags4-check-json]
  ags4check --> cliutil[laterite-cliutil]
```

See [[crate-map]] for the workspace dependency graph.

See [[parity-model]] for the lat ↔ py-ags4-check-json cross-check.

## Related
[[parity-model]] · [[laterite-cli]] · [[crate-map]] · [[edition-resolution]] · [[surface-census]] · [[data-single-source-audit]] · [[dec-ags-idx-certificate]] · [[cert-trust-v2]]
