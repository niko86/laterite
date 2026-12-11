"""One repeated-heading detector (#1440), held by a source scan.

"Does this HEADING row name a heading twice?" decides which groups every reader
refuses, and which rows the validator reports under Rule 7. It was answered in
five places, in four languages, and each copy could drift from the others. The
test now lives once, in the parse leaf (`laterite_ags4_parse::repeated_heading`),
and everything else asks it: core re-exports it, the validator calls it, the
Python binding exposes it to `read_typed`.

This scan fails on any other predicate of that shape in the shipped sources, in
the style of `test_error_domain_parity.py`. The browser build's copy is the one
exception: the wasm engine is held to the others by the `refuse_read` xcheck
cases, which run the `wasm-engine` leg. Every allowance must still match, so a
deleted copy cannot leave a stale excuse behind, and the scan prints what it did
not read, since a filter nobody can see is a blind spot with a green tick.
"""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from typing import TYPE_CHECKING

import pytest
from _tools import REPO

if TYPE_CHECKING:
    from pathlib import Path

#: Where a copy could hide: every shipped source tree, by language.
TREES: dict[str, tuple[str, tuple[str, ...]]] = {
    "rust": ("rust-packages", ("*/src/**/*.rs",)),
    "python": ("packages/laterite/python", ("**/*.py",)),
    "node": ("rust-packages/laterite-node/ts", ("**/*.ts",)),
    "web": ("web/src", ("**/*.ts", "**/*.tsx")),
}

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

#: The files allowed a copy, and why. Each must still hold one.
ALLOWED = {
    "rust-packages/laterite-ags4-parse/src/lib.rs": "the one detector",
    "rust-packages/laterite-ags4-wasm/src/read.rs": (
        "the browser build's copy, the one exception: it does not link core, "
        "and the refuse_read xcheck cases hold it to the others on the "
        "wasm-engine leg"
    ),
    "web/src/components/explore/ExplorePane.tsx": (
        "the browser app's Explore tab asks it of a group's headings before "
        "loading the group; whether it may stay is the owner's call (#1440)"
    ),
}


@dataclass
class Scan:
    hits: dict[str, list[int]] = field(default_factory=dict)
    read: dict[str, int] = field(default_factory=dict)
    not_read: dict[str, int] = field(default_factory=dict)

    def summary(self) -> str:
        reads = ", ".join(f"{t} {n}" for t, n in self.read.items())
        skips = ", ".join(f"{why} {n}" for why, n in self.not_read.items()) or "none"
        return f"read {reads} file(s); not read: {skips}"


def scan(root: Path) -> Scan:
    out = Scan()
    for tree, (base, globs) in TREES.items():
        out.read[tree] = 0
        for pattern in globs:
            for path in sorted((root / base).glob(pattern)):
                rel = path.relative_to(root).as_posix()
                why = next((w for rx, w in NOT_READ if rx.search(rel)), None)
                if why is not None:
                    out.not_read[why] = out.not_read.get(why, 0) + 1
                    continue
                out.read[tree] += 1
                lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
                for i, line in enumerate(lines):
                    if not any(s.search(line) for s in SHAPES):
                        continue
                    near = lines[max(0, i - WINDOW) : i + WINDOW + 1]
                    if any("heading" in n.lower() for n in near):
                        out.hits.setdefault(rel, []).append(i + 1)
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
    extra = {f: lines for f, lines in repo_scan.hits.items() if f not in ALLOWED}
    assert not extra, (
        "a repeated-heading test outside the parse leaf. Ask "
        "laterite_ags4_parse::repeated_heading (or its binding) instead of "
        f"writing another: {extra}. {repo_scan.summary()}"
    )


def test_every_allowance_is_live(repo_scan: Scan) -> None:
    stale = sorted(set(ALLOWED) - set(repo_scan.hits))
    assert not stale, (
        f"allowed a copy that is no longer there: {stale}. Delete the allowance "
        "with the copy, or this gate excuses a copy nobody can see"
    )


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


def test_a_scan_of_an_empty_tree_reads_nothing(tmp_path: Path) -> None:
    """What `test_every_tree_was_read` guards against: no file is no finding."""
    assert set(scan(tmp_path).read.values()) == {0}


def test_the_browser_copy_is_held_by_refuse_read_cases_on_the_wasm_leg() -> None:
    """The exception is allowed only because cases hold it: each `refuse_read`
    case over a repeated-heading fixture runs `wasm-engine`, never excusing it,
    and they cover more than the plain repeat."""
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
