# CLAUDE.md

This file guides Claude Code (and any agentic contributor) working in this repository. It is the AI-assistant companion to `CONTRIBUTING.md`.

> **This repo is the development home.** `niko86/laterite` holds the shipped
> product **and** the knowledge base (`ags-wiki/`), and releases publish from
> here. The **shipped** product is the **AGS4** toolchain (validator + core +
> bindings + wasm + the `lat` CLI). The experimental **AGS5** strand (`.ags5db`
> DuckDB store + `.agsx` tar/zstd format) is a **dormant concept**, not shipped
> and not in this tree — represent it as an idea, never as a shipped feature.

## Knowledge base — consult the wiki first

The **why** — design decisions, format concepts, the crate map, the O-1..O-N
divergence catalogue, editions, and per-crate tool pages — lives in **`ags-wiki/`**
in this repo. **Reach for it before** answering an AGS4 question, changing
validator/parity behaviour, or touching the architecture (crate layout, the
wheel/dep/build split, the PyO3 or wasm boundary) — **and before asserting how any
part of this repo behaves**, in an issue, a PR body, a review comment or a triage
note.

That last trigger is the one most easily missed, because it fires when you are
**not editing anything**, so neither of the others does. A wrong claim published to
the tracker outlives the session that made it and gets acted on by someone else.
And much of the wiki — `concepts/`, `design/`, `tools/`, `strategies/` — is about
how the **repo** works (CI, the docs gates, e2e, testing strategy) rather than how
AGS4 does, so "not an AGS4 question" is not a reason to skip it. Worked example: an
issue was filed claiming a docs gate read a marker nothing consumed;
`ags-wiki/concepts/docs-site.md` already described the two-gate split that made it false.

**To find what covers the files you are about to change — or the files a claim you
are about to publish is about** — ask; don't guess from filenames, and don't assume
nothing covers them:

```bash
uv run --no-project python ags-wiki/.bootstrap/librarian.py --paths <files…>
```

Under a second, no build. It inverts the `repo:` citations already on the pages
and prints them ranked, with their titles, marking a hit that comes only from a
page citing a parent *directory* as `(directory only — may not describe this
file)`. A stem lookup cannot answer this: the page covering
`rust-packages/laterite-ags4-reference/src/dict.rs` is called
`edition-resolution`. It is a lookup, not a gate — nothing checks that you ran
it.

For orientation rather than lookup: `ags-wiki/start-here.md`, and
`ags-wiki/concepts/crate-map.md` is the keystone crate map.

Treat a page as a pointer, not gospel: verify a load-bearing claim against the
repo authority it cites (`observations.json`, `ags_dictionary.json`, the validator
rule modules) before relying on it — code can move under a page.

**Adding or changing an O-N divergence record:** `observations.json` is the
source of truth and every view of it is generated, so read the docstring of
`tools/gen_observations.py` first. It carries the record shape, the house style,
the wiki page each record needs, and the commands that regenerate and check them.

> Private, dev-only notes (CI/runner operations, the dormant AGS5 strand, the QA
> tool design pages, session-workflow recipes) are **not** in this public repo —
> they live in the private satellite checkout. If a `CLAUDE.local.md` is present
> (gitignored), it points to them.

## Commands

Everything goes through `uv` — this is a uv workspace, not a plain venv project.

```bash
uv sync                                          # install laterite + dev deps
uv run pytest packages/laterite/tests -q         # the shipped wheel's own tests
cd packages/laterite && uv run --no-sync maturin develop --release --uv  # rebuild the PyO3 wheel
uv run pytest packages/laterite/tests/test_certificate.py -v         # one file
uv run pytest packages/laterite/tests/test_certificate.py::test_xxx -v   # one test by node id

uv run ruff check .                              # lint (the only linter; CI runs this exact command)
uv run ruff format --check .                     # format gate (CI enforces it)
uv run ty check                                  # Astral `ty` type-faithfulness gate over the shipped package

uv run lat validate delivery.ags --json          # the shipped AGS4 validator CLI (laterite-cli)

cargo run -p laterite-ags4-corpus-qa -- check <file-or-dir>   # dual-validate against python-ags4:
                                                 # each side's rules + per-rule counts + the parity
                                                 # verdict. A directory sweeps recursively. This is
                                                 # how you compare the two engines on real files.

./tools/run_python_ags4_tests.sh                 # python-ags4's own suite vs laterite.compat
                                                 # (parity oracle; needs ../ags-python-library cloned from GitLab)

uv run --no-project python tools/ci_failures.py <pr>   # a red PR: each failed check's step + error lines, one call
```

**Run the gates before pushing, in this order.** `tools/check_changelog.py --base
origin/main` **first** — it is surface-independent, so it is the one a
"what did my change touch?" reading misses. Then `git add -A`, because the
tracked-file scanners (`check_doc_refs.py`, `check_issue_refs.py`, the generator
`--check` gates) are blind to a new file that is still unstaged and will report
green over it. Then the touched surfaces' full sets — lint AND format AND types AND
tests, not whichever one seems relevant. Derive that list from the workflows rather
than from the diff: a default-feature clippy cannot see a broken `#[cfg]`, and node
carries its own prettier. `uv run --no-sync python tools/local_gates.py` derives it
(changelog gate first; `--run` runs it; `--help` for the rest).

