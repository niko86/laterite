#!/usr/bin/env python3
"""Which CI gates does this diff need, and did they pass? Read from the workflows.

Before this, every change worked out by hand which of `.github/workflows/*.yml`'s
jobs its diff wakes, and gates were missed and judged one at a time (#1356).
This reads the same YAML CI reads, so the list cannot be a second copy that
drifts from the first:

1. THE DIFF. `BASE...HEAD` (committed), plus staged, unstaged, and untracked
   files that are not ignored. Renames count as both paths (`--no-renames`), a
   superset of what GitHub reports, which errs towards running a gate.
2. THE TRIGGERS. Every workflow with a `pull_request` trigger is considered,
   with its `branches:`, `paths:` and `paths-ignore:` applied. A workflow with
   no such trigger is named once and not considered.
3. THE FILTERS. A job that runs `dorny/paths-filter` (ci.yml's and parity.yml's
   `changes`) is not run; its filters are evaluated against the diff with
   `tests/test_paths_filter.py::_matches`, the picomatch reimplementation
   `tools/check_paths_filter_matcher.py` holds to the real picomatch. There is
   no second glob engine here. The native `paths:` filters use the same
   matcher, with GitHub's last-match-wins reading of `!` patterns.
4. THE JOBS. Each job's `if:` is evaluated as GitHub would on a pull request,
   by a small evaluator for the expression subset the workflows use, with
   `needs.<job>.result` read as `success` for a selected job and `skipped`
   otherwise. A job with no `if:` always runs (when its needs do).
5. THE STEPS. Each step is classified, in CI order:

     run    a `run:` block, with `${{ }}` expressions substituted from what is
            known locally: `github.base_ref` from `--base`, `github.workspace`
            as the repo root, `runner.temp` and `$RUNNER_TEMP` as one shared
            directory under `output/local-gates/`, `matrix.*` from the leg.
     skip   with a reason, printed by job and name on every run: a `uses:`
            action (never guessed at, skipped by its name), a secret or the
            pull request's event payload, a non-bash shell, a step that reaches
            outside the checkout (`../`), or one that only provisions the
            runner (`uv python install`, `uv sync`, `rustup toolchain install`,
            `cargo install`). Those last are named with their command, to run
            yourself if your environment is behind.

   A shape the tool cannot read (an unknown context, an unparsable `if:`, a
   step that is neither `run:` nor `uses:`, a paths-filter option it does not
   model) is UNREADABLE, not skipped. It is printed and the exit is non-zero,
   because a tool that silently stops reading a workflow is the hand-kept list
   again. `tests/test_local_gates.py` holds the live workflows to it.

DECISIONS a reader should not have to rediscover:

* MATRIX: the host's leg only. A leg whose `runs-on` matches this OS wins,
  else the first leg; every other leg is named as skipped.
* OTHER OSES: a Windows job is skipped on a Unix host. A Linux job runs here
  and is labelled with the OS CI uses, since a pass on macOS is not a pass on
  Linux. Jobs with `container:`, `services:` or `environment:` are skipped.
* BUILDS: never assumed. The build steps CI runs (`maturin develop`, the
  release `lat`, the Node dist, the wasm builds) are `run:` steps like any
  other, so they run. `--job` pulls in the named job's `needs:` closure, so
  the `python` job always brings `build-ext` and never tests a stale wheel.
  Artifact uploads and downloads are skipped: every local job shares this
  checkout and one `$RUNNER_TEMP`, so a producer's output is already on disk.
* FAILURES: `--run` continues past a failed step, where CI skips the rest of
  that job, so one red gate does not hide the verdicts after it. A step whose
  `if:` reads an earlier step's outcome still sees the real one.
* ORDER: the changelog gate first (`tools/check_changelog.py --base BASE`, the
  local form of `changelog.yml`, which needs the PR's title and labels). Then
  the workflows in the order shown, each job after its needs.

Usage:
    uv run --no-sync python tools/local_gates.py                  # the plan
    uv run --no-sync python tools/local_gates.py --list-filters   # what the diff trips
    uv run --no-sync python tools/local_gates.py --run            # run it
    uv run --no-sync python tools/local_gates.py --run --job repo-gates
    uv run --no-sync python tools/local_gates.py --run --skip-job semver --skip-job wasm-size
    uv run --no-sync python tools/local_gates.py --paths rust-packages/laterite-ags4-core/src/lib.rs

`--run` logs each step to `output/local-gates/` (gitignored), prints its real
exit code, and ends with a summary; it exits 1 if any step failed. Exit 3 means
a workflow has a shape this tool cannot read.
"""

from __future__ import annotations

import argparse
import functools
import importlib.util
import itertools
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import TYPE_CHECKING, Any

import yaml

if TYPE_CHECKING:
    from collections.abc import Callable, Iterable
    from types import ModuleType

REPO = Path(__file__).resolve().parents[1]
WORKFLOWS = REPO / ".github" / "workflows"
OUT = REPO / "output" / "local-gates"

#: A workflow has a shape this tool does not read. Its own code, so a caller
#: can tell "a gate failed" from "the plan itself is incomplete".
EXIT_UNREADABLE = 3

#: The changelog workflow's gate, run first in its local form (CLAUDE.md).
CHANGELOG_WORKFLOW = "changelog.yml"
PRELUDE_TOOL = "tools/check_changelog.py"


# --- the matcher, reused ----------------------------------------------------


@functools.cache
def _matches() -> Callable[[str, str], bool]:
    """`tests/test_paths_filter.py::_matches`, through the loader the picomatch
    cross-check already uses, so both read the one matcher it verifies."""
    path = REPO / "tools" / "check_paths_filter_matcher.py"
    spec = importlib.util.spec_from_file_location(path.stem, path)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module._load_matcher()


# --- the diff ---------------------------------------------------------------


@dataclass
class Changes:
    base: str
    merge_base: str = ""
    commits: int = 0
    committed: list[str] = field(default_factory=list)
    staged: list[str] = field(default_factory=list)
    unstaged: list[str] = field(default_factory=list)
    untracked: list[str] = field(default_factory=list)
    synthetic: bool = False

    @property
    def paths(self) -> list[str]:
        return sorted({*self.committed, *self.staged, *self.unstaged, *self.untracked})


def _git(*args: str) -> str:
    out = subprocess.run(
        ["git", "-C", str(REPO), *args], capture_output=True, text=True, check=False
    )
    if out.returncode:
        msg = f"git {' '.join(args)} failed: {out.stderr.strip()}"
        raise SystemExit(msg)
    return out.stdout


def _lines(text: str) -> list[str]:
    return [line for line in text.splitlines() if line]


def collect_changes(base: str) -> Changes:
    _git("rev-parse", "--verify", f"{base}^{{commit}}")
    merge_base = _git("merge-base", base, "HEAD").strip()
    return Changes(
        base=base,
        merge_base=merge_base,
        commits=int(_git("rev-list", "--count", f"{merge_base}..HEAD").strip()),
        committed=_lines(
            _git("diff", "--name-only", "--no-renames", merge_base, "HEAD")
        ),
        staged=_lines(_git("diff", "--name-only", "--no-renames", "--cached")),
        unstaged=_lines(_git("diff", "--name-only", "--no-renames")),
        untracked=_lines(_git("ls-files", "--others", "--exclude-standard")),
    )


# --- the expression evaluator -----------------------------------------------


class Unavailable(Exception):
    """The expression is well-formed but its value only exists on a runner."""


class Unreadable(Exception):
    """A shape this tool does not read. Drift: the tool must learn it."""


