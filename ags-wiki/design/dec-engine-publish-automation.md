---
type: decision
title: "How the engine tier publishes: not release-plz, yet — and the one trigger that changes it"
status: accepted
tags: [design, decision, release, crates-io, versioning, ci]
decided: 2026-08-19
supersedes: []
from_gap: []
related: [dec-rust-api-crates-io, dec-monorepo-structure, crate-map, laterite-cli, reliquary]
sources:
  - "https://release-plz.dev/docs/config"
  - "https://github.com/release-plz/release-plz/tree/release-plz-v0.3.160"
---

# How the engine tier publishes: not release-plz, yet

## Context

Three registries carry this project, and they are not equally guarded. PyPI and
npm publish from `release.yml` behind trusted publishers and an environment
approval. crates.io — the **append-only** one, where a version can never be taken
back — is the only tier published from a checkout on the maintainer's machine, by
`repo:tools/publish_crates.py`. `cargo publish` appears nowhere in
`.github/workflows/`.

Beta brings outside attention to releases, and whatever the path is at that
moment becomes "the process". `release-plz` is the obvious candidate to automate
it, so the question was asked before the answer calcified: adopt it, or record why
not.

Spiked read-only against release-plz `release-plz-v0.3.160` and this tree — see
[#216](https://github.com/niko86/laterite/issues/216). **The findings live in that
issue's spike comment**, which is the primary source; this page records the
decision and the conditions that would reopen it.

## Options considered

1. **Full adoption** — `release-plz release-pr` derives the version from commit
   subjects, `release-plz release` publishes.
2. **The publisher half only** — keep `bump-version.sh engine` deciding the
   number and `changelog.json` owning the prose; use `release-plz release` purely
   to publish what the manifests already say.
3. **Neither, for now** — keep `publish_crates.py`.

## Decision

**Option 3 — not yet.** Option 2 is recorded as the reversible half-step, and is
what the reopening trigger below should be measured against.

## Why

The mechanical fit turned out **substantially better** than the issue that asked
the question assumed, and that is the part most at risk of being lost:

- **Subset scoping needs zero configuration.** The product crates carry
  `publish = false`, and release-plz's package set is publishable packages only.
- **Lockstep is native, not something to fight.** `version.workspace = true` is a
  first-class case; adopting it would not force per-crate semver.
- **`changelog.json` can stay sole SSOT** — `changelog_update = false` writes no
  file.

So the objection is not fit. It is that full adoption changes what a version
*means* here: the number stops being a decision and becomes a derivation from
commit subjects, on a history where a substantial share of commits carry no
conventional type and several house-invented ones are in use. That is recoverable
with custom increment regexes — a new configuration surface which is silent when
wrong. It also tightens 0.x semantics in a way the current scheme does not
(`feat:` would take the patch, not the minor), and it puts **two** release
automations on one repo where today there is one script with a required first
argument.

Against that, the cost of waiting is one hand-run publish per engine release.

## What would reopen it

Two conditions were considered; only one needs watching.

- **The engine stops being lockstep.** Structurally impossible today — every
  engine crate is `version.workspace = true`. It cannot arrive by accident, only
  as a deliberate decision, and that decision reopens this question by itself.
  Nothing needs to watch for it.

  > [!note] This trigger fired: per-crate landed 2026-08-30 (#781)
  > Every published crate now carries its own `version`
  > (`tools/release/bump_crate.py` moves one; the lockstep files are retired),
  > so this page's question is REOPENED as #781 predicted — and #781 already
  > frames it: the owner's model wants a **nightly per-crate cut decision**
  > (derive each crate's part from its API snapshot, cut when warranted,
  > fail fast on a compile error and publish nothing on a partial build),
  > which is release-plz's native shape. The decision to make is now
  > **build vs adopt**: `release_status.py` already derives per-crate verdicts
  > nightly (the build half's report exists), and Trusted Publishing already
  > owns the upload, so what release-plz would add is the cut itself. Decide it
  > on #781's step 4, and record the answer here.
  >
  > **Answered 2026-08-30: BUILD.** See "The reopened question, answered" below.
- **The crates.io publish needs to leave the maintainer's laptop.** The stronger
  trigger, and the one that was being tracked — see
  [#463](https://github.com/niko86/laterite/issues/463), which carries the
  evidence and records the publisher-half-step as the alternative it was measured
  against. That framing is deliberate: adopting release-plz stays **one decision**
  away rather than one investigation away.

  > [!note] The trigger fired, and release-plz was not what answered it
  > #463 moved the publish into `repo:.github/workflows/publish-crates.yml`,
  > authenticated by crates.io Trusted Publishing — an OIDC exchange with no
  > stored token, the same shape `pypi-publish` and `npm-publish` already use.
  > What changed under this page is the registry, not the tool: crates.io shipped
  > trusted publishing after the spike, so the half-step that made release-plz
  > attractive here (someone to hold the credential) stopped being needed at all.
  >
  > So the condition is **spent**, not pending. Adopting release-plz is now a
  > plain decision with nothing waiting on it, which is a weaker case than the
  > one this page deferred — the manual step it would have refunded is gone.

**"When there are N crates" is NOT the trigger**, and recording that was half the
point of the spike. `publish_crates.py` derives its waves from the manifests on
every run — deliberately, so the dependency order is never stated twice — so
another engine crate costs nothing release-plz would refund.

## The reopened question, answered (2026-08-30)

Per-crate versioning landed and reopened this page, as #781 predicted. The
question narrowed to **build the nightly cut on `release_status.py`, or adopt
release-plz for it** — and the answer is **build**, tracked in #806.

Two reasons, the first structural rather than a preference.

**The publish stays approval-gated, so `publish_crates.py` stays with it.** That
spends release-plz's strongest advantage before the comparison starts. This page
already recorded why: crates.io shipped Trusted Publishing after the spike, so
the half-step that made release-plz attractive — someone to hold the credential —
stopped being needed at all. What remained was the cut alone.

**And it would supply the cut from weaker evidence.** release-plz derives the
version part from conventional commit subjects; #216's spike measured that a
substantial share of recent commits carry no conventional type, and that 0.x
semantics tighten under it. This repo's part comes from the `cargo-public-api`
snapshot — the public surface itself, and the only source that can see an
addition at all, since `cargo semver-checks` has no `function_added` lint.
Adopting would mean a second release automation replacing better evidence with a
proxy, and inheriting the spike's unverified list, chiefly whether
`--manifest-path` carries a workspace below the git root.

**What building costs, stated so it is not discovered later:** the cut logic
becomes ours to own, and it is subtler than a snapshot diff. Its baseline must be
the last **published** version rather than the last stamp — measuring from a
stamp that never published reports a bump as owed when the standing number
already covers it, which is a wrong verdict a human shrugs at and a machine acts
on. #806 carries that as a prerequisite rather than a follow-up.

**What the decision does not change.** The dispatch becomes automatic; ~~the
`crates` environment approval does not. That gate is the reason this page's
earlier consequence could be struck through, and nothing here reopens it.~~
**Overtaken 2026-09-03** — the approval retired; see the section below. The
struck-through consequence stays honoured by a different gate: the PR merge.

## The approval retires (2026-09-03)

The `crates` environment keeps its branch policy and its Trusted Publishing
OIDC binding, and loses its required reviewer: a dispatched run executes
unattended. Owner-decided, on the observation that every version stamp reaches
`main` through a PR the owner reviews and merges — so the environment approval
was a second look by the same person, adding latency and no judgement.

The trigger was the 2026-09-02/03 release round (#849), where the approval
gate's pending window did active harm twice:

- A run approved **before** its bump PR merged published `laterite-ags4-merge`
  0.12.2 and `laterite-ags4-trust` 0.13.2 with the old floors, minting a
  second ring of owed bumps (#888) that one merged-first run would not have —
  the "publishes `main` as of approval time" staleness this page already
  recorded, exercised in the other direction.
- The same mid-CI publish raced `cargo semver-checks`' baseline choice on the
  open PR and stranded two superseded versions (#887).

With no reviewer there is no pending window: a dispatched run reflects `main`
at dispatch time, and the nightly's cancel-stale-then-dispatch loop becomes a
defensive no-op rather than a staleness bound. What still stands between a
keystroke and the append-only registry: the PR gates on everything that moves
a stamp, the owner's merge, `check_package_contents --verify-buildable` inside
the publish workflow before the first upload, and the publisher's own
wave-by-wave build-and-resolve discipline. What is deliberately given up: a
human pause between "stamped on `main`" and "on crates.io". `pypi` and `npm`
keep their reviewers — the product trains are tag-driven and carry no
equivalent per-stamp PR review.

## Consequences

- `repo:tools/publish_crates.py` stays, and stays the only publish path for the
  engine tier. ~~`engine-version.toml` and its guard test stay with it.~~
  **Overtaken 2026-08-29:** #781's per-crate versioning (landed in #795)
  retired the lockstep pin file; bumps go through
  `repo:tools/release/bump_crate.py` now.
- ~~The highest-consequence manual step in the release process remains manual, on
  the one registry that cannot be corrected after the fact.~~ **Paid, in #463.**
  The publish runs from GitHub behind the `crates` environment's reviewer, so the
  append-only registry is now the one with an approval in front of it rather than
  the one without. ~~What stays manual is the *dispatch* and the approval, which
  is the point of them.~~ **Overtaken twice:** the dispatch went automatic with
  the nightly cut (2026-08-30, below), and the approval retired 2026-09-03
  (section above) — the manual act is the PR merge that moves a stamp.
- **The cut is ours to build (#806), and the nightly gains a second duty.**
  The same report that says a bump is owed also says a publish is owed, so one
  derivation drives both — opening a cut PR, and dispatching the approval-gated
  publish for anything stamped but absent from the registry.
- **The report reads the registry now (#801).** `repo:tools/release/release_status.py`
  looks each crate's stamp up in the crates.io sparse index, so *stamped here but
  never published* — the state the manual-dispatch shape leaves reachable, and
  which `laterite-ags4-emit` 0.12.0 sat in unnoticed — is reported rather than
  invisible. That is evidence for the build-vs-adopt question above, not an answer
  to it: it closes the detection gap, and says nothing about who should run the cut.
- **Built, 2026-08-30.** The cut ships as `repo:tools/release/engine_cut.py`
  over `repo:tools/release/release_status.py`'s derivation, run by the
  nightly's `engine-cut` job (which replaced `release-owed`, keeping its
  reporting duty). Three things the build settled beyond the design table:
  - **The baseline is the published tarball's own commit**
    (`.cargo_vcs_info.json` from static.crates.io), not the stamp commit — the
    prerequisite's first cut used the stamp and immediately over-reported emit
    (+7 −4 already on the registry). When the tarball's commit cannot be
    placed in history, an API/code delta is reported but never acted on.
  - **The API delta is measured on one toolchain (#998).** A snapshot text
    diff is only valid when both sides were rendered on the same rustdoc
    nightly. #988's re-render read as `+30 −30` per crate, and the 2026-09-30
    cut spent twelve minors on no API movement. The cut now reads the nightly
    pinned in `repo:tools/check_public_api.py` at the baseline commit. If it
    differs from HEAD's (or predates the pin) and the text moved, both sides
    are rendered with `cargo public-api diff <published>` on HEAD's nightly.
    A render that cannot run sends the crate to a human. Every report names
    each crate's measure.
  - **An addition takes a patch (#1477, 2026-12-18).** The API delta gave
    any addition a minor until then, and a minor leaves every `^0.y` pin
    behind, so #1461's one new function in types would have re-cut every
    crate pinning types. Cargo reads an added public item as a z change on 0.y.z,
    and `RELEASING.md` already did for the product. A removal, a stale pin
    and a public dep move keep the minor. A breaking addition shows here
    as added lines only, so `repo:tools/check_semver.py` is what catches it.
  - **A fourth signal existed that no crate-local reading has**: a
    `[workspace.dependencies]` floor moved past the pins a published sibling
    carries (#809 — three crates stranded with every local gate green). The
    sparse-index rows carry each version's requirement ranges, so the cut
    derives it, and ci.yml's repo-gates run the same check per PR,
    failing only debt the PR introduces.
  - **The cascade a cut causes is applied in the same run (#1043,
    2026-10-10).** The derivation above reads the registry as it stands, so
    it cannot see the pins a bump made *that night* strands. Those were
    pushed onto the cut branch by hand (#953: three patches; #1031: two
    rounds; #1065: three) and thrown away by the next nightly rebuild.
    `repo:tools/release/engine_cut.py`'s `--cascade` now runs the coherence
    reading after the owed bumps, bumps every engine crate it names, and
    repeats. ~~Each bump is a patch.~~ **Since #1073** it is a minor when the
    crate's committed API snapshot names the moved dep — the same rule the
    derivation now applies to any incompatible move of a dep the API names,
    which a version-free snapshot showed as `+0 −0` (validator 0.19.2 was cut
    a patch over `parse ^0.13` → `^0.14`). Until #1194 that derivation read
    only `laterite*` deps, by their own crate path, so arrow 59 → 60 in
    types and emit went unseen. A snapshot names a type where it is
    *defined* (`arrow_array::`, never `arrow::`). So every dep now counts,
    and `Cargo.lock` lets a dep claim the crates it pulls in. Moves judged
    private are counted on every report, along with deps that have no
    readable requirement. **Since #1466** the cascade judges by the same
    function (`api_names` in `repo:tools/release/release_status.py`), with the
    same lock and deps. It had kept its own copy, which looked only for the
    dep's own path, so hostopts, which reaches reference's types through
    validator, would have been cut a patch that the stamps gate then failed.
    **Since #1464** a patch the cascade gave is judged again in each later
    round, against every pin the crate's *published* version carries that
    the floors now leave behind. On #1463, excel and merge were patched in
    round 1 for types, which their APIs do not name. In the same round core
    and emit took minors, which their APIs do name. Once stamped ahead of the
    registry the two no longer read as stranded, so nothing judged them
    again, and the stamps gate failed the cut PR. Such a patch is now
    re-stamped a minor.
    At most two rounds per published engine crate (its bump, then at most one
    re-stamp): a round that adds no new crate and re-stamps none, or the
    limit, fails the job before the PR step. The cut PR lists
    the cascade apart from the owed bumps, each with the floor that caused it.
  - **The facade is asked, never cascaded (#1073).** The coherence reading
    skipped every non-engine crate, so a floor that stranded the facade's
    published pins passed without a word. It is asked now. The PR gate
    *warns* of a *product release owed* and does not fail. The cascade lists
    it in the cut PR body (the tracker carries a standing one) and never runs
    `bump_crate.py` on it, because the facade carries the product number,
    which only a product cut moves. It warns rather than fails by the owner's
    decision. #1068 broke because a *patch* carried an incompatible floor move
    that the facade's caret then resolved to. The public-dep rule above makes
    that move a minor, which the caret never reaches, so a stranded facade is
    stale, not broken, and when to cut the product release is a release
    decision, not something a merge gate should force.
  - **Publish dispatch is automatic nightly** for stamped-but-absent crates —
    the facade among them since #1073, once a product cut has stamped it;
    before that its publish waited on a by-hand dispatch (0.14.1's did) —
    cancelling any stale pending run first — a pending approval publishes
    `main` as of *approval* time, so nightly re-dispatch bounds that staleness
    to one night. ~~The `crates` environment approval is unchanged.~~
    **Overtaken 2026-09-03** — the approval retired (section above); the
    cancel loop stays as defence against a run ever stuck `waiting` again.
  - **A stamp is held to its required part (#1147).** An **under-bump** is a
    stamped bump smaller than `required_part`, both measured from the
    published baseline (the published tarball's commit). #1128 stamped
    `laterite-ags4-emit` 0.20.5, a patch, over a move to `validator ^0.21`
    that emit's API names. `required_part` already said minor. The cut owed
    emit a bump, but the publish dispatch uploads every stamp the registry
    lacks, so 0.20.5 went up beside the crates that were owed, and the
    published facade stopped compiling. Coherence only asks whether
    requirements can be satisfied, and the dispatch only asks whether a
    version is on the registry, so neither could see it.
    `repo:tools/release/release_status.py`'s `stamp_reading` is the one check,
    run in two places. ci.yml's repo-gates run `--check-stamps`, which fails
    on an under-bump and names an over-bump, a stamp with no publish-commit
    baseline and an unreachable crate without failing. The nightly's publish
    step refuses the **whole** owed set on an under-bump, on any crate it
    could not measure, or on an owed stamp with no publish-commit baseline
    (#1155): the gate skips that stamp, but the publisher would upload it
    unjudged. **Since #1475** the under-bump message also says that a stamp
    the nightly cascade made is the cascade's bug to file: #1031 and #1455
    re-stamped such stamps by hand, as the message's `bump_crate.py` line
    said, and the cascade's bug went unfiled until #1464. A first publish
    has nothing to measure from and does not refuse. The step fails the
    job after the cut PR has opened. It covers engine crates and the
    facade, and has no escape hatch. A wrong
    patch already on the registry is out of its reach: the cure there is a
    yank.
- **Rollout state: ~~answer-only, as the design row requires~~ PROMOTED to PR
  mode, 2026-09-03.** The design row's condition — the cut must be seen to
  agree with a human across real cuts before it acts — was met by the #849
  round: the two cuts a human ran by hand (#886: emit + validator; #888: the
  merge + trust floor cascade) matched the nightly's derivation command for
  command. `ENGINE_CUT_MODE=pr` is set, with `ENGINE_CUT_TOKEN` (a
  fine-grained PAT, contents + pull-requests write) — with the default
  `github.token` a bot-created PR triggers **no** workflows, its required
  checks never report, and it cannot merge. That answers the spike's "can a
  bot PR satisfy every required check" unverified item: not with the default
  token, by design. Two operational notes from the promotion:
  - The PAT's **expiry is the mode's maintenance point**: an expired token
    fails the cut-PR step loudly in the nightly rather than falling back, so
    the failure is heard (`notify` needs the job), but the fix is a human
    re-minting the token.
  - `repo:tools/release/bump_crate.py`'s faithfulness check runs
    **project-free** (`--no-project --with pytest --with pyyaml`, addopts
    shed): the engine-cut job deliberately never syncs the dev environment —
    a sync would build the PyO3 wheel — and the first promoted run would have
    found `--no-sync` pointing at an environment that does not exist there.
  - **A by-hand bump re-runs the two release gates itself.**
    `repo:tools/release/bump_crate.py` ends by asking the coherence and stamp
    readings and printing the next bump they name, exiting non-zero while one
    is owed. A contributor used to have to remember to re-run both gates
    after every bump, and a patch that owed a minor reached CI three times
    before it was right. An unanswered registry concludes nothing and does
    not fail. The cut passes `--no-check` on every bump it scripts, in the
    nightly and in `cut-release.sh` alike: the cascade is already the loop
    that settles the debt, and a per-bump re-run would stop it at the first
    bump that leaves one owed.
  The nightly cut PR lands only through the owner's merge; with the `crates`
  approval retired (above), that merge is the one human act in an engine
  release.
- **Pre-upload build verification is wired** (`check_package_contents.py
  --verify-buildable` in publish-crates.yml, before the first upload): a
  wave-3 compile failure no longer strands waves 1–2 on the append-only
  registry. Its stated ceiling stands — a crate whose deps' new floors are not
  yet on the registry is unverifiable before its wave, and the skip prints.

## Unverified

Stated rather than assumed, because a future adoption should start by proving it:

- Whether `--manifest-path` works end to end for a workspace **below** the git
  root, which is this repo's shape (`rust-packages/`). The flags exist and the
  types support it; no documentation covers the case and the spike ran nothing.
  **The single highest-value thing to prove before any adoption.**
- Whether a bot-authored release PR can satisfy every required check.
- Whether any post-update hook could keep a file like `engine-version.toml` in
  step — absent from the config reference and the JSON schema, which is weaker
  than a doc saying so.
- Behaviour on a **squash-merged** release PR, which is how this repo merges.
- What crates.io trusted publishing requires, and whether it composes with
  environment approvals the way the PyPI and npm ones do.

## One hazard to carry forward

release-plz's default tag template flips to `v{{ version }}` for a
**single**-package workspace. This repo's PyPI release train already owns `v*`
(`repo:RELEASING.md`), so any adoption must set `git_tag_name` explicitly rather
than rely on the default — a tag collision here would fire the wrong publish
workflow.
