#!/usr/bin/env python3
"""No em dash in the strings a user reads, outside the docs site (#1426).

`check_docs_em_dash.py` holds the docs site. The same policy covers the other two
places this project talks to a reader, and nothing held either, so the dash came
back through them: the web app's copy under `web/src`, and what the `lat` CLI
prints (the Rust binary, the wheel's `_cli.py` and Node's `ts/cli.ts`, which copy
each other's words and are held equal by the content gate).

WHAT COUNTS. Any em dash that is not in a comment. Outside a comment and a
string, a source file cannot hold one at all, except as JSX text, which is reader
copy too (`<p>a — b</p>`), so "not in a comment" is the same test as "in a string
or in text" and needs no parser for either language, only a scanner that knows
where comments and string literals begin and end.

WHAT IS EXEMPT, and printed on every run, pass or fail, because a gate that
drops input says what it dropped (CODING_STANDARDS.md):

* **Comments**, line and block, `///` and `//!` included. Counted.
* **Test code**: a web `*.test.*` / `*.spec.*` file or anything under a `test` /
  `tests` / `__tests__` directory, and in Rust everything from the file's
  `#[cfg(test)]` line to its end (the project puts the test module last). A test
  asserts what a tool prints, so it may name a character no reader sees.
  Counted.
* **Python docstrings**: they describe code to its maintainer, as comments do.
  Counted.

WHAT IT CANNOT SEE. Printed with the scope rather than left to be found:

* A `//` inside JSX text or a regex literal reads as a comment, so the rest of
  that line is passed over. The scanner resets at each newline for quoted
  strings, so one stray apostrophe in JSX text hides at most the line it is on.
* Rust doc comments on clap-derived items are compiled into `--help`. They are
  comments here, as the issue ruled, so a dash in one passes. The `--help` text
  itself is what `check_docs_em_dash.py` reads, through the generated CLI
  reference.
* Strings assembled from pieces, a dash arriving from a data file, and any
  surface not listed in `SURFACES`.

Usage:
    uv run --no-project python tools/check_string_em_dash.py
    uv run --no-project python tools/check_string_em_dash.py --exempt
"""

from __future__ import annotations

import argparse
import ast
import io
import re
import sys
import tokenize
from dataclasses import dataclass, field
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EM_DASH = "—"

#: Test directories by name, under any of the scanned trees.
_TEST_DIRS = {"test", "tests", "__tests__"}
_TEST_FILE = re.compile(r"\.(test|spec)\.[cm]?[jt]sx?$")
_CHAR_LITERAL = re.compile(r"'(?:\\(?:u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)|[^\\'])'")
_RAW_OPEN = re.compile(r'b?r(#*)"')


@dataclass(frozen=True)
class Surface:
    name: str
    kind: str  # "ts" | "rust" | "py"
    globs: tuple[str, ...]


SURFACES = (
    Surface("web app copy", "ts", ("web/src/**/*.ts", "web/src/**/*.tsx")),
    Surface("lat (Rust binary)", "rust", ("rust-packages/laterite-cli/src/**/*.rs",)),
    Surface("lat (wheel)", "py", ("packages/laterite/python/laterite/_cli.py",)),
    Surface("lat (Node)", "ts", ("rust-packages/laterite-node/ts/cli.ts",)),
)


@dataclass
class Scan:
    """One file's result: reader hits, and what was passed over and why."""

    hits: list[tuple[int, str]] = field(default_factory=list)
    comment: int = 0
    test: int = 0
    docstring: int = 0


def _blank(text: str) -> str:
    """The same text with every non-newline character a space, so line numbers
    and columns survive the removal of a comment."""
    return re.sub(r"[^\n]", " ", text)


def _regex_may_start(text: str, i: int) -> bool:
    """Is the `/` at `i` the start of a regex literal rather than a division?
    Decided by what precedes it, as every tokenizer without a grammar must."""
    before = text[:i].rstrip(" \t")
    if not before or before[-1] in "(,=:[!&|?{;\n":
        return True
    return bool(re.search(r"\b(?:return|typeof|case|in|of)$", before))


