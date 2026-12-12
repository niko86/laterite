---
type: decision
title: "The launcher contract: machine output is exact, human output is content-bound and layout-free"
status: accepted
tags: [design, decision]
decided: 2026-08-22
supersedes: []
from_gap: []
related: [design/_README, concepts/agent-first-cli-contract, concepts/surface-census, tools/laterite-ags4-xcheck, tools/laterite-cliutil, tools/laterite-cli]
sources: []
---

# The launcher contract: machine output is exact, human output is content-bound and layout-free

## Context

`lat` ships behind three launchers — the native Rust binary, `uvx --from laterite
lat`, and `npx laterite`. `surfaces/cli.md` opened with "It is the same tool
however you launch it", and the strong claim under it was scoped to `--json` /
`--ndjson`. Nothing said what the *human* output promised, so the sentence was
read as promising everything.

It does not deliver everything. The three launchers render human output three
ways: the binary and `uvx` draw comfy-table boxes (`uvx` by a deliberate hand-port
of the glyphs), and `npx` draws `padEnd` columns joined by `" | "`. On `rules` the
column order differs; on `validate` the shape differs entirely.

Which of those are defects depended on a promise nobody had written down.

**"Parity" could not carry the answer.** It already names six distinct things
here: rule-key presence against python-ags4 ([[parity-model]]), per-class
confidence ([[parity-confidence-model]]), the four surfaces' numbered-rule floor
([[laterite-ags4-compliance]]), the four surfaces' emitted values
([[laterite-ags4-xcheck]]), the three launchers' verb set
([[surface-census]]), and the Rust facade's API level ([[dec-facade-parity]]).
A seventh sense would have been unusable.

Note also that **surface** and **launcher** are different sets: four surfaces
(rust / python / node / wasm) and three launchers. Rendering is a launcher
property — wasm has no CLI — and [[surface-census]] is named for the first while
measuring the second.

## Options considered

1. **Scope the claim in prose only.** Say the byte-level promise covers the
   scriptable outputs, and qualify the cookbook CLI tabs.
2. **Bring `npx` onto the shared rendering.** Either take `comfy-table` +
   `indicatif` into the napi addon, or hand-port as `uvx` did.
3. **Split the promise by kind** — exact on machine output, content-bound and
   layout-free on human output.

Option 2 has no cheap form. `comfy-table` lives in [[laterite-cliutil]], which is
bin-side deliberately: the validator library's lean dep-graph (no
walkdir/rayon/ratatui) is a hard guarantee of the [[agent-first-cli-contract]].
Sharing the renderer would either break that guarantee or put the UI crates in
the addon, so option 2 reduces to a *third* hand-written box-drawing
implementation.

## Decision

The **launcher contract**, in three tiers:

| tier | promise | held by |
| --- | --- | --- |
| **Verbs and flags** | identical across the three launchers | [[surface-census]] |
| **Machine output** (`--json` / `--ndjson` / `--csv`) | **byte-exact** | one renderer in the engine, called by all three; [[laterite-ags4-xcheck]]'s CLI legs compare raw stdout |
| **Human output** | **content** is identical; **layout** is each launcher's own | a content gate across the three launchers, plus a byte gate on the binary ↔ `uvx` pair |

A reader must not learn *less* from one launcher than another. A reader may see
it drawn differently.

The binary ↔ `uvx` pair is additionally held **byte-identical on every verb's
human stdout**. That is not a contract term — it is a tripwire on a deliberate
implementation choice, and it is recorded as exceeding the contract so nobody
reads it as evidence the contract says more than it does.

## Why

Splitting by kind is the only division that matches what each output is *for*.
Machine output has a consumer that breaks on a byte; human output has a reader
who does not care whether the rule is drawn with `-` or `─`, and each language's
conventions and tooling differ enough that forcing one layout buys nothing and
costs a hand-port that decays.

Binding **content** is what keeps that from becoming a licence to drift. Layout
is free; facts are not. It also makes the promise checkable, which "we aim to
keep them close" was not.

Keeping the binary ↔ `uvx` byte gate despite layout being unpromised is
deliberate: the hand-port was expensive and rots silently. A tripwire on a choice
is not the same as a term of the contract, and the difference is written into the
gate.

## Consequences

**Committed to:**

- One engine renderer per machine output, called by every launcher — extending
  the treatment `read` and `validate` already have to `diff` and `merge`.
- A content gate over the three launchers' human output. It needs all three built,
  so it reports what it could not reach rather than skipping quietly.
- The binary ↔ `uvx` byte gate covering every verb, not only `read`.
- Human-output content divergences are defects. Three are known: `npx validate`
  states the dictionary edition and resolution where the other two do not (the
  binary gains it — knowing which dictionary judged the file is worth having);
  `npx diff` omits the header, the `groups added` / `groups removed` lines and
  the `total:` line, and lists only changed groups; `npx fix` prints its result
  to **stderr**, where the others use stdout — a straight departure from the
  [[agent-first-cli-contract]]'s "resolved-mode results to stdout".