_TOKEN = re.compile(
    r"""\s*(?:
      (?P<str>'(?:[^']|'')*')
     |(?P<num>-?\d+(?:\.\d+)?)
     |(?P<op>&&|\|\||==|!=|<=|>=|<|>|!|\(|\)|,)
     |(?P<name>[A-Za-z_][A-Za-z0-9_-]*(?:\.(?:[A-Za-z_][A-Za-z0-9_-]*|\*))*)
    )""",
    re.VERBOSE,
)
_EXPR = re.compile(r"\$\{\{(.*?)\}\}", re.DOTALL)
_STATUS = re.compile(r"\b(?:always|success|failure|cancelled)\s*\(")


def _tokens(src: str) -> list[tuple[str, str]]:
    out, pos = [], 0
    while pos < len(src):
        if src[pos:].strip() == "":
            break
        m = _TOKEN.match(src, pos)
        if not m or m.end() == pos:
            msg = f"cannot parse expression at {src[pos:]!r} in {src!r}"
            raise Unreadable(msg)
        kind = m.lastgroup
        assert kind
        out.append((kind, m.group(kind)))
        pos = m.end()
    return out


def parse_expression(src: str) -> tuple:
    """`src` to a small AST. Unreadable on anything outside the subset."""
    toks = _tokens(src)
    pos = 0

    def peek() -> tuple[str, str] | None:
        return toks[pos] if pos < len(toks) else None

    def take(value: str | None = None) -> tuple[str, str]:
        nonlocal pos
        tok = peek()
        if tok is None or (value is not None and tok[1] != value):
            msg = f"expected {value or 'a token'} in {src!r}"
            raise Unreadable(msg)
        pos += 1
        return tok

    def binary(ops: tuple[str, ...], kind: str, sub: Callable[[], tuple]) -> tuple:
        node = sub()
        while (tok := peek()) and tok[0] == "op" and tok[1] in ops:
            take()
            node = (kind, tok[1], node, sub())
        return node

    def or_() -> tuple:
        return binary(("||",), "bool", and_)

    def and_() -> tuple:
        return binary(("&&",), "bool", cmp)

    def cmp() -> tuple:
        return binary(("==", "!=", "<", ">", "<=", ">="), "cmp", unary)

    def unary() -> tuple:
        tok = peek()
        if tok == ("op", "!"):
            take()
            return ("not", unary())
        return primary()

    def primary() -> tuple:
        kind, value = take()
        if (kind, value) == ("op", "("):
            node = or_()
            take(")")
            return node
        if kind == "str":
            return ("lit", value[1:-1].replace("''", "'"))
        if kind == "num":
            return ("lit", float(value))
        if kind == "name":
            low = value.lower()
            if low in {"true", "false"}:
                return ("lit", low == "true")
            if low == "null":
                return ("lit", None)
            if peek() == ("op", "("):
                take()
                args = []
                if peek() != ("op", ")"):
                    args.append(or_())
                    while peek() == ("op", ","):
                        take()
                        args.append(or_())
                take(")")
                return ("call", low, args)
            return ("ref", value.split("."))
        msg = f"unexpected {value!r} in {src!r}"
        raise Unreadable(msg)

    node = or_()
    if peek() is not None:
        msg = f"trailing {peek()} in {src!r}"
        raise Unreadable(msg)
    return node


def _truthy(v: Any) -> bool:
    if isinstance(v, float) and v != v:  # NaN
        return False
    return v not in (None, False, 0, "")


def _num(v: Any) -> float:
    if v is None:
        return 0.0
    if isinstance(v, bool):
        return float(v)
    if isinstance(v, (int, float)):
        return float(v)
    if isinstance(v, str):
        try:
            return float(v) if v.strip() else 0.0
        except ValueError:
            return float("nan")
    return float("nan")


def _compare(op: str, a: Any, b: Any) -> bool:
    if isinstance(a, str) and isinstance(b, str):
        x, y = a.casefold(), b.casefold()
    else:
        x, y = _num(a), _num(b)
    return {
        "==": x == y,
        "!=": x != y,
        "<": x < y,
        ">": x > y,
        "<=": x <= y,
        ">=": x >= y,
    }[op]


def text_of(v: Any) -> str:
    if v is None:
        return ""
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, float):
        return str(int(v)) if v.is_integer() else str(v)
    if isinstance(v, (dict, list)):
        return json.dumps(v)
    return str(v)


@dataclass
class Context:
    """What a runner would know, as far as it is knowable here."""

    base: str
    base_ref: str
    repository: str = ""
    runner_os: str = "Linux"
    runner_temp: str = ""
    env: dict[str, str] = field(default_factory=dict)
    matrix: dict[str, Any] = field(default_factory=dict)
    needs: dict[str, dict] = field(default_factory=dict)
    #: id -> {"outcome": ..., "outputs": {...}} for steps BEFORE this one.
    steps: dict[str, dict] = field(default_factory=dict)
    job_failed: bool = False
    #: Plan mode: a `run:` step's outputs are not known until it runs.
    deferred: bool = True

    def resolve(self, parts: list[str]) -> Any:
        root, rest = parts[0].lower(), parts[1:]
        dotted = ".".join(parts)
        if root == "github":
            key = rest[0].lower() if rest else ""
            known = {
                "base_ref": self.base_ref,
                "event_name": "pull_request",
                "workspace": str(REPO),
                "repository": self.repository,
            }
            if key in known and len(rest) == 1:
                return known[key]
            if key == "event":
                msg = f"reads the pull request's event payload (`{dotted}`)"
                raise Unavailable(msg)
            msg = f"reads `{dotted}`, which only a runner has"
            raise Unavailable(msg)
        if root == "secrets":
            msg = f"needs the secret `{dotted}`"
            raise Unavailable(msg)
        if root in {"vars", "inputs"}:
            msg = f"reads `{dotted}`, set only on GitHub"
            raise Unavailable(msg)
        if "*" in rest:
            msg = f"`{dotted}` filters an object, which only a runner holds"
            raise Unavailable(msg)
        if root == "env":
            return self.env.get(rest[0], "") if rest else dict(self.env)
        if root == "matrix":
            if rest and rest[0] in self.matrix:
                return self.matrix[rest[0]]
            msg = f"`{dotted}` names no axis of this job's matrix leg"
            raise Unreadable(msg)
        if root == "needs":
            return self._needs(rest, dotted)
        if root == "steps":
            return self._steps(rest, dotted)
        if root == "runner":
            key = rest[0].lower() if rest else ""
            if key == "os":
                return self.runner_os
            if key == "temp":
                return self.runner_temp
            msg = f"reads `{dotted}`, which only a runner has"
            raise Unavailable(msg)
        if root in {"job", "strategy"}:
            msg = f"reads `{dotted}`, which only a runner has"
            raise Unavailable(msg)
        msg = f"unknown context `{root}` in `{dotted}`"
        raise Unreadable(msg)

    def _needs(self, rest: list[str], dotted: str) -> Any:
        if not rest or rest[0] not in self.needs:
            msg = f"`{dotted}` names a job this one does not `needs:`"
            raise Unreadable(msg)
        need = self.needs[rest[0]]
        if len(rest) == 2 and rest[1] == "result":
            return need["result"]
        if len(rest) == 3 and rest[1] == "outputs":
            outputs = need.get("outputs")
            if outputs is None:
                msg = f"`{dotted}` is set when that job runs, not before"
                raise Unavailable(msg)
            if rest[2] not in outputs:
                msg = f"`{dotted}`: that job declares no output `{rest[2]}`"
                raise Unreadable(msg)
            return outputs[rest[2]]
        msg = f"`{dotted}` is not a shape of `needs` this tool reads"
        raise Unreadable(msg)

    def _steps(self, rest: list[str], dotted: str) -> Any:
        if not rest or rest[0] not in self.steps:
            msg = f"`{dotted}` names no earlier step's `id:`"
            raise Unreadable(msg)
        step = self.steps[rest[0]]
        if len(rest) == 2 and rest[1] in {"outcome", "conclusion"}:
            return step["outcome"]
        if len(rest) == 3 and rest[1] == "outputs":
            if rest[2] in step["outputs"]:
                return step["outputs"][rest[2]]
            # A step that ran here but has not yet: its value is unknown in the
            # plan, and the run re-reads it.
            if self.deferred and step.get("will_run"):
                return f"<{dotted}>"
            return ""
        msg = f"`{dotted}` is not a shape of `steps` this tool reads"
        raise Unreadable(msg)

    def call(self, name: str, args: list[Any]) -> Any:
        if name == "always":
            return True
        if name == "success":
            return not self.job_failed
        if name == "failure":
            return self.job_failed
        if name == "cancelled":
            return False
        if name in {"contains", "startswith", "endswith"} and len(args) == 2:
            hay, needle = args
            if name == "contains" and isinstance(hay, list):
                return any(_compare("==", h, needle) for h in hay)
            hay, needle = text_of(hay).casefold(), text_of(needle).casefold()
            return {
                "contains": needle in hay,
                "startswith": hay.startswith(needle),
                "endswith": hay.endswith(needle),
            }[name]
        if name == "format" and args:
            out = text_of(args[0])
            for i, a in enumerate(args[1:]):
                out = out.replace("{" + str(i) + "}", text_of(a))
            return out
        if name == "fromjson" and len(args) == 1:
            return json.loads(text_of(args[0]))
        if name == "tojson" and len(args) == 1:
            return json.dumps(args[0])
        if name == "hashfiles":
            msg = "`hashFiles()` is computed on a runner"
            raise Unavailable(msg)
        msg = f"function `{name}()` with {len(args)} argument(s) is not read here"
        raise Unreadable(msg)

    def evaluate(self, node: tuple) -> Any:
        kind = node[0]
        if kind == "lit":
            return node[1]
        if kind == "ref":
            return self.resolve(node[1])
        if kind == "call":
            return self.call(node[1], [self.evaluate(a) for a in node[2]])
        if kind == "not":
            return not _truthy(self.evaluate(node[1]))
        if kind == "bool":
            left = self.evaluate(node[2])
            if node[1] == "&&":
                return self.evaluate(node[3]) if _truthy(left) else left
            return left if _truthy(left) else self.evaluate(node[3])
        if kind == "cmp":
            return _compare(node[1], self.evaluate(node[2]), self.evaluate(node[3]))
        msg = f"AST node {kind}"
        raise Unreadable(msg)

    def condition(self, src: Any) -> bool:
        """A job or step `if:`. Always an expression, wrapped or not."""
        text = str(src).strip()
        m = re.fullmatch(r"\$\{\{(.*)\}\}", text, re.DOTALL)
        if m:
            text = m.group(1)
        return _truthy(self.evaluate(parse_expression(text)))

    def interpolate(self, text: str) -> str:
        return _EXPR.sub(
            lambda m: text_of(self.evaluate(parse_expression(m.group(1)))), text
        )