def strip_ts(text: str) -> tuple[str, str]:
    """(code, comments) of a TS/TSX source, each the length of the input.

    Quoted strings end at a newline, as they do in the language, which bounds
    the damage of an apostrophe in JSX text. A template literal spans lines and
    nests `${ ... }`, tracked with a stack.
    """
    code, comments = list(text), [" "] * len(text)
    i, n = 0, len(text)
    # A stack of what a `}` closes: "tpl" returns to a template string, "brace"
    # is a plain block. Empty at the top level.
    stack: list[str] = []
    mode = "code"  # code | tpl | line | block | sq | dq

    def to_comment(a: int, b: int) -> None:
        for k in range(a, b):
            if text[k] != "\n":
                comments[k], code[k] = text[k], " "

    while i < n:
        c = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if mode == "code":
            if c == "/" and nxt == "/":
                j = text.find("\n", i)
                j = n if j < 0 else j
                to_comment(i, j)
                i = j
                continue
            if c == "/" and nxt == "*":
                j = text.find("*/", i + 2)
                j = n if j < 0 else j + 2
                to_comment(i, j)
                i = j
                continue
            if c == "/" and _regex_may_start(text, i):
                # A regex literal can hold a quote or a backtick (`/"/g`), which
                # would otherwise open a string that never closes.
                j, in_class = i + 1, False
                while j < n and text[j] != "\n":
                    if text[j] == "\\":
                        j += 1
                    elif text[j] == "[":
                        in_class = True
                    elif text[j] == "]":
                        in_class = False
                    elif text[j] == "/" and not in_class:
                        break
                    j += 1
                i = j + 1
                continue
            if c == "'":
                mode = "sq"
            elif c == '"':
                mode = "dq"
            elif c == "`":
                mode = "tpl"
            elif c == "{":
                stack.append("brace")
            elif c == "}" and stack and stack.pop() == "tpl":
                mode = "tpl"
            i += 1
        elif mode in ("sq", "dq"):
            if c == "\\":
                i += 2
                continue
            if c == "\n" or c == ("'" if mode == "sq" else '"'):
                mode = "code"
            i += 1
        else:  # tpl
            if c == "\\":
                i += 2
                continue
            if c == "`":
                mode = "code"
            elif c == "$" and nxt == "{":
                stack.append("tpl")
                mode = "code"
                i += 1
            i += 1
    return "".join(code), "".join(comments)


def strip_rust(text: str) -> tuple[str, str]:
    """(code, comments) of a Rust source, each the length of the input.

    Handles nested block comments, raw strings with any number of hashes, and
    tells a char literal from a lifetime.
    """
    code, comments = list(text), [" "] * len(text)
    i, n = 0, len(text)

    def to_comment(a: int, b: int) -> None:
        for k in range(a, b):
            if text[k] != "\n":
                comments[k], code[k] = text[k], " "

    while i < n:
        c = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if c == "/" and nxt == "/":
            j = text.find("\n", i)
            j = n if j < 0 else j
            to_comment(i, j)
            i = j
        elif c == "/" and nxt == "*":
            depth, j = 1, i + 2
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            to_comment(i, j)
            i = j
        elif (m := _RAW_OPEN.match(text, i)) and (
            i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
        ):
            close = '"' + m.group(1)
            j = text.find(close, m.end())
            i = n if j < 0 else j + len(close)
        elif c == '"':
            j = i + 1
            while j < n and text[j] != '"':
                j += 2 if text[j] == "\\" else 1
            i = j + 1
        elif c == "'" and (m := _CHAR_LITERAL.match(text, i)):
            # A char literal is code to this scanner, so a dash in one is a hit.
            i = m.end()
        else:
            i += 1
    return "".join(code), "".join(comments)


def _is_test_path(rel: Path) -> bool:
    return bool(_TEST_FILE.search(rel.name)) or any(
        part in _TEST_DIRS for part in rel.parts[:-1]
    )


def _line_hits(code: str) -> list[tuple[int, str]]:
    return [
        (n, line.strip())
        for n, line in enumerate(code.split("\n"), start=1)
        if EM_DASH in line
    ]


def scan_ts(text: str, rel: Path) -> Scan:
    code, comments = strip_ts(text)
    out = Scan(comment=comments.count(EM_DASH))
    found = _line_hits(code)
    if _is_test_path(rel):
        out.test = code.count(EM_DASH)
    else:
        out.hits = [(n, _text_line(text, n)) for n, _ in found]
    return out


def _text_line(text: str, n: int) -> str:
    return text.split("\n")[n - 1].strip()


def scan_rust(text: str, rel: Path) -> Scan:
    code, comments = strip_rust(text)
    out = Scan(comment=comments.count(EM_DASH))
    # The project puts a file's test module last, so everything from the first
    # `#[cfg(test)]` on is test code. A test module that is NOT last would have
    # its tail read as reader strings, which fails loud rather than hiding.
    cut = text.find("#[cfg(test)]")
    tail_from = text.count("\n", 0, cut) + 1 if cut >= 0 else None
    for n, _ in _line_hits(code):
        if tail_from is not None and n >= tail_from:
            out.test += code.split("\n")[n - 1].count(EM_DASH)
        else:
            out.hits.append((n, _text_line(text, n)))
    return out


