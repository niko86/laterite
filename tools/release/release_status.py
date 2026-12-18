"""What is unreleased, on both tiers — and what part the next bump should be.

## Why this exists

The product tier moves only when someone runs `bump-version.sh`; each published
engine crate moves only when someone runs `bump_crate.py` on it (per-crate since
#781). Nothing bumps on merge, which is correct —
a release is a decision, not a side effect. But nothing said a release was
*owed* either, and the two drifted: between engine 0.9.0 (#184) and this being
written, the product shipped three times (0.10.0, 0.10.1, 0.11.0) while the
engine stayed put and accumulated four figures of public API. crates.io
consumers — and `laterite-duckdb`, which pins the engine crates from the
registry — were that far behind what every `pip install laterite` user ran.

That is a *reporting* gap, not a scheme gap. This is the report.

## Where the numbers come from

The bump part is DERIVED, from the two records this repo already keeps and
already gates:

* `tools/release/public-api/*.txt` — committed `cargo-public-api` snapshots, the
  factual public surface per published crate — and, since #781, the census of
  the per-crate engine tier: one snapshot, one crate, one verdict. A `+pub` line is an addition, a
  `-pub` line is a removal. This is the only source for the additive axis:
  `cargo semver-checks` has **no `function_added` lint at all**, so an addition
  is invisible to it by construction (it also skips every `minor` lint when
  baseline and current versions match, which they always do between releases).
* `changelog.json` — every PR is forced to add an entry under a Keep-a-Changelog
  section by `tools/check_changelog.py`, so the sections are a complete record
  of what kind of change landed.

The engine baseline is the last **published** version, not the last stamp
(#806's prerequisite): a delta measured from a stamp that never published
reports a bump as owed when the standing number already covers it — a wrong
verdict a human shrugs at and a machine acts on. When the registry gives no
answer, the delta falls back to the crate's own last stamp and the cut
concludes nothing from it.

## The cut, and the signal no crate-local reading has

Since #806 this also derives the ACTION per engine crate — bump, publish,
needs-a-human, or nothing — which is what the nightly cut executes. Three
signals feed the owed part: the API delta (a break takes a minor under 0.x and
an addition a patch, #1477; never a major — a one-way door to 1.0.0), code changed
under the crate with no API movement (patch), and the one #809 proved
invisible to everything crate-local: **a dependency's floor moved past the pins
the registry froze**. In-tree the laterite deps are `path` deps and always
unify, so the workspace compiles, every gate passes, and the published graph is
still incoherent — a consumer mixing two crates gets two copies of the moved
dep. The sparse-index rows carry each published version's requirement ranges,
so the answer is derived from data this report already fetches.

The two answer different questions and neither is authoritative alone. The
snapshots are facts about the Rust API and say nothing about the wheel's Python
surface; the changelog is reader-facing prose and cannot tell a CLI flag from a
`pub fn`. So both are printed, the engine verdict is the part `required_part`
derives from the snapshots (#1482), and the product verdict is taken from the
changelog — each from the source that can actually see it.

## Scope — what this does NOT look at

* **The product's own API surface is not measured.** There is no committed
  snapshot for the Python or Node surface the way there is for the crates, so
  the product verdict rests on changelog sections alone and is a suggestion
  rather than a derivation. `modality.json` is the nearest thing and is a
  capability register, not an API diff.
* **`laterite-duckdb` is a separate repo and is not inspected.** It pins the
  engine crates from crates.io, so it is downstream of an engine publish; this
  reports that it will need attention, never that it has had it (#717).
* **crates.io is read; PyPI and npm are not.** Each engine crate's stamp is
  checked against the sparse index — what `cargo` itself resolves against — so
  "stamped here, never published" is a reported state rather than an invisible
  one. It was invisible, and not theoretically: `laterite-ags4-emit` 0.12.0 was
  stamped, written up as published, and absent from the registry, with nothing
  in the tree able to notice. The product tier keeps the old blind spot,
  because nothing here asks PyPI or npm — a stamped product version whose tag
  was never cut is still invisible (0.8.1/0.8.2 exist in git and on no
  registry).
* **A failed registry read is not a finding.** Unreachable travels to the
  render as its own state and is never folded into "unpublished": a nag that
  cries publish-owed because a runner lost DNS is a nag that gets switched off.
  How many crates went unasked is printed on every run.
"""

from __future__ import annotations

import argparse
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import tomllib
import urllib.error
import urllib.request
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, NamedTuple

if TYPE_CHECKING:
    from collections.abc import Callable

ROOT = Path(__file__).resolve().parents[2]
SNAPSHOTS = ROOT / "tools" / "release" / "public-api"

# The snapshot tool owns the pin and the facade's name; read both from it
# rather than restating them here. Stdlib-only, so the project-free nightly
# job can import it.
sys.path.insert(0, str(ROOT / "tools"))
import check_public_api as cpa  # noqa: E402

#: Where the rendering nightly is pinned, read at a commit by `pin_at`.
PIN_SOURCE = "tools/check_public_api.py"
CHANGELOG = ROOT / "changelog.json"
ENGINE_MANIFEST = ROOT / "rust-packages" / "Cargo.toml"
PRODUCT_MANIFEST = ROOT / "pyproject.toml"

#: The sparse index rather than the JSON API: this is what `cargo` resolves
#: against, so "present here" is exactly "a consumer can depend on it", and it
#: is CDN-served rather than governed by the API's crawler policy.
REGISTRY_INDEX = "https://index.crates.io"
#: Where the published tarballs live — the only place that records WHICH commit
#: a published version was built from (`.cargo_vcs_info.json`).
STATIC_CRATES = "https://static.crates.io/crates"
#: Shared with tools/release/trusted_publishing.py, so the release tooling
#: reaches crates.io under one recognisable identity.
UA = "laterite-release-tooling (https://github.com/niko86/laterite)"
REGISTRY_TIMEOUT_S = 10

#: Registry state -> what the verdict column shouts. `ok`, `unknown` and
#: `skipped` deliberately say nothing there: one needs no action and the other
#: two are absences of knowledge, which the footer reports as counts instead.
REGISTRY_FLAG = {
    "owed": "PUBLISH OWED",
    "new": "FIRST PUBLISH OWED",
    "yanked": "STAMP IS YANKED",
}

#: Changelog section -> the smallest bump that section justifies.
#:
#: `removed` is the only unambiguous major: a feature that is gone breaks whoever
#: used it. `changed` is NOT mapped to major even though it can be breaking —
#: Keep-a-Changelog's "changes in existing functionality" covers both a reworded
#: message and a signature that moved, and a verdict that shouts MAJOR on every
#: release because some entry landed under `changed` is a verdict nobody reads.
#: It is reported separately instead, as the section a human has to look at.
SECTION_BUMP = {
    "removed": "major",
    "changed": "minor",
    "deprecated": "minor",
    "added": "minor",
    "fixed": "patch",
    "security": "patch",
}

#: The section whose entries cannot be classified from their section alone.
AMBIGUOUS = "changed"
ORDER = ["major", "minor", "patch", "none"]

# --- the report's shape ------------------------------------------------------
#
# One typed record per crate instead of a 17-string-key dict: the renderers,
# the nightly's `engine_cut` accessors and two hand-mirrored test fixtures all
# read the same keys by string, so a typo was a silent wrong answer at a
# distance and #802's three new keys had to be threaded through both fixtures
# by hand. Frozen dataclasses make the typo an AttributeError at the line that
# made it, and the fixtures collapse to `dataclasses.replace(DEFAULT, **kw)`.
#
# The field ORDER is the `--json` wire order (`dataclasses.asdict` preserves
# it, and nightly.yml's later steps read that file) — append, don't reorder.


