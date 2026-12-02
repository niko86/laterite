---
type: decision
title: "Validator finding UX: rule-aware highlighting + an Apply-Fixes tab (roadmap)"
status: proposed
tags: [design, decision, roadmap]
decided: 2026-05-30
supersedes: []
from_gap: []
related: [validator-site, tech-stack-wasm, pyo3-boundary, crate-map, laterite-cli, parity-model, dec-rust-drives-python, O-62, O-64, design/_README]
sources: []
---

# Validator finding UX: rule-aware highlighting + an Apply-Fixes tab

Continuation of [[validator-site]] (the client-side wasm validator, Phases
0–3). Two workstreams that evolve how validation findings are **shown**
and **acted on**, planned in stages with decisions surfaced to the user
and recorded here.

> [!note] Status legend
> ✅ done · 🚧 in progress · ⏳ next · ❓ awaiting user decision

## Why

Today a finding renders the whole **hit line** highlighted (see
`repo:web/src/components/validate/FindingsView.tsx`). Two gaps observed
on-device:
1. the row highlight stops at the visible width, not the full scrolled
   line (a rendering bug — see Workstream A / quick fix);
2. the **specific offending element** isn't pinpointed — e.g. Rule 9
   flags heading `LOCA_ID` / `SAMP_TOP` but only the line is lit, not the
   token. Users can't see *what* in the line is wrong.

And there is no way to **apply** the fixes the validator implies.

## Design principles (load-bearing — set by the user)

1. **Location metadata is an engine concern, emitted once, consumed
   everywhere.** The "what is wrong and *where*" (offending heading,
   field/column index, char span) belongs in the **Rust `laterite-ags4-validator`
   finding model**, not the web layer — so the *same* data drives the
   `lat` CLI JSON, the `laterite` Python wheel, the `laterite-ags4-wasm`
   browser app, and any future report/PDF renderer. The web is one
   consumer. See [[pyo3-boundary]] / [[crate-map]] / [[dec-rust-drives-python]].
2. **Two-level, non-obscuring highlight.** A soft, full-width **row**
   highlight gives context ("the tool flagged this line"); a stronger
   **token** highlight pinpoints the offending element on top — the row
   must not obscure the token.
3. **Column-aligned rendering where it helps.** AGS rows are positional
   CSV (`GROUP`/`HEADING`/`UNIT`/`TYPE`/`DATA`); misaligned fields are
   hard to eyeball, so an aligned render mode is in scope where a rule's
   issue is about a column position.

```mermaid
flowchart LR
  rules[laterite-ags4-validator rules] --> fm["finding model<br/>+ location metadata"]
  fm --> cli[lat JSON]
  fm --> py[laterite PyO3]
  fm --> wasm[laterite-ags4-wasm]
  fm --> pdf([future: PDF/report])
  wasm --> web[web FindingsView<br/>row + token highlight]
  fm --> fix["Apply-Fixes engine<br/>(fixable findings)"]
  fix --> web
```

## Workstream A — rule-aware finding display & highlighting

| stage | what | status |
|---|---|---|
| A0 | Scaffold this roadmap | ✅ |
| A1 | **Doc pair:** (i) finding data-model across Rust→CLI/PyO3/wasm + what location data to add as engine-level; (ii) per-rule "what to highlight" matrix + where column-alignment helps | ✅ |
| A2 | Synthesise → **user decisions** (engine payload + char-span + serde + severity + alignment + per-rule strategy) — see Decisions below | ✅ |
| A3 | **Architect pair:** implementation plan (engine+bindings / web rendering) — see Build plan below | ✅ |
| A4 | Implement + deploy, slice by slice (P0–P4) | ✅ |

The **row-highlight-width** bug (gap 1) is batched here (A4); the user
wants it fixed *with* token highlighting so the layered highlight is
designed coherently (row context must not obscure the token).

_Per-rule highlighting matrix → filled from the A1 doc pair._

## Workstream B — "Apply Fixes" third tab

