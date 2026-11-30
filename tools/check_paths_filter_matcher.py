"""Cross-check the path-filter test's matcher against the real picomatch.

`tests/test_paths_filter.py` judges ci.yml's `changes` filters with `_matches`,
a reimplementation of the picomatch subset those filters use. Every verdict
that file reaches is only as good as that reimplementation, and the one thing
showing the two agree is the series in its docstring. The series was kept by
hand, with two throwaway scripts rewritten from memory each time. This is that
protocol as one command, so a run is the same run every time:

1. THE COMPARISON. Every tracked file x every pattern in the filters block,
   `_matches` against `picomatch(pattern, { dot: true })`, which is what
   dorny/paths-filter matches with.
2. THE PLANTED FAULT. The same comparison with `_matches` inverted on `.rs`
   paths. It must produce mismatches. A comparison that cannot fail has
   compared nothing, and "0 mismatches" from one is not agreement.

It then prints the line to paste into the series. Run it whenever a PATTERN is
added to the block; `test_cross_check_series_is_current` fails until the
newest entry carries the live pattern count.

It needs the real matcher, `web/node_modules/picomatch`, and `node`. Without
either it says so and exits non-zero. It never reports agreement it did not
measure, which is also why no Python job runs it: none has `web/node_modules`.

Usage:
    npm --prefix web ci        # once, if web/node_modules is absent
    uv run --no-sync python tools/check_paths_filter_matcher.py
    uv run --no-sync python tools/check_paths_filter_matcher.py --entry '#1297 (at case table)'
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import shutil
import subprocess
import sys
from pathlib import Path
from typing import TYPE_CHECKING

import yaml

if TYPE_CHECKING:
    from collections.abc import Callable

REPO = Path(__file__).resolve().parents[1]
PICOMATCH = REPO / "web" / "node_modules" / "picomatch"

#: No matcher to compare against. Its own code, so a caller can tell "nothing
#: was compared" from "compared, and they disagree".
EXIT_NO_MATCHER = 2

# Reads {patterns, paths, py} on stdin; `py[i][j]` is the Python verdict for
# pattern i on path j. Prints the mismatch count and the first few pairs.
_NODE = """
const pm = require(process.argv[1]);
const d = JSON.parse(require("fs").readFileSync(0, "utf8"));
let bad = 0;
const first = [];
d.patterns.forEach((p, i) => {
  const is = pm(p, { dot: true });
  d.paths.forEach((f, j) => {
    if (is(f) !== d.py[i][j]) {
      if (first.length < 5) first.push([p, f]);
      bad++;
    }
  });
});
console.log(JSON.stringify({ mismatches: bad, first }));
"""


def _load_matcher() -> Callable[[str, str], bool]:
    # The unit under comparison lives in the test module; importing it is the
    # only way to be sure this checks the matcher the tests actually use.
    # By path, as tests/_tools.py loads a tool: neither directory is a package.
    path = REPO / "tests" / "test_paths_filter.py"
    sys.path.insert(0, str(path.parent))  # it imports its sibling `_tools`
    spec = importlib.util.spec_from_file_location(path.stem, path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module._matches


def filter_patterns() -> list[str]:
    workflow = yaml.safe_load(
        (REPO / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8")
    )
    step = next(
        s for s in workflow["jobs"]["changes"]["steps"] if s.get("id") == "filter"
    )
    filters = yaml.safe_load(step["with"]["filters"])
    return [p for patterns in filters.values() for p in patterns]


def tracked_paths() -> list[str]:
    out = subprocess.run(
        ["git", "-C", str(REPO), "ls-files"], capture_output=True, text=True, check=True
    )
    return out.stdout.splitlines()


def compare(
    node: str,
    patterns: list[str],
    paths: list[str],
    matches: Callable[[str, str], bool],
) -> dict:
    verdicts = [[matches(p, f) for f in paths] for p in patterns]
    proc = subprocess.run(
        [node, "-e", _NODE, str(PICOMATCH)],
        input=json.dumps({"patterns": patterns, "paths": paths, "py": verdicts}),
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(proc.stdout)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    ap.add_argument(
        "--entry",
        default="#<PR> (<what changed>)",
        help="the series entry's head, e.g. '#1297 (at case table)'; "
        "no brackets inside the label",
    )
    args = ap.parse_args(argv)

    node = shutil.which("node")
    if not PICOMATCH.is_dir() or node is None:
        missing = "node is not on PATH" if node is None else f"{PICOMATCH} is absent"
        print(
            f"check_paths_filter_matcher: {missing} — there is no real picomatch "
            "to compare against, so NOTHING was compared and nothing is claimed.\n"
            "  npm --prefix web ci    # then re-run",
            file=sys.stderr,
        )
        return EXIT_NO_MATCHER

    matches = _load_matcher()
    patterns, paths = filter_patterns(), tracked_paths()
    pairs = len(paths) * len(patterns)
    # The scope, on every run: tracked files only, so an unstaged new file is
    # not among the paths.
    print(
        f"check_paths_filter_matcher: {len(paths)} tracked paths x "
        f"{len(patterns)} patterns = {pairs} pairs (`git ls-files`; untracked "
        "files are not compared), picomatch `dot: true`"
    )

    real = compare(node, patterns, paths, matches)
    planted = compare(
        node,
        patterns,
        paths,
        lambda p, f: not matches(p, f) if f.endswith(".rs") else matches(p, f),
    )
    print(f"  comparison:    {real['mismatches']} mismatches")
    for pattern, path in real["first"]:
        print(f"    MISMATCH {pattern!r} on {path!r}")
    print(
        f"  planted fault: {planted['mismatches']} mismatches "
        "(`_matches` inverted on `.rs` paths; must be more than none)"
    )

    if planted["mismatches"] == 0:
        print(
            "FAIL: the planted fault produced no mismatch, so the comparison "
            "above cannot fail and its result means nothing.",
            file=sys.stderr,
        )
        return 1
    if real["mismatches"]:
        print(
            "FAIL: `_matches` disagrees with picomatch — fix "
            "tests/test_paths_filter.py::_regex before trusting any filter test.",
            file=sys.stderr,
        )
        return 1

    print("\nexact agreement. Paste into the series in tests/test_paths_filter.py:\n")
    print(
        f"  {args.entry}  {len(paths)} paths x {len(patterns)} patterns = "
        f"{pairs} pairs, exact agreement\n"
        "                        — <what joined or left, and why>. Falsified\n"
        "                          first the #786 way: a planted `_matches`\n"
        "                          inversion on `.rs` paths produced "
        f"{planted['mismatches']}\n"
        "                          mismatches. `dot: true`, as above."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