The changelog gate **refuses to report success on an empty diff** ("a gate that sees
no diff has checked nothing"), so run it against a commit, not a dirty tree — a pass
before you commit is not a pass.

The python-ags4 parity runner shims `python_ags4` to `laterite.compat`. The
`parity` CI gate (`.github/workflows/parity.yml`) enforces the failing SET **by
identity** (`parity-known-failures.json`, `tools/check_parity.py`) — a required
merge check.

**Three programs answer to `lat`**: the shipped Rust binary (`laterite-cli`), the
wheel's console script, and the Node launcher. They are the same tool **by contract,
not by construction** — one guide, mirrored into each package and gate-held
byte-identical — so a gate that resolves `lat` from `PATH` tests whichever one the
environment happened to put there. Name the one you mean: `LAT_BIN` is how
`tools/gen_doc_outputs.py` is pointed at a specific binary, and it prints what it
resolved rather than assuming.

The dev workspace floor is Python ≥ 3.12 (`requires-python` in the root
`pyproject.toml`), matching the shipped wheel. There is **no `.python-version`**
— this line used to claim the dev interpreter was pinned to 3.14 by one, and no
such file has ever been tracked. The **shipped** `laterite` wheel is
**abi3-py312** → installable on **≥ 3.12** (green on 3.12/3.13/3.14).

**Dep-shape split:** what `pip install laterite` and each extra bring is a
user-visible contract, set out in `ags-wiki/tools/laterite.md` under *Install &
dependency shape*. Read it before touching a dependency or an extra in
`packages/laterite/pyproject.toml`.

## Architecture

This section is the *how*; the **why** is in the wiki (see above), starting at
`ags-wiki/concepts/crate-map.md`.

**AGS group definitions live in one JSON file** (`ags_dictionary.json`) and
everything else is generated from it. Before adding a group or touching that
codegen, read `ags-wiki/tools/laterite-ags4-reference.md`, *Adding an AGS group*.

`ags-wiki/concepts/crate-map.md` names every workspace crate and its edges; the
shipped Python import surface is in `ags-wiki/tools/laterite.md`, *Public import
surface*. The synthetic-AGS4 generator, forge, is its own repo
(`niko86/laterite-forge`); the perf workflows and bench tools run its pinned
release binary through `tools/fetch_forge.py` and never build it.

Distribution & language strategy: `lat` is the shipped Rust binary
(`tools/build-rust.sh`); the Python `laterite` package is the primary library
surface + parity oracle. The intended Rust↔Python boundary is **Rust drives
Python** (PyO3 / embedded), never the reverse — see
`ags-wiki/design/dec-rust-drives-python.md`.

## Conventions

The rules a change is held to are in `CODING_STANDARDS.md`. Read it before
writing a comment, a doc or wiki page with a number in it, a gate, or an issue
reference, and when reviewing a diff.

`output/` is gitignored working space.

### Working in this environment (tool-call hygiene)

- **Small batches.** Parallelize only genuinely independent, read-only calls, and
  keep it to a handful. Never put many mutating calls in one message.
- **No mixed-dependency batches.** If step B reads what step A wrote (write →
  reindex → lint → commit → push), make them separate, sequential,
  individually-checked calls — one failure in a batch cancels its siblings.
- **Absolute paths always.** Don't rely on cwd.
- **Keep each Bash call plain.** In a worktree-isolated session the harness refuses
  any command it cannot verify stays inside the worktree — compound pipelines, `for`
  loops, heredocs feeding a second command, output redirects. One command per call
  costs a round trip; a refused one costs two and returns nothing.
- **Verify against disk/git, then act.** When results look off, re-read the file
  or `git status` *first*, in its own step. Git state is the source of truth, not
  a possibly-stale tool echo.
- **Disk is tight here.** `rust-packages/target/debug` balloons (DuckDB + PyO3).
  Reuse the workspace target dir; reclaim with `rm -rf target/*/incremental`
  before heavy builds.
- **Branch hygiene.** Reconcile in one read-only pass at session start and after
  PR merges: `git fetch --all --prune`, fast-forward `main`, delete merged local
  branches; surface stale remote branches for the owner rather than deleting.
  At session start, also read `gh issue list --label tracking --state open`: a red
  nightly opens or updates one (`tools/issue_tracker.py`), and that issue is the
  only place it says so (#1433 sat three days unread).

## Agent skills

Configuration the installed engineering skills read. These files answer *where*
things live; they do not restate the rules above.

### Issue tracker

GitHub issues on `niko86/laterite`, via the `gh` CLI. External PRs are **not** a
request surface. See `docs/agents/issue-tracker.md`, which also carries the PR
rules a skill would otherwise get wrong (every change goes through a PR, the
maintainer merges, a stacked PR runs zero CI).

### Triage labels

The five canonical roles, each label string equal to its name; all five exist
on the repo. `tracking` marks an issue that is not itself a ticket, so it
takes no state role. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context, but **not** the usual `CONTEXT.md` + `docs/adr/` layout — this
repo's domain layer is the wiki, so `ags-wiki/start-here.md` stands in for
`CONTEXT.md` and `ags-wiki/design/dec-*.md` for the ADRs. See
`docs/agents/domain.md`.
