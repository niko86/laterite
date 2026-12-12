"""One repeated-heading detector (#1440), held by a source scan.

"Does this HEADING row name a heading twice?" decides which groups every reader
refuses, and which rows the validator reports under Rule 7. It was answered in
five places, in four languages, and each copy could drift from the others. The
test now lives once, in the parse leaf (`laterite_ags4_parse::repeated_heading`),
and everything else asks it: core re-exports it, the validator calls it, the
Python binding exposes it to `read_typed`.

This scan fails on any other predicate of that shape in the shipped sources, in
the style of `test_error_domain_parity.py`. There is no exception (#1440): the
browser engine asks the parse leaf too, and the web app reads the engine's
answer from `meta()`. The `refuse_read` xcheck cases over the repeated-heading
fixtures still run the `wasm-engine` leg. The scan prints what it did not read
(the files it skips, those its globs leave out, the directories it does not
walk) and the shape matches it let go for want of a heading near them, since a
filter nobody can see is a blind spot with a green tick.
"""

from __future__ import annotations

import json
import os
import re
from dataclasses import dataclass, field
from pathlib import Path

import pytest
from _tools import REPO

#: Where a copy could hide: every shipped source tree, by language. A file of
#: the tree's language that no glob takes is counted as left out, never silent.
TREES: dict[str, tuple[str, tuple[str, ...], tuple[str, ...]]] = {
    "rust": ("rust-packages", ("*/src/**/*.rs", "*/build.rs"), (".rs",)),
    "python": ("packages/laterite/python", ("**/*.py",), (".py",)),
    "node": ("rust-packages/laterite-node/ts", ("**/*.ts",), (".ts",)),
    "web": ("web/src", ("**/*.ts", "**/*.tsx"), (".ts", ".tsx")),
}

#: Directories not walked at all, and why. Each one pruned is printed.
PRUNED = {"target": "build output", "node_modules": "installed packages"}

#: Files inside those trees that are not read, and why. Printed on every run.
NOT_READ = (
    (re.compile(r"\.test\.tsx?$"), "a test"),
    (re.compile(r"(^|/)tests?/"), "a test"),
    (re.compile(r"^web/src/wasm[^/]*/"), "wasm-pack output, generated from the Rust"),
    (re.compile(r"\.d\.ts$"), "a type declaration, no code"),
)

#: The shapes a "this heading came round again" test takes in each language.
SHAPES = (
    # Rust: the first name a set refuses (`find(|h| !seen.insert(h))`).
    re.compile(r"\.find\(\s*\|[^|]*\|\s*!\s*\w+\.insert\("),
    # Rust: a name already in the prefix before it (`headings[..i].contains(h)`).
    re.compile(r"\[\s*\.\.\s*\*?\w+\s*\]\s*\.contains\("),
    # Python: the seen-set loop (`if heading in seen:`).
    re.compile(r"\bif\s+\w+\s+in\s+seen\b"),
    # Python: a set smaller than its list.
    re.compile(r"len\(\s*set\([^)]*\)\s*\)\s*(?:!=|<)\s*len\("),
    # TypeScript: an earlier index of the same name (`indexOf(h) < i`).
    re.compile(r"\.indexOf\(\s*\w+\s*\)\s*(?:<|!==|!=)\s*\w+"),
    # TypeScript: a set smaller than its array.
    re.compile(r"new Set\([^)]*\)\.size\s*(?:!==|!=|<)"),
)

#: A shape counts as the predicate when a heading is named this near it.
WINDOW = 4

#: The one detector. Every other match is a copy, and none is allowed: the
#: browser engine and the web app ask it too, the app through the engine's
#: `meta()` (#1440).
CANONICAL = "rust-packages/laterite-ags4-parse/src/lib.rs"