def scan_py(text: str, rel: Path) -> Scan:
    out = Scan()
    tree = ast.parse(text)
    docstrings: list[tuple[int, int]] = []
    for node in ast.walk(tree):
        if isinstance(
            node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)
        ) and (
            node.body
            and isinstance(node.body[0], ast.Expr)
            and isinstance(node.body[0].value, ast.Constant)
            and isinstance(node.body[0].value.value, str)
        ):
            d = node.body[0]
            docstrings.append((d.lineno, d.end_lineno or d.lineno))
    lines = text.split("\n")
    for tok in tokenize.generate_tokens(io.StringIO(text).readline):
        if tok.type == tokenize.COMMENT:
            out.comment += tok.string.count(EM_DASH)
        elif tok.type in (tokenize.STRING, getattr(tokenize, "FSTRING_MIDDLE", -1)):
            if EM_DASH not in tok.string:
                continue
            row = tok.start[0]
            if any(a <= row <= b for a, b in docstrings):
                out.docstring += tok.string.count(EM_DASH)
                continue
            for k, part in enumerate(tok.string.split("\n")):
                if EM_DASH in part:
                    out.hits.append((row + k, lines[row + k - 1].strip()))
    # A string spanning several tokens can name one line twice.
    out.hits = sorted(set(out.hits))
    return out


_SCANNERS = {"ts": scan_ts, "rust": scan_rust, "py": scan_py}


def files_of(surface: Surface, root: Path) -> list[Path]:
    seen: dict[Path, None] = {}
    for pattern in surface.globs:
        for p in sorted(root.glob(pattern)):
            if p.is_file():
                seen[p] = None
    return list(seen)


FAILURE_CAP = 40


def main(argv: list[str] | None = None, root: Path = ROOT) -> int:
    ap = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    ap.add_argument(
        "--exempt",
        action="store_true",
        help="name every file whose test or docstring dashes were passed over",
    )
    args = ap.parse_args(argv)

    failures: list[str] = []
    detail: list[str] = []
    print("check_string_em_dash: reader-facing strings outside the docs site")
    total_comment = total_test = total_doc = 0
    for surface in SURFACES:
        files = files_of(surface, root)
        if not files:
            # A surface that matched nothing is a moved directory, and a scan of
            # nothing is not a pass.
            failures.append(f"  {surface.name}: no file matched {surface.globs}")
            continue
        scan = _SCANNERS[surface.kind]
        comment = test = doc = nhits = 0
        for path in files:
            rel = path.relative_to(root)
            res = scan(path.read_text(encoding="utf-8"), rel)
            comment, test, doc = (
                comment + res.comment,
                test + res.test,
                doc + res.docstring,
            )
            nhits += len(res.hits)
            if args.exempt and (res.test or res.docstring):
                detail.append(
                    f"  {rel.as_posix()}: {res.test} in test code, "
                    f"{res.docstring} in docstrings"
                )
            failures.extend(
                f"  {rel.as_posix()}:{n}  {line[:110]}" for n, line in res.hits
            )
        total_comment, total_test, total_doc = (
            total_comment + comment,
            total_test + test,
            total_doc + doc,
        )
        print(
            f"  {surface.name}: read {len(files)} file(s); {nhits} reader-facing "
            f"hit(s); exempt: {comment} in comments, {test} in test code"
            + (f", {doc} in docstrings" if surface.kind == "py" else "")
        )
    print(
        f"  exempt in all: {total_comment} in comments, {total_test} in test code, "
        f"{total_doc} in docstrings. Not seen: a `//` inside JSX text or a regex "
        f"(the rest of its line reads as a comment), Rust doc comments that clap "
        f"turns into `--help` (comments here; the generated CLI reference is "
        f"read by check_docs_em_dash.py), strings built from pieces or read from "
        f"a data file, and any surface not listed in SURFACES."
    )
    for line in detail:
        print(line)

    if failures:
        print(
            f"\ncheck_string_em_dash: {len(failures)} problem(s). Rewrite the "
            f"sentence rather than swapping the character: a colon, a comma, a "
            f"full stop or brackets each say what the dash stood in for. On "
            f"`lat`, change the Rust binary, the wheel and Node together.",
            file=sys.stderr,
        )
        for line in failures[:FAILURE_CAP]:
            print(line, file=sys.stderr)
        if len(failures) > FAILURE_CAP:
            print(f"  ... and {len(failures) - FAILURE_CAP} more", file=sys.stderr)
        return 1
    print("check_string_em_dash: OK, no em dash in a reader-facing string")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