def substitute_base(text: str, base: str) -> str:
    """`origin/${{ github.base_ref }}` is CI's spelling of the base. Replace the
    whole thing with `--base`, so a base that is not `origin/<branch>` (a SHA,
    `HEAD~3`) still lands where CI's would."""
    return re.sub(r"origin/\$\{\{\s*github\.base_ref\b[^}]*\}\}", lambda _: base, text)


# --- triggers and filters ---------------------------------------------------


def _on(workflow: dict) -> dict:
    # PyYAML reads the bare key `on` as the boolean True.
    on = workflow.get("on", workflow.get(True))
    if isinstance(on, str):
        return {on: None}
    if isinstance(on, list):
        return dict.fromkeys(on)
    return on or {}


def _ordered_hits(patterns: list[str], paths: Iterable[str]) -> list[str]:
    """GitHub's native `paths:`: the LAST pattern to match a path decides, and a
    `!` pattern excludes. Not dorny's OR — the two read `!` differently."""
    matches = _matches()
    hits = []
    for path in paths:
        included = False
        for pattern in patterns:
            if pattern.startswith("!"):
                if matches(pattern[1:], path):
                    included = False
            elif matches(pattern, path):
                included = True
        if included:
            hits.append(path)
    return hits


def pr_trigger(workflow: dict, paths: list[str], base_ref: str) -> tuple[bool, str]:
    """Does a pull request with these paths, into `base_ref`, run this workflow?"""
    on = _on(workflow)
    if "pull_request" not in on:
        return False, "not triggered on pull_request"
    spec = on["pull_request"] or {}
    extra = set(spec) - {
        "branches",
        "branches-ignore",
        "paths",
        "paths-ignore",
        "types",
    }
    if extra:
        msg = f"pull_request trigger keys this tool does not model: {sorted(extra)}"
        raise Unreadable(msg)
    matches = _matches()
    if "branches" in spec and not any(matches(b, base_ref) for b in spec["branches"]):
        return False, f"pull_request branches {spec['branches']} exclude {base_ref}"
    if "branches-ignore" in spec and any(
        matches(b, base_ref) for b in spec["branches-ignore"]
    ):
        return False, f"pull_request branches-ignore names {base_ref}"
    if "paths" in spec:
        hits = _ordered_hits(spec["paths"], paths)
        if not hits:
            return False, "no changed path matches its pull_request `paths:`"
        return True, f"pull_request `paths:` matched {_few(hits)}"
    if "paths-ignore" in spec:
        ignored = set(_ordered_hits(spec["paths-ignore"], paths))
        kept = [p for p in paths if p not in ignored]
        if not kept:
            return False, "every changed path is in its `paths-ignore:`"
        return True, f"outside `paths-ignore:`: {_few(kept)}"
    return True, "pull_request, no path filter"


def _few(items: list[str], n: int = 3) -> str:
    shown = ", ".join(items[:n])
    return shown + (f" (+{len(items) - n} more)" if len(items) > n else "")


DORNY = "dorny/paths-filter@"


def _filter_step(job: dict) -> dict | None:
    return next(
        (s for s in job.get("steps") or [] if str(s.get("uses", "")).startswith(DORNY)),
        None,
    )


def dorny_filters(step: dict) -> dict[str, list[str]]:
    options = step.get("with") or {}
    # `list-files: json` is modelled: each filter's matched paths become its
    # `<filter>_files` output. Any other value would change that shape.
    extra = set(options) - {"filters", "list-files"}
    if options.get("list-files", "json") != "json":
        extra.add(f"list-files: {options['list-files']}")
    if extra:
        msg = f"dorny/paths-filter options this tool does not model: {sorted(extra)}"
        raise Unreadable(msg)
    data = yaml.safe_load(options.get("filters") or "")
    if not isinstance(data, dict):
        msg = "dorny/paths-filter `filters:` is not an inline mapping"
        raise Unreadable(msg)
    for name, patterns in data.items():
        if not isinstance(patterns, list) or not all(
            isinstance(p, str) for p in patterns
        ):
            msg = f"filter `{name}` is not a plain list of patterns"
            raise Unreadable(msg)
    return data


def filter_hits(
    filters: dict[str, list[str]], paths: list[str]
) -> dict[str, list[str]]:
    """dorny/paths-filter: a path is in a filter if ANY of its patterns match."""
    matches = _matches()
    return {
        name: [p for p in paths if any(matches(pat, p) for pat in patterns)]
        for name, patterns in filters.items()
    }


# --- step classification ----------------------------------------------------

#: `uses:` families, by prefix, with what stands in for them locally. Matched
#: only to word the reason: every `uses:` is skipped whether listed or not.
_USES_REASONS = (
    ("actions/checkout", "the checkout: you are in it"),
    ("actions/upload-artifact", "artifact handoff; local jobs share this checkout"),
    ("actions/download-artifact", "artifact handoff; the producing job ran here"),
    ("actions/cache", "a CI cache"),
    ("swatinem/rust-cache", "a CI cache"),
    ("actions/setup-", "toolchain setup; your installed one stands in"),
    ("astral-sh/setup-uv", "toolchain setup; your installed uv stands in"),
    ("dtolnay/rust-toolchain", "toolchain setup; your rustup stands in"),
    ("codecov/", "uploads coverage to a third-party service"),
    (DORNY, "the path filter; evaluated by this tool"),
    ("./", "a local composite action; not expanded"),
)

