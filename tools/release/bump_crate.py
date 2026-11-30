"""Bump ONE published engine crate — the per-crate half of what bump-version.sh was.

#781 (decided 2026-08-29) retired the engine lockstep: each published crate
carries its own version, moves when it changes, and publishes individually.
This is the tool that moves one. It rewrites every spelling that must agree —

  * the crate's own `version` in `rust-packages/<crate>/Cargo.toml`,
  * the `[workspace.dependencies]` entry siblings declare it at (the publish
    floor; cargo strips `path` at publish, so this is what a published sibling
    actually pins), and
  * the surface pins (#781 step 5): any member manifest declaring this crate
    as `{ path, version }` — found by scan, never by list — so a product tag's
    manifests record which engine versions shipped —

then regenerates `Cargo.lock` and runs the faithfulness gate, so the
spellings cannot drift apart by hand-editing one of them.
`tests/test_version_faithful.py::test_engine_dependency_versions_match_engine`
asserts the same equality per crate; this tool is why it should never fire.

The facade (`laterite`) is bumpable here too: it has no
`[workspace.dependencies]` entry, so only its manifest moves — that asymmetry
is expected, not a partial failure.

No commit, no tag, no publish — deliberately less than bump-version.sh does.
A per-crate bump is an input to a PR (or to the nightly cut machinery #781
step 4 designs), not a release act on its own. The publisher skips crates whose
version matches the registry, so a content change WITHOUT a bump silently keeps
the registry stale — that trap is recorded on #781, and running this is how the
next publish stops skipping the crate.

A bump is rarely the last one. Moving a floor can strand the crates pinning
it, and a patch can turn out to owe a minor, so the two release gates CI runs
(`release_status.py --check-coherence --base origin/main`, then
`--check-stamps`) have to be asked again after EVERY bump. Remembering to was
the weak link: a patch that owed a minor was pushed with the stamp gate not
re-run, and CI took three rounds to say so. So this tool finishes by asking
both itself and printing the next `bump_crate.py` command they name, exiting
`EXIT_OWED` while one is owed. `--no-check` skips that, for a caller that
applies a whole set of bumps and settles the debt itself (the nightly cut and
`cut-release.sh`, whose coherence cascade IS that loop).

Usage:
    uv run --no-project python tools/release/bump_crate.py <crate> <major|minor|patch>
    uv run --no-project python tools/release/bump_crate.py <crate> --new-version X.Y.Z
    … --no-check    apply the bump only; do not re-run the release gates
"""

from __future__ import annotations

import functools
import re
import subprocess
import sys
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable
    from types import ModuleType

ROOT = Path(__file__).resolve().parents[2]
WORKSPACE = ROOT / "rust-packages" / "Cargo.toml"

#: The bump is applied and a release gate still names something owed. Its own
#: code, so a caller can tell "bump again" from `die`'s "nothing was bumped".
EXIT_OWED = 2

#: What the coherence gate measures "introduced" against — the same base CI's
#: repo-gates pass, so this reads the debt the PR will be failed for.
GATE_BASE = "origin/main"

_RUN = "uv run --no-project python"
_BY_HAND = (
    f"{_RUN} tools/release/release_status.py --check-coherence --base {GATE_BASE}",
    f"{_RUN} tools/release/release_status.py --check-stamps",
)
#: Never run here: it BUILDS every packaged tarball, which is minutes.
_BUILDABLE = f"{_RUN} tools/check_package_contents.py --verify-buildable"

_VERSION_LINE = re.compile(r'^version = "([0-9]+)\.([0-9]+)\.([0-9]+)"', re.MULTILINE)


def die(msg: str) -> None:
    print(f"bump_crate: {msg}", file=sys.stderr)
    raise SystemExit(1)


def publishable_crates() -> list[str]:
    """Crates with their OWN version and no `publish = false` — the bumpable set.

    Derived from the manifests rather than listed, so a crate joining the
    publish set is covered the day it lands. The aux crates (`version.workspace
    = true`) and the product surfaces (`publish = false`) both fall out.
    """
    out = []
    for manifest in sorted(ROOT.glob("rust-packages/*/Cargo.toml")):
        text = manifest.read_text()
        if "publish = false" in text:
            continue
        if _VERSION_LINE.search(text):
            out.append(manifest.parent.name)
    return out


