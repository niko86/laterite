---
type: decision
title: "AGS4 merge semantics: union, argument-order authority, KEY-based identity"
status: accepted
tags: [design, decision, architecture, merge]
decided: "2026-07-12"
supersedes: []
from_gap: []
related: [crate-map, laterite-ags4-reference, laterite-ags4-types, rule-08-typed-values, rule-17-type-group, rule-16-abbr-group, dec-duckdb-extension, O-58, O-59]
sources: []
---

# AGS4 merge semantics: union, argument-order authority, KEY-based identity

## Context

Real geotechnical delivery is incremental: a site investigation issues one
AGS4 file per round (a batch of boreholes, a lab-results supplement, a
re-survey), each carrying only what that round captured. Reconciling N such
deliveries into one file — cross-referencing rows, resolving conflicting
values, tracking what changed — was previously a manual (spreadsheet) task.
`laterite-ags4-merge` (new crate, `repo:rust-packages/laterite-ags4-merge`)
is a wasm-safe leaf that automates it: `merge_parsed(files: &[ParsedFile],
opts: &MergeOpts) -> Result<MergeResult, MergeError>`
(`repo:rust-packages/laterite-ags4-merge/src/lib.rs`).

It reuses the shipped primitives rather than reinventing them: the shared
parse leaf (`laterite-ags4-parse`) for tokenising, the reference leaf
(`laterite-ags4-reference`) for the dictionary + the row-identity keychain,
`laterite-ags4-types::parse_value` for type-aware cell comparison, and
`laterite-ags4-emit` for byte-faithful output. Landed alongside a **row-
identity consolidation**: `keychain` (with its `key_heading_names` — the one
definition of "what KEY headings identify a row") moved from
`laterite-ags4-core` into `laterite-ags4-reference`
(`repo:rust-packages/laterite-ags4-reference/src/keychain.rs`, re-exported
unchanged at `laterite-ags4-core::keychain` for existing consumers), so merge
and `laterite-ags4-diff` — the two things that need to match rows across
files — share one derivation instead of each re-deriving it.

Several semantic questions have no single obviously-correct answer for AGS4
specifically (no per-row timestamp, `KEY` headings are the only declared row
identity, groups nest hierarchically); this decision records the answers
chosen and why.

## Options considered

1. **Intersection semantics** (only rows present in every file survive).
   Rejected: silently drops legitimate single-file data — a producer who
   sent one supplementary group in only one delivery would lose it.
2. **Union semantics, later-file-wins on conflict** (chosen).
3. **Timestamp-based recency** (trust an explicit revision date per row).
   Rejected: AGS4 carries no per-row timestamp; the closest proxy,
   `TRAN_DATE`, is file-level only — a per-row precedence rule would be
   fabricating precision the format doesn't have.
4. **A delete/supersede primitive** (a row can explicitly retract an earlier
   one). Deferred: no such primitive exists in AGS4 groups today, and adding
   one would be a own schema extension, not a projection of the spec.

## Decision

**Union, never intersection.** A row or group absent from a later file reads
as *silence*, not deletion — a producer simply expressed no opinion on it
that round. Merge only ever *adds* to the accumulated state.

**Argument order is authority; `TRAN_DATE` only cross-checks.** Callers
supply files in delivery order; when two files carry the same KEY with
different content, the later argument wins. If a later file's `TRAN_DATE`
predates an earlier one's, that's *warned* (`recency_contradiction`), never
blocking — `TRAN_ISNO`/`TRAN_STAT` are free text (AGS type `X`), only
`TRAN_DATE` (`DT`) is machine-orderable, and even that is file-level, blind
to a per-row regression inside an overall-newer file.