#: Lines that only provision the runner. A step made of nothing else is skipped
#: and its command printed; one that also checks something runs whole.
_PROVISION = (
    re.compile(r"^uv python install\b"),
    re.compile(r"^uv sync\b"),
    re.compile(r"^rustup (?:toolchain install|target add|component add)\b"),
    re.compile(r"^(?:command -v \S+[^|]*\|\|\s*)?cargo install\b"),
)
_OUTSIDE = re.compile(r"(?<![\w./-])\.\./")
_SHELLS = {
    None: ["bash", "-e"],
    "bash": ["bash", "--noprofile", "--norc", "-eo", "pipefail"],
    "sh": ["sh", "-e"],
}


def _code_lines(script: str) -> list[str]:
    return [
        s
        for line in script.splitlines()
        if (s := line.strip()) and not s.startswith("#")
    ]


def _uses_reason(step: dict, *, named: bool) -> str:
    uses = str(step["uses"])
    low = uses.lower()
    why = next(
        (r for prefix, r in _USES_REASONS if low.startswith(prefix)),
        "an action, not a command; not run locally",
    )
    if low.startswith("taiki-e/install-action"):
        tools = str((step.get("with") or {}).get("tool", "")).replace(",", " ").split()
        missing = [t for t in tools if not shutil.which(t.split("@")[0])]
        why = f"installs {', '.join(tools) or 'a tool'}" + (
            f"; NOT on your PATH: {', '.join(missing)}" if missing else "; on your PATH"
        )
    return f"`uses: {uses.split('@')[0]}`: {why}" if named else why


@dataclass
class Step:
    index: int
    name: str
    kind: str  # "run" | "skip" | "unreadable"
    reason: str = ""
    raw: dict = field(default_factory=dict)
    script: str = ""
    env: dict[str, str] = field(default_factory=dict)
    cwd: Path = REPO
    shell: list[str] = field(default_factory=list)
    step_id: str | None = None


def step_name(step: dict) -> str:
    if step.get("name"):
        return str(step["name"])
    if step.get("uses"):
        return str(step["uses"]).split("@")[0]
    first = _code_lines(str(step.get("run", "")))
    return first[0][:60] if first else "(unnamed step)"


def classify_step(
    step: dict,
    index: int,
    ctx: Context,
    *,
    job_env: dict[str, str],
    env_unavailable: dict[str, str],
    default_cwd: str | None,
    default_shell: str | None,
) -> Step:
    out = Step(index, step_name(step), "skip", raw=step, step_id=step.get("id"))
    try:
        if "uses" in step:
            out.reason = _uses_reason(step, named=bool(step.get("name")))
            return out
        if "run" not in step:
            out.kind, out.reason = "unreadable", "neither `run:` nor `uses:`"
            return out
        # Read every `if:` now, so an unreadable one fails the plan. One that
        # names a status function (`failure()`, `always()`) is decided at run
        # time, when an earlier step's real outcome exists.
        if (
            "if" in step
            and not ctx.condition(step["if"])
            and not _STATUS.search(str(step["if"]))
        ):
            out.reason = f"its `if:` is false here ({step['if']})"
            return out
        shell = step.get("shell", default_shell)
        if shell not in _SHELLS:
            out.reason = f"runs under `shell: {shell}`"
            return out
        out.shell = _SHELLS[shell]
        env = dict(job_env)
        step_ctx_env = dict(ctx.env)
        for key, value in (step.get("env") or {}).items():
            env[key] = step_ctx_env[key] = ctx.interpolate(
                substitute_base(text_of(value), ctx.base)
            )
        out.env = env
        script = ctx.interpolate(substitute_base(str(step["run"]), ctx.base))
        for var, why in env_unavailable.items():
            if re.search(rf"\$\{{?{re.escape(var)}\b", script):
                out.reason = f"${var} {why}"
                return out
        cwd = step.get("working-directory", default_cwd)
        if cwd:
            out.cwd = REPO / ctx.interpolate(str(cwd))
        out.script = script
        code = _code_lines(script)
        if any(_OUTSIDE.search(line) for line in code):
            out.reason = (
                "reaches outside the checkout (`../`); a runner is disposable, "
                "this machine is not"
            )
            return out
        if code and all(any(p.match(line) for p in _PROVISION) for line in code):
            out.reason = "provisions the runner; run it yourself if behind: " + (
                " && ".join(code)
            )
            return out
        out.kind = "run"
    except Unavailable as e:
        out.reason = str(e)
        if PRELUDE_TOOL in str(step.get("run", "")):
            out.reason += "; its local form runs first, as the prelude"
    except Unreadable as e:
        out.kind, out.reason = "unreadable", str(e)
    return out


# --- jobs and the plan ------------------------------------------------------


@dataclass
class Job:
    workflow: str
    key: str
    selected: bool = False
    why: str = ""
    skip_reason: str = ""  # selected by CI, not runnable here
    unreadable: str = ""
    is_filter: bool = False
    needs: list[str] = field(default_factory=list)
    steps: list[Step] = field(default_factory=list)
    leg: dict[str, Any] = field(default_factory=dict)
    skipped_legs: list[str] = field(default_factory=list)
    ci_os: str = "Linux"
    job_env: dict[str, str] = field(default_factory=dict)
    env_unavailable: dict[str, str] = field(default_factory=dict)
    excluded: bool = False  # by --job, or by --skip-job
    skipped_by_name: bool = False  # by --skip-job: named on every run

    @property
    def label(self) -> str:
        return f"{self.workflow}/{self.key}"


@dataclass
class WorkflowPlan:
    name: str
    considered: bool
    triggered: bool
    why: str
    filters: dict[str, list[str]] = field(default_factory=dict)
    jobs: list[Job] = field(default_factory=list)
    unreadable: str = ""
    #: job -> {"result", "outputs"}, as a dependent job's `needs.*` reads it.
    results: dict[str, dict] = field(default_factory=dict)


def host_os() -> str:
    return {"Darwin": "macOS", "Windows": "Windows"}.get(platform.system(), "Linux")


def _os_family(text: str) -> str:
    low = text.lower()
    if "windows" in low:
        return "Windows"
    if "macos" in low:
        return "macOS"
    return "Linux"


def matrix_legs(strategy: Any) -> list[dict[str, Any]]:
    """Every leg of a `strategy.matrix`, with include/exclude applied."""
    matrix = (strategy or {}).get("matrix")
    if matrix is None:
        return [{}]
    if not isinstance(matrix, dict):
        msg = "a matrix built from an expression"
        raise Unreadable(msg)
    axes = {k: v for k, v in matrix.items() if k not in {"include", "exclude"}}
    for k, v in axes.items():
        if not isinstance(v, list):
            msg = f"matrix axis `{k}` is not a list"
            raise Unreadable(msg)
    legs = [
        dict(zip(axes, combo, strict=True))
        for combo in itertools.product(*axes.values())
    ]
    if not axes:
        legs = []
    for ex in matrix.get("exclude") or []:
        legs = [leg for leg in legs if not all(leg.get(k) == v for k, v in ex.items())]
    base = list(legs)
    for inc in matrix.get("include") or []:
        fits = [
            leg
            for leg in base
            if all(leg.get(k) == v for k, v in inc.items() if k in axes)
        ]
        for leg in fits:
            leg.update({k: v for k, v in inc.items() if k not in axes})
        if not fits:
            legs.append(dict(inc))
    return legs or [{}]