**Ruled out:**

- A third box-drawing implementation in TypeScript.
- `comfy-table` / `indicatif` as dependencies of the napi addon.
- Reading the byte gate as a contract term.

**Resolved (was left open):** whether a fixture carrying non-ASCII splits
`diff --json` and `merge` across launchers. It did, and asymmetrically — the
falsification record is on #542. `diff --json` split (`uvx`'s `json.dumps`
round trip ASCII-escaped what the other two emit raw), so the shared renderer
was a **repair** there; the merged *file* bytes came through identical, so the
merge half was hygiene. The merge `--json` stdout wrapper turned out to carry
its own non-ASCII surface — the `--out` path the CLI echoes back — and split on
that, which is why the wrapper has a non-ASCII case of its own
(`merge.json.nonascii_out`). All the committed gates now exist: the shared
`delta_json` renderer in `laterite-ags4-diff`, the engine-owned merge audit
shape, the human-content gate (`tools/xcheck/check_cli_content.py`, nightly)
and the every-verb binary ↔ `uvx` byte gate — and the three known human
divergences are closed.

**Refusals are human output too (#1288).** A refused flag value and the
`--index not used` note were the same exit code on all three launchers and three
different sentences. Here the words are the content, so the wheel's `lat` and the
Node `lat` print the Rust binary's line (clap's) for a value that is not a whole
number or is out of range, and for a value flag given no value; a missing
certificate is "not found" on all three rather than each runtime's OS error text.
The content gate compares that first `error:` / `note:` line. The lines under it
are layout. Not converged: a refusal clap words that the other two parsers word
themselves (an unknown flag, a missing operand), and the OS text for a
certificate that is there but unreadable.

