#!/usr/bin/env python3
"""Which xcheck legs a run takes, and why (#1440).

A pull request runs the legs whose own binding's paths it changed. Every leg
runs when a shared path changed: the engine crates, the Rust binary, the cases,
the comparator, the emitters, the register of differences or the workflow. Any
path no binding claims is shared, so a crate added tomorrow wakes every leg
rather than none. A run that is not a pull request runs every leg.

The legs built in the `compliance` job itself (the authority, the facade and
the native `lat`) run whenever that job does.

Runs in CI's `changes` job over the `compliance` filter's changed files. Writes
one `true`/`false` output per binding, which gates that binding's emit steps,
and the whole plan as JSON, which the comparator reads (`xcheck --leg-plan`) to
require the legs that should have run and to print each skipped leg with its
reason. Stdlib only.

A skipped leg can be the one the comparator would have compared the others
with, when the authority does not run a case. The comparator's reference rule
in `judge()` allows for that, so a leg's verdict does not depend on which legs
this plan skipped (#1472).

    python tools/xcheck/leg_plan.py --event <name> --changed-json '<json list>'
                                    [--github-output <file>]
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

#: Each binding, the path prefixes it owns, and the legs it produces. A path
#: under one of these prefixes wakes that binding's legs and no others.
BINDINGS: dict[str, tuple[tuple[str, ...], tuple[str, ...]]] = {
    "python": (
        ("packages/laterite/", "rust-packages/laterite-py/"),
        ("python", "python-compat", "cli-uvx"),
    ),
    "node": (("rust-packages/laterite-node/",), ("node", "cli-npx")),
    "wasm": (("rust-packages/laterite-ags4-wasm/",), ("wasm-engine",)),
}

#: Built in the `compliance` job from the engine, so they run on every run of it.
IN_JOB = ("rust-leaf", "rust-facade", "cli-native")


def _binding_of(path: str) -> str | None:
    for name, (prefixes, _) in BINDINGS.items():
        if path.startswith(prefixes):
            return name
    return None


def _all(why: str) -> dict:
    legs = {leg: {"run": True, "why": why} for leg in IN_JOB}
    for _, produced in BINDINGS.values():
        legs.update({leg: {"run": True, "why": why} for leg in produced})
    return {"legs": legs}


def plan(event: str, changed: list[str]) -> dict:
    """Every leg, whether it runs, and why."""
    if event != "pull_request":
        return _all(f"a {event} run takes every leg")
    shared = [p for p in changed if _binding_of(p) is None]
    if shared:
        more = f" and {len(shared) - 1} more" if len(shared) > 1 else ""
        return _all(f"every leg: the shared path {shared[0]}{more} changed")
    legs = {
        leg: {"run": True, "why": "built in the compliance job on every run"}
        for leg in IN_JOB
    }
    for name, (prefixes, produced) in BINDINGS.items():
        own = [p for p in changed if _binding_of(p) == name]
        if own:
            more = f" and {len(own) - 1} more" if len(own) > 1 else ""
            why = f"{own[0]}{more} changed"
        else:
            why = (
                f"no path under {' or '.join(prefixes)} changed, and no shared path did"
            )
        legs.update({leg: {"run": bool(own), "why": why} for leg in produced})
    return {"legs": legs}


def plan_from_json(event: str, changed_json: str) -> dict:
    """`plan` over the filter's JSON list. A list that cannot be read runs
    every leg: the safe side of not knowing is to compare everything."""
    try:
        changed = json.loads(changed_json or "[]")
    except ValueError as e:
        return _all(f"every leg: the changed-file list could not be read ({e})")
    if not isinstance(changed, list) or not all(isinstance(p, str) for p in changed):
        return _all(
            "every leg: the changed-file list could not be read (not a list of paths)"
        )
    return plan(event, changed)


def outputs(p: dict) -> dict[str, str]:
    """The step's outputs: `true`/`false` per binding, and the plan as JSON."""
    out = {
        name: "true" if any(p["legs"][leg]["run"] for leg in produced) else "false"
        for name, (_, produced) in BINDINGS.items()
    }
    out["plan"] = json.dumps(p, separators=(",", ":"))
    return out


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--event", required=True)
    ap.add_argument("--changed-json", default="[]")
    ap.add_argument("--github-output")
    args = ap.parse_args(argv)

    p = plan_from_json(args.event, args.changed_json)
    for leg, d in sorted(p["legs"].items()):
        print(f"leg_plan: {leg}: {'run' if d['run'] else 'skip'} ({d['why']})")
    lines = [f"{k}={v}" for k, v in outputs(p).items()]
    if args.github_output:
        with Path(args.github_output).open("a", encoding="utf-8") as fh:
            fh.write("\n".join(lines) + "\n")
    else:
        print("\n".join(lines))
    return 0


if __name__ == "__main__":
    sys.exit(main())
