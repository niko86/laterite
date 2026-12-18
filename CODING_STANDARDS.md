# Coding standards

The rules a change to this repo is held to, read when writing a comment, a doc, a
wiki page or a gate, and by whoever reviews the diff. `CLAUDE.md` points here
rather than carrying them, since it loads on every turn and these are needed when
the change is written and reviewed.

## Comments

Comments lead with **why**, not what — see
`rust-packages/laterite-ags4-core/src/index.rs` and
`rust-packages/laterite-ags4-validator/src/parse.rs` for the established tone.
Don't narrate obvious code.

## Measured values

**Never write a MEASURED value into prose** — a comment, a doc, or a wiki page. A
number some tool recomputes on every run (the PWA precache weight, an artifact's
size, a coverage percentage, a benchmark timing) belongs where something *reads*
it: a gate, a threshold, an assertion. In prose it acquires no reader, so nothing
fails when it drifts — and it drifts on the very next build. Name the
**instrument**, not the reading: "the figure `vite-plugin-pwa` prints on every
build", never the figure.

Worked example (#345): the precache weight was stated in three places and gated
in none. Each was corrected in turn and wrong again within days — including
inside the comment that explained the mechanism ("a stale number in a gate fails
the build, a stale number here fails nobody").

Three carve-outs, and only three:

- **A gated threshold** — cite the gate **by name, never the number inside it**.
  `tools/release/check-wasm-tier1.mjs` fails CI when its ceilings are crossed, so
  they cannot go stale; a copy of one in prose propagates it again and rots
  identically when the ceiling moves. (This is the carve-out most easily misread
  as "numbers with a gate are fine". They are not.)
- **A historical series** — 3.3 MB → 4.8 MB → 6.6 MB describes builds that
  already happened, so it cannot drift.
- **Loose orders of magnitude** — "a multi-MB engine", "tens of MB". Third-party
  artifacts this repo neither builds nor measures (DuckDB's ~36/41 MB) count here.

## Surgical changes

**Surgical, targeted changes.** Change only what the task needs; don't refactor,
"improve", or reformat adjacent code beyond scope — smaller diffs succeed more and
regress less. Spotted relics (dead code, stale comments, redundant tests) get
**inventoried first** (an issue, or the active design page), then removed
**deliberately, one at a time**, each in the phase/PR that retires the feature
they belong to — never an indiscriminate sweep. The living relic register is
`ags-wiki/design/reliquary.md`.

## Gates say what they drop

**A gate that drops input says what it dropped.** Every gate here carries a
scope — a class of input it silently does not look at — and nothing audits those
scopes, so a gate reports green while being blind to exactly the thing that later
breaks. The worked example is `tools/check_doc_refs.py`, whose precision
heuristic skips backticked tokens containing no `/`: `compat.py` was cited in the
docs and never checked, and the blind spot surfaced months later by someone
tripping over it rather than by the gate that was meant to catch it. So report
what was filtered out **on every run, pass or fail** — a count is enough, and
`tools/check_package_contents.py` and `tools/check_released_crate_readmes.py`
already do it. A filter nobody can see is a blind spot with a green tick on it.
(#295 found three of these in one day; #460 — `check_doc_refs.py` itself, the
last gate owing its report — was discharged, and that gate now prints its
skipped-token count with a `--skipped` flag to list them.)

## Issue numbers

**A bare `#N` means an issue or PR in THIS repo.** That is what a reader
assumes and what GitHub autolinks, so a number that means somewhere else carries
its repo — `laterite-dev#512` for the dev satellite, `microsoft/mimalloc#1327`
upstream. Getting it wrong is not a dead link: a borrowed number resolves to
nothing until this repo's numbering climbs past it, and then starts resolving to
a real, plausible, unrelated page with nothing failing anywhere (#458).
`tools/check_issue_refs.py` holds the numbers already known to be foreign; it
cannot judge a new one, and says so on every run.