**A value outside a closed set, and an empty value, joined them (#1296).** An
unknown mode was the third unconverged refusal above. The wheel's `lat` and the
Node `lat` now print clap's whole text for it: the line, the `[possible values:
…]` list (each launcher's own list, already asked of the engine) and the
`tip: a similar value exists` suggestion. The suggestion is clap's own measure
(Jaro similarity above 0.7, as the `strsim` crate computes it), ported into both
launchers so the tip appears for the same values; the content gate now compares
the list and the tip as well as the first line, because that line is the same
with or without them. An empty value (`--index=`, `--out ''`) is "none supplied"
to clap for a path or a mode, and was read as the flag being absent by the other
two, so the verb ran. Both now refuse it. Empty TEXT is a value to clap
(`--dict-version=`, `--encoding=`, `--tran-status=`), so those run on all three;
`--dict-version` is text to clap too, and its refusal is the engine's sentence
behind the flag's name on every launcher. The two refusals left unconverged are
accepted, and are written down for readers in
`web/docs-site/docs/reference/surface-differences.md` (rendered since #1440 from
the rows of `repo:surface-differences.json`), with one this change
exposed: a command line with two mistakes reports whichever its parser meets
first, so the three can name different ones. Not examined then: a flag given
twice, which clap refuses and the other two resolved to the last (see below).

**A group that repeats a heading is refused by name, in one sentence (#1296).**
`lat read` and `lat excel` on a file holding such a group failed whole, with the
codec's sentence on the binary and Node and each library's own on the wheel's
and Node's `lat excel`, and the wheel's `lat read` exited 4 where the other two
exited 6. All three now read the file group by group through one reader
(`read_ags4_partial` in `laterite-ags4-core`): the listing and the sound groups
print, and the group asked for is refused, exit 6, in the binary's sentence.
That sentence names what a shell has (`lat fix --risky`,
`--recover-duplicate-headings`), where the libraries' names their own
`fix(risky=True)`, so it is written out in each launcher and the content gate
holds the three equal. `lat excel` takes the recovery flag its refusal names;
the gate compares the workbook the three write with it, part by part.

**A flag given twice, a refused pair, and the leftovers (#1296).** Every flag
`lat` has is single-use to clap: none appends or counts. The wheel's `lat` and
the Node `lat` kept the last and ran the verb, so `--out a --out b` wrote `b`
with the file's own exit code. Both now refuse it, exit 5, in clap's text. The
same for the pairs clap declares as unusable together (`--json` / `--ndjson`,
the two warning dials, `read`'s `--json` / `--csv`, `fix`'s two destinations,
`excel`'s two directions): one of them was three sentences, and three ran the
verb on a launcher or two. Under both refusals clap prints a `Usage:` line, and
there it is content: the verb's general form under a repeated flag, the command
line read back less one of the pair under a conflict. So each launcher builds
it from its own flag table, and the gate compares it. `--quiet` ahead of a
written verb belongs to the root command, so once there and once after the verb
is not a repeat; the Node `lat` and, since #1418, the wheel's count the two
apart as clap does.

Closed in the same change, each with a gate check: an unknown `--encoding`
label is one sentence, written once in `laterite-ags4-hostopts`
(`unknown_encoding`) and asked for by all three; a `--dict` that cannot be read
names the flag on the Node `lat` as on the other two (the Node binding now
spells that knob as the Python binding does); the wheel's `lat read` exits 6
for any file the codec refuses, not only a repeated heading; `lat excel`
prints the converter's sheet and row counts and its warnings on all three;
`validate --out` confirms with one line on stdout and `--json-out` and `read
--out` with one note on stderr; and a refusal under
`--recover-duplicate-headings` (the suffixed name is already a heading) no
longer ends by offering that flag. Left as it was: what `pack`, `unpack`, `lock`
and `unlock` say on success. The binary's line carries the time the run took,
so the three cannot print one line, and the gate says on every run that it does
not read them.

**The wheel's and the Node `lat` take the binary's words (#1418).** Ahead of a
written verb only `--quiet` is accepted; a verb's flag there is refused in
clap's text, its `tip:` naming the verb that takes it. The wheel stopped reading
`--ou` as `--out`. Where a library names its own keywords (`dict_replace`, the
`laterite error (exit N):` label on a transport or workbook failure), the
launcher prints the binary's sentence instead, and so for `cannot certify`, a
missing group, `lat read`'s excess-field refusal and the two `--index` notes
(stale, and certified with who minted it and when). Each has a content-gate
case except the abbreviation, whose unknown-flag wording is still unconverged,
and the certificate notes, whose mint time a per-leg certificate cannot share.

**The last gaps (#1417).** A certificate that loads and cannot answer for any
reason but staleness (another engine, validator, edition, encoding) is noted in
the binary's words on all three; a committed certificate whose engine no build
has gives the gate a case that never goes stale. `--dict-replace` without
`--dict` is refused in the flags' spelling. The wheel exits a transport or
workbook failure with the code its engine label carries, and Node puts the
binary's `schema error:` label on a transport failure. `lat excel` takes
`--truncate-excess-fields`, so its excess-field refusal names a flag it has.
And every launcher pre-scans a leading flag as one without a value, as the
binary does: `lat --out x validate f` reads `x` as the first operand, so it is
validate with `validate` as the file, and `f` is refused as one operand too
many. That needed Node to refuse an operand past the ones a verb takes, which
it had dropped without a word.

**`lat merge --mode` (#1419).** The flag is the libraries' `merge(mode=)` keyword,
spelled as every other `lat` flag spells its keyword, with their values and
default (`report`). All three launchers take the set from the emit crate's
`EmitMode::ALL`, as they take every other closed set, and a strict merge that
refuses its output is refused in the binary's `emitting merged file:` words.

**Launcher text from one source (#1442).** Each sentence `lat` words itself is a
variant of `Refusal` in `laterite-ags4-hostopts`: the stdin refusals, the
`--dict-replace` pair, an unknown `--encoding` label, `fix`'s two selection
refusals, `excel`'s direction and export-only refusals, a missing input, a
repeated heading under `read` and `excel`, a missing group and a partial TRAN
stamp. The binary prints it, and the wheel's and the Node `lat` ask their
binding for it by id, so none of the three types a sentence out. The value name
each flag is shown with (`--out <PATH>`) is `hostopts`' `FLAG_VALUE_NAMES`:
clap's `value_name` reads it, and the two launchers ask for it, where Node kept
a table and the wheel a `metavar` on every flag. The empty-path refusal reads
the same table. The [[surface-census]] records the name each launcher shows, so
a launcher that stops reading the table is a divergence. clap's own text stays a
port in the two launchers. The content gate asks the binary's census for every
class of refusal it raises, each `Refusal` variant and each clap error kind, and
fails on a class with no check and no row of the register of differences
([[dec-register-of-differences]]). A missing operand, one `merge` file, a value
given to a switch and a global flag with no verb are ported too, with the lines
clap lists under its own and its usage line, and the gate compares those lines.
The binary declares no argument group (`#[group(skip)]` on every arg struct, and
`conflicts_with` for a pair refused together), because clap writes a group into
a usage line as `<FILE|GROUP|--json|...>`, which neither launcher could know.
`merge`'s files are read as clap reads them, run by run between flags, each two
or more. A bare `lat` prints clap's help on the binary and one line on
the launchers; it is a row held by xcheck's `cli_stderr` cases, and every run of
the gate names it as a class it does not read.

## Related

[[agent-first-cli-contract]] · [[surface-census]] · [[laterite-ags4-xcheck]] ·
[[laterite-cliutil]] · [[dec-facade-parity]] · [[parity-model]] ·
repo:web/docs-site/docs/surfaces/cli.md ·
repo:rust-packages/laterite-node/ts/cli.ts ·
repo:rust-packages/laterite-cli/src/render.rs ·
repo:packages/laterite/python/laterite/_cli.py ·
repo:tools/xcheck/emit_cli.py