@dataclass
class Scan:
    hits: dict[str, list[int]] = field(default_factory=dict)
    read: dict[str, int] = field(default_factory=dict)
    not_read: dict[str, int] = field(default_factory=dict)
    #: Directory -> why it was not walked.
    pruned: dict[str, str] = field(default_factory=dict)
    #: Shape matches with no heading named near them: not a finding, but input
    #: the scan looked at and let go.
    dropped: dict[str, list[int]] = field(default_factory=dict)

    def summary(self) -> str:
        reads = ", ".join(f"{t} {n}" for t, n in self.read.items())
        skips = ", ".join(f"{why} {n}" for why, n in self.not_read.items()) or "none"
        dirs = ", ".join(f"{d} ({why})" for d, why in self.pruned.items())
        matches = sum(len(v) for v in self.dropped.values())
        return (
            f"read {reads} file(s); not read: {skips}; "
            f"{len(self.pruned)} dir(s) not walked{f': {dirs}' if dirs else ''}; "
            f"{matches} shape match(es) with no heading near"
        )


def _walk(root: Path, base: str, exts: tuple[str, ...], out: Scan) -> list[Path]:
    """Every file of the tree's language, pruning (and recording) PRUNED dirs."""
    found: list[Path] = []
    for here, dirs, files in os.walk(root / base):
        for d in sorted(dirs):
            if d in PRUNED:
                out.pruned[(Path(here) / d).relative_to(root).as_posix()] = PRUNED[d]
        dirs[:] = sorted(d for d in dirs if d not in PRUNED)
        found.extend(Path(here) / f for f in sorted(files) if f.endswith(exts))
    return found


def scan(root: Path) -> Scan:
    out = Scan()
    for tree, (base, globs, exts) in TREES.items():
        out.read[tree] = 0
        globbed = {p for pattern in globs for p in (root / base).glob(pattern)}
        for path in _walk(root, base, exts, out):
            rel = path.relative_to(root).as_posix()
            why = next((w for rx, w in NOT_READ if rx.search(rel)), None)
            if why is None and path not in globbed:
                why = "outside the globs"
            if why is not None:
                out.not_read[why] = out.not_read.get(why, 0) + 1
                continue
            out.read[tree] += 1
            lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
            for i, line in enumerate(lines):
                if not any(s.search(line) for s in SHAPES):
                    continue
                near = lines[max(0, i - WINDOW) : i + WINDOW + 1]
                bucket = (
                    out.hits
                    if any("heading" in n.lower() for n in near)
                    else out.dropped
                )
                bucket.setdefault(rel, []).append(i + 1)
    return out


@pytest.fixture(scope="module")
def repo_scan() -> Scan:
    found = scan(REPO)
    print(f"\none-detector scan: {found.summary()}")
    return found


def test_every_tree_was_read(repo_scan: Scan) -> None:
    empty = [t for t, n in repo_scan.read.items() if n == 0]
    assert not empty, (
        f"the scan read no file in {empty}: a moved tree would pass this gate "
        f"by being invisible to it. {repo_scan.summary()}"
    )


def test_no_other_repeated_heading_predicate(repo_scan: Scan) -> None:
    extra = {f: lines for f, lines in repo_scan.hits.items() if f != CANONICAL}
    assert not extra, (
        "a repeated-heading test outside the parse leaf. Ask "
        "laterite_ags4_parse::repeated_heading (or its binding, or the browser "
        f"engine's `meta()`) instead of writing another: {extra}. "
        f"{repo_scan.summary()}"
    )


def test_the_scan_still_sees_the_one_detector(repo_scan: Scan) -> None:
    """A scan that no longer matches the canonical shape would pass over a
    copy written the same way."""
    assert CANONICAL in repo_scan.hits, repo_scan.summary()


PLANTED = {
    "rust-packages/x/src/lib.rs": (
        "fn dup(headings: &[String]) -> Option<&String> {\n"
        "    let mut seen = HashSet::new();\n"
        "    headings.iter().find(|h| !seen.insert(*h))\n}\n"
    ),
    "rust-packages/y/src/read.rs": (
        "fn dup(headings: &[String]) -> Option<&str> {\n"
        "    headings.iter().enumerate()\n"
        "        .find(|(i, h)| headings[..*i].contains(h))\n"
        "        .map(|(_, h)| h.as_str())\n}\n"
    ),
    "packages/laterite/python/laterite/x.py": (
        "def dup(headings):\n    seen = set()\n    for heading in headings:\n"
        "        if heading in seen:\n            return heading\n"
        "        seen.add(heading)\n"
    ),
    "packages/laterite/python/laterite/y.py": (
        "def dup(headings):\n    return len(set(headings)) != len(headings)\n"
    ),
    "rust-packages/laterite-node/ts/x.ts": (
        "const dup = (headings: string[]) =>\n"
        "  headings.find((h, i) => headings.indexOf(h) < i);\n"
    ),
    "web/src/lib/x.ts": (
        "export const dup = (headings: string[]) =>\n"
        "  new Set(headings).size !== headings.length;\n"
    ),
}