**Rows are identified by dictionary KEY headings — the ONE shared
definition.** `keychain::key_heading_names_in(&Dictionary, code)`, filtered to
the KEY headings actually present in a group's union schema (a child missing
an ancestor KEY, e.g. `LOCA` without `PROJ_ID`, keys on what it has). Under a
bundled edition it is the union registry's `key_heading_names`; a custom
dictionary (`merge_parsed_in`, every surface's `--dict` / `dictionary`)
answers for the groups it defines or redefines (#1305). A keyless group
(custom or passthrough, with no custom dictionary keying it) falls back to
whole-union-tuple identity — it dedups only rows identical across every
column, so it never merges distinct rows and never loses data, but a
same-content re-send collapses.

**A KEY every input types as a number is matched by value (#1317, owner
decision 2026-11-30).** Which headings identify a row is the shared definition
above; how their cells compare is merge's own. A KEY heading that every input
carrying it declares `nDP`, `nSF`, `nSCI` or `U` is matched on its exact
decimal value (`laterite_ags4_emit::numeric_key_value`), so `1.5` under `1DP`
and `1.50` under `2DP` are one record, as non-KEY cells already compare. The
types and the comparison are the ones `row_order = key` sorts by
(`is_numeric_key_type`), so the sort never ties two rows merge kept apart.
Rules, each held by `rust-packages/laterite-ags4-merge/tests/numeric_key.rs`:

- **Conservative on type.** One input typing the column otherwise (`X`, `ID`,
  `MC`, …) or leaving its TYPE blank keeps the whole column exact text: that
  producer did not say its KEYs are numbers. Under `coerce`, a column one input
  declared `X` is therefore still matched as text, though it is padded.
- **Exact, never through a float.** Two different numbers stay two records
  however close (`0.1` and `0.10000000000000000001`). A value in the column
  that is not a number is matched as text.
- **The later input's form is written.** The KEY cell takes the last input's
  bytes like every other cell (argument order, and written as given, #1302);
  under `promote` the pad then applies as before. The KEY cell is never itself
  a revision; a differing non-KEY cell is one revision, as for a text KEY.
- **The same inside one input.** `1.5` and `1.50` twice in one file are one KEY,
  warned as `duplicate_key_in_file`, later row wins, as an exact repeat already
  was. Rule 10a compares the text, so such a file can pass Rule 10a; one of the
  two spellings fails Rule 8 under any fixed-form TYPE.

`laterite-ags4-diff` pairs rows by the same rule since #1331 (owner decision
2026-12-01): a KEY both files declare a number type is paired on its value, so
the pair above is one row there too. The rule now lives in
`laterite-ags4-types` (`is_numeric_key_type`, `numeric_key_value`,
`ExactDecimal`), which emit re-exports under its old names, so diff shares it
without depending on emit and through it the validator. Diff then compares the
paired row cell by cell, the KEY cell included, as it compares any cell: a
respelled KEY is no change under `nDP`, `nSF` or `nSCI`, and a changed cell
under `U`, which diff compares as text everywhere.

The `recode` KEY collision guard compares by the same rule since #1332 (owner
decision 2026-12-01). It compared text, so a code rewrite that left `1.5` and
`1.50` as the only difference between two rows reported no collision, and
reconciliation then folded them into one. It reads the TYPEs from the inputs
it already receives, so under `merge` every input decides and under `fix` the
file's own TYPE row does. In `fix` the fold is real too: the Rule 8 reformat
in the same pass writes `1.5` as `1.50` under `2DP`, so the two rows left with
one KEY. Both now refuse it as a collision: merge with `KeyCollision`, `fix`
by skipping the set.

Not shared, and unchanged: the content-addressed `_id` hashes the KEY's
trimmed bytes by design
(`repo:rust-packages/laterite-ags4-reference/src/keychain.rs`), and the
validator's Rules 10a and 10c compare text. A child row elsewhere that repeats
the parent KEY in the form that did not survive no longer matches it as text,
which Rule 10c reports on the merged file.

**A custom dictionary is the dictionary for the whole merge (#1305).**
`merge_parsed_in` takes the `Dictionary` that `merge_parsed` builds from
`opts.edition`, and everything merge asks a dictionary reads it: row identity,
the KEY `round` refuses to touch, the KEY collision guard of a code rewrite, a
revised parent's children, the standard ABBR spellings, and, through
`emit_ags4_keeping_in`, the column order, a stamped TRAN's UNIT/TYPE, the
`row_order = key` keys, the rows `dict_rows = prune` counts as restating it,
and the findings an `AutoFix` / `Strict` write judges by. Its edition stands in
for `opts.edition`, so a merge-TRAN's `TRAN_AGS` names it.

**TYPE conflict handling — a ladder with no hidden fallback (#1276).**
`on_type_clash` is a typed choice, `TypeClashMode::{Error, Promote, Coerce,
Widen, Round}` (`repo:rust-packages/laterite-ags4-merge/src/lib.rs`),
single-sourced via `TypeClashMode::ALL` + its `FromStr`: the CLI's clap
`PossibleValuesParser` is *projected* from `ALL`, and Python/Node/wasm all
parse the caller's string through the same `FromStr`, so no surface can drift
on the token names or the rejection message. (It replaced a two-state
`lenient: bool` in laterite-dev#500, before `merge` had shipped a release.)

Types sit on three levels: the fixed-form numbers (`nDP`, `nSF`, `nSCI`), then
`U` (any finite number), then `X` (anything). Each value tries harder than the
one before to keep the column a number:

| Clash | `error` | `promote` | `coerce` | `widen` | `round` |
| --- | --- | --- | --- | --- | --- |
| `2DP` + `1DP` | stops | `2DP`, zeros added | `2DP`, zeros added | `U` | `1DP`, rounded |
| `2DP` + `3SF` / `2SCI` | stops | stops | stops | `U` | stops |
| `2DP` + `U` | stops | stops | stops | `U` | stops |
| `2DP` + `X`, every value a number | stops | stops | `2DP`, zeros added | `X` | stops |
| `2DP` + `X`, some value real text | stops | stops | `2DP`; text kept as written, warned | `X` | stops |
| `U` + `X` | stops | stops | `U`, nothing rewritten | `X` | stops |
| a number type + a non-number type | stops | stops | stops | `X` | stops |

- `error` (default) — refuse. Reconciling two independent producers' declared
  types is high-stakes and less reversible than a single-file fixup, so any
  automatic resolution must be opted into.
- `promote` — when **every** clashing code is in the `nDP` family, join to
  **max(n)** and zero-pad the coarser files' cells (`2DP` + `5DP` → `5DP`;
  `10.00` → `10.00000`, warned as `type_promoted`). `canonical_type` maps
  `2DP`/`3SF`/`2SCI` all to the same `Decimal` bucket, too coarse to drive
  this, so the ladder keys on the AGS **code family** via
  `laterite_ags4_types::decimal_places(code) -> Option<usize>` (`nDP` only).
  Padding *decimal places* is a formatting change; padding *significant
  figures* would overstate measurement precision (`3SF` → `5SF` asserts two
  digits the instrument never resolved) — that's why `nSF`/`nSCI` never join.
- `coerce` — `promote`, and a column one file declared `X` joins the typed
  column: `X` is read as "the producer did not say". The target is what
  `promote` gives the typed files, so `2DP` + `1DP` + `X` is `2DP` and
  `2DP` + `3SF` + `X` stops. Values are zero-padded, never rounded. A value
  the pad refuses (real text, more places than the target, or a number not
  written as plain digits with an optional minus sign: `+1`, `.5`, `1e3`) is
  handed on as written and counted in one `coerce_value_kept_verbatim` warning per column;
  Rule 8 then reports it on the merged file. `U` + `X` becomes `U` with
  no cell rewritten (values that are not finite numbers are counted the same
  way). `nSF`/`nSCI` + `X` stops, for the reason `promote` never pads them.
- `widen` — always finishes, going up only as far as it must: `U` when every
  clashing code is a number type (`type_widened_to_u`), `X` otherwise. It
  rewrites no value. To `X`, two *different* non-`X` types warn as
  `type_widened`, and one non-`X` type meeting `X` warns as
  `type_absorbed_by_x` (#1249: the bytes are untouched but the file that
  declared the type stops *reading* as that type). With three or more files
  the `X` kind follows the count of distinct non-`X` codes: one is absorbed,
  two or more is a `type_widened` whose message lists the `X` as well — never
  both for one heading. `type_widened` keeps meaning "now `X`"; the `U`
  outcome has a kind of its own so a caller filtering on it does not start
  catching columns that are still numbers.
- `round` — the one lossy value. Only when every clashing code is `nDP`: take
  **min(n)** and round the finer files' cells half away from zero
  (`type_rounded`, whose message counts the values that lost a non-zero
  digit; a value that only dropped trailing zeros is not counted). It refuses
  a KEY heading — a rounded KEY is a different row identity — and any clash
  that is not all `nDP`. A cell from a file already at the target precision
  is not touched.

**Number types are `nDP`, `nSF`, `nSCI` and `U`, and nothing else.** `XN` and
`MC` hold numbers in practice, but Rule 8 does not hold either to a numeric
form (`repo:rust-packages/laterite-ags4-validator/src/rules/typed_values.rs`
skips both), so a clash involving one widens to `X`, and `promote`, `coerce`
and `round` stop on it.

**No fallback: `promote`, `coerce` and `round` stop instead of widening. This
reverses the rule this page recorded until #1276**, under which `promote` fell
through to `widen` for anything outside the `nDP` family and reported it as
`type_widened` or `type_absorbed_by_x`. A caller who asked for numbers was
handed text, and the only sign was a warning kind. Now a clash one of these
three will not settle is collected rather than raised at once, and when every
group has been reconciled the merge fails with one
`MergeError::TypeUnsettled` naming **every** such column and why, so the
inputs can be fixed in one pass. Nothing is written. It carries the same
`type_conflict` token and exit code as an unchosen clash on every surface.
`widen` changed in the same release: `2DP` + `1DP` used to become `X` and is
now `U`. No value turns a clash between number types into text: a caller who
wants `X` there declares the column `X` in one of the inputs, which `widen`
then absorbs.

**Promote, never demote; round is the explicit way down.** `max(n)` is the
only lossless direction — the lower precision would round (`10.00123` →
`10.00`) and destroy data — which also makes `promote`'s outcome
**independent of argument order**, deliberately unlike the KEY-conflict rule
(later argument wins). `round` goes the other way on purpose and says what it
cost.

**Three values rewrite a cell: `promote` and `coerce` by padding, `round` by
rounding.** (A requested ABBR code rewrite, below, is merge's other rewrite.)
`laterite_ags4_types::pad_decimals(raw, n) -> Option<String>` pads —
**string-only, never via `f64`**: the validator's existing `format_ndp` is an
f64 round-and-render (right for a Rule 8 *fix*, where rounding is the intent;
wrong for a *widen*, and an f64 round-trip silently perturbs a value past
2^53). `pad_decimals` returns `None` — "keep the producer's bytes verbatim" —
for anything it cannot pad losslessly (more places than the target, or
anything outside its `-?\d+(\.\d*)?` grammar, which is text and also a number
written another way: `+1`, `.5`, `1e3`); merge then hands that cell on
byte-for-byte and raises a
`promote_value_kept_verbatim` / `coerce_value_kept_verbatim` warning rather
than rounding it. `round` is decimal text arithmetic in the merge crate for
the same reason: `2.675` is not representable in binary and a float rounds it
to `2.67`. A cell outside the same grammar is kept and counted in
`round_value_kept_verbatim`. The coerce and round messages say what merge
rewrites and that everything else is kept, rather than what the kept value is:
"not a number, or has more than 2 decimal places" was true of neither `+1` nor
`1e3` (#1296). The promote message needed no change, since a value the pad
refuses there was already invalid for the `nDP` its own file declared.

**Every value merge was not asked to change is written as its input had it
(#1302, owner ruling 2026-11-30).** Merge emits under `EmitMode::Report`, which
repairs nothing. A value that does not fit its column's TYPE is not merge's to
settle: it is written unchanged, the rule that covers it reports it on the
merged file as it would on the input, and `fix` on the merged file is the
repair, which lists what it changed.

Until #1302 the default was `EmitMode::AutoFix`, so the validator's safe repairs
ran over the file merge wrote and a value could differ from every input with
nothing in `warnings` or `revisions`: two `1DP` files merged plainly turned
`8.555` into `8.6`. #1278 had stopped that for the cells a
`*_value_kept_verbatim` warning counts; #1302 makes it the rule for every cell,
because a caller cannot audit a merge whose output differs from its inputs in
ways the merge does not report.

What merge changes on purpose, each reported:

| Change | Asked for by | Reported as |
| --- | --- | --- |
| zeros added to a clashing column's values | `on_type_clash` = `promote` / `coerce` | `type_promoted` / `type_coerced` |
| a clashing column's finer values rounded | `on_type_clash` = `round` | `type_rounded`, with a count |
| the merged TYPE row of a clashing column (and a `U` row in the `TYPE` group when it widens to `U`) | any settling `on_type_clash` | the `type_*` warning |
| ABBR codes, in the ABBR rows and every `PA` cell | `recode`, `on_code_case` = `standard` | `abbr_code_case` |
| one synthesised `TRAN` row in place of the inputs' | a `TranStamp` | the row; `TRAN_REM` lists the inputs |
| a row's cells, where a later input restates its KEY | argument order | `revisions` |
| DICT rows dropped | `dict_rows` = `prune` | not reported (never adds a finding) |
| row order | `row_order` = `key` | not reported (order only) |

What the write does that is not a change to a value, and stays:

- groups in the order `PROJ`, `TRAN`, then by code; columns in dictionary
  order (`in_dictionary_order`, Rule 7); every field quoted, a quote doubled;
  CRLF line endings; no BOM; UTF-8.
- a row gets a cell for every heading of the group's union: a column only one
  input has, or a cell a short row lacked, is written empty.
- a UNIT or TYPE cell every input left blank is written blank (#1316, owner
  decision 2026-11-30). Merge used to leave it for emit to fill from the
  dictionary (`resolved_meta`), or `X` for a TYPE no dictionary defines, so a
  value no input's TYPE had judged was judged against one no producer
  declared, and two inputs that validated clean could merge into a file with
  Rule 8 (and Rule 17) findings. Merge now asks emit to keep the blank
  (`KeptCells::keep_blank_unit_type`, [[laterite-ags4-emit]]), and the merged
  file's findings for such a column are the union of its inputs'
  (`rust-packages/laterite-ags4-merge/tests/blank_meta.rs`). A stamped TRAN, which merge synthesises with no
  UNIT or TYPE of its own, still fills. `fix` fills no blank UNIT or TYPE
  either: none of its fix kinds writes one.
- where one input declares a UNIT or TYPE and another leaves it blank, the
  declared one is written, in either argument order: blank states nothing, so
  it is not a disagreement (the UNIT rule below). The blank input's values are
  then judged against that TYPE for the first time, which can surface a Rule 8
  finding neither input reported. #1316 found this and kept it.
- a cell holding a line break is refused (`MergeError::Emit`): AGS4 has no
  in-field escape for one, and nothing is written.

What the write no longer does, because each was a repair nobody had asked merge
for. All are `fix`'s safe repairs, and `fix` on the merged file still makes
them:

| Repair | Example | Now |
| --- | --- | --- |
| reformat a number to its declared `nDP` / `nSF` / `nSCI` | `8.555` → `8.6` under `1DP`; `+1` → `1.00`; ` 8.50 ` → `8.50` | written as given, Rule 8 |
| rewrite a `DT` column whose every value shares another form than its UNIT | `18/08/2020` → `2020-08-18` | written as given, Rule 8 |
| trim padding off a `PA` code ABBR defines | ` CP` → `CP` | written as given, Rule 16 |
| fill an empty `TRAN_DLIM` / `TRAN_RCON` on the first `TRAN` row | `""` → `\|` / `+` | written as given, Rule 11a / 11b |
| drop a row equal to an earlier one in every field | two rows `promote` padded onto one KEY | both written, Rule 10a |

The last two are the least obvious. The `TRAN` fill reaches an unstamped merge
only (a stamp writes both cells itself). The duplicate row arose when
`promote` pads a KEY heading two inputs typed differently: `1.5` under `1DP`
and `1.50` under `2DP` were two KEYs to reconciliation, which matched on the
text, and one KEY once padded. The old write removed the second row when every
other field agreed and left both when any differed; #1302 wrote both and let
Rule 10a report them. Since #1317 such a KEY is matched by value, so the two are
one record before any pad. It can still arise under `coerce`, where a column
one input declared `X` is matched as text and then padded.

**`AutoFix` is still a caller's to set, and a kept value survives it (#1278).**
`MergeOpts::emit_mode` and the facade's `Merge::mode` remain, and Python's and
Node's `merge` take it as `mode`, defaulting to `report` (#1309). `lat merge
--mode` and the browser's `mode` option take the same values and default
(#1419), and the crate re-exports `EmitMode` so a caller needs no emit
dependency to name one. `AutoFix`'s Rule 8 repair is the f64 round-and-render
above, and merge names every cell counted in a `*_value_kept_verbatim` warning
to emit (`emit_ags4_keeping`, [[laterite-ags4-emit]]), which computes no repair
for them. The warnings themselves are unchanged by #1302 and still say
something a caller needs: every value outside a clash is now written as given
without comment, but in a settled column the other values were padded or
rounded and these were not.

**Two rule interactions, verified against the shipped validator (`promote.rs`
emits every fixture under `EmitMode::Strict`, which refuses to write a file
breaking any error-severity rule — so bytes coming back at all *is* the
validity proof):**
- **Rule 8** ([[rule-08-typed-values]]) — promoting the TYPE without rewriting
  the values yields an invalid file (`5DP` declared, `10.00` present → Rule 8
  error). That's *why* the pad is mandatory, not optional.
- **Rule 17** ([[rule-17-type-group]]) — a column widened to `U` may use a
  code no input declared (`2DP` + `1DP`), so merge appends a `U` row to the
  merged `TYPE` group when it has none; `ladder.rs` emits that case Strict.
  Every other resolution lands on a code an input already declared. A
  promoted code (e.g. `5DP`) is
  always one an input already declared, so its `TYPE`-group row rides in free
  with merge's group union; a declared-but-now-unused leftover code (e.g. the
  old `2DP` row) validates clean too — Rule 17 only requires every code *used*
  to be *declared*, not the reverse, and there is no rule requiring a
  heading's TYPE to equal the *dictionary's* TYPE (promoting `LOCA_GL` from
  `2DP` to `5DP` is spec-legal even though the dictionary says `2DP`).
  The validator's `FYI (Related to Rule 8)` does report such a difference
  ([[O-59]]) — on a join key as `Warning (Related to Rule 8)`, shown by
  default — so a promoted merge validated with FYIs on names the promoted
  heading; it is never an error, and `on_type_clash` still settles only
  clashes between the inputs' declared TYPE rows.

**The composition payoff with `_content_hash` (#448/#499).** `content_hash`
canonicalises a cell *through its declared TYPE*
(`repo:rust-packages/laterite-ags4-reference/src/keychain.rs`), so `10.00`
hashes as a **number** under `2DP` but as a **string** under `X` — and under
`U`, which `canonical_type` classes with the strings. A *widened*
merge therefore no longer value-dedups against its own typed inputs, while a
*promoted* one does — pinned by a passing test in both
`packages/laterite/tests/test_merge.py` and
`rust-packages/laterite-ags4-merge/tests/promote.rs`. This composition
argument didn't exist when merge v1 shipped `Strict`/`Lenient` — `promote` is
the response to it, not a re-litigation.

**#448 rollout now complete, every read surface.** `_content_hash` ships on
Python (laterite-dev#499/#536), Node (laterite-dev#537), wasm (laterite-dev#538) and — as of laterite-duckdb#28
— the DuckDB extension's `read_ags`/`read_ags_text`, where it is
trailing and always-on (the library surfaces keep it opt-in). `SELECT
DISTINCT ON (_content_hash)` is the SQL form of the value-dedup this section
describes; see [[dec-duckdb-extension]] for the extension-side detail.

**UNIT conflict handling — fatal under EVERY `on_type_clash` value.** This is
the one place merge is deliberately *less* forgiving than it is about types, and
the asymmetry is the whole reason it exists: **`TYPE` has a universal absorber
(`X`); `UNIT` has none.** There is no supertype of metres and millimetres, and
merge must never *convert* — AGS units are free text, not a unit system. So the
only choices on a genuine unit clash are (a) pick one and silently mislabel the
other file's values, or (b) refuse. Merge originally did (a) — "first non-empty
`UNIT` wins" — which is **undetectable data corruption**: given `LOCA_GL` in `m`
(`10.00`) and in `mm` (`10500.00`), *both survive as valid `2DP` numbers under
the surviving `m` label*, so no downstream check can ever catch it and the
borehole's ground level silently becomes 10,500 metres. Contrast a `DT`
format clash (`yyyy-mm-dd` vs `dd/mm/yyyy`, whose format lives in the `UNIT`
row): that at least trips Rule 8 on the merged file. The numeric case trips
nothing, ever. Hence (b), unconditionally —
`MergeError::UnitConflict` / kind `unit_conflict` / exit 6, and the message
deliberately offers **no** `--on-type-clash` hint — unlike `TypeConflict`,
where the CLI prints every way out, no mode
can absorb a UNIT clash, so hinting one would just send the caller in a
circle. **Blank is not a
disagreement**: an empty `UNIT` means "unspecified", so blank-vs-`m` resolves to
`m` and all-blank is written blank (#1316) — only two
*different non-empty* units conflict. (found while speccing the
TYPE lattice in laterite-dev#500, and strictly more urgent than it.)

**A KEY-value correction is architecturally inseparable from a new row —
pinned, not a bug.** If a later file corrects `"BH1"` → `"BH01"`, merge has
no way to know that's a rename rather than a new borehole: both rows
persist. This is an inherent limit of KEY-based identity with no
delete/supersede primitive (see Options #4) — documented, not silently
"fixed" by guessing intent.

**The merged file IS a new transmission.** Callers may supply a
`TranStamp` — all five REQUIRED headings together, which
`repo:rust-packages/laterite-ags4-emit/src/emit.rs::from_parts` is the one place
that decides — to write a freshly synthesised `TRAN` row recording every input's
`ISNO`/`DATE` in `TRAN_REM` for provenance. Without a stamp, `TRAN` is reconciled like any
other group and a warning (`tran_not_stamped`) notes no merge-transmission
stamp was supplied.

**"Newest wins" is the right rule and it never fires on TRAN**, which is worth
stating because the obvious diagnosis is the wrong one. `TRAN_ISNO` is
`KEY+REQUIRED`, so reconciliation has a key to work with — it simply never sees
a collision, because two deliveries carry two different transmission numbers.
Every input's TRAN row therefore survives, and Rule 14 wants exactly one. The
fallback detects the situation and cannot repair it: only the caller knows what
transmission the merged file is.

**The caller may ask to be refused instead of warned.** `on_missing_tran`
(`MissingTranMode`) takes `reconcile` — the default, and exactly the behaviour
above — or `error`, which refuses before any bytes are emitted. It is read only
on the no-stamp path; supplying a stamp makes it irrelevant.

The argument for it is the one `from_parts` already makes one level down: the
type layer refuses to guess at a half-stated transmission rather than leaving a
rule to report it afterwards, and merge's posture elsewhere is the same — a TYPE
clash refuses by default, a UNIT conflict is fatal in every mode. Emitting a file
merge has already determined will fail Rule 14 was the one place merge did the
opposite, and a caller who wanted the refusal had no way to ask for it.

`reconcile` stays the default and that is a decision, not an omission. Flipping
it is a breaking change on every surface at once, and the engine half publishes
to an append-only registry where a version can never be withdrawn — so the cost
of being wrong is unbounded and the benefit is available opt-in. Whoever revisits
this should weigh those separately: "error is the better default" and "error can
become the default" are different claims.

An `omit` mode — drop `TRAN` entirely and let Rule 14 report the absence — was
considered and declined. It discards every input's provenance to produce a file
that still fails Rule 14, just differently. `MissingTranMode::ALL` is the single
vocabulary authority every surface derives from or is pinned to, so adding a
third value later costs one enum edit and the tests that go red with it.

**A per-row TYPED revision report.** `RevisionNote` records the group, KEY
tuple, changed headings, and winning file index — but only when the *typed*
comparison (`parse_value`) disagrees. A formatting-only change (`"1.0"` →
`"1.00"`) is not a revision; a TYPE widen over identical raw bytes (e.g.
`2DP`→`X`) is not a revision either — the type change would otherwise make
equal bytes compare unequal across the boundary. Where merge settled the
column as a number whatever each file declared, the two sides are compared as
numbers: under `coerce`, `8.50` (`2DP`) restated as `8.5` (`X`) is one value.
In a rounded column they are compared **after rounding**, so rounding alone
is never a revision (no later file changed anything; `type_rounded` reports
it) and `12.55` restated as `12.6` is not one either, in either order.

**Cardinality differs by UI, not by engine.** `lat merge <files...>
--out`, `laterite.merge(*sources, …)`, Node's `merge(sources[], …)` and, since
#1311, the browser engine's `merge_all(files, opts)` are all N-ary (2+ files) —
the same reconciliation a delivery of any batch size needs; the browser's
`merge(a, b, opts)` stays the two-file call beside it. The browser **Tools →
Merge** tab is 2-file only (`repo:web/src/components/tools/MergeTool.tsx`) — a
deliberately narrower UI for the common "merge one incoming delivery into what
I'm working on" case, not a capability gap in the engine underneath.

**DICT is unioned like any other group, and may be pruned on request.**
Exporters often restate the dictionary in DICT, so the union can carry many
rows that define nothing ([[O-60]]). `dict_rows` (`DictRows`, `keep` by
default) is handed to the emit merge ends in; `prune` drops the restating
rows and those for user-defined names the merged file lacks, and never adds
a finding (`lat merge --dict-rows prune`).

**Row order is first-seen by default, and may be sorted on request (#1008).**
Rows are written in the order reconciliation first met their KEY, which
interleaves the deliveries. `row_order` (`RowOrder`, `input` by default) is
handed to the emit like `dict_rows`; `key` sorts each group by the same
`key_heading_names` row identity this page keys on. The sort runs in the emit,
after every group is reconciled, so it never changes which row wins, nor
`revisions`, `warnings` or a conflict — only the order the rows are written in
(`lat merge --row-order key`).

**ABBR codes that differ only by letter case are always warned, and rewritten
only on request (#1010).** Rule 16 looks codes up exactly, so `"Undisturbed"`
from one delivery and `"UNDISTURBED"` from the next are two codes: both ABBR
rows survive the union and every row carrying the other spelling reads as a
revision. Merge now raises one `abbr_code_case` warning per such set in every
mode, naming the heading, each spelling, the inputs that used it, and the
single standard code matching them (the suggestion a caller can act on). It
rewrites them only when asked: `recode` (`{heading: {from: to}}`, applied
first) names the change, and `on_code_case = standard` settles a set only when
exactly one standard code matches it ignoring case — none or several leaves it
as written. Merge never picks a spelling by input order. The rewrite is the
shared plan in `repo:rust-packages/laterite-ags4-reference/src/recode.rs`,
applied to the inputs before reconciliation: ABBR rows collapse to one per
target (the target's own row if an input declares one, else the standard
description, else the first mapped row's), and every `PA` cell under the
heading is rewritten part by part on its input's `TRAN_RCON`. A rewrite that
would give two rows a KEY they did not share is refused
(`MergeError::KeyCollision`, `MergeConflictError` on the bindings), before any
bytes are written (`lat merge --on-code-case standard`, `--recode <json>`).

## Why

- **Silence ≠ deletion is the only safe default for a *reconciliation* tool**
  — merge cannot know whether an omission is deliberate or incidental, so it
  must never destroy data a caller didn't explicitly ask to drop.
- **Argument order as authority is the simplest, most auditable precedence
  rule** available given AGS4 has no per-row timestamp; anything smarter
  would be inventing precision the format doesn't carry.
- **Sharing `key_heading_names` with diff closes a drift vector** the same
  way the laterite-dev#475 dictionary-leaf extraction did: two independent derivations of
  "what identifies a row" could silently diverge; one shared function cannot.
- **TYPE-conflict `error`-by-default matches the "required CLI args, not
  hard-coded defaults" convention's spirit** — a lossy, hard-to-reverse
  decision (widening or promoting a column's declared type) needs an
  explicit opt-in, not a silent guess.
- **No value falls back to another (#1276), for the same reason.** A fallback
  is a second decision made on the caller's behalf inside the first: asking
  for `promote` and receiving a widened column is the silent guess the
  default exists to prevent, one level down.
- **`promote` keys on the AGS code family, not `canonical_type`** — the
  taxonomy that drives every other type-aware decision in this codebase is
  deliberately too coarse for this one call: it can't tell `2DP` from `3SF`,
  but promote must, because padding one is a formatting change and padding
  the other overstates measurement precision.
- **A code rewrite is admissible because the caller asks for it, and it is
  safe because of where and how it runs (#1010).** It unifies spellings the
  AGS rules treat as distinct codes but that downstream consumers commonly do
  not: importers often key the ABBR list ignoring case, and AGS 4.2 itself
  describes that list as not case-sensitive (§3.3 and §6.2, paraphrased; the
  Rule 16 consequence is #1033). Merge still never chooses on its own — only a
  named `recode` or a single standard match moves a spelling. It runs before
  reconciliation, so a settled case difference never reaches `revisions`; and
  because a rewrite can change identity, which `promote` never does, the KEY
  collision guard refuses it loudly rather than letting reconciliation fold two
  rows into one.

## Consequences

- **Behaviour-neutral for existing surfaces.** The keychain relocation is a
  pure move + re-export shim; the content-addressed `_id`/`_parent_id` golden
  UUIDs (#303) are unchanged, and `laterite-ags4-diff`'s row-matching
  behaviour is unchanged (it now calls the same function from a new home).
- **No delete/supersede primitive exists**, so a KEY-value correction always
  reads as a new row. A future supersede primitive is the only way to change
  this — tracked as an open idea, not built here.
- **The `.ags5db` writer's stateless cross-delivery merge remains a separate,
  still-open follow-up** ([[dec-duckdb-extension]] Consequences) — dedup
  *inside a persisted store* via the same keychain, a different problem from
  this leaf's file-to-file reconciliation with no store at all.
- **Test coverage**: the merge crate's own tests (`poc.rs`, `hardening.rs`,
  `unit_conflict.rs`, `promote.rs` (laterite-dev#500's lattice, `EmitMode::Strict`
  as the Rule 8/17 validity oracle), `ladder.rs` (#1276: one test per cell of
  the table above, plus the collected error, the `U` row and `round`'s
  counting and refusals), `as_given.rs` (#1302: under each `on_type_clash`
  value, every value merge was not asked to change is the input's and is
  reported as on the input; one file in, the same bytes out; a merged file
  merged again is unchanged), `numeric_key.rs` (#1317: a numeric KEY matched
  by value, its surviving form, and the cases that stay text) and
  `properties.rs`'s proptest invariants —
  order-independence of the merged KEY set, and a reformatted re-send
  collapsing with zero revisions), Python
  (`packages/laterite/tests/test_merge.py`), Node
  (`rust-packages/laterite-node/test/p3-merge.test.ts`), CLI integration
  tests (`rust-packages/laterite-cli/tests/cli_merge.rs`), and a
  browser e2e (`web/e2e/merge.spec.ts`). `on_missing_tran` adds two seams and no
  others: behaviour at the Rust facade
  (`repo:rust-packages/laterite/tests/merge.rs`, beside the unstamped-merge test
  it changes) and vocabulary beside the sibling option's drift gate
  (`repo:packages/laterite/tests/test_missing_tran_modes_single_source.py`).
  `on_code_case`/`recode` (#1010) are held in the merge crate
  (`repo:rust-packages/laterite-ags4-merge/tests/code_case.rs`), in the shared
  plan's own unit tests, and once per surface
  (`repo:packages/laterite/tests/test_merge_code_case.py`,
  `repo:rust-packages/laterite-node/test/code-case.test.ts`, the wasm
  `merge.rs` tests, `lat`'s `cli_verbs.rs`). This is an
  inventory of WHERE, not of how many: the counts are what
  `cargo test -p laterite-ags4-merge`, `pytest --collect-only -q` and
  `vitest list` print for those files.

## Related

[[crate-map]] · [[laterite-ags4-reference]] · [[laterite-ags4-types]] · [[rule-08-typed-values]] · [[rule-17-type-group]] · [[dec-duckdb-extension]] · dec-registry-driven-generation · AGS5 experiment: dual dedup (raw-string _content_hash contrast)