@dataclass(frozen=True)
class CrateStatus:
    """One engine crate's row, exactly as `--json` serialises it."""

    crate: str
    version: str
    last_stamp: str
    registry_state: str
    registry_latest: str
    api_added: int
    api_removed: int
    api_removed_names: list[str]
    tier: str
    published_live: str
    delta_baseline: str
    code_changed: bool
    deps_behind: list[str]
    part_required: str
    cut_action: str
    cut_why: str
    api_delta_source: str
    #: `publish` | `stamp` | '' — what `delta_baseline` was measured from. The
    #: stamp check (#1147) trusts only `publish`, so it is a field, not a parse.
    baseline_kind: str
    #: Why `part_required` is what it is, whatever the cut does with it.
    part_why: str
    #: Deps that moved incompatibly but that the API snapshot does not name, so
    #: the move was judged private (#1194). Said on every run, never dropped.
    deps_moved_private: list[str]
    #: Deps with no readable requirement (bare `path`/`git`): not judged at all.
    deps_unread: list[str]


@dataclass(frozen=True)
class ProductStatus:
    version: str
    last_stamp: str
    verdict: str


@dataclass(frozen=True)
class Report:
    engine_crates: list[CrateStatus]
    product: ProductStatus
    changelog_unreleased: dict[str, int]

    @classmethod
    def from_json(cls, data: dict) -> Report:
        """Rehydrate a `--json` file — how `engine_cut` reads the snapshot back."""
        return cls(
            engine_crates=[CrateStatus(**c) for c in data["engine_crates"]],
            product=ProductStatus(**data["product"]),
            changelog_unreleased=data["changelog_unreleased"],
        )


def sh(*args: str) -> str:
    """Run a git command from the repo root and return stripped stdout."""
    return subprocess.run(
        args, cwd=ROOT, capture_output=True, text=True, check=False
    ).stdout.strip()


def version_of(manifest: Path, pattern: str) -> str:
    m = re.search(pattern, manifest.read_text(), re.MULTILINE)
    return m.group(1) if m else "?"


def engine_crates() -> list[str]:
    """The published set, derived from the snapshots — one file per crate.

    The snapshot directory is already the census of what has a public API to
    answer for; a crate joining the publish set gains a snapshot in the same PR
    (check_public_api refuses otherwise), so there is no second list to forget.

    One file there is NOT a crate: `laterite.all-features.txt`, the facade's
    second snapshot (dec-facade-parity decision 4; the name is
    check_public_api.FACADE_ALL_FEATURES_SNAPSHOT). Exactly that file is
    excluded — nothing broader — so an unexpected stray in the directory still
    lands in the census and fails the tier guard loudly, instead of vanishing
    into a filter nothing reports on.
    """
    return sorted(
        f.stem for f in SNAPSHOTS.glob("*.txt") if f.name != "laterite.all-features.txt"
    )


def crate_manifest(crate: str) -> Path:
    return ROOT / "rust-packages" / crate / "Cargo.toml"


def version_of_text(text: str) -> str:
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
    return m.group(1) if m else "?"


def last_stamp(manifest: Path, anchor: str) -> tuple[str, str]:
    """The last commit that changed `anchor`'s version line in `manifest`.

    Matched on the VERSION LINE rather than on the commit subject, because both
    tiers commit the same `release: X` subject — `bump-version.sh` line 190 uses
    one message for both while telling the engine caller it wrote
    `release: engine X`. A subject grep cannot tell the tiers apart; a diff of
    the line that actually moved can.
    """
    rel = manifest.relative_to(ROOT)
    out = sh(
        "git",
        "log",
        "--format=%H %h %ad %s",
        "--date=short",
        "-L",
        f"{anchor}:{rel}",
        "--no-patch",
    )
    first = out.splitlines()[0] if out else ""
    if not first:
        return "", "(no stamp found)"
    sha, rest = first.split(" ", 1)
    return sha, rest


class ApiDelta(NamedTuple):
    """One crate's API delta, and which measure produced it (#998).

    `source` is `snapshot` (the committed snapshots' text diff), `render` (both
    sides rendered on HEAD's nightly) or `unavailable` (the render was needed
    and could not run; `note` says why, and the counts mean nothing).
    """

    added: int
    removed: int
    removed_names: list[str]
    source: str
    note: str = ""


def net_delta(lines: list[str]) -> tuple[int, int, list[str]]:
    """Net `pub` and `impl` lines: added, removed, and the removed lines' text.

    Net, not raw: a line removed and re-added verbatim is not a change to the
    surface. Shared by the snapshot text diff and `cargo public-api diff`,
    which lists a changed item as a `-`/`+` pair, so the two measures count
    alike.

    `impl` lines count because a method-less impl (`Copy`, `Eq`, `Error`, the
    auto traits) has no `pub fn` line to stand for it, so adding one was cut
    as a patch where the 0.x mapping wants a minor (#1023). An impl WITH
    methods is now counted twice, which cannot move a verdict: the mapping
    only asks whether anything was added or removed.
    """
    api = ("pub", "impl")
    added = {ln[1:] for ln in lines if ln[:1] == "+" and ln[1:].startswith(api)}
    removed = {ln[1:] for ln in lines if ln[:1] == "-" and ln[1:].startswith(api)}
    net_add, net_rm = added - removed, removed - added
    return len(net_add), len(net_rm), sorted(net_rm)


def pin_at(rev: str) -> str:
    """The rendering nightly pinned at `rev`; '' before #997 pinned one."""
    return cpa.pinned_nightly(sh("git", "show", f"{rev}:{PIN_SOURCE}"))


#: Generous: the render documents the published crate and its deps from
#: scratch. A render that times out is a failed render, not a zero.
RENDER_TIMEOUT_S = 900