| stage | what | status |
|---|---|---|
| B1 | **Doc pair:** which rules are auto-fixable vs not; the fix per rule; determinism/ambiguity/safety; engine location (Rust shared vs JS); python-ags4 autofix prior art | ✅ |
| B2 | Synthesise → **user decisions** (which fixes, engine location, UX for ambiguous fixes) | ✅ |
| B3 | **Architect pair:** tab plan (list fixable → preview diff → apply → re-validate → export; engine; integration) | ✅ |
| B4 | Implement + deploy | ✅ shipped (PR #13) |

**B2 decisions (locked 2026-05-31):** engine in **Rust**; **full safe fix set**;
UX **preview-diff then apply**. (All three the B1-recommended path.)

**B3 architecture (locked 2026-05-31):**
- **Separate wasm exports `compute_fixes` / `apply_fixes`** — NOT a `fix`
  field on `Finding`. This keeps `Finding`/`ValidationReport` JSON
  byte-identical, so the parity oracle (`laterite-ags4-parity`,
  `line_only_finding_serializes_minimally`) cannot regress. Fixes are
  computed on demand (only when the user opens the Fixes panel), not on the
  hot `validate` path.
- **Fix model** (`rust-packages/laterite-ags4-validator/src/fixes.rs`, new):
  `Fix { kind, label, rule, line, edits: Vec<SpanEdit> }`; `SpanEdit {
  line, start, end, replacement, expected }` with `expected` as an
  abort-guard (refuse the edit if the current span text ≠ expected →
  protects against a stale finding after an earlier edit shifted offsets).
  Char offsets share the `parse::field_span` / `Location.char_span` space.
- **Two apply layers:** in-line char-span edits (Rule 6/7/8/11a/11b) use
  `SpanEdit`; **byte-level** fixes (Rule 2a CRLF, Rule 1 BOM) carry
  `edits: []` and are handled by a whole-file byte transform — because
  `RawLine.text` already has the terminator/BOM stripped, so they can't be
  expressed as in-line char spans.
- **Apply algorithm:** in-line edits first, grouped by line, **right-to-left**
  (descending `start`) so offsets stay valid; `expected` guard skips a stale
  edit; overlapping spans on one line → apply first, defer rest to the next
  validate→compute pass; then byte-level CRLF/BOM; re-encode to UTF-8 (apply
  always emits UTF-8 — also normalises a cp1252 input, Rule-1-friendly).
  `apply_fixes` returns **new bytes only**; the web loop re-runs the existing
  `validate` + a fresh `compute_fixes` reactively (bounded iteration cap).
- **B1 mismatch caught:** no `convert_to_text` exists in Rust. Rule 8
  reformat reuses the validator's own `typed_values::format_nsf` (+ new
  sibling `format_ndp`/`format_nsci`) rather than pulling in `laterite-ags4-types`
  (`ags4_str` needs a typed `Value` and lives in a crate the validator
  doesn't depend on) — keeps the lean dep-graph.
- **Conditional-safe flags** (surface in the UI): Rule 7 `X`→`X_1` may then
  trip Rule 9 (unknown heading) if `X` was a dictionary KEY; Rule 8 only
  reformats values that parse as `f64`, never non-numeric cells.

**B4 commit sequence:** (1) Rust fix model + `compute`/`apply` + per-fix unit
tests [host-only, no wasm]; (2) wasm `compute_fixes`/`apply_fixes` exports;
(3) wasm rebuild (the heavy/fragile step — `rm -rf target/*/incremental`
first, reuse workspace target dir per the disk caveat); (4) TS bindings +
export `highlightSpan`; (5) `FixesPanel.tsx` + ValidatePane wiring.

**B4 shipped (2026-05-31, PR #13).** Built as planned; `FixesPanel` placed
as an in-pane Findings/Apply-Fixes sub-toggle (shares the
`bytes`/`encoding`/`dictVersion`/`text` signals). 145 Rust tests green
(101 validator + 30 regression + 14 fixes); the
`line_only_finding_serializes_minimally` oracle guard stayed green,
confirming the separate-export design protected byte-faithful JSON.
**Two CI-toolchain gaps surfaced post-open and are worth remembering**
(both invisible to a local repro on an older toolchain):
- `cargo fmt --all --check` is a hard CI gate — the fix engine landed
  unformatted. Always `cargo fmt` before pushing a new Rust file.
- CI's `dtolnay/rust-toolchain@stable` tracks the *latest* stable
  (1.96.0 at ship), which carries clippy lints a pinned-older local
  toolchain (1.94.1 here) won't emit — `clippy::unnecessary_sort_by`
  fired only on CI. When a clippy `-D warnings` failure can't be
  reproduced locally, `rustup update stable` to match the runner before
  assuming it's spurious. (See `concepts/ci-and-runners.md` in the
  private dev notes, outside this repo.)

Sequenced **after A**: A's deep rule survey + finding/location model is
the foundation a fix engine builds on.

### B5 — Fix-tab severity transparency (web-only, 2026-06-06)

Owner hit the seam left by the deliberate **no-severity-on-`Fix`** decision
(B3): on a BOM file the validator emits a Rule 1 finding (the fixable, error
one) **plus** a sibling `FYI (Related to Rule 1)` advisory
(`repo:rust-packages/laterite-ags4-validator/src/rules/line_format.rs` `has_bom` block),
so the single safe fix ("strip the BOM") also clears an FYI. Since Validate
hides FYI by default, a fix appeared to touch something the list wasn't showing
— "shows one item, fixes FYI items."

Key realisation that shaped the fix: **no safe fix is *purely* FYI-targeted**
(every v1 safe fix — Rule 2a/6/7/8/11a/b + the Rule 1 BOM — resolves an
error/warning finding; the only FYI-only Rule 1 fix, typographic→ASCII
substitution, is already RISKY/opt-in). So an "exclude FYI from Fix-all-safe"
toggle would gate nothing — dead UI. The honest fix is **transparency, not
exclusion**, kept entirely in the web layer (the Rust `Fix` model stays
severity-free, protecting the parity oracle):
- `FixPane` runs a parallel `validate(…, includeFyi:true)` purely to **map each
  fix → the severity of the finding it resolves** (join on rule + line;
  most-severe wins on a tie, so a fix is only "FYI" when unambiguously so).
- Each fix card gets a **severity badge** (`FixesPanel` `severityOf` prop).
- A one-line **explainer** appears when a safe fix also touches an FYI advisory:
  fixing changes the *file*; the Validate severity filter only narrows the
  *list*, it doesn't gate fixing.
Behaviour of fix-all-safe / fix-until-clean is unchanged. e2e `fix-severity.spec`
(BOM fixture `bom_only.ags`) guards the badge + explainer.

#### B5a — the label a nobody-looked report cannot carry (2026-08-18, #412)

B5's join answers from a report, and B5 left it answering even when there is no
report. `workerChannel`'s `retire()` rejects only the **pending** op
(`repo:web/src/lib/workerChannel.ts`), so a `computeFixes` that already replied
survives the worker that dies under the labelling `validate`: real fixes, no
report, every badge falling to the join's `?? "warning"`. Error-backed and
FYI-backed fixes then read alike, and the FYI explainer above suppresses itself
— `touchesFyi()` needs the report the pane no longer has.

The cure is to stop letting one return value mean two absences. `buildSevIndex`
returns `undefined` for **no report**; a report that merely doesn't raise a given
rule still yields the `"warning"` default, so the benign gap is not repainted.
(That last clause is **superseded by B5b below** — the gap turned out not to be
benign, or reachable, and the default is gone.)
`fixSeverity` is therefore `Severity | undefined`, and `FixesPanel` renders the
undefined case as a `muted`/`outline` **`unlabelled`** chip rather than a
confident tier.

The pane-side guard has to say `loading` as well as `error`, and that arm is the
one a reviewer caught: a Solid resource keeps its PREVIOUS value across a
refetch, so a guard reading only `.error` labels the second file you open from
the FIRST file's report — a confident badge sourced from different bytes, which
is worse than the `warning` default this record removes, not better. So
`sevReport()` answers one question — is there a report for THESE bytes — and
both readers (`sevIndex` and `touchesFyi`) take that same answer.

This is the third recorded instance of one fallback. `severityOf`
(`repo:web/src/lib/validator.ts`) carries the first: defaulting absent severity
to `"warning"` at five sites silently reclassified every error, because absent
is how the wire encodes an error. `FindingsView`'s `severityBand`
(`repo:web/src/components/validate/FindingsView.tsx`) carries the second, cured
by making the switch exhaustive so no fallback arm remains. Read the three
together: a severity default is a guess wearing a tier's clothes, and the fix is
always to make the absence representable instead.

Two things deliberately **not** done. The shared `engineFailureMessage` keeps its
"the rest of the app is unaffected" wording — true on the three panes that aren't
this one — and FixPane carries the exception itself, the same way the helper's
per-surface overrides already work. And `touchesFyi()` keeps returning `false`
silently: with no report we cannot know whether a fix touches FYI, and a banner
saying so would claim knowledge the pane hasn't got.

The badges moved onto the shared `Chip` in the same change. B5's three tints
differed only in colour, so after the status-token work (#404) findings survived
greyscale and fix badges did not — a ticket about badges failing to distinguish
severities is the right place to close that.

Unit-tested at `repo:web/src/lib/fixSeverity.test.ts` — the join lifted out of the
pane precisely so the no-report state is constructible, `web/` having no
component-test stack.

#### B5b — the arm that could only mean disagreement (2026-08-19, #430)

B5a left one default standing: a fix whose rule the labelling report never
raised still got `"warning"`. It was kept because the case read as benign — a
fixer repairing something the validator files under a different rule name. It
isn't benign; reading the two paths together, it cannot happen at all.

- Every fixer in `repo:rust-packages/laterite-ags4-validator/src/fixes.rs` is
  gated on `found.contains_key(RULE_X)` / `found.get(RULE_X)` and stamps that
  same const as the fix's `rule`. Gate key and emitted key are one constant, so
  a fix's rule is always a key of the findings the fix pass was handed.
- Both passes enter through the one door,
  `check_parsed_with_dict(…, &WorldScope::None)`, over the same bytes, encoding
  and dictionary: the browser's `compute_fixes`
  (`repo:rust-packages/laterite-ags4-wasm/src/fixes.rs`) and the labelling
  `validate` FixPane issues beside it, FYI-inclusive and uncapped.
- They differ in exactly one option, and it is the harmless direction:
  `compute_fixes_core` takes `include_warnings` from `CheckOptions::default()`
  (off), the report runs with it on.
  `repo:rust-packages/laterite-ags4-validator/src/rules/groups.rs` was the only
  rule module reading the flag when this was written; `relational.rs` (#844/#846,
  Rule 10c's orphan warning), `typed_values.rs` (#1218) and `lib.rs`'s overlay
  findings have since joined it. Still true either way: no
  rule in `FIXABLE_RULE_LABELS` sits
  behind it — warnings-on merely ADDS the `Warning (Related to Rule N)` labels,
  and the one key warnings-off can hold alone is the top-level `FYI` bucket,
  which no fixer gates on.

So the arm returns `undefined` like its siblings. What that buys is NOT a
diagnostic — `unlabelled` is also the chip every fix wears while the labelling
`validate` is still in flight, which is the common case on every file, so the
badge alone can never tell you the engines disagreed. It buys the same thing
`severityOf` bought: a fabricated tier reads exactly like a real one, and a
missing label doesn't. The join also leans on the report being **uncapped** —
`maxFindingsPerRule` can serialise a rule with a true `total` and zero items, and an
empty group puts nothing in the index — which is why FixPane passes
`maxFindingsPerRule: null` and why capping that second pass for performance would
reintroduce the arm rather than merely slim the payload. Checked
empirically as well as structurally — a throwaway fix-vs-report differential
over the private corpus, the repo's own fixtures, and synthetic files for the
fixers neither exercises, reaching every fixable rule and every `FixKind` with
no counterexample (run and results on #430, kept out of the tree).

The pane guards the REPORT resource on `loading` and not the fixes one, so the
mirror-image staleness — this file's report labelling the previous file's fixes —
is prevented by ordering rather than by a guard: both ops go to the same worker
in declaration order and `computeFixes` replies synchronously in
`repo:web/src/lib/engineDispatch.ts`, ahead of the `validate` queued behind it.
Checked, not fixed: a guard there would blank labels on every refetch to buy
nothing the queue isn't already buying.

## Decisions — Workstream A (locked 2026-05-30)

From the A1 (data-model) + A2 (rule matrix) doc pair → user decisions:

- **Engine finding payload:** add a `Default`-valued `Location { target,
  field_index, heading, data_row, char_span }` **and** a structured
  `Severity { Error, Warning, Fyi }` to `Finding`
  (`repo:rust-packages/laterite-ags4-validator/src/findings.rs`). **char_span is
  IN** (needs a span-aware line tokenizer / on-demand `field_span` helper,
  since `split_ags_line` discards offsets today) — so Rules 1/6
  (bad code point / embedded CR) can pinpoint the character, not just the
  field. Rules already hold the column index at detection time; migrate
  them to populate `Location` incrementally (un-migrated rules stay
  `target: Line`).
- **serde on the engine:** **add `serde` (derive feature) unconditionally**
  and `#[derive(Serialize)]` the finding types — NOT feature-gated. serde
  is lean by every metric that the engine's guarantee actually protects
  (wasm-safe, net-zero new wasm weight since the bindings already link
  serde, compile-time-only derive); strict avoidance only triplicates the
  CLI/PyO3/wasm serializers and invites drift as the schema grows. Keep
  `serde_json` OUT of the engine (bindings own serialization). Update the
  dep-contract comment to record serde as a deliberate lean inclusion.
- **Output compat:** new fields omitted when unset → CLI/PyO3 JSON stays
  byte-identical for line-only findings; python-ags4 count-parity oracle
  untouched. See [[parity-model]].
- **Per-rule highlight strategy:** adopt the A2 matrix (token-precise /
  multi-token KEY·REQ / row+aligned / rule-level), with the row+token
  coexistence model (soft full-width row band; drop the blanket
  `text-amber-300` foreground recolor so the token reads as foreground).
- **Column-aligned render mode:** **build it as a toggle** (raw ↔ aligned)
  for the rules where alignment is the diagnostic (7-order, 4-count,
  8-cell, 10b-empty).
- The **row-highlight-width** fix is part of A4 (full-width band).

## Build plan (A3) — engine ⇄ web, interleaved, slice-first

**Reconciled contract** (the two cross-architect items):
- **`field_index` is tag-stripped** (= the `ci` the rules already hold;
  `headings[ci]`). Raw-line field 0 is the `DATA`/`HEADING` tag, so the
  web wraps raw field `field_index + 1` (document the +1 once).
  `char_span`, when present, is absolute raw-line offsets and supersedes
  `field_index`.
- **`char_span` = char offsets (not byte), content-only (inside the
  quotes), half-open**, computed lazily in wasm via a
  `field_span(line, idx)` helper. JS slices UTF-16; for all valid AGS
  (BMP) content `char` == UTF-16 unit so they match — the only divergence
  is astral-plane chars, which Rule 1 flags as invalid anyway.

**Guarantees:** parity can't drift (the oracle `repo:rust-packages/laterite-ags4-parity/src/verdict.rs`
compares rule-label *presence* only); JSON stays byte-identical when
fields unset (`skip_serializing_if` + `line,group,desc`-first order,
golden-tested); serde is derive-only, no `serde_json` in the engine,
wasm32-green (P0 adds a `cargo build --target wasm32-unknown-unknown`
check).

| phase | engine | web | ships | status |
|---|---|---|---|---|
| **P0** | `Location`/`Severity`/`Target` on `Finding` + serde derive + `add_at`; Cargo note | extend `FindingDto` TS optionals | nothing (additive, behaviour-neutral) | ✅ PR #8 |
| **P1** | migrate **Rule 9** (`field_index`+`heading`) → wasm DTO | `agsline.ts` splitter + token-wrap + **row-band full-width fix** + **severity bands** | **first slice: Rule 9 token highlight live** | ✅ PR #8 |
| **P2** | token-index rules (8, 11c, 19/19a/b, 20-data) + multi-token KEY/REQ (7, 10a/b/c); FYI sites → `Severity::Fyi` | inner-value highlight (graceful-degrades) | breadth of cell/heading highlighting | ✅ PR #10 |
| **P3** | `field_span` helper + Rules 1/6 char spans; wasm injects `char_span` | char_span sub-field slicing | char-precise highlighting | ✅ PR #10 |
| **P4** | collapse CLI/PyO3 hand-built JSON → `to_value(&finding)` (byte-identical for line-only; CLI byte-parity test green) | aligned-columns toggle (web-only group reconstruction) | dedup + aligned mode | ✅ PR #10 |

Each phase is a PR; **P0+P1 was the first deployable increment** (PR #8,
proves the path engine→wasm→web on one rule). **P2–P4 shipped together in
PR #10** (combined to avoid redundant deploys). The web fallback path
means the engine migrates rules incrementally without breaking the UI.

**Resolved in P2/P3:** the highlight-span bug (the field token had been
lighting its surrounding quotes + trailing comma, e.g. `"ERES_LAB",`) —
fixed by highlighting only the field's **inner value** via
`agsline.ts` `valueStart/valueEnd`; `char_span` (Rules 1/6, or the
wasm-computed field span) supersedes when present. **Resolved in P4:** a
wasm perf nit (per-finding linear raw-line lookup → one-time `HashMap`).

**Known limitation:** in aligned-columns mode, `char_span` (which indexes
the raw line) doesn't survive padding, so the highlight falls back to the
field's inner value within its padded cell — still precise at field
granularity. Acceptable; revisit only if sub-field aligned highlighting
is requested.

## Workstream C — findings-list navigation (collapse + filtering)

Added 2026-05-31 (user-requested, after on-device feedback on finding
volume). Folds into `FindingsView` — not a separate engine concern.

| stage | what | status |
|---|---|---|
| C1 | Doc scope: render-volume risk + pagination/filtering options | ✅ |
| C2 | Implement: collapse + lazy-render + full filter bar | ✅ this PR |

- **The real cliff was eager render**, not list length: every `<details>`
  was hard-`open` and every `FindingRow` rendered up-front (+ per-finding
  aligned re-tokenisation). Fix: controllable `<details>` with the inner
  `<For>` gated behind open-state (`<Show>`), so a collapsed group mounts
  zero rows. Groups with >20 findings default collapsed; expand/collapse-all.
- **Full filter bar** (new `FilterBar.tsx`, absorbed the old `Legend`):
  rule toggles (+ jump, all/none), severity chips, group chips, debounced
  free-text over desc/heading, live "showing N of M". Filtering is a pure
  `filteredReport` memo in `ValidatePane` (rule mute → per-item
  severity/group/text → drop empty groups).
- **FYI unified into the severity filter:** wasm now always emits FYI
  (`validate(..., includeFyi: true)` always); the old `includeFyi` toggle
  is gone, fyi chip defaults off (preserves the prior default view).
- Deferred: within-rule virtualization (only if one rule routinely >500
  findings); per-block aligned memo (moot now collapsed groups don't
  tokenize). The aligned-mode DATA-row **windowing** fix (header rows +
  bounded data window + "N more" marker) shipped alongside.

## Workstream B — B1 doc-pair findings (recommendations; await B2 ratification)

The B1 doc pair (fixability survey + fix-engine architecture) reported:

- **Engine in Rust, in `laterite-ags4-validator` beside `findings`** (recommended),
  surfaced via wasm/CLI/PyO3 — one fix model, every consumer, mirroring
  findings. Reject JS-only. Parity oracle + byte-faithful JSON untouched
  (a `fix: Option<Fix>` field that `skip_serializing_if` at default).
- **Mechanism: targeted raw-line span edits** keyed on `Location`/`char_span`
  (uses `parse::field_span` + `RawLine.had_crlf`) — NOT a parse→serialize
  round-trip (which would reformat untouched data, breaking byte-faithfulness).
  Reserve round-trips for rare structural fixes (defer past v1).
- **Loop:** list `fix != null` → preview diff (reuse `highlightSpan`) →
  apply (wasm) → **re-validate** (existing `validate`) → export; client-side.
  Apply edits right-to-left per line; overlapping spans defer to the next
  re-validate pass; cap iterations. `Fix` carries `kind`, `label`, `edits`
  (each with an `expected` abort-guard), `safe_default`, and `options` for
  the ambiguous class.
- **v1 safe fix set** (deterministic, low-risk, ranked): Rule 2a (normalise
  CRLF), Rule 1 (strip BOM), Rule 8 (reformat numeric to declared
  nDP/nSCI/nSF — prior art in `compat.convert_to_text`), Rule 7-dup
  (`X→X_1`), Rule 6 (strip embedded CR), Rule 11a/b (insert spec-default
  `TRAN_DLIM`/`TRAN_RCON`). **Engine caveat:** column-affecting fixes
  (7-order, 9-delete) MUST move the whole column across all rows in lockstep
  or they corrupt the file.
- **Forks for the user (B2):** engine location (Rust vs JS); apply-all scope
  for ambiguous fixes; the ambiguous classes (Rule 9 rename/delete/DICT,
  Rule 5 quoting, Rule 8 rounding) — all deferred past v1 until the
  options-in-model UX is settled.

## Date repairs are judged by the column (#1241)

Every fix above answers one finding. The date repairs do not: a Rule 8 date
error is per value, and whether a rewrite is mechanical, a guess or a person's
call is a fact about the **column**. So `compute_fixes` reads each `DT` column
through `date_columns` in
`repo:rust-packages/laterite-ags4-validator/src/rules/date_columns.rs`, the same
reading the per-column Rule 8 note uses ([[O-62]]), and offers:

- **one fix for the whole column**, all or nothing, when every non-blank value
  shares one other form: `safe` when each value reads with certainty, `risky`
  (reading each day-first) when any does not;
- **one `risky` fix for a month-first column**, reading each value
  month-first, when every value's second number is above 12 so none could be
  day-first; a column that looks month-first with even one value that could
  be day-first gets nothing at either tier (#1342). No value is read
  month-first on its own;
- **one `risky` fix per readable odd value** for any other column, and nothing
  safe. One value is never used as evidence for another;
- **nothing** for a value that is no real date, or where the rewrite would lose
  something.

The declared UNIT is the reference whatever format it names. `on_date_mismatch`
(`"values"` default, `"unit"`) on `fix()` turns it round: `"unit"` offers a
`risky` `rewrite_datetime_unit` fix that changes the UNIT cell to declare a
uniform column's values and lists the new unit in the `UNIT` group, and offers
no value rewrite. That fix is the first whose edit adds a line (a replacement
starting with a line break, at the end of the `UNIT` group's last line), so a
preview that assumes one edit stays on one line must not.

## A fix that adds a column (#1243)

The `TRAN` defaults repair ([[O-64]]) is the first fix that adds a column, and
it keeps the engine caveat above: one zero-width edit per `TRAN` line (HEADING,
UNIT, TYPE, every DATA row) inserts the new fields at the same index, the
dictionary position, so the columns move in lockstep. It answers no finding of
its own column: an absent `TRAN_DLIM` / `TRAN_RCON` raises nothing ([[O-23]]),
so it hangs off the Rule 16 finding it clears and carries that rule, with the
existing `insert_tran_rcon` kind. It refuses a `TRAN` line that is not quoted
throughout or not exactly as wide as its HEADING, rather than guess where the
field belongs.

## Related

[[validator-site]] · [[tech-stack-wasm]] · [[pyo3-boundary]] · [[crate-map]] · [[laterite-cli]] · [[parity-model]] · [[dec-rust-drives-python]] · [[O-62]] · [[O-64]]