@pytest.mark.parametrize("planted", sorted(PLANTED))
def test_a_planted_copy_is_caught(tmp_path: Path, planted: str) -> None:
    for rel, text in PLANTED.items():
        if rel == planted:
            target = tmp_path / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text, encoding="utf-8")
    assert planted in scan(tmp_path).hits


def test_a_copy_in_a_test_file_is_not_read_and_is_counted(tmp_path: Path) -> None:
    target = tmp_path / "web/src/lib/x.test.ts"
    target.parent.mkdir(parents=True)
    target.write_text(PLANTED["web/src/lib/x.ts"], encoding="utf-8")
    found = scan(tmp_path)
    assert found.hits == {}
    assert found.not_read == {"a test": 1}


def test_a_build_script_is_read(tmp_path: Path) -> None:
    """A `build.rs` ships its output, so a copy there is a copy."""
    target = tmp_path / "rust-packages/x/build.rs"
    target.parent.mkdir(parents=True)
    target.write_text(PLANTED["rust-packages/x/src/lib.rs"], encoding="utf-8")
    assert "rust-packages/x/build.rs" in scan(tmp_path).hits


def test_a_file_the_globs_leave_out_is_counted(tmp_path: Path) -> None:
    target = tmp_path / "rust-packages/x/benches/b.rs"
    target.parent.mkdir(parents=True)
    target.write_text(PLANTED["rust-packages/x/src/lib.rs"], encoding="utf-8")
    found = scan(tmp_path)
    assert found.hits == {}
    assert found.not_read == {"outside the globs": 1}
    assert "outside the globs 1" in found.summary()


def test_a_build_output_dir_is_not_walked_and_is_counted(tmp_path: Path) -> None:
    target = tmp_path / "rust-packages/target/debug/build/x/out/gen.rs"
    target.parent.mkdir(parents=True)
    target.write_text(PLANTED["rust-packages/x/src/lib.rs"], encoding="utf-8")
    found = scan(tmp_path)
    assert found.hits == {}
    assert found.pruned == {"rust-packages/target": "build output"}
    assert "1 dir(s) not walked" in found.summary()


def test_a_shape_with_no_heading_near_is_dropped_and_counted(tmp_path: Path) -> None:
    target = tmp_path / "rust-packages/x/src/lib.rs"
    target.parent.mkdir(parents=True)
    target.write_text(
        "fn dup(rows: &[String]) -> Option<&String> {\n"
        "    let mut seen = HashSet::new();\n"
        "    rows.iter().find(|r| !seen.insert(*r))\n}\n",
        encoding="utf-8",
    )
    found = scan(tmp_path)
    assert found.hits == {}
    assert found.dropped == {"rust-packages/x/src/lib.rs": [3]}
    assert "1 shape match(es) with no heading near" in found.summary()


def test_a_scan_of_an_empty_tree_reads_nothing(tmp_path: Path) -> None:
    """What `test_every_tree_was_read` guards against: no file is no finding."""
    assert set(scan(tmp_path).read.values()) == {0}


def test_the_browser_is_held_by_refuse_read_cases_on_the_wasm_leg() -> None:
    """Each `refuse_read` case over a repeated-heading fixture runs
    `wasm-engine`, never excusing it, and they cover more than the plain
    repeat, so the browser is held to the other surfaces on this rule."""
    cases = json.loads(
        (REPO / "rust-packages/laterite-ags4-xcheck/cases/refusal.json").read_text(
            encoding="utf-8"
        )
    )["cases"]
    held = [
        c
        for c in cases
        if c["op"] == "refuse_read" and "repeated_heading" in c["input"]["fixture"]
    ]
    assert len(held) >= 3, [c["id"] for c in held]
    for c in held:
        assert "wasm-engine" in c["legs"], c["id"]
        assert "wasm-engine" not in c.get("cannot_run", {}), c["id"]
        assert c.get("pr") is True, f"{c['id']} must run on pull requests"