def render_api_diff(
    crate: str, version: str, toolchain: str, *, all_features: bool
) -> list[str] | None:
    """`cargo public-api diff <version>` on `toolchain`: both sides, one renderer.

    It fetches the published `version` from crates.io, so the old side is
    what consumers actually have. `None` on any failure (no nightly, no
    `cargo-public-api`, the registry), never an empty list: an empty list
    would read as "no API change".
    """
    try:
        proc = subprocess.run(
            [
                "cargo",
                "public-api",
                "--manifest-path",
                str(ROOT / "rust-packages" / crate / "Cargo.toml"),
                *(["--all-features"] if all_features else []),
                "--omit",
                "blanket-impls",
                "diff",
                version,
            ],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
            timeout=RENDER_TIMEOUT_S,
            env={**os.environ, "RUSTUP_TOOLCHAIN": toolchain},
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0:
        return None
    return proc.stdout.splitlines()


def api_delta(
    since: str,
    crate: str,
    live: str,
    render: Callable[..., list[str] | None] = render_api_diff,
) -> ApiDelta:
    """Net public-API additions and removals in ONE crate since `since`.

    The cheap measure is the text diff of the committed snapshot. It is only
    right when both sides were rendered on the same nightly. A new nightly
    rewrites lines with no API change: #988's `-> Self` derives read as +30
    -30 and cut twelve minors with no API movement behind any of them. So:

    * same pin at `since` and HEAD: the text diff stands;
    * the text did not move at all: zero, whatever the pins. A re-render
      would have rewritten something;
    * otherwise (pins differ, or `since` predates the pin and the toolchain
      is unknown): render the published `live` version and HEAD on HEAD's
      nightly, and count that. If it cannot run, the delta is `unavailable`
      and the cut sends the crate to a human.

    Per crate since #781: the whole-directory diff this used to take collapsed
    eleven independently versioned surfaces into one verdict, which is exactly
    the reading lockstep imposed and per-crate versioning exists to retire.
    """
    if not since:
        return ApiDelta(0, 0, [], "snapshot")
    snap = SNAPSHOTS / f"{crate}.txt"
    diff = sh("git", "diff", f"{since}..HEAD", "--", str(snap.relative_to(ROOT)))
    counted = net_delta(diff.splitlines())
    pin_then, pin_now = pin_at(since), pin_at("HEAD")
    if (pin_then and pin_then == pin_now) or counted == (0, 0, []):
        return ApiDelta(*counted, "snapshot")
    mismatch = f"snapshots rendered on {pin_then or 'an unpinned nightly'} vs {pin_now}"

    def unmeasured(why: str) -> ApiDelta:
        return ApiDelta(0, 0, [], "unavailable", f"{mismatch}, and {why}")

    if not live:
        return unmeasured("no published version to render against")
    # The facade keeps two snapshots (default + all-features), so it renders
    # both; every engine crate's single snapshot is the all-features one.
    variants = (False, True) if crate == cpa.FACADE else (True,)
    lines: list[str] = []
    for all_features in variants:
        out = render(crate, live, pin_now, all_features=all_features)
        if out is None:
            return unmeasured(
                f"`cargo public-api diff {live}` on {pin_now} could not run"
            )
        lines += out
    return ApiDelta(*net_delta(lines), "render")


def index_path(crate: str) -> str:
    """`crate`'s path in the sparse index, per cargo's name-length layout.

    Implemented in full rather than assuming the 4+ branch every crate here
    happens to occupy: a wrong path 404s, a 404 reads as "never published", and
    that is the false-alarm direction.
    """
    name = crate.lower()
    if len(name) <= 2:
        return f"{len(name)}/{name}"
    if len(name) == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


def fetch_index(crate: str) -> list[dict] | None:
    """Every version of `crate` the sparse index carries; `None` if unreachable.

    `None` is not an empty list, and that difference is the point.
    `publish_crates.py::on_registry` collapses every failure to "no" because it
    retries — both answers mean "wait" there. A report gets no second ask, so
    "could not reach the registry" has to survive as its own answer.
    """
    req = urllib.request.Request(
        f"{REGISTRY_INDEX}/{index_path(crate)}", headers={"User-Agent": UA}
    )
    try:
        with urllib.request.urlopen(req, timeout=REGISTRY_TIMEOUT_S) as resp:
            body = resp.read().decode()
    except urllib.error.HTTPError as exc:
        # 404 is a fact — the crate has never been published — not a failure.
        return [] if exc.code == 404 else None
    except (urllib.error.URLError, TimeoutError, ValueError):
        return None
    out: list[dict] = []
    for line in body.splitlines():
        if not line.strip():
            continue
        try:
            out.append(json.loads(line))
        except json.JSONDecodeError:
            return None  # a half-read index is not evidence of anything
    return out


def version_key(version: str) -> tuple[int, ...]:
    """Sort key for a plain `x.y.z`, with a prerelease sorting BELOW its release.

    That last part is load-bearing rather than pedantry: if `0.12.0-rc.1` is the
    newest thing on the index, the newest RELEASE is not 0.12.0, and a key that
    treated the two as equal would report a release the registry does not carry
    — inventing progress instead of understating it. A non-numeric part counts
    as 0 rather than raising, for the same reason: this runs in a report that
    must not fall over on a version shape nobody anticipated.
    """
    core, _, prerelease = version.partition("-")
    parts = [int(p) if p.isdigit() else 0 for p in core.split("+")[0].split(".")]
    parts += [0] * (3 - len(parts))  # a short core compares against a full one
    return (*parts, 0 if prerelease else 1)


def registry_state(stamped: str, versions: list[dict] | None) -> tuple[str, str]:
    """`(state, highest published)` for one crate's stamped version.

    Five states because five different things have to happen next: `ok`
    nothing; `owed` someone runs the publish; `new` the same, but it is a first
    upload; `yanked` needs a human, since crates.io is append-only and that
    number can never be published again; `unknown` means conclude nothing.
    """
    if versions is None:
        return "unknown", "?"
    if not versions:
        return "new", "—"
    highest = max((v.get("vers", "") for v in versions), key=version_key)
    match = next((v for v in versions if v.get("vers") == stamped), None)
    if match is None:
        return "owed", highest
    if match.get("yanked"):
        return "yanked", highest
    return "ok", highest


def highest_live(versions: list[dict] | None) -> str:
    """The newest NON-YANKED published version — the baseline the cut measures from.

    Distinct from the display column, which shows the highest version including
    yanked ones: a yanked version is a fact worth showing but not a baseline —
    nobody resolves against it.
    """
    if not versions:
        return ""
    live = [v.get("vers", "") for v in versions if not v.get("yanked")]
    return max(live, key=version_key) if live else ""


def workspace_floors(manifest_text: str | None = None) -> dict[str, str]:
    """crate -> the `[workspace.dependencies]` version floor siblings declare it at.

    This is what a published sibling actually pins (cargo strips `path` at
    publish), so it is the tree's side of the coherence question. `manifest_text`
    lets the PR gate read the floors of a git ref instead of the working tree.
    """
    src = manifest_text if manifest_text is not None else ENGINE_MANIFEST.read_text()
    deps = tomllib.loads(src).get("workspace", {}).get("dependencies", {})
    return {
        name: spec["version"]
        for name, spec in deps.items()
        if isinstance(spec, dict)
        and isinstance(spec.get("version"), str)
        and name.startswith("laterite")
    }


TIERS = ("engine", "product")


def release_tier(crate: str) -> str:
    """'engine' | 'product' | '?' from `[package.metadata.laterite].release_tier`.

    The cut bumps `engine` crates only; the facade is `product` and rides the
    product trains (dec-facade-parity) — the cut only publishes its stamp and
    the coherence reading asks it, never bumps it (#1073). An
    unlabelled crate reads as '?' and the cut refuses to act on it — the guard
    test in tests/test_engine_cut.py is what makes the omission loud rather
    than silently tiered.
    """
    try:
        data = tomllib.loads(crate_manifest(crate).read_text())
    except (OSError, tomllib.TOMLDecodeError):
        return "?"
    tier = (
        data.get("package", {})
        .get("metadata", {})
        .get("laterite", {})
        .get("release_tier")
    )
    return tier if tier in TIERS else "?"


def caret_admits(req: str, version: str) -> bool:
    """Does the requirement `req` admit `version`, under cargo's caret rules?

    On 0.x this is the whole ballgame: `^0.11.0` does NOT admit 0.12.0, which
    is how a floor moving under a published crate strands it. Only caret and
    `=` are decided; any other operator (this repo never publishes one) reads
    as admitting, because the false-alarm direction here is a bump demanded
    that isn't owed.
    """
    req = req.strip()
    if req.startswith("="):
        return req[1:].strip() == version
    if req.startswith("^"):
        req = req[1:].strip()
    if not req or not req[0].isdigit():
        return True
    base, v = version_key(req), version_key(version)
    if v < base:
        return False
    major, minor, patch = base[0], base[1], base[2]
    if major > 0:
        upper = (major + 1, 0, 0, 0)
    elif minor > 0:
        upper = (0, minor + 1, 0, 0)
    else:
        upper = (0, 0, patch + 1, 0)
    return v < upper


def deps_behind(
    versions: list[dict] | None, live: str, floors: dict[str, str]
) -> list[str]:
    """Which of the LIVE published version's laterite pins the tree's floors left.

    Each sparse-index row carries the full `deps` array of requirement ranges —
    the data #809's fault was written in, fetched all along and never read. A
    non-empty answer means: this crate will not be re-published (its version
    matches the registry), yet a consumer following the tree's floors can no
    longer unify it with its siblings.
    """
    row = next((v for v in versions or [] if v.get("vers") == live), None)
    if row is None:
        return []
    out = []
    for dep in row.get("deps", []):
        name = dep.get("package") or dep.get("name", "")
        floor = floors.get(name)
        if floor and not caret_admits(dep.get("req", ""), floor):
            out.append(f"{name} {dep.get('req')} left behind by floor {floor}")
    return sorted(out)


def published_sha(crate: str, version: str) -> str:
    """The commit the published tarball records in `.cargo_vcs_info.json`, or ''.

    The stamp commit is NOT the publish: content can land between the bump and
    the publish at the same number, and the registry copy carries it. emit
    0.13.0 proved the direction matters — measured from its stamp it showed
    +7 -4 owed, when every one of those lines was already ON the registry and
    a machine acting on that verdict would have spent 0.14.0 on nothing.
    """
    url = f"{STATIC_CRATES}/{crate}/{crate}-{version}.crate"
    req = urllib.request.Request(url, headers={"User-Agent": UA})
    try:
        with urllib.request.urlopen(req, timeout=REGISTRY_TIMEOUT_S) as resp:
            blob = resp.read()
        with tarfile.open(fileobj=io.BytesIO(blob), mode="r:gz") as tar:
            member = tar.extractfile(f"{crate}-{version}/.cargo_vcs_info.json")
            if member is None:
                return ""
            sha = json.loads(member.read()).get("git", {}).get("sha1", "")
            return sha if isinstance(sha, str) else ""
    except (
        urllib.error.URLError,
        TimeoutError,
        ValueError,
        tarfile.TarError,
        KeyError,
        OSError,
    ):
        return ""


def commit_exists(sha: str) -> bool:
    return bool(sha) and sh("git", "cat-file", "-t", sha) == "commit"


def stamp_of_version(manifest: Path, version: str) -> str:
    """The commit that last set `manifest`'s version line to `version`, or ''.

    `-G` finds both the bump TO this version and the later bump AWAY from it;
    the manifest's content AT each commit tells the two apart. This is what
    makes the published version — not the latest stamp — the measuring point.
    """
    rel = str(manifest.relative_to(ROOT))
    needle = f'version = "{version}"'
    out = sh(
        "git",
        "log",
        "--format=%H",
        "-G",
        f'^version = "{re.escape(version)}"',
        "--",
        rel,
    )
    for sha in out.splitlines():
        if needle in sh("git", "show", f"{sha}:{rel}"):
            return sha
    return ""


def code_changed_since(sha: str, crate: str) -> bool:
    """Any shipped-code file changed under the crate since `sha` — #806's second signal.

    Catches the change the snapshot cannot: behaviour moved but no `pub`
    signature did. What this deliberately does NOT see, so it is written down:
    `tests/`, `benches/`, `examples/` (a consumer never compiles them), the
    README (`check_released_crate_readmes.py` is the gate that forces a publish
    when it rewrites onto new API), and the manifest itself — a metadata or
    comment edit must not cut a release, at the price that a dep-only change
    with zero code movement goes unseen here and waits for a human or the
    coherence signal.
    """
    if not sha:
        return False
    prefix = f"rust-packages/{crate}/"
    out = sh("git", "diff", "--name-only", f"{sha}..HEAD", "--", prefix)
    skip = (prefix + "tests/", prefix + "benches/", prefix + "examples/")
    inert = (prefix + "Cargo.toml", prefix + "README.md")
    return any(
        ln and not ln.startswith(skip) and ln not in inert for ln in out.splitlines()
    )


def crate_path(crate: str) -> str:
    """How `crate` is spelled inside another crate's API snapshot."""
    return crate.replace("-", "_") + "::"


def snapshot_text(crate: str) -> str:
    """Every committed snapshot line for `crate` — both of the facade's files."""
    names = [f"{crate}.txt"]
    if crate == cpa.FACADE:
        names.append(cpa.FACADE_ALL_FEATURES_SNAPSHOT)
    return "\n".join(
        (SNAPSHOTS / n).read_text() for n in names if (SNAPSHOTS / n).is_file()
    )


def _workspace_requirements(workspace_text: str) -> dict[str, str]:
    """Every `[workspace.dependencies]` entry -> its version requirement.

    Not `workspace_floors`: that one answers the coherence question, which is
    about siblings only. A third-party dep declared once for the workspace
    publishes this requirement too.
    """
    deps = tomllib.loads(workspace_text).get("workspace", {}).get("dependencies", {})
    out: dict[str, str] = {}
    for name, spec in deps.items():
        if isinstance(spec, str):
            out[name] = spec
        elif isinstance(spec, dict) and isinstance(spec.get("version"), str):
            out[name] = spec["version"]
    return out


class DepRequirements(NamedTuple):
    """What a crate publishes for each dep, and the deps that publish none."""

    reqs: dict[str, str]
    #: Deps with no readable version requirement (a bare `path` or `git` dep):
    #: there is nothing to compare, so nothing is judged about them.
    unread: list[str]


def dep_requirements(crate_manifest_text: str, workspace_text: str) -> DepRequirements:
    """Every dep -> the requirement the crate PUBLISHES for it.

    `[dependencies]` only, optional ones included: a dev-dependency never
    reaches a consumer, and a build-dependency cannot put its types in the
    crate's API. Third-party deps count as much as siblings (#1194): arrow
    59 -> 60 changed `laterite-ags4-types`' signatures for every consumer, and
    a `laterite`-only filter read it as no move at all. A `workspace = true`
    dep publishes the workspace requirement.
    """
    ws = _workspace_requirements(workspace_text)
    deps = tomllib.loads(crate_manifest_text).get("dependencies", {})
    reqs: dict[str, str] = {}
    unread: list[str] = []
    for name, spec in deps.items():
        if isinstance(spec, str):
            reqs[name] = spec
        elif isinstance(spec, dict) and isinstance(spec.get("version"), str):
            reqs[name] = spec["version"]
        elif isinstance(spec, dict) and spec.get("workspace") and name in ws:
            reqs[name] = ws[name]
        else:
            unread.append(name)
    return DepRequirements(reqs, sorted(unread))


def _caret_line(req: str) -> tuple[int, ...]:
    """The part of a requirement a caret holds fixed: 1.x, 0.y, or 0.0.z."""
    major, minor, patch = version_key(req.strip().lstrip("^=").strip())[:3]
    if major:
        return (major,)
    if minor:
        return (0, minor)
    return (0, 0, patch)


def lock_children(lock_text: str) -> dict[str, set[str]]:
    """package -> the packages it depends on, across every version in the lock.

    The lock writes a dependency as `name` or, when two versions coexist,
    `name version`; only the name matters here.
    """
    out: dict[str, set[str]] = {}
    for pkg in tomllib.loads(lock_text).get("package", []):
        kids = {d.split(" ", 1)[0] for d in pkg.get("dependencies", [])}
        out.setdefault(pkg["name"], set()).update(kids)
    return out


def api_paths(dep: str, children: dict[str, set[str]], direct: set[str]) -> set[str]:
    """The crate paths through which `dep`'s types can reach a snapshot.

    Its own, plus those of the crates it depends on: a facade crate re-exports
    them, and the snapshot names the type where it is DEFINED. `arrow`'s
    `RecordBatch` reaches `laterite-ags4-types`' snapshot as
    `arrow_array::RecordBatch`, never `arrow::` (#1194). A child the crate also
    depends on directly is left to that direct dep, so `serde_json` moving does
    not claim the `serde::` paths the crate's own `serde` dep put there.
    """
    paths = {crate_path(dep)}
    paths.update(crate_path(c) for c in children.get(dep, set()) - direct)
    return paths


def api_names(
    snapshot: str, dep: str, children: dict[str, set[str]], direct: set[str]
) -> bool:
    """Does the API in `snapshot` name `dep` — by its own path or a re-export's?

    The one home of the rule both the stamps gate and the nightly cut's
    cascade judge a dep move by (#1466). The cascade held its own copy, which
    read only the dep's own path, and a dep reached through a re-export got a
    patch there that this gate then failed.
    """
    return any(path in snapshot for path in api_paths(dep, children, direct))


class DepMoves(NamedTuple):
    """An incompatible-move reading, with what it did not call public."""

    #: Moved incompatibly AND named by the API: each forces a minor.
    public: list[str]
    #: Moved incompatibly, but no path of theirs is in the snapshot.
    private: list[str]


def public_dep_moves(
    snapshot: str,
    base: dict[str, str],
    head: dict[str, str],
    children: dict[str, set[str]] | None = None,
) -> DepMoves:
    """The deps whose requirement moved incompatibly AND that the API names (#1073).

    The snapshot names a dep's types by their crate path but never its
    version, so validator 0.19.2's move from `parse ^0.13` to `^0.14` read +0
    -0 and was cut as a patch, while every signature naming a parse type had
    become a different type for its consumers. A dep the snapshot does not
    name is private: its move changes nothing a consumer can see. `children`
    (from `lock_children`) lets a dep claim the crates it re-exports.
    """
    kids = children or {}
    direct = set(head)
    public: list[str] = []
    private: list[str] = []
    for dep, req in sorted(head.items()):
        if dep not in base or _caret_line(base[dep]) == _caret_line(req):
            continue
        move = f"{dep} {base[dep]} -> {req}"
        named = api_names(snapshot, dep, kids, direct)
        (public if named else private).append(move)
    return DepMoves(public, private)


NO_MOVES = DepMoves([], [])


def public_moves_since(since: str, crate: str) -> tuple[DepMoves, list[str]]:
    """`public_dep_moves` between the manifests at `since` and the working tree.

    Also returns the deps the reading could not judge, which the report counts.
    """
    if not since:
        return NO_MOVES, []
    rel = crate_manifest(crate).relative_to(ROOT)
    base_crate = sh("git", "show", f"{since}:{rel}")
    base_ws = sh("git", "show", f"{since}:{ENGINE_MANIFEST.relative_to(ROOT)}")
    if not base_crate or not base_ws:
        return NO_MOVES, []  # the crate did not exist there: nothing to have moved
    try:
        base = dep_requirements(base_crate, base_ws)
    except tomllib.TOMLDecodeError:
        return NO_MOVES, []
    head = dep_requirements(
        crate_manifest(crate).read_text(), ENGINE_MANIFEST.read_text()
    )
    lock = ENGINE_MANIFEST.with_name("Cargo.lock")
    children = lock_children(lock.read_text()) if lock.is_file() else {}
    moves = public_dep_moves(snapshot_text(crate), base.reqs, head.reqs, children)
    return moves, sorted(set(base.unread) | set(head.unread))


def required_part(
    added: int,
    removed: int,
    code_changed: bool,
    deps_stale: bool,
    public_dep_moved: bool = False,
) -> str:
    """The 0.x part mapping (#806): a break takes a MINOR, an addition a PATCH.

    Cargo reads 0.y.z → 0.y.(z+1) as compatible and an added public item as a
    z change (the Cargo Book, *SemVer Compatibility*), as RELEASING.md does for
    the product. An addition took a minor until #1477, and a minor leaves every
    `^0.y` pin behind, so one new function in a low crate re-cut each crate
    pinning it. A breaking addition (an exhaustive enum's new variant, a
    required trait item) reads here as added lines only; `cargo semver-checks`
    in `tools/check_semver.py` is what holds the version pair to it.

    Never 'major' — that is a one-way door to 1.0.0 and a human's to open. A
    stale pin takes a minor: the moved types sit in the pinning crate's own
    public signatures, so the re-pin is breaking for its consumers. The same
    holds when the crate itself moves a dep its API names (#1073).
    """
    if removed or deps_stale or public_dep_moved:
        return "minor"
    if added or code_changed:
        return "patch"
    return "none"


def covers(published: str, stamped: str, part: str) -> bool:
    """Does the stamped version already contain the owed `part` over `published`?

    This is the check that stops the machine spending versions: a stamp that
    already covers the part means the cut owes a PUBLISH, not another bump on
    an append-only registry.
    """
    if part == "none":
        return True
    p, s = version_key(published), version_key(stamped)
    if s <= p:
        return False
    if part == "patch":
        return True
    return s[:2] > p[:2]


def cut_action(
    state: str,
    tier: str,
    live: str,
    stamped: str,
    part: str,
    baseline_kind: str,
    deps_stale: bool,
    delta_unavailable: str = "",
) -> tuple[str, str]:
    """(action, why) for one crate: none | bump | publish | human | unconcluded.

    Every branch either acts on knowledge the registry confirmed or declines to
    act at all — 'unconcluded' is the machine's way of saying a human should
    look, which is different from 'nothing owed'. The append-only registry sets
    the bias: when the baseline is only a stamp (the published tarball's commit
    could not be placed in this history), an API or code delta is NOT acted on,
    because the delta may already be on the registry and a bump would spend a
    version on nothing. The stale-pin signal is registry-derived and survives
    that doubt.

    `delta_unavailable` (#998) is the reason an API delta could not be
    measured on one toolchain. The counts then mean nothing, so even a patch
    owed for code movement would undersell an API change nobody could see.

    The product-tier facade is never bumped here, but its stamp is still
    publish-owed (#1073): only a product cut the maintainer merges stamps it,
    which is the same human gate an engine stamp has. Without this, 0.14.1's
    facade sat stamped and unpublished until someone dispatched by hand.
    """
    if tier == "product":
        if state == "unknown":
            return "unconcluded", "the registry did not answer"
        if state == "owed" and version_key(stamped) > version_key(live or "0"):
            return (
                "publish",
                f"{stamped} is stamped by a product cut; the registry has {live}",
            )
        return "none", f"tier is {tier!r} — outside the engine cut"
    if tier != "engine":
        return "none", f"tier is {tier!r} — outside the engine cut"
    if state in ("unknown", "skipped"):
        return "unconcluded", "the registry was not asked or did not answer"
    if state == "yanked":
        return "human", "its stamp is yanked — append-only, needs a fresh number"
    if state == "new":
        return "publish", "first publish"
    if live and version_key(live) > version_key(stamped):
        return "human", f"the registry ({live}) is ahead of the tree ({stamped})"
    if not baseline_kind:
        return "unconcluded", f"no baseline places the published {live} in this history"
    if delta_unavailable:
        return "human", f"API delta unmeasured: {delta_unavailable}"
    if part == "none":
        if state == "owed":
            return "publish", f"{stamped} is stamped; the registry has {live}"
        return "none", "level with the registry"
    if baseline_kind == "stamp" and not deps_stale:
        return "unconcluded", (
            f"moved since the {live} stamp, but the published content is not "
            "placeable in this history — the delta may already be on the registry"
        )
    if covers(live, stamped, part):
        # Only reachable when state == "owed": a covering stamp is by
        # construction ahead of the published version, so it cannot already
        # be on the registry.
        return "publish", f"the stamped {stamped} already covers the owed {part}"
    return "bump", ""


def registry_scope(status: Report) -> str:
    """What the registry read did not cover — printed on every run.

    The house rule is that a gate dropping input says what it dropped, and an
    unreachable crate is dropped input. This line is the only thing standing
    between "we could not ask" and a silent green.
    """
    states = [c.registry_state for c in status.engine_crates]
    total = len(states)
    skipped = sum(1 for st in states if st == "skipped")
    unknown = sum(1 for st in states if st == "unknown")
    if total and skipped == total:
        return "registry: NOT ASKED (--no-registry) — no publish state derived for any crate."
    return (
        f"registry: {total - skipped - unknown} of {total} crates answered, "
        f"{unknown} unreachable, {skipped} not asked — nothing concluded for either."
    )


#: `ApiDelta.source` -> its tag on a crate's report line. Unmeasured is shouted,
#: because its +0 -0 is an absence of knowledge, not a reading.
DELTA_TAG = {"snapshot": "snapshot", "render": "render", "unavailable": "UNMEASURED"}


def dep_scope(status: Report) -> str:
    """What the public-dep reading judged private or could not read (#1194)."""
    private = sum(len(c.deps_moved_private) for c in status.engine_crates)
    unread = sorted({d for c in status.engine_crates for d in c.deps_unread})
    tail = f" ({', '.join(unread)})" if unread else ""
    return (
        f"dep moves: {private} incompatible move(s) judged private (no path of theirs "
        f"in the snapshot), {len(unread)} dep(s) with no readable requirement not "
        f"judged{tail}."
    )


def delta_scope(status: Report) -> str:
    """Which measure each crate's API delta came from (#998), on every run."""
    sources = [c.api_delta_source for c in status.engine_crates]
    return (
        f"api delta: {sources.count('snapshot')} from snapshot text, "
        f"{sources.count('render')} from a same-toolchain render, "
        f"{sources.count('unavailable')} unmeasured (toolchain mismatch, render failed)."
    )


def changelog_sections() -> dict[str, int]:
    if not CHANGELOG.exists():
        return {}
    unreleased = json.loads(CHANGELOG.read_text()).get("unreleased", {})
    return {k: len(v) for k, v in unreleased.items() if isinstance(v, list) and v}


def verdict_from_sections(sections: dict[str, int]) -> str:
    parts = [SECTION_BUMP[s] for s in sections if s in SECTION_BUMP]
    return min(parts, key=ORDER.index) if parts else "none"


def collect(
    fetch: Callable[[str], list[dict] | None] | None = fetch_index,
    render: Callable[..., list[str] | None] = render_api_diff,
) -> Report:
    """The whole report. `fetch=None` asks the registry nothing."""
    _, product_stamp = last_stamp(PRODUCT_MANIFEST, "/^version/,+1")
    sections = changelog_sections()
    floors = workspace_floors()
    crates = []
    for crate in engine_crates():
        manifest = crate_manifest(crate)
        tier = release_tier(crate)
        sha, stamp = last_stamp(manifest, "/^version/,+1")
        version = version_of(manifest, r'^version\s*=\s*"([^"]+)"')
        rows = fetch(crate) if fetch else None
        state, published = registry_state(version, rows) if fetch else ("skipped", "—")
        live = highest_live(rows)
        baseline_kind = baseline = ""
        if live:
            # Best: the exact commit the published tarball was built from.
            psha = published_sha(crate, live)
            if commit_exists(psha):
                baseline_kind, baseline = "publish", psha
            else:
                # Fallback: the commit that stamped the version line. Content
                # can have landed between that stamp and the publish, so the
                # cut treats a delta measured from here as unactable.
                st = stamp_of_version(manifest, live)
                if st:
                    baseline_kind, baseline = "stamp", st
        if baseline:
            since, delta_baseline = baseline, f"{baseline_kind} {live}"
            code = code_changed_since(baseline, crate)
        else:
            # No published version to measure from: fall back to the crate's
            # own last stamp for the report, and conclude nothing in the cut.
            since, delta_baseline = sha, "last stamp"
            code = False
        delta = api_delta(since, crate, live, render)
        added, removed, removed_names = delta.added, delta.removed, delta.removed_names
        # A crate being republished anyway (owed/new) carries fresh floors with
        # it, so stale pins are only a fact about crates the registry already
        # has at their stamped version.
        stale = deps_behind(rows, live, floors) if state == "ok" else []
        moves, unread = public_moves_since(since, crate)
        part = required_part(added, removed, code, bool(stale), bool(moves.public))
        action, why = cut_action(
            state, tier, live, version, part, baseline_kind, bool(stale), delta.note
        )
        # Computed for every crate, not only a bump: the stamp check (#1147)
        # has to say why a stamp falls short, and that crate's action is
        # whatever the cut made of it.
        reasons = []
        if added or removed:
            reasons.append(f"API +{added} -{removed} since {live}")
        if stale:
            reasons.append("published pins left behind: " + "; ".join(stale))
        if moves.public:
            reasons.append(
                "a dependency its API names moved incompatibly: "
                + "; ".join(moves.public)
            )
        if code and not (added or removed):
            reasons.append("code changed with no API movement")
        part_why = "; ".join(reasons)
        if action == "bump":
            why = part_why
        crates.append(
            CrateStatus(
                crate=crate,
                version=version,
                last_stamp=stamp,
                registry_state=state,
                registry_latest=published,
                api_added=added,
                api_removed=removed,
                api_removed_names=removed_names[:20],
                tier=tier,
                published_live=live,
                delta_baseline=delta_baseline,
                code_changed=code,
                deps_behind=stale,
                part_required=part,
                cut_action=action,
                cut_why=why,
                api_delta_source=delta.source,
                baseline_kind=baseline_kind,
                part_why=part_why,
                deps_moved_private=moves.private,
                deps_unread=unread,
            )
        )
    return Report(
        engine_crates=crates,
        product=ProductStatus(
            version=version_of(PRODUCT_MANIFEST, r'^version\s*=\s*"([^"]+)"'),
            last_stamp=product_stamp,
            verdict=verdict_from_sections(sections),
        ),
        changelog_unreleased=sections,
    )


def render(s: Report) -> str:
    p = s.product
    lines = [
        "engine crates (per-crate since #781; verdict = the part owed since the last"
        " PUBLISHED version, or the last stamp when the registry has no answer):"
    ]
    for c in s.engine_crates:
        # The label is the part `required_part` owes (#1482), said once: a row
        # the cut bumps names it in its BUMP flag.
        owes = c.part_required != "none" and c.cut_action != "bump"
        verdicts = [c.part_required.upper()] if owes else []
        shout = REGISTRY_FLAG.get(c.registry_state)
        if shout:
            verdicts.append(shout)
        if c.cut_action == "bump":
            verdicts.append(f"BUMP {c.part_required.upper()} OWED")
        elif c.cut_action == "human":
            verdicts.append("NEEDS A HUMAN")
        if c.deps_behind and c.cut_action != "bump":
            # A crate the cut does not act on (the facade, an unlabelled crate)
            # can still be pinning versions the floors have left — a fact, not
            # an action, so it is said without being shouted as owed.
            verdicts.append("PINS BEHIND FLOORS")
            if c.tier == "product":
                verdicts.append("PRODUCT RELEASE OWED")  # its remedy (#1073)
        flag = f"   ->  {', '.join(verdicts)}" if verdicts else ""
        reg = f"crates.io {c.registry_latest}"
        measure = DELTA_TAG.get(c.api_delta_source, c.api_delta_source)
        lines.append(
            (
                f"  {c.crate:<26} {c.version:<8} "
                f"+{c.api_added} -{c.api_removed} {f'[{measure}]':<14}{reg:<18}{flag}"
            ).rstrip()
        )
    lines += [
        f"product  {p.version:<10} last stamped {p.last_stamp}",
        "         changelog [unreleased]: "
        + (
            ", ".join(f"{k} {v}" for k, v in sorted(s.changelog_unreleased.items()))
            or "empty"
        )
        + f"   ->  {p.verdict.upper()}",
    ]
    removed = [(c.crate, n) for c in s.engine_crates for n in c.api_removed_names]
    if removed:
        lines.append("")
        lines.append(
            "  public API REMOVED since a crate's baseline — a consumer has to follow:"
        )
        lines += [f"    {crate}: {n}" for crate, n in removed]
    n_changed = s.changelog_unreleased.get(AMBIGUOUS, 0)
    if n_changed:
        lines.append("")
        plural = "y" if n_changed == 1 else "ies"
        lines.append(
            f"  {n_changed} entr{plural} under `{AMBIGUOUS}` — the one section that cannot be"
        )
        lines.append(
            "  classified from its section alone. Read them: a reworded message is a patch,"
        )
        lines.append("  a signature that moved is a major.")
    lines.append("")
    lines.append(
        "  each crate's verdict is from ITS API snapshot, code and pins; the product's from the"
    )
    lines.append(
        "  changelog sections. The product's own API surface is NOT measured — no committed"
    )
    lines.append(
        "  snapshot exists for the Python/Node surface — so treat that one as a suggestion."
    )
    if all(c.registry_state == "skipped" for c in s.engine_crates):
        lines.append(
            "  The crates.io column is EMPTY this run — nothing was asked, so no crate here"
        )
        lines.append("  is claimed to be published or unpublished.")
    else:
        lines.append(
            "  crates.io IS read — the column is the highest version its sparse index"
        )
        lines.append(
            "  carries, so a stamp that never reached the registry shows as PUBLISH OWED."
        )
    lines.append(
        "  PyPI and npm are NOT read, so the product tier keeps that blind spot: a stamped"
    )
    lines.append("  version whose tag was never cut is still invisible here.")
    lines.append(f"  {registry_scope(s)}")
    lines.append(f"  {delta_scope(s)}")
    lines.append(f"  {dep_scope(s)}")
    return "\n".join(lines)


def render_nag(s: Report) -> str:
    p = s.product
    owed_crates = [c for c in s.engine_crates if c.cut_action == "bump"]
    humans = [c for c in s.engine_crates if c.cut_action == "human"]
    unpublished = [c for c in s.engine_crates if c.registry_state in ("owed", "new")]
    unknown = sum(1 for c in s.engine_crates if c.registry_state == "unknown")
    parts = []
    if owed_crates:
        parts.append(
            "crate bumps owed: "
            + ", ".join(f"{c.crate} ({c.part_required})" for c in owed_crates)
        )
    if humans:
        parts.append("needs a human: " + ", ".join(c.crate for c in humans))
    if unpublished:
        parts.append(
            "stamped but not on crates.io: " + ", ".join(c.crate for c in unpublished)
        )
    if p.verdict != "none":
        parts.append(f"product {p.version} release owed ({p.verdict})")
    # Said out loud even when nothing else is owed: a bare "nothing owed" would
    # be claiming knowledge a failed registry read does not have.
    caveat = f" ({unknown} crate(s) unreachable on crates.io)" if unknown else ""
    if not parts:
        return (
            "release-status: nothing owed — every crate and the product are level "
            f"with their stamps{caveat}."
        )
    return "release-status: " + " · ".join(parts) + caveat


def render_cut(s: Report) -> str:
    """The actionable view (#806): what the nightly cut would DO, one line per act."""
    by = {
        a: [c for c in s.engine_crates if c.cut_action == a]
        for a in ("bump", "publish", "human", "unconcluded")
    }
    lines = ["engine cut (#806) — baseline: the last PUBLISHED version of each crate:"]
    lines.extend(
        f"  bump    {c.crate} {c.part_required}   ({c.cut_why})" for c in by["bump"]
    )
    lines.extend(
        f"  publish {c.crate} {c.version}   ({c.cut_why})" for c in by["publish"]
    )
    lines.extend(f"  HUMAN   {c.crate}: {c.cut_why}" for c in by["human"])
    lines.extend(f"  ?       {c.crate}: {c.cut_why}" for c in by["unconcluded"])
    if not (by["bump"] or by["publish"] or by["human"]):
        lines.append(
            "  nothing owed"
            + (
                f" — but {len(by['unconcluded'])} crate(s) concluded nothing, so this"
                " is not an all-clear"
                if by["unconcluded"]
                else ""
            )
        )
    if by["bump"]:
        lines.append("")
        lines.append("commands (what the nightly's PR mode runs):")
        lines.extend(
            "  uv run --no-project python tools/release/bump_crate.py "
            f"{c.crate} {c.part_required}"
            for c in by["bump"]
        )
    lines.append("")
    lines.append(f"  {registry_scope(s)}")
    lines.append(f"  {delta_scope(s)}")
    return "\n".join(lines)


@dataclass(frozen=True)
class Coherence:
    """One coherence reading: the stranded `(crate, reason)` pairs and its scope.

    The gate prints it and the nightly cut's cascade (#1043) acts on it, so
    both read one derivation rather than the cascade re-deriving the debt.

    `introduced` is engine-tier debt only — what the cascade bumps. The
    product-tier facade's debt is `product` (#1073): it carries the product
    number, so a `bump_crate.py` patch is not its remedy; a product release is.
    `skipped` counts crates with no recognised tier, which nothing asks.

    `republishing` is the pins an engine crate's PUBLISHED version carries that
    the floors left behind, for a crate stamped ahead of the registry. That
    crate is not stranded — it republishes with fresh pins — but those moves
    still decide its part, and the cascade judges its patches by them (#1464).
    """

    introduced: list[tuple[str, str]]
    standing: int
    unreachable: int
    asked: int
    product: list[tuple[str, str]] = field(default_factory=list)
    skipped: int = 0
    republishing: list[tuple[str, str]] = field(default_factory=list)


def coherence_reading(
    fetch: Callable[[str], list[dict] | None], base_manifest_text: str | None
) -> Coherence:
    """Which published crates this tree's floors strand — see `check_coherence`."""
    floors = workspace_floors()
    base_floors = (
        workspace_floors(base_manifest_text) if base_manifest_text is not None else {}
    )
    introduced: list[tuple[str, str]] = []
    product: list[tuple[str, str]] = []
    republishing: list[tuple[str, str]] = []
    standing = unreachable = asked = skipped = 0
    for crate in engine_crates():
        tier = release_tier(crate)
        if tier not in TIERS:
            skipped += 1
            continue
        rows = fetch(crate)
        if rows is None:
            unreachable += 1
            continue
        asked += 1
        version = version_of(crate_manifest(crate), r'^version\s*=\s*"([^"]+)"')
        state, _ = registry_state(version, rows)
        if state != "ok":
            # Being republished anyway — its fresh floors ride along.
            if state == "owed" and tier == "engine":
                live = highest_live(rows)
                republishing += [(crate, d) for d in deps_behind(rows, live, floors)]
            continue
        live = highest_live(rows)
        now = deps_behind(rows, live, floors)
        before = (
            set(deps_behind(rows, live, base_floors))
            if base_manifest_text is not None
            else set()
        )
        standing += len(set(now) & before)
        new = [(crate, d) for d in now if d not in before]
        if tier == "product":
            product += new
        else:
            introduced += new
    return Coherence(
        introduced, standing, unreachable, asked, product, skipped, republishing
    )


def check_coherence(
    fetch: Callable[[str], list[dict] | None], base_manifest_text: str | None
) -> int:
    """The PR gate for #809's class: a floor may not move past a published pin.

    Fails (1) only on debt this tree INTRODUCES relative to the base manifest —
    standing debt is the nightly cut's to fix, and a gate that reddens every PR
    over someone else's debt is a gate that gets skipped. With no base, all
    debt counts (the nightly's absolute reading). The facade's debt is printed
    as a product release owed and never fails the run (#1073). An unreachable registry
    concludes nothing and fails nothing, out loud — the scope line prints on
    every run, pass or fail.
    """
    reading = coherence_reading(fetch, base_manifest_text)
    standing, unreachable, asked = reading.standing, reading.unreachable, reading.asked
    introduced = [f"{crate}: {d}" for crate, d in reading.introduced]
    product = [f"{crate}: {d}" for crate, d in reading.product]
    # "published crate(s)", not "engine": the product-tier facade is asked too
    # (#1073), and an unlabelled crate is counted as skipped rather than vanishing.
    print(
        f"coherence: {asked} published crate(s) asked (engine + the product-tier "
        f"facade), {unreachable} unreachable, {reading.skipped} skipped (no "
        "recognised release tier)"
        + (
            f", {standing} standing stale pin(s) left to the nightly cut"
            " (the facade's: to a product release)"
            if standing
            else ""
        )
    )
    if unreachable:
        print(
            "  the unreachable crates concluded NOTHING — this pass does not cover them."
        )
    if introduced:
        print()
        print("this change moves a floor past pins the registry already froze. The")
        print("pinned crates will not republish (their versions match the registry),")
        print("so a consumer mixing them gets two copies of the moved crate (#809).")
        print("Bump them in this same PR:")
        for line in introduced:
            print(f"  {line}")
    if product:
        # Reported, never failed (#1073, the owner's call). #1068 broke because a
        # PATCH carried an incompatible floor move that the facade's caret pin
        # then resolved to. `public_dep_moves` now makes that move a minor, which
        # the facade's caret never reaches, so a stranded facade is stale rather
        # than broken. Its remedy is a product release, and when to cut one is a
        # release decision, not something a merge gate should force.
        print()
        print("WARNING (does not fail): this change strands the published facade's")
        print("pins. The facade carries the product number, so bump_crate.py is not")
        print("its remedy — a product release owed (tools/release/cut-release.sh) is:")
        for line in product:
            print(f"  {line} — product release owed")
    return 1 if introduced else 0


def stamped_part(published: str, stamped: str) -> str:
    """The part `stamped` moved over `published`: major | minor | patch | none."""
    p, s = version_key(published), version_key(stamped)
    if s <= p:
        return "none"
    if s[0] > p[0]:
        return "major"
    if s[:2] > p[:2]:
        return "minor"
    return "patch"


@dataclass(frozen=True)
class Stamp:
    """One stamp held to the part its published baseline requires (#1147)."""

    crate: str
    live: str
    stamped: str
    stamped_part: str
    required: str
    why: str
    tier: str = "engine"


@dataclass(frozen=True)
class Stamps:
    """The stamp check's reading — the PR gate prints it, the publish step obeys it.

    An under-bump is a stamped bump smaller than `required_part`, both measured
    from the published baseline. `held` stamps carry exactly the part owed.
    """

    under: list[Stamp] = field(default_factory=list)
    over: list[Stamp] = field(default_factory=list)
    held: list[Stamp] = field(default_factory=list)
    #: `(crate, why)` — a stamp with nothing trustworthy to measure it from.
    skipped: list[tuple[str, str]] = field(default_factory=list)
    #: The registry did not answer, so whether a stamp is owed is unknown.
    unreachable: list[str] = field(default_factory=list)
    #: `(crate, why)` — measured, but a missing API delta leaves it undecided.
    unmeasured: list[tuple[str, str]] = field(default_factory=list)
    #: Level with the registry: nothing stamped, nothing to hold.
    level: list[str] = field(default_factory=list)
    #: The skipped stamps that WILL publish: owed, with no publish commit to
    #: measure from. A subset of `skipped`; the nightly refuses on it (#1155).
    unbased: list[str] = field(default_factory=list)

    @property
    def checked(self) -> int:
        return len(self.under) + len(self.over) + len(self.held)


def _unjudgeable(c: CrateStatus) -> str:
    """Why `c`'s stamp cannot be held to anything, or '' when it can."""
    if c.tier not in TIERS:
        return f"tier is {c.tier!r}, not a recognised release tier"
    if c.registry_state == "new":
        return "never published, so there is no baseline"
    if c.registry_state == "yanked":
        return f"its stamp {c.version} is yanked and will not publish again"
    if c.published_live and version_key(c.published_live) > version_key(c.version):
        return f"the registry ({c.published_live}) is ahead of the tree ({c.version})"
    return ""


def _unbased(c: CrateStatus) -> str:
    """Why an owed stamp has no publish commit to measure from, or ''."""
    if not c.published_live:
        return "no live published version to measure from"
    if c.baseline_kind != "publish":
        # A stamp-commit baseline may already carry the delta the registry has,
        # so a part measured from it can be too big or too small.
        return f"no publish-commit baseline for {c.published_live}"
    return ""


def stamp_reading(status: Report) -> Stamps:
    """Hold every stamp ahead of the registry to its `required_part` (#1147).

    The cut never applies this to a stamp it did not make: `cut_action` sends
    an insufficient engine stamp to `bump`, but `publish_crates.py` publishes
    everything the registry lacks, so the bump never mattered — #1128's emit
    0.20.5 went up beside the crates that were owed. And the facade's stamp is
    published on identity alone.

    An unmeasured API delta (#998) leaves the counts at +0 -0, so
    `part_required` is then only a floor. A stamp short of that floor is
    still an under-bump, and a minor stamp covers anything a 0.x signal can
    ask; only the stamps in between are unmeasured.
    """
    reading = Stamps()
    for c in status.engine_crates:
        if c.registry_state == "unknown":
            reading.unreachable.append(c.crate)
            continue
        if c.registry_state == "ok":
            reading.level.append(c.crate)
            continue
        if c.registry_state == "skipped":
            continue  # --no-registry: the caller says nothing was asked
        why = _unjudgeable(c)
        if why:
            reading.skipped.append((c.crate, why))
            continue
        why = _unbased(c)
        if why:
            reading.skipped.append((c.crate, why))
            reading.unbased.append(c.crate)
            continue
        live, stamped, part = c.published_live, c.version, c.part_required
        stamp = Stamp(
            c.crate,
            live,
            stamped,
            stamped_part(live, stamped),
            part,
            c.part_why,
            c.tier,
        )
        if not covers(live, stamped, part):
            reading.under.append(stamp)
        elif c.api_delta_source == "unavailable":
            if covers(live, stamped, "minor"):
                reading.held.append(stamp)
            else:
                reading.unmeasured.append(
                    (
                        c.crate,
                        f"{stamped} is a {stamp.stamped_part}; API delta unmeasured",
                    )
                )
        elif ORDER.index(stamp.stamped_part) < ORDER.index(part):
            reading.over.append(stamp)
        else:
            reading.held.append(stamp)
    return reading


def render_stamps(reading: Stamps) -> str:
    """The stamp check's report; the counts line prints on every run, pass or fail."""
    r = reading
    lines = [
        f"stamps: {r.checked} checked, {len(r.skipped)} skipped, "
        f"{len(r.unreachable)} unreachable, {len(r.unmeasured)} unmeasured, "
        f"{len(r.level)} level with the registry "
        "(required part measured from each crate's published commit, #1147)"
    ]

    def row(tag: str, s: Stamp) -> str:
        line = (
            f"  {tag:<11} {s.crate} {s.live} -> {s.stamped} is a {s.stamped_part}; "
            f"{s.required} owed"
        )
        return line + (f" ({s.why})" if s.why else "")

    lines += [row("UNDER-BUMP", s) for s in r.under]
    lines += [row("over-bump", s) + " — passes" for s in r.over]
    lines += [f"  skipped     {crate}: {why}" for crate, why in r.skipped]
    lines += [
        f"  unreachable {crate}: the registry did not answer — nothing concluded"
        for crate in r.unreachable
    ]
    lines += [f"  unmeasured  {crate}: {why}" for crate, why in r.unmeasured]
    if r.under:
        lines += [
            "",
            "An under-bumped stamp publishes a smaller number than its change",
            "needs (#1128: emit 0.20.5 broke `laterite` 0.15.0). Re-stamp it:",
        ]
        # The facade carries the product number, which only a product cut
        # moves (#1073), so bump_crate.py is not its remedy.
        lines += [
            f"  uv run --no-project python tools/release/bump_crate.py {s.crate} "
            f"{s.required}   (from the published {s.live})"
            if s.tier == "engine"
            else f"  {s.crate}: re-cut the product release as a {s.required} "
            "(tools/release/cut-release.sh)"
            for s in r.under
        ]
        # #1031 and #1455 re-stamped the cascade's under-bumps by hand, as the
        # lines above say, and its bug went unfiled until #1464.
        lines += [
            "",
            "If the nightly cut made this stamp (`engine_cut.py --cascade`), the",
            "cascade and this gate disagree: file it against the cascade. A hand",
            "re-stamp on the cut's PR is rebuilt away each night, and one on a",
            "release PR hides the bug.",
        ]
    return "\n".join(lines)


def _no_render(*_args: object, **_kwargs: object) -> None:
    """The PR gate never renders: a cold `cargo public-api` build is minutes."""


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument(
        "--json", action="store_true", help="machine-readable, for a workflow step"
    )
    ap.add_argument(
        "--nag", action="store_true", help="one line, for a scheduled summary"
    )
    ap.add_argument(
        "--cut",
        action="store_true",
        help="the actionable view: what the nightly cut would do (#806)",
    )
    ap.add_argument(
        "--check-coherence",
        action="store_true",
        help="gate: fail if this tree's floors strand a published crate's pins (#809)",
    )
    ap.add_argument(
        "--check-stamps",
        action="store_true",
        help="gate: fail if a stamp is smaller than its required part (#1147)",
    )
    ap.add_argument(
        "--base",
        default=None,
        help="with --check-coherence: only debt introduced relative to REF fails",
    )
    ap.add_argument(
        "--no-registry",
        action="store_true",
        help="skip the crates.io read (offline, or a deliberately fast local run)",
    )
    args = ap.parse_args()

    if args.check_coherence:
        if args.no_registry:
            print("coherence: --no-registry asked nothing, so nothing is concluded.")
            return 0
        base_text = None
        if args.base:
            proc = subprocess.run(
                ["git", "show", f"{args.base}:rust-packages/Cargo.toml"],
                cwd=ROOT,
                capture_output=True,
                text=True,
                check=False,
            )
            if proc.returncode != 0:
                # A base that cannot be read must not fail innocents on an
                # absolute reading — say so and conclude nothing instead.
                print(f"coherence: cannot read {args.base} — concluding nothing.")
                return 0
            base_text = proc.stdout
        return check_coherence(fetch_index, base_text)

    if args.check_stamps:
        if args.no_registry:
            print("stamps: --no-registry asked nothing, so nothing is concluded.")
            return 0
        # Absolute, not relative to a base: a PR that lands code under a crate
        # already stamped a patch can be what makes the stamp too small, and
        # that PR's own stamp line never moved.
        reading = stamp_reading(collect(fetch=fetch_index, render=_no_render))
        print(render_stamps(reading))
        return 1 if reading.under else 0

    s = collect(fetch=None if args.no_registry else fetch_index)
    if args.json:
        print(json.dumps(asdict(s), indent=2))
    elif args.nag:
        print(render_nag(s))
    elif args.cut:
        print(render_cut(s))
    else:
        print(render(s))
    return 0


if __name__ == "__main__":
    sys.exit(main())