def _leg_os(runs_on: str, leg: dict) -> str:
    return _os_family(runs_on + (" " + json.dumps(leg) if "matrix." in runs_on else ""))


def pick_leg(legs: list[dict], runs_on: str, host: str) -> tuple[dict, list[dict]]:
    """The host's leg: the first whose runner matches this OS, else the first."""

    chosen = next((leg for leg in legs if _leg_os(runs_on, leg) == host), legs[0])
    return chosen, [leg for leg in legs if leg is not chosen]


def _topo(jobs: dict[str, dict]) -> list[str]:
    """Jobs in file order, each after its needs, as CI would start them."""
    done: list[str] = []

    def visit(key: str, trail: tuple[str, ...]) -> None:
        if key in done:
            return
        if key in trail:
            msg = f"`needs:` cycle through {key}"
            raise Unreadable(msg)
        for need in _needs(jobs[key]):
            if need not in jobs:
                msg = f"`{key}` needs `{need}`, which is not a job"
                raise Unreadable(msg)
            visit(need, (*trail, key))
        done.append(key)

    for key in jobs:
        visit(key, ())
    return done


def _needs(job: dict) -> list[str]:
    needs = job.get("needs") or []
    return [needs] if isinstance(needs, str) else list(needs)


@functools.cache
def _repository() -> str:
    url = subprocess.run(
        ["git", "-C", str(REPO), "remote", "get-url", "origin"],
        capture_output=True,
        text=True,
        check=False,
    ).stdout.strip()
    m = re.search(r"[:/]([^/:]+/[^/]+?)(?:\.git)?$", url)
    return m.group(1) if m else ""


def plan_workflow(
    name: str, workflow: dict, paths: list[str], base: str, host: str
) -> WorkflowPlan:
    base_ref = base.removeprefix("origin/")
    try:
        if "pull_request" not in _on(workflow):
            return WorkflowPlan(name, considered=False, triggered=False, why="")
        triggered, why = pr_trigger(workflow, paths, base_ref)
    except Unreadable as e:
        return WorkflowPlan(name, True, False, "", unreadable=str(e))
    plan = WorkflowPlan(name, considered=True, triggered=triggered, why=why)
    jobs = workflow.get("jobs") or {}
    try:
        order = _topo(jobs)
    except Unreadable as e:
        plan.unreadable = str(e)
        return plan
    unknown = {"result": "skipped", "outputs": None}
    for key in order:
        job = jobs[key]
        planned = Job(name, key, needs=_needs(job))
        plan.jobs.append(planned)
        ctx = Context(
            base=base,
            base_ref=base_ref,
            repository=_repository(),
            needs={n: plan.results.get(n, unknown) for n in planned.needs},
        )
        try:
            step = _filter_step(job)
            if step is not None:
                outputs = _plan_filter(planned, job, step, ctx, plan, paths)
                plan.results[key] = {"result": "success", "outputs": outputs}
                continue
            _plan_job(
                planned, job, ctx, triggered=triggered, host=host, workflow=workflow
            )
        except Unreadable as e:
            planned.unreadable = str(e)
        plan.results[key] = {
            "result": "success" if planned.selected else "skipped",
            "outputs": None,
        }
    return plan


_LEG_PLAN = "tools/xcheck/leg_plan.py"


def _load_leg_plan() -> ModuleType:
    """The leg-plan tool, imported by path (`tools/` is not a package)."""
    spec = importlib.util.spec_from_file_location("leg_plan", REPO / _LEG_PLAN)
    if spec is None or spec.loader is None:
        msg = f"cannot load {_LEG_PLAN}"
        raise Unreadable(msg)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def _plan_filter(
    planned: Job,
    job: dict,
    step: dict,
    ctx: Context,
    plan: WorkflowPlan,
    paths: list[str],
) -> dict[str, str]:
    """A dorny/paths-filter job: evaluate its filters, then its `outputs:`."""
    planned.is_filter, planned.why = True, "the path filter"
    plan.filters = filter_hits(dorny_filters(step), paths)
    sid = step.get("id")
    if not sid:
        msg = "the dorny/paths-filter step has no `id:`, so nothing can read it"
        raise Unreadable(msg)
    filter_outputs = {k: text_of(bool(v)) for k, v in plan.filters.items()}
    # `list-files: json` adds each filter's matched paths as `<filter>_files`.
    filter_outputs.update(
        {f"{k}_files": json.dumps(v) for k, v in plan.filters.items()}
    )
    ctx.steps = {sid: {"outcome": "success", "outputs": filter_outputs}}
    # The xcheck leg plan (#1440) is a `run:` step whose outputs gate jobs, so
    # it is evaluated here, in-process, over the same paths, rather than left
    # unknown: an unknown output would read every gated step as unplannable.
    for later in job.get("steps") or []:
        lid = later.get("id")
        if lid and _LEG_PLAN in str(later.get("run", "")):
            changed = ctx.interpolate(str((later.get("env") or {}).get("CHANGED", "")))
            tool = _load_leg_plan()
            ctx.steps[lid] = {
                "outcome": "success",
                "outputs": tool.outputs(tool.plan_from_json("pull_request", changed)),
            }
    # An output wired to a filter that does not exist reads as the empty
    # string on GitHub: every job gated on it silently never runs (#207).
    for out, expr in (job.get("outputs") or {}).items():
        for ref in re.findall(
            rf"steps\.{re.escape(sid)}\.outputs\.([\w-]+)", str(expr)
        ):
            if ref not in plan.filters:
                msg = f"output `{out}` reads filter `{ref}`, which is not defined"
                raise Unreadable(msg)
    try:
        return {
            out: ctx.interpolate(str(expr))
            for out, expr in (job.get("outputs") or {}).items()
        }
    except Unavailable as e:
        raise Unreadable(str(e)) from e


def _plan_job(
    planned: Job, job: dict, ctx: Context, *, triggered: bool, host: str, workflow: dict
) -> None:
    """Select the job, then read its steps. The steps of EVERY job are read:
    whether a job is readable must not depend on what this diff woke."""
    cond = job.get("if")
    needs_ok = all(ctx.needs[n]["result"] == "success" for n in planned.needs)
    try:
        passed = ctx.condition(cond) if cond is not None else True
    except Unavailable as e:
        msg = f"its `if:` cannot be decided locally: {e}"
        raise Unreadable(msg) from e
    # GitHub reads an `if:` with no status function as `success() && ...`.
    gated = cond is not None and _STATUS.search(str(cond))
    planned.selected = triggered and passed and (needs_ok or bool(gated))
    planned.why = (
        _why(cond, ctx, passed=passed, needs_ok=needs_ok)
        if triggered
        else "workflow not triggered"
    )
    if "uses" in job:
        planned.skip_reason = f"calls the reusable workflow `{job['uses']}`"
        return
    for key in ("container", "services", "environment"):
        if job.get(key):
            planned.skip_reason = f"needs `{key}:`, which only a runner provides"
    runs_on = text_of(job.get("runs-on", ""))
    planned.leg, others = pick_leg(matrix_legs(job.get("strategy")), runs_on, host)
    planned.skipped_legs = [json.dumps(leg, sort_keys=True) for leg in others]
    planned.ci_os = _leg_os(runs_on, planned.leg)
    if planned.ci_os == "Windows" and host != "Windows":
        planned.skip_reason = "runs on Windows in CI"
    ctx.matrix = planned.leg
    ctx.runner_os = host
    ctx.runner_temp = str(OUT / "runner-temp")
    env: dict[str, str] = {}
    for source in (workflow.get("env") or {}, job.get("env") or {}):
        for k, v in source.items():
            try:
                env[k] = ctx.interpolate(substitute_base(text_of(v), ctx.base))
            except Unavailable as e:
                planned.env_unavailable[k] = str(e)
            ctx.env = dict(env)
    planned.job_env = env
    defaults = {
        **((workflow.get("defaults") or {}).get("run") or {}),
        **((job.get("defaults") or {}).get("run") or {}),
    }
    for i, raw in enumerate(job.get("steps") or [], start=1):
        classified = classify_step(
            raw,
            i,
            ctx,
            job_env=env,
            env_unavailable=planned.env_unavailable,
            default_cwd=defaults.get("working-directory"),
            default_shell=defaults.get("shell"),
        )
        planned.steps.append(classified)
        if classified.step_id:
            ctx.steps[classified.step_id] = {
                "outcome": "success" if classified.kind == "run" else "skipped",
                "outputs": {},
                "will_run": classified.kind == "run",
            }


