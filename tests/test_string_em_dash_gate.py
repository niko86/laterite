"""The reader-string em-dash gate: what it reports, and what it exempts (#1426).

Each exemption is a place the policy can be broken with a green tick over it, so
each one is pinned here, beside a positive control that a scanner reporting
nothing could not pass.
"""

from __future__ import annotations

from pathlib import Path

import pytest
from _tools import load_tool

DASH = "—"


@pytest.fixture(scope="module")
def gate():
    return load_tool("check_string_em_dash")


def _ts(gate, text: str, name: str = "App.tsx"):
    return gate.scan_ts(text, Path("web/src") / name)


def test_a_string_and_jsx_text_are_reported(gate):
    assert _ts(gate, f'const a = "x {DASH} y";\n').hits
    assert _ts(gate, f"<p>x {DASH} y</p>\n").hits


def test_comments_are_exempt_and_counted(gate):
    res = _ts(gate, f"// x {DASH} y\n/* a {DASH}\n b */\nconst a = 1;\n")
    assert res.hits == []
    assert res.comment == 2


def test_a_regex_with_a_quote_does_not_hide_the_next_comment(gate):
    res = _ts(gate, f"const q = (s) => s.replace(/\"/g, 'x');\n// {DASH}\n")
    assert res.hits == []
    assert res.comment == 1


def test_test_files_are_exempt_and_counted(gate):
    res = gate.scan_ts(f'x("{DASH}");\n', Path("web/src/lib/a.test.ts"))
    assert res.hits == []
    assert res.test == 1


def test_rust_strings_count_and_test_modules_do_not(gate):
    src = (
        f'fn a() {{ "x {DASH} y"; }}\n// {DASH}\n#[cfg(test)]\nmod t {{ "{DASH}"; }}\n'
    )
    res = gate.scan_rust(src, Path("a.rs"))
    assert [n for n, _ in res.hits] == [1]
    assert (res.comment, res.test) == (1, 1)


def test_python_docstrings_are_exempt_and_strings_are_not(gate):
    src = f'"""doc {DASH}"""\nx = "a {DASH} b"\n# {DASH}\n'
    res = gate.scan_py(src, Path("_cli.py"))
    assert [n for n, _ in res.hits] == [2]
    assert (res.docstring, res.comment) == (1, 1)


def test_the_tree_is_clean_and_says_what_it_exempted(gate, capsys):
    assert gate.main([]) == 0
    out = capsys.readouterr().out
    assert "exempt in all:" in out


def test_a_planted_dash_fails_the_run(gate, tmp_path, capsys):
    """The positive control at the whole-run level, on a copy of the layout."""
    for surface in gate.SURFACES:
        for pattern in surface.globs:
            target = tmp_path / pattern.replace("**/", "").replace("*", "x")
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text("" if surface.kind != "py" else "x = 1\n")
    plant = tmp_path / "web/src/x.ts"
    plant.write_text(f'export const s = "a {DASH} b";\n')
    assert gate.main([], root=tmp_path) == 1
    assert "web/src/x.ts:1" in capsys.readouterr().err