def bump(crate: str, part_or_version: str) -> None:
    manifest = ROOT / "rust-packages" / crate / "Cargo.toml"
    crates = publishable_crates()
    if crate not in crates:
        die(
            f"'{crate}' is not a publishable crate with its own version — one of: {', '.join(crates)}"
        )

    text = manifest.read_text()
    m = _VERSION_LINE.search(text)
    assert m  # publishable_crates() proved it
    old = ".".join(m.groups())
    major, minor, patch = (int(g) for g in m.groups())

    if part_or_version == "major":
        new = f"{major + 1}.0.0"
    elif part_or_version == "minor":
        new = f"{major}.{minor + 1}.0"
    elif part_or_version == "patch":
        new = f"{major}.{minor}.{patch + 1}"
    elif re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", part_or_version):
        new = part_or_version
    else:
        die(f"expected major|minor|patch or an X.Y.Z version, got {part_or_version!r}")
    if new == old:
        die(f"{crate} is already {old} — nothing to do")

    manifest.write_text(text.replace(f'version = "{old}"', f'version = "{new}"', 1))
    print(f"bump_crate: {crate} {old} -> {new}")

    ws = WORKSPACE.read_text()
    entry = re.compile(
        rf'^({re.escape(crate)} = \{{[^}}]*version = "){re.escape(old)}(")',
        re.MULTILINE,
    )
    ws_new, n = entry.subn(rf"\g<1>{new}\g<2>", ws)
    if n == 1:
        WORKSPACE.write_text(ws_new)
        print(f"bump_crate:   [workspace.dependencies] floor {old} -> {new}")
    elif crate == "laterite":
        print("bump_crate:   (facade has no [workspace.dependencies] entry — expected)")
    else:
        die(
            f"found {n} [workspace.dependencies] entries for {crate} at {old} — "
            "expected exactly 1; the manifest edit is applied, fix the entry by hand"
        )

    # The surface pins (#781 step 5): a product surface declares its engine deps
    # as `{ path, version }`, so the manifest at any product tag RECORDS which
    # engine versions it shipped. Derived by scan, not a list of surfaces — any
    # member manifest that pins this crate is moved, and the guard test
    # (`test_surface_engine_pins_record_what_ships`) fails on one this missed.
    # Cargo enforces its half too: a pin the path crate no longer satisfies is
    # a resolution error, not a quiet lie.
    for member in sorted((ROOT / "rust-packages").iterdir()):
        dep_manifest = member / "Cargo.toml"
        if member.name == crate or not dep_manifest.is_file():
            continue
        dep_text = dep_manifest.read_text()
        dep_new, moved = entry.subn(rf"\g<1>{new}\g<2>", dep_text)
        if moved:
            dep_manifest.write_text(dep_new)
            print(f"bump_crate:   {member.name} pin {old} -> {new}")

    print("bump_crate: regenerating Cargo.lock…")
    subprocess.run(
        ["cargo", "update", "--workspace", "--quiet"],
        cwd=ROOT / "rust-packages",
        check=True,
    )
    print("bump_crate: verifying version faithfulness…")
    # Project-free on purpose: the nightly's engine-cut job (PR mode) runs this
    # on a checkout with no synced venv — `--no-sync` there makes an EMPTY env,
    # and the root addopts need pytest-benchmark. The test itself is stdlib +
    # pyyaml, so `--with` supplies everything and `-o addopts=` sheds the rest.
    subprocess.run(
        [
            "uv",
            "run",
            "--no-project",
            "--with",
            "pytest",
            "--with",
            "pyyaml",
            "pytest",
            "-o",
            "addopts=",
            "tests/test_version_faithful.py",
            "-q",
        ],
        cwd=ROOT,
        check=True,
    )
    print(
        f"bump_crate: done — {crate} {new} stamped, not committed. The next\n"
        "  publish_crates.py run publishes it (siblings that did not bump are\n"
        "  skipped by version identity, which after THIS bump is the correct skip)."
    )