def _why(cond: Any, ctx: Context, *, passed: bool, needs_ok: bool) -> str:
    if cond is None:
        return "no `if:`: always runs" if needs_ok else "a need did not run"
    refs = re.findall(r"needs\.([\w-]+)\.outputs\.([\w-]+)", str(cond))
    shown = []
    for job, out in refs:
        try:
            shown.append(f"{out}={ctx.needs[job]['outputs'][out]}")
        except (KeyError, TypeError):
            shown.append(f"{out}=?")
    detail = f" ({', '.join(shown)})" if shown else ""
    if not passed:
        return f"`if:` false{detail}"
    return f"`if:` true{detail}" if needs_ok else f"`if:` true{detail}, needs skipped"


def load_workflows(directory: Path = WORKFLOWS) -> dict[str, dict]:
    return {
        p.name: yaml.safe_load(p.read_text(encoding="utf-8"))
        for p in sorted(directory.glob("*.yml"))
    }


def _workflow_order(names: Iterable[str]) -> list[str]:
    # The changelog gate first, then ci.yml (the required gates), then the rest.
    rank = {CHANGELOG_WORKFLOW: 0, "ci.yml": 1}
    return sorted(names, key=lambda n: (rank.get(n, 2), n))


def build_plan(
    workflows: dict[str, dict], paths: list[str], base: str, host: str | None = None
) -> list[WorkflowPlan]:
    host = host or host_os()
    return [
        plan_workflow(name, workflows[name], paths, base, host)
        for name in _workflow_order(workflows)
    ]


def limit_to_jobs(plans: list[WorkflowPlan], names: list[str]) -> list[str]:
    """Keep the named jobs and their `needs:` closure. Returns unknown names."""
    wanted: set[tuple[str, str]] = set()
    known = {(p.name, j.key): j for p in plans for j in p.jobs}
    unknown = []
    for name in names:
        hits = [k for k in known if name in (k[1], f"{k[0]}/{k[1]}")]
        if not hits:
            unknown.append(name)
        stack = list(hits)
        while stack:
            k = stack.pop()
            if k in wanted:
                continue
            wanted.add(k)
            stack.extend((k[0], n) for n in known[k].needs)
    for k, job in known.items():
        job.excluded = k not in wanted and not job.is_filter
    return unknown


def skip_jobs(plans: list[WorkflowPlan], names: list[str]) -> list[str]:
    """Leave the named jobs out (`--skip-job`); returns the names that match none.

    Unlike `--job`, no `needs:` closure is touched: a skipped producer's output
    is whatever is already on disk, which is the point (a size gate that needs a
    release build is skipped, not rebuilt). Dependents still see it as passed,
    as they do for any job that is selected. Applied after `limit_to_jobs`, so
    the two compose. Each skipped job is named by `print_skips` on every run.
    """
    unknown = []
    for name in names:
        hits = [
            j
            for p in plans
            for j in p.jobs
            if name in (j.key, j.label) and not j.is_filter
        ]
        if not hits:
            unknown.append(name)
        for j in hits:
            j.excluded = j.skipped_by_name = True
    return unknown


def audit(plans: list[WorkflowPlan]) -> list[str]:
    """Every shape this tool could not read. Empty, or the plan is incomplete."""
    problems = [f"{p.name}: {p.unreadable}" for p in plans if p.unreadable]
    for p in plans:
        for job in p.jobs:
            if job.unreadable:
                problems.append(f"{job.label}: {job.unreadable}")
            problems.extend(
                f"{job.label} step {s.index} ({s.name}): {s.reason}"
                for s in job.steps
                if s.kind == "unreadable"
            )
    return problems


# --- output -----------------------------------------------------------------


def _runnable(plans: list[WorkflowPlan]) -> list[tuple[Job, Step]]:
    return [
        (job, step)
        for p in plans
        for job in p.jobs
        if job.selected and not job.skip_reason and not job.excluded
        for step in job.steps
        if step.kind == "run"
    ]


def changelog_prelude(changes: Changes) -> tuple[str, str]:
    """The command, and the reason it cannot run (empty when it can)."""
    cmd = f"uv run --no-project python {PRELUDE_TOOL} --base {changes.base}"
    if changes.synthetic:
        return cmd, "--paths is synthetic and the changelog gate reads commits"
    return cmd, ""


def print_header(changes: Changes) -> None:
    if changes.synthetic:
        print(f"local_gates: {len(changes.paths)} synthetic path(s) from --paths")
        return
    print(
        f"local_gates: base {changes.base} (merge-base {changes.merge_base[:10]}), "
        f"{len(changes.paths)} changed path(s): {len(changes.committed)} committed "
        f"over {changes.commits} commit(s), {len(changes.staged)} staged, "
        f"{len(changes.unstaged)} unstaged, {len(changes.untracked)} untracked "
        "(not ignored; ignored files are not read)"
    )
    loose = sorted({*changes.unstaged, *changes.untracked})
    if loose:
        print(
            f"  WARNING: {len(loose)} path(s) unstaged or untracked: {_few(loose)}.\n"
            "  The tracked-file scanners (check_doc_refs, check_issue_refs, the\n"
            "  generator --check gates) read the index and cannot see them: "
            "`git add -A` first."
        )
    if changes.commits == 0:
        print(
            f"  WARNING: no commits over {changes.base}. check_changelog.py refuses "
            "an empty diff\n  (a gate that sees no diff has checked nothing): "
            "commit first."
        )
    elif changes.staged or changes.unstaged or changes.untracked:
        print(
            "  NOTE: check_changelog.py reads commits only; uncommitted paths are "
            "invisible to it."
        )


def print_filters(plans: list[WorkflowPlan]) -> None:
    for p in plans:
        if not p.filters:
            continue
        print(f"\nfilters in {p.name}:")
        for name, hits in p.filters.items():
            mark = "true " if hits else "false"
            print(f"  {mark} {name:<12} {_few(hits) if hits else ''}".rstrip())


def print_plan(plans: list[WorkflowPlan], changes: Changes) -> None:
    print("\nworkflows on pull_request:")
    for p in plans:
        if p.considered:
            verdict = (
                "UNREADABLE" if p.unreadable else ("runs" if p.triggered else "skipped")
            )
            print(f"  {p.name:<16} {verdict}: {p.unreadable or p.why}")
    others = [p.name for p in plans if not p.considered]
    print(f"  not on pull_request, not considered ({len(others)}): {', '.join(others)}")

    print("\nplan (CI order):")
    cmd, why_not = changelog_prelude(changes)
    print(
        f"  [prelude] changelog gate, first (CLAUDE.md)  {'SKIPPED: ' + why_not if why_not else ''}"
    )
    print(f"      $ {cmd}")
    for p in plans:
        for job in p.jobs:
            if job.is_filter or not job.selected or job.excluded:
                continue
            note = f"  [{job.label}]  {job.why}"
            if job.needs:
                note += f"; needs {', '.join(job.needs)}"
            if job.skip_reason:
                print(f"{note}\n      NOT RUN HERE: {job.skip_reason}")
                continue
            if job.ci_os != host_os():
                note += f"; CI runs it on {job.ci_os}, this is {host_os()}"
            if job.leg:
                note += f"; matrix leg {json.dumps(job.leg, sort_keys=True)}"
            print(note)
            for leg in job.skipped_legs:
                print(f"      matrix leg skipped: {leg}")
            for s in job.steps:
                if s.kind != "run":
                    continue
                where = "" if s.cwd == REPO else f"  (in {_shown(s.cwd)})"
                print(f"    {s.index:>2}. {s.name}{where}")
                for line in s.script.rstrip().splitlines():
                    print(f"        {line}")


