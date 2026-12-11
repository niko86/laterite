"""Every feature a tested crate declares is on in the workspace `cargo test` step.

A feature that no test step turns on compiles nothing it guards, so the tests
behind it never run and nothing says so. laterite-cli's `tui` tests sat that way
until #1415, and clippy had the same blind spot until #1054. This gate reads the
`cargo test (workspace)` step out of ci.yml (the command CI runs, not a copy),
asks cargo which features that command resolves, and fails on any declared
feature of a tested crate that is neither resolved nor listed in `EXEMPT` with a
reason. An exemption that no longer applies fails too, so the list stays true.

Every run prints what it did not check: the exempt features with their reasons,
and the crates the step excludes, which carry test steps of their own.

Stdlib only; it needs `cargo` on PATH and runs from anywhere in the repo.

Usage:
    uv run --no-project python tools/check_feature_coverage.py
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
CI = REPO / ".github" / "workflows" / "ci.yml"
STEP_NAME = "cargo test (workspace)"

#: `crate/feature` -> why the workspace tests may leave it off.
EXEMPT: dict[str, str] = {
    "laterite/unstable-engine": "guards no code yet; it names the way past the facade",
    "laterite-ags4-excel/wasm": "inert on native; laterite-ags4-wasm turns it on, "
    "and its own test steps build it",
}


def parse_step(ci_text: str) -> tuple[list[str], list[str]]:
    """The `--exclude` crates and `--features` entries of the workspace test step."""
    start = ci_text.find(f"- name: {STEP_NAME}")
    if start < 0:
        sys.exit(f"check_feature_coverage: no `{STEP_NAME}` step in ci.yml")
    nxt = ci_text.find("\n      - ", start + 1)
    block = ci_text[start : nxt if nxt >= 0 else len(ci_text)]
    excluded = re.findall(r"--exclude\s+(\S+)", block)
    features = [
        f for m in re.findall(r"--features\s+(\S+)", block) for f in m.split(",")
    ]
    return excluded, features


def parse_tree(lines: list[str]) -> dict[str, set[str]]:
    """`{p}|{f}` lines from `cargo tree`, unioned per workspace crate.

    A workspace crate prints with its path in brackets; registry crates do not,
    and are dropped. One crate can print more than once (normal and dev edges).
    POSIX paths only: CI and the dev machines this runs on are Linux and macOS.
    """
    out: dict[str, set[str]] = {}
    for line in lines:
        pkg, _, feats = line.partition("|")
        if "(/" not in pkg:
            continue
        name = pkg.split()[0]
        feats = feats.replace(" (*)", "").strip()
        out.setdefault(name, set()).update(f for f in feats.split(",") if f)
    return out


def report(
    declared: dict[str, set[str]],
    resolved: dict[str, set[str]],
    exempt: dict[str, str],
    excluded: list[str],
) -> tuple[bool, list[str]]:
    """Compare declared features with resolved ones; the verdict and what to print."""
    missing: list[str] = []
    checked = 0
    for crate in sorted(declared):
        for feat in sorted(declared[crate] - {"default"}):
            key = f"{crate}/{feat}"
            if key in exempt:
                continue
            checked += 1
            if feat not in resolved.get(crate, set()):
                missing.append(key)

    stale: list[str] = []
    for key in sorted(exempt):
        crate, _, feat = key.partition("/")
        if feat not in declared.get(crate, set()):
            stale.append(f"{key}: no longer declared; drop it from EXEMPT")
        elif feat in resolved.get(crate, set()):
            stale.append(f"{key}: now on in the tests; drop it from EXEMPT")

    out = [
        f"check_feature_coverage: {len(declared)} crate(s), {checked} feature(s) "
        f"checked, {len(exempt)} exempt"
    ]
    out += [f"  exempt {key}: {why}" for key, why in sorted(exempt.items())]
    if excluded:
        out.append(f"  not checked: {', '.join(excluded)} (excluded by the step)")
    if missing:
        out.append(f"FAIL: {len(missing)} feature(s) no test step turns on:")
        out += [f"  {key}" for key in missing]
        out.append(
            f"  add each to the `--features` list of `{STEP_NAME}` in ci.yml, "
            "or to EXEMPT with the reason it may stay off"
        )
    if stale:
        out.append(f"FAIL: {len(stale)} exemption(s) no longer apply:")
        out += [f"  {line}" for line in stale]
    return not missing and not stale, out


def _cargo(*args: str) -> str:
    return subprocess.run(
        ["cargo", *args],
        cwd=REPO / "rust-packages",
        check=True,
        capture_output=True,
        text=True,
    ).stdout


def main() -> int:
    excluded, features = parse_step(CI.read_text(encoding="utf-8"))
    meta = json.loads(_cargo("metadata", "--format-version", "1", "--no-deps"))
    declared = {
        p["name"]: set(p["features"])
        for p in meta["packages"]
        if p["name"] not in excluded
    }
    tree = _cargo(
        "tree",
        "--workspace",
        *[a for crate in excluded for a in ("--exclude", crate)],
        *(["--features", ",".join(features)] if features else []),
        "-e",
        "normal,build,dev",
        "--prefix",
        "none",
        "-f",
        "{p}|{f}",
    )
    resolved = parse_tree(tree.splitlines())
    ok, out = report(declared, resolved, EXEMPT, excluded)
    print("\n".join(out))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