def _base_manifest(base: str) -> str | None:
    proc = subprocess.run(
        ["git", "show", f"{base}:rust-packages/Cargo.toml"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    return proc.stdout if proc.returncode == 0 else None


def check_gates(
    rs: ModuleType,
    part: Callable[[str, tuple[str, ...]], str],
    fetch: Callable[[str], list[dict] | None],
    base_text: str | None,
) -> int:
    """Ask the two release gates about the tree as it now stands.

    Their own readings (`coherence_reading`, `stamp_reading`), never a second
    derivation, so what this prints is what CI will hold the PR to. `part`
    picks a stranded crate's bump the way the nightly cascade does.

    A crate the registry did not answer for concludes nothing, so it is
    neither owed nor cleared: it is counted and the by-hand commands are
    printed, and it never fails the run. A bump has to work on a train.
    """
    print("bump_crate: re-running the release gates (coherence, then stamps)…")
    owed: list[str] = []
    unanswered = 0
    if base_text is None:
        # The gate's own rule: with no base every standing debt would read as
        # introduced here, so it concludes nothing rather than blame this bump.
        print(f"coherence: cannot read {GATE_BASE} — concluding nothing.")
    else:
        rs.check_coherence(fetch, base_text)
        coherence = rs.coherence_reading(fetch, base_text)
        unanswered = coherence.unreachable
        reasons: dict[str, list[str]] = {}
        for crate, reason in coherence.introduced:
            reasons.setdefault(crate, []).append(reason)
        owed += [
            f"{_RUN} tools/release/bump_crate.py {crate} {part(crate, tuple(because))}"
            for crate, because in sorted(reasons.items())
        ]
    stamps = rs.stamp_reading(rs.collect(fetch=fetch, render=rs._no_render))
    print(rs.render_stamps(stamps))
    unanswered = max(unanswered, len(stamps.unreachable))
    owed += [
        f"{_RUN} tools/release/bump_crate.py {s.crate} {s.required}"
        if s.tier == "engine"
        # The facade carries the product number; only a product cut moves it.
        else f"tools/release/cut-release.sh   ({s.crate} owes a {s.required})"
        for s in stamps.under
    ]

    print()
    if owed:
        print("bump_crate: STILL OWED — the release gates fail until these run:")
        for line in owed:
            print(f"  {line}")
        print("  (each bump re-runs the gates, so take them one at a time)")
    blind = []
    if unanswered:
        blind.append(f"{unanswered} crate(s) got no answer from the registry")
    if base_text is None:
        blind.append(f"{GATE_BASE} could not be read")
    if not owed:
        print(
            "bump_crate: the release gates name nothing further owed"
            + (" in what they could read." if blind else ".")
        )
    if blind:
        print(
            "bump_crate: "
            + " and ".join(blind)
            + " — NOTHING is concluded there. Run the gates by hand once they can be:"
        )
        for line in _BY_HAND:
            print(f"  {line}")
    print("bump_crate: next, before pushing (slow — it builds every tarball):")
    print(f"  {_BUILDABLE}")
    return EXIT_OWED if owed else 0


def _check() -> int:
    sys.path.insert(0, str(Path(__file__).resolve().parent))  # not a package
    import engine_cut as ec
    import release_status as rs

    return check_gates(
        rs,
        lambda crate, because: ec.cascade_part(rs.snapshot_text(crate), because),
        # The registry does not move mid-run, and both gates ask every crate.
        functools.cache(rs.fetch_index),
        _base_manifest(GATE_BASE),
    )


def main() -> int:
    argv = [a for a in sys.argv[1:] if a != "--no-check"]
    if len(argv) == 3 and argv[1] == "--new-version":
        bump(argv[0], argv[2])
    elif len(argv) == 2:
        bump(argv[0], argv[1])
    else:
        die(
            "usage: bump_crate.py <crate> <major|minor|patch>  or  "
            "<crate> --new-version X.Y.Z   [--no-check]"
        )
    if "--no-check" in sys.argv[1:]:
        print("bump_crate: --no-check — the release gates were NOT re-run.")
        return 0
    return _check()


if __name__ == "__main__":
    sys.exit(main())