def print_skips(plans: list[WorkflowPlan]) -> int:
    """On every run, pass or fail: what CI runs that this plan does not."""
    skipped = [
        (job, s)
        for p in plans
        for job in p.jobs
        if job.selected and not job.excluded and not job.skip_reason
        for s in job.steps
        if s.kind == "skip"
    ]
    whole = [
        j
        for p in plans
        for j in p.jobs
        if j.selected and not j.excluded and j.skip_reason
    ]
    print(f"\nskipped: {len(skipped)} step(s) CI runs in the selected jobs")
    current = None
    for job, s in skipped:
        if job.label != current:
            current = job.label
            print(f"  {job.label}")
        print(f"    - {s.index:>2}. {s.name}: {s.reason}")
    if whole:
        print(f"skipped: {len(whole)} whole job(s) CI runs")
        for j in whole:
            print(f"  {j.label}: {j.skip_reason}")
    unselected = [
        j
        for p in plans
        if p.considered
        for j in p.jobs
        if not j.is_filter and not j.selected and not j.unreadable
    ]
    print(f"not selected by this diff: {len(unselected)} job(s)")
    for j in unselected:
        print(f"  {j.label}: {j.why}")
    excluded = [
        j
        for p in plans
        for j in p.jobs
        if j.excluded and j.selected and not j.skipped_by_name
    ]
    if excluded:
        print(f"excluded by --job: {', '.join(j.label for j in excluded)}")
    named = [j for p in plans for j in p.jobs if j.skipped_by_name]
    if named:
        # Every run, pass or fail: a job left out by hand is a scope cut the
        # reader of a green summary must be able to see. One this diff did not
        # select is named too, so a typo'd or stale skip is visible as such.
        print(
            f"skipped by --skip-job: {len(named)} job(s): "
            + ", ".join(
                j.label if j.selected else f"{j.label} (not selected by this diff)"
                for j in named
            )
        )
    return len(skipped)


#: The one command a docs job's `mkdocs` steps need. Read from the job's own
#: provisioning step when it has one (that step is skipped here, never run), so
#: this is a fallback and not a second copy of the workflow.
DOCS_INSTALL = "uv sync --group docs"


def docs_toolchain_present() -> bool:
    """Can `uv run --no-sync mkdocs` spawn? The docs jobs run it without syncing."""
    try:
        return (
            subprocess.run(
                ["uv", "run", "--no-sync", "mkdocs", "--version"],
                cwd=REPO,
                capture_output=True,
                check=False,
            ).returncode
            == 0
        )
    except OSError:
        return False


def docs_toolchain_gap(
    plans: list[WorkflowPlan],
) -> tuple[str, list[tuple[Job, Step]]]:
    """The command that installs mkdocs, and the runnable steps that need it,
    when it is missing; `("", [])` when nothing runs mkdocs or it is there.

    CI provisions it with a `uv sync` step this tool skips, so without a check
    the docs job fails on `Failed to spawn: mkdocs` and the reader has to work
    out what was never run. Steps held back are named in `--run`'s summary.
    """
    needing = [
        (job, step)
        for job, step in _runnable(plans)
        if re.search(r"\bmkdocs\b", step.script)
    ]
    if not needing or docs_toolchain_present():
        return "", []
    install = DOCS_INSTALL
    for job, _ in needing:
        for step in job.steps:
            run = str(step.raw.get("run", "")).strip()
            if step.kind == "skip" and "uv sync" in run and "docs" in run:
                install = run.splitlines()[0]
    return install, needing


# --- running ----------------------------------------------------------------


def _shown(path: Path) -> str:
    return str(path.relative_to(REPO)) if path.is_relative_to(REPO) else str(path)


def _slug(text: str) -> str:
    return re.sub(r"[^A-Za-z0-9]+", "-", text).strip("-").lower()[:48]


def _read_env_file(path: Path) -> dict[str, str]:
    """`$GITHUB_ENV` / `$GITHUB_OUTPUT`: `K=V` lines and `K<<DELIM` heredocs."""
    out: dict[str, str] = {}
    if not path.is_file():
        return out
    lines = path.read_text(encoding="utf-8").splitlines()
    i = 0
    while i < len(lines):
        line = lines[i]
        if "<<" in line and ("=" not in line or line.index("<<") < line.index("=")):
            key, delim = line.split("<<", 1)
            body = []
            i += 1
            while i < len(lines) and lines[i] != delim:
                body.append(lines[i])
                i += 1
            out[key] = "\n".join(body)
        elif "=" in line:
            key, value = line.split("=", 1)
            out[key] = value
        i += 1
    return out


@dataclass
class Result:
    label: str
    name: str
    exit: int | None  # None: skipped at run time
    log: Path | None
    note: str = ""


def _run_one(
    n: int, label: str, name: str, script: str, shell: list[str], cwd: Path, env: dict
) -> tuple[int, Path, dict[str, str], dict[str, str], list[str]]:
    slug = f"{n:03d}-{_slug(label)}-{_slug(name)}"
    log = OUT / f"{slug}.log"
    io = OUT / "io" / slug
    io.mkdir(parents=True, exist_ok=True)
    script_path = io / "step.sh"
    script_path.write_text(script, encoding="utf-8")
    files = {
        k: io / k.lower()
        for k in ("GITHUB_ENV", "GITHUB_OUTPUT", "GITHUB_PATH", "GITHUB_STEP_SUMMARY")
    }
    for f in files.values():
        f.write_text("", encoding="utf-8")
    full_env = {
        **os.environ,
        **env,
        **{k: str(v) for k, v in files.items()},
        "GITHUB_WORKSPACE": str(REPO),
        "RUNNER_TEMP": str(OUT / "runner-temp"),
    }
    with log.open("w", encoding="utf-8") as fh:
        fh.write(f"# {label} :: {name}\n# cwd: {cwd}\n# shell: {' '.join(shell)}\n")
        # What the workflow (and earlier steps' $GITHUB_ENV) set, so a step that
        # read an empty variable is visible as such rather than as a pass.
        for key in sorted(k for k in env if k != "PATH"):
            fh.write(f"# env: {key}={env[key]}\n")
        fh.write(script.rstrip() + "\n# ---- output ----\n")
        fh.flush()
        if not cwd.is_dir():
            fh.write(f"working directory {cwd} does not exist\n")
            return 1, log, {}, {}, []
        proc = subprocess.run(
            [*shell, str(script_path)],
            cwd=cwd,
            env=full_env,
            stdout=fh,
            stderr=subprocess.STDOUT,
            check=False,
        )
    return (
        proc.returncode,
        log,
        _read_env_file(files["GITHUB_ENV"]),
        _read_env_file(files["GITHUB_OUTPUT"]),
        _lines(files["GITHUB_PATH"].read_text(encoding="utf-8")),
    )


def _untracked() -> set[str]:
    return set(_lines(_git("ls-files", "--others", "--exclude-standard")))


