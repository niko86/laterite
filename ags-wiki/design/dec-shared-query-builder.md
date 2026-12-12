---
type: decision
title: "One set of query rules in core, read by the Python and Node builders"
status: accepted
tags: [design, decision]
decided: 2026-12-12
supersedes: []
from_gap: []
related: [design/_README, design/dec-register-of-differences, tools/laterite-ags4-xcheck, concepts/modality-register, design/dec-facade-parity]
sources: []
---

# One set of query rules in core, read by the Python and Node builders

## Context

Python's `AgsQuery` (`.at()`, `.query()`, `.filter()`, `.select()`, `.frame()`)
held its rules in the wheel's Python code: how a value is compared with a cell,
which values were not found, which groups a key reaches, which tables a query
loads and the sentences each misuse raises. Node had `.at()` and a separate
`AgsSubset` that kept its own copy of the comparison rules in TypeScript, held
equal to Python's by a test that compared two regular expressions. Node had no
single-result builder at all. Each rule therefore existed twice, written in two
languages, and drifted in small ways: Node counted `1` and `1n` as two values,
read every group before a query, and named misuse in its own words.

## Options considered

1. Keep two implementations and hold them equal with more tests.
2. Move the rules into the Rust core and have each surface call them, leaving
   only rendering and the host engine call in each surface.
3. Run the whole builder, engine included, in Rust.

## Decision

Option 2. `laterite_ags4_core::query` is the one statement of the rules. It is
engine-free and stateless: a surface hands it the builder's state and a
borrowed parse, and it answers with a SQL statement and typed parameters, the
groups that statement reaches, or a refusal. The not-found check runs over the
core's own typed cells, so a `.at()` warning needs no engine. Misuse sentences
are a `Sentence` enum beside it, rendered per syntax: Python spelling for the
wheel, JavaScript spelling for Node. Each surface renders the values it could
not find in its own idiom (`repr` in Python, a JavaScript literal in Node).

What stays in each surface: its host engine (DuckDB through Python or the Node
peer), the frame type it returns, and the reading of a caller-written base's
column types, which only the engine knows.

## Why the comparison rules exist twice

The rules for "does this value equal this cell" are written once in Rust and
once in the SQL the core emits. They cannot be one: the not-found check must
run without an engine, and the filter must run inside one, over columns the
engine has typed. The two are held together by a gate rather than by a shared
function. The xcheck `query` op runs each value through both, and its
`found_iff_selected` invariant fails a case where a value the check calls found
is not selected by the filter, or the reverse. A case that names that invariant
covers text, number and date-time keys on both surfaces.

Option 3 was declined because the engine is the host's: the wheel and the Node
package each drive their own DuckDB and return that host's frames.

## Consequences

- A new comparison rule is written in `query.rs` twice (the Rust check and the
  SQL), and a case under the `query` op with `found_iff_selected` proves they
  agree.
- Node gains `query()`, `filter()`, `select()`, `frame()`, `pipe()` and
  `register()`; `AgsSubset` is now the same type as `AgsQuery`, kept as a
  deprecated alias.
- Node counts repeated values by Python's rule and passes integers beyond 64
  bits as floats; both are Breaking for Node and recorded in the changelog.
- Differences that remain by design (Python-only terminals, Node's Arrow
  output) are rows in `surface-differences.json`.

## Related

[[dec-register-of-differences]] · [[laterite-ags4-xcheck]] ·
[[modality-register]] · [[dec-facade-parity]] ·
repo: `repo:rust-packages/laterite-ags4-core/src/query.rs`,
`repo:rust-packages/laterite-py/src/query_fns.rs`,
`repo:rust-packages/laterite-node/src/query_fns.rs`,
`repo:rust-packages/laterite-node/ts/query.ts`,
`repo:rust-packages/laterite-ags4-xcheck/cases/query.json`
