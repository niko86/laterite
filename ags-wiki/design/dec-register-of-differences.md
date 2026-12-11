---
type: decision
title: "Surfaces agree by default; one register records each accepted difference"
status: accepted
tags: [design, decision]
decided: 2026-12-11
supersedes: []
from_gap: []
related: [design/_README, tools/laterite-ags4-xcheck, concepts/surface-census, concepts/modality-register, design/dec-launcher-contract, design/dec-facade-parity]
sources: []
---

# Surfaces agree by default; one register records each accepted difference

## Context

One engine ships through the Python wheel, the Node package, the Rust crate,
the browser build and three `lat` launchers. Before #1440 the differences
between them that were accepted lived in three places, each read by a different
gate or by none:

- the xcheck value allow-list (`xcheck-allow.json`), read by the comparator,
  with a known-bug budget;
- the census's own `divergences` list in `surface-census.json`, read by
  `gen_census.py --check`;
- a hand-written docs page, `surface-differences.md`, read by no gate, so a
  difference could be fixed and stay on the page, or appear and never reach it.

A gate that holds half the differences reports green over the other half. And a
page nobody checks drifts, which is the one shape in this repo that has drifted
every time it was tried (see `repo:web/docs-site/docs/reference/divergences.md`,
rendered from the O-N canon for the same reason).

## Options considered

1. **A behaviour table**: one row per behaviour per surface, agreement included.
   Complete, but almost every row would restate "the same as the others", and
   the rows a reader needs would be lost among them.
2. **Extend `modality.json`.** It already has a row per capability and surface.
   But its cells say whether a surface *offers* a door at all; a difference in
   what an offered door *does* is another axis, and folding it in would make one
   file answer two questions.
3. **A register of differences** (chosen): surfaces agree by default, and the
   gates that compare them hold that. A row exists only where they differ.

## Decision

`repo:surface-differences.json` is the register. It took in the allow-list (with
its `known_bug_budget` ratchet) and the census divergences, and the hand-written
page's entries became its rows. A row names:

- `held_by`: the gate that reproduces the difference (`xcheck`, `census`), or
  `none` for a difference no gate reproduces yet;
- `case`: the case in that gate (an xcheck case id; `<table>:<key>` for the
  census);
- `outcomes`: each differing surface's outcome, the full observation an xcheck
  leg reports, or the census's detail line;
- `verdict`: `by-design`, or `known-bug` naming its `issue`;
- `user_facing`, optional: a section, a title and a body for the docs page.

Each gate reads its own rows and fails both ways: on a difference with no row,
and on a row whose difference is gone. `repo:tools/gen_surface_differences.py`
holds what no single gate can: the row schema over closed sets, the known-bug
budget, that an xcheck row names a case that exists, and the page,
`repo:web/docs-site/docs/reference/surface-differences.md`, rendered from the
rows with a `user_facing` block. Its `--check` runs in `repo-gates`, on every
pull request.

### How a row's relevance is decided

Three questions, in order, each answered on the row and never derived:

1. **Is it a difference at all?** Only if a gate comparing two surfaces would
   see it. A surface that does not offer a door has a gap, which belongs to
   `modality.json`; a register row is for an offered door that behaves
   differently.
2. **Is it accepted?** `by-design` when the difference is the decision (a host's
   idiom, a client library's behaviour the surface does not own); `known-bug`
   when it is a defect we mean to fix, with the issue that will. Known bugs
   count against the budget, which only rises by a reviewed edit.
3. **Does a reader need it?** A row gets a `user_facing` block when a user would
   see the difference and could act on it: an example and what to do instead.
   A difference between two internal paths (the Excel round trip's 3SF
   formatting, pinned for the cross-path equivalence check) stays off the page.

Relevance ends with the difference: when a gate stops seeing it, the row fails
as stale and is deleted, and the page loses the entry with it.

## Why

One place means one answer to "do the surfaces differ here?", and a row that is
checked both ways cannot outlive its difference or go missing for a new one.
Keeping agreement implicit keeps the register short enough to read, and the
page is then only the user-facing subset of a list that is already true.

The cost is the rows with `held_by: none`, the page entries no gate reproduces
yet. They are counted on every run of the generator rather than hidden, so the
gap stays visible until a case holds each one.

## Consequences

- A new feature enters the behaviour table by a `modality.json` capability row,
  an xcheck op with cases on every leg that offers it, and a register row for
  each accepted difference.
- A gate that comes to reproduce a difference adds its name to `held_by`'s
  closed set and reads its rows the way the comparator and the census do.
- The docs page is generated; editing it by hand fails `repo-gates`.

## Related

[[laterite-ags4-xcheck]] · [[surface-census]] · [[modality-register]] ·
[[dec-launcher-contract]] · [[dec-facade-parity]] ·
repo: `repo:surface-differences.json`, `repo:tools/gen_surface_differences.py`,
`repo:tools/xcheck/leg_plan.py`, `repo:rust-packages/laterite-ags4-xcheck/src/bin/xcheck.rs`,
`repo:tools/gen_census.py`
