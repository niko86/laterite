---
type: tool
title: laterite-ags4-xcheck
status: drafted
tags: [tool]
tool_kind: crate
language: rust
artifact: laterite-ags4-xcheck
ags_editions: []
repo_refs:
  root: "repo:rust-packages/laterite-ags4-xcheck"
related: [laterite-ags4-compliance, laterite-ags4-emit, crate-map, dec-shared-query-builder]
sources: []
---
# laterite-ags4-xcheck

<!-- BEGIN GENERATED: crate-card — DO NOT EDIT BY HAND. Regenerate: uv run --no-project python tools/gen_crate_graph.py -->
> [!note] **Not published** — `laterite-ags4-xcheck` is a workspace crate, internal to this repo, versioned with the workspace.
> **Used by** — nothing else in this workspace.
<!-- END GENERATED: crate-card -->

## What it is
> [!quote] **Implemented** (`repo:rust-packages/laterite-ags4-xcheck`). The
> cross-surface **output-value** gate: it holds every surface's *emitted
> values* (not just its findings) to a single authority, so a surface that
> parses/emits a cell differently is caught — the layer below findings
> agreement.

It was a deliberately **lean** crate — deps only `validator + emit + parse +
core` — so
the gate built fast and carried none of the findings-agreement harness's deps.
It was extracted out of the (larger) findings harness for exactly that reason;
see [[laterite-ags4-compliance]] for the split. The refusal cases (#1372) added
the published `laterite` facade, for one leg: its error mapping is what that leg
checks, and a leg driving the engines directly would check the engines again.

## Inputs / outputs
> [!quote] In: the shared **case manifest** (`cases/*.json` + `cases/inputs/`)
> — the single case-list SSOT this crate owns. Out: a pass/fail value-agreement
> verdict; non-zero exit on any unexplained split. **Zero normalisation** —
> JSON equality.

Three bins share one `#[path]`-included module (`xcheck_shared.rs`):
- `emit-cases` — the **authority** leg: drives the shared emit/format leaves
  directly (not through a binding), so its column is the reference every
  surface leg is held to.
- `emit-facade` — the **facade** leg (`rust-facade`): drives the published
  `laterite` crate for the refusal cases.
- `xcheck` — the **comparator**: loads the case manifest + every leg's
  observation file, runs N-way equality + leaf authority + the spec invariants
  (`emit_reparses`, `found_iff_selected`), and exits non-zero on any
  unexplained split.

### Query cases

The `query` op (`cases/query.json`, #1444) runs the query builder on the
`python` and `node` legs: `.at()` keys and not-found warnings, `by="_id"`
reach, and the single-result builder's SQL and misuse refusals. Both builders
read their rules from one core module (see [[dec-shared-query-builder]]), but
that module states the comparison rule twice, once as the not-found check and
once as SQL. The `found_iff_selected` invariant holds the two together: on every
leg, a value warns as not found exactly when a filter on it alone selects no
row.

### Refusal cases

A `refuse_*` case (`cases/refusal.json`) compares a refusal, not an output
value. Every leg reports `{refused, kind, exit_code}` in the facade's
`ErrorKind` vocabulary, each emitter mapping its own error classes onto it. The
legs cannot all say the same amount, so the comparator holds each to the case's
`expect` through what it can report: the facade, Python and Node on kind and
exit code; the three `lat` launchers on exit code alone. The browser engine is
held to kind and exit code like the library legs: since #1298 its thrown errors
and `validate`'s `report.error` carry both, and the `kind_unknown` waiver that
excused it is gone. The ops are `refuse_read`, `refuse_validate`, `refuse_fix`,
`refuse_diff`, `refuse_merge` and `refuse_certify` (`refuse_fix` and
`refuse_diff` since #1382, `refuse_certify` since #1389); the browser's
`refuse_fix` door is `compute_fixes`. An `encoding` option is handed to every
door in each surface's own spelling.

A refusal case must account for all seven legs. A leg that cannot run it (the
browser has no filesystem, so no missing path) is named in `cannot_run` with the
reason; a leg left off with no reason fails the comparator.

### Library legs on the file verbs' value cases

The value cases of `read`, `validate`, `diff`, `merge` and `fix` (#1440) run the
`python`, `node` and `wasm-engine` legs beside the three launchers. A library's
return value is not a launcher's rendering of it, so a library leg drives the
door its verb's refusal cases use and reports the call's outcome, held to the
case's `expect` on refusal kind and exit code; the launcher legs are still
compared by value. The map from value op to door is `library_door` in
`xcheck_shared.rs`, mirrored in `repo:tools/xcheck/emit_py.py` and
`repo:tools/xcheck/emit_js.mjs`. Each such case runs or excuses all three
library legs, as a refusal case does its seven.

### The register of differences

Surfaces agree by default. A split passes only when a row of
`repo:surface-differences.json` records it: the row names the case, pins each
differing leg's full observation in `outcomes`, and carries a verdict. The leg is
still compared, to the pinned value instead of the reference, so a row can never
hide a *new* wrong value. A row whose difference is gone fails the run too, so a
fix forces the deletion of its own row. The comparator reads only the rows held
by `xcheck` and prints how many it left to other gates. The register's schema,
its known-bug budget and the docs page it renders are
`repo:tools/gen_surface_differences.py`'s; see [[dec-register-of-differences]].

Some ops exist only to hold a row (#1441). `cli_stderr` records a launcher's
exit code and one line of its stderr, for the rows about how the three `lat`
word a refusal. `refusal_shape` records the class and attributes a library
throws. `sql_rows` records what `sql()` hands back. `excel_encoding` runs each
surface's Excel export on a file that is not UTF-8. The Excel import order row
is held by the `python-compat` leg of `emit.excel_roundtrip.excel_order`. The
one row with no case is the `with_group` door, which a surface without it cannot
run.

### The two anti-rot switches

Both are **CI-only**, and both exist because the same silence means different
things locally and on a runner:

| switch | locally | in CI |
|---|---|---|
| `--require-legs all` | a leg with no built artefact self-skips | a skipped leg is a **FAILURE** |
| `--require-engines all` | a leg that cannot name its engine is warned about | an unreported engine is a **FAILURE** |

On a pull request `--leg-plan` stands in for `--require-legs all`: it requires
the legs the plan says should have run, and prints each skipped leg with its
reason, pass or fail.

The second is the newer half. Every leg reports the engine digest it is
*actually* running, and the comparator holds each to the authority's before any
case is compared — but a leg that stops reporting would otherwise degrade to a
warning printed above a green run. On your machine that is a fact about your
working tree; on a runner it means a surface dropped out of the identity check
while the gate still said OK.

Neither `engine-mismatch` nor `engine-unreported` can be a register row. There
is no finding to triage: the comparison a row would excuse did not happen
between the things it claims.

### Where it runs: nightly, and a tagged subset on PRs

The full case set runs nightly, in `repo:.github/workflows/nightly.yml`'s
`output-values` job, which builds all four surfaces itself.

A case tagged `"pr": true` also runs on pull requests (#1379). Every refusal
case is tagged, and no other case is. The tagged cases run inside the
`compliance` job in `repo:.github/workflows/ci.yml`, on the builds that job's
producers already make, so the subset adds no job and no path filter of its own:

| producer job | legs it emits | built from |
|---|---|---|
| `build-ext` | `python`, `cli-uvx` | the cdylib it compiles; `cli-uvx` is `python -m laterite._cli` in that venv |
| `node` | `node`, `cli-npx` | the napi addon and tsup dist it builds; `cli-npx` is this checkout's `bin.mjs` |
| `ts-lint` | `wasm-engine` | the tier-1 wasm build in `web/src/wasm` |
| `compliance` | `rust-leaf`, `rust-facade`, `cli-native` | the workspace and a release `lat` it builds itself, then compares |

On a pull request each producer emits only the legs its binding owes (#1440).
`repo:tools/xcheck/leg_plan.py`, run in the `changes` job over the
`compliance` filter's changed files, says which: a binding's own paths wake its
legs; any other path, the engine crates, the binary, the cases, the comparator,
the emitters, the register, the workflow, or a path no binding claims, wakes
every leg; and a run that is not a pull request runs every leg. The comparator
reads the same plan.

None of these legs runs a published package. The browser leg on a PR is the
tier-1 build the app ships. Nightly builds the full-feature engine instead, so
the two runs cover different wasm builds.

`--pr-subset` is the one switch for this. Every emitter and the comparator take
it, and each prints how many untagged cases it skipped. In subset mode the
comparator:

- holds each tagged case to every rule a full run does, with both anti-rot
  switches on;
- always loads the `rust-leaf` file, because no tagged case lists that leg and
  every other leg's engine is checked against it. Under
  `--require-engines all`, a missing `rust-leaf` file fails the run;
- does not call a register row stale if its case was skipped, or its leg was
  skipped by the plan, since that case never ran. Rows for tagged cases are
  still staleness-checked;
- fails a tagged case whose `equivalent_to` sibling is untagged, because that
  comparison would otherwise pass without being made;
- prints, pass or fail, the number of tagged cases checked and of untagged
  cases skipped, and the number of register outcomes left unjudged.

`--leg` on `repo:tools/xcheck/emit_cli.py` and `repo:tools/xcheck/emit_js.mjs`
lets a producer run only the legs it built. A leg asked for by name that cannot
load fails the producer instead of skipping. Without the flag, a launcher that
exists but was not built would answer every case with a crash: `bin.mjs` with
no dist, or an interpreter without `laterite`.

## Relationship to laterite-ags4-compliance
Separate concern, separate crate. [[laterite-ags4-compliance]] checks *findings*
agreement; this crate checks *output values*. The case-list SSOT lives here, and
compliance's harness bins never touch it — so the value gate stays slim and the
two are decoupled.

## Where it lives
`repo:rust-packages/laterite-ags4-xcheck`. Deps [[laterite-ags4-emit]] +
`laterite-ags4-validator` + `laterite-ags4-parse` + [[laterite-ags4-core]] —
all lean leaves — and the `laterite` facade for the facade leg.

## Relationship to other components
```mermaid
flowchart LR
  emit[laterite-ags4-emit] --> xcheck[laterite-ags4-xcheck]
  val[laterite-ags4-validator lib] --> xcheck
  parse[laterite-ags4-parse] --> xcheck
  core[laterite-ags4-core] --> xcheck
  facade[laterite facade] --> xcheck
  xcheck -->|full set| nightly[nightly.yml output-values]
  xcheck -->|pr: true subset| ci[ci.yml compliance job]
```

## Related
[[laterite-ags4-compliance]] · [[laterite-ags4-emit]] · [[crate-map]] · [[dec-shared-query-builder]]