def execute(
    plans: list[WorkflowPlan],
    changes: Changes,
    hold: dict[int, str] | None = None,
) -> int:
    """Run the plan. `hold` maps a step (by `id`) to the command that would let
    it run: those steps are not spawned, and a run that held any is not a pass."""
    hold = hold or {}
    if OUT.exists():
        shutil.rmtree(OUT)
    (OUT / "runner-temp").mkdir(parents=True)
    before = _untracked()
    results: list[Result] = []
    held_run: list[str] = []
    total = len(_runnable(plans)) + 1
    n = 0

    def announce(label: str, name: str) -> None:
        print(f"[{n:>3}/{total}] {label}: {name} ... ", end="", flush=True)

    def finish(code: int, log: Path, began: float) -> None:
        verdict = "ok" if code == 0 else "FAIL"
        print(f"exit {code} {verdict} ({time.monotonic() - began:.1f}s)", flush=True)
        if code:
            print(f"      log: {_shown(log)}")
            for line in log.read_text(encoding="utf-8", errors="replace").splitlines()[
                -12:
            ]:
                print(f"      | {line}")

    print("\nrunning:")
    cmd, why_not = changelog_prelude(changes)
    n += 1
    if why_not:
        print(f"[{n:>3}/{total}] prelude: changelog gate ... SKIPPED: {why_not}")
        results.append(Result("prelude", "changelog gate", None, None, why_not))
    else:
        announce("prelude", "changelog gate")
        began = time.monotonic()
        code, log, *_ = _run_one(
            n, "prelude", "changelog", cmd + "\n", _SHELLS[None], REPO, {}
        )
        finish(code, log, began)
        results.append(Result("prelude", "changelog gate", code, log))

    for p in plans:
        for job in p.jobs:
            if not job.selected or job.skip_reason or job.excluded or job.is_filter:
                continue
            ctx = Context(
                base=changes.base,
                base_ref=changes.base.removeprefix("origin/"),
                repository=_repository(),
                runner_os=host_os(),
                runner_temp=str(OUT / "runner-temp"),
                matrix=job.leg,
                deferred=False,
                needs={need: p.results[need] for need in job.needs},
            )
            env = dict(job.job_env)
            path_prefix: list[str] = []
            for s in job.steps:
                if s.kind != "run":
                    if s.step_id:
                        ctx.steps[s.step_id] = {"outcome": "skipped", "outputs": {}}
                    continue
                n += 1
                ctx.env = {**env, **s.env}
                if id(s) in hold:
                    why = f"toolchain missing; run `{hold[id(s)]}` first"
                    print(f"[{n:>3}/{total}] {job.label}: {s.name} ... NOT RUN: {why}")
                    results.append(Result(job.label, s.name, None, None, why))
                    held_run.append(s.name)
                    continue
                try:
                    if "if" in s.raw and not ctx.condition(s.raw["if"]):
                        print(
                            f"[{n:>3}/{total}] {job.label}: {s.name} ... SKIPPED: `if:` false at run time"
                        )
                        results.append(
                            Result(
                                job.label, s.name, None, None, "`if:` false at run time"
                            )
                        )
                        if s.step_id:
                            ctx.steps[s.step_id] = {"outcome": "skipped", "outputs": {}}
                        continue
                    script = ctx.interpolate(
                        substitute_base(str(s.raw["run"]), changes.base)
                    )
                except (Unavailable, Unreadable) as e:
                    print(f"[{n:>3}/{total}] {job.label}: {s.name} ... SKIPPED: {e}")
                    results.append(Result(job.label, s.name, None, None, str(e)))
                    continue
                step_env = {**env, **s.env}
                if path_prefix:
                    step_env["PATH"] = os.pathsep.join(
                        [*path_prefix, os.environ.get("PATH", "")]
                    )
                announce(job.label, s.name)
                began = time.monotonic()
                code, log, new_env, outputs, new_path = _run_one(
                    n, job.label, s.name, script, s.shell, s.cwd, step_env
                )
                finish(code, log, began)
                results.append(Result(job.label, s.name, code, log))
                env.update(new_env)
                path_prefix = [*new_path, *path_prefix]
                if code:
                    ctx.job_failed = True
                if s.step_id:
                    ctx.steps[s.step_id] = {
                        "outcome": "success" if code == 0 else "failure",
                        "outputs": outputs,
                    }

    print("\nsummary:")
    print(f"  {'exit':>5}  {'job':<28} step")
    for r in results:
        code = "skip" if r.exit is None else str(r.exit)
        mark = "  <-- FAIL" if r.exit else ""
        print(f"  {code:>5}  {r.label:<28} {r.name}{mark}")
    failed = [r for r in results if r.exit]
    ran = [r for r in results if r.exit is not None]
    print(
        f"\n{len(ran)} step(s) ran, {len(failed)} failed, "
        f"{len(results) - len(ran)} skipped at run time. Logs: {_shown(OUT)}/"
    )
    print(
        "  (CI stops a job at its first failed step; this run continues, so a "
        "step after a failure in the same job may fail because of it.)"
    )
    left = sorted(_untracked() - before)
    if left:
        print(f"  the run left {len(left)} new untracked path(s): {_few(left, 8)}")
    named = [j.label for p in plans for j in p.jobs if j.skipped_by_name]
    if named:
        # Repeated at the foot, where the verdict is read.
        print(f"  left out by --skip-job: {', '.join(named)}")
    if held_run:
        print(
            f"  NOT A PASS: {len(held_run)} step(s) never ran for want of the docs "
            "toolchain."
        )
    return 1 if failed or held_run else 0


# --- main -------------------------------------------------------------------


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        description=(__doc__ or "").split("\n")[0],
        epilog="The module docstring carries the decisions behind each step class.",
    )
    ap.add_argument(
        "--base", default="origin/main", help="base ref (default origin/main)"
    )
    ap.add_argument(
        "--run", action="store_true", help="run the runnable steps in CI order"
    )
    ap.add_argument(
        "--job",
        action="append",
        default=[],
        metavar="NAME",
        help="limit to this job (`repo-gates` or `ci.yml/repo-gates`) and its needs; repeatable",
    )
    ap.add_argument(
        "--skip-job",
        action="append",
        default=[],
        metavar="NAME",
        help="leave this job out, however the diff selects it (`ci.yml/docs` or `docs`); "
        "repeatable; named in the output of every run",
    )
    ap.add_argument(
        "--list-filters", action="store_true", help="show which filters the diff trips"
    )
    ap.add_argument(
        "--paths",
        nargs="+",
        metavar="PATH",
        help="plan for these paths instead of the git diff (no changelog gate)",
    )
    args = ap.parse_args(argv)

    if args.paths:
        changes = Changes(base=args.base, committed=sorted(args.paths), synthetic=True)
    else:
        changes = collect_changes(args.base)
    plans = build_plan(load_workflows(), changes.paths, args.base)
    if args.job:
        unknown = limit_to_jobs(plans, args.job)
        if unknown:
            print(f"local_gates: no job named {unknown}", file=sys.stderr)
            return 2
    if args.skip_job:
        unknown = skip_jobs(plans, args.skip_job)
        if unknown:
            print(f"local_gates: --skip-job: no job named {unknown}", file=sys.stderr)
            return 2

    print_header(changes)
    print_filters(plans)
    if args.list_filters:
        return 0
    print_plan(plans, changes)
    print_skips(plans)
    problems = audit(plans)
    if problems:
        print(
            f"\nUNREADABLE: {len(problems)} workflow shape(s) this tool does not read, "
            "so the plan above is incomplete. Teach tools/local_gates.py:",
            file=sys.stderr,
        )
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
    runnable = len(_runnable(plans))
    print(f"\n{runnable} runnable step(s) + the changelog prelude.")
    install, held = docs_toolchain_gap(plans)
    if held:
        print(
            f"\nDOCS TOOLCHAIN MISSING: {len(held)} step(s) run mkdocs, which `uv run "
            f"--no-sync` cannot find here. Install it first:\n    {install}"
        )
    if not args.run:
        print("Plan only; `--run` runs it.")
        return EXIT_UNREADABLE if problems else 0
    code = execute(plans, changes, hold={id(s): install for _, s in held})
    return EXIT_UNREADABLE if problems else code


if __name__ == "__main__":
    sys.exit(main())
