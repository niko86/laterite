"""The xcheck op-to-door map has three copies, held equal here (#1440).

A file verb's value op (`read_json`, `merge_out`, ...) also runs the library
legs, each of which drives the refusal door the map names for it. The
comparator reads `library_door` in `xcheck_shared.rs`; the Python and Node
emitters each keep their own `LIBRARY_DOORS`, because each is a script in its
own language with no build step to share a table through. A copy that drifts
sends a library leg through the wrong door, or none, and the comparator would
then hold it to a case it never ran. So the three are read here as text and
compared, and a planted drift shows the comparison can fail.
"""

from __future__ import annotations

import ast
import re

import pytest
from _tools import REPO

RUST = REPO / "rust-packages/laterite-ags4-xcheck/src/xcheck_shared.rs"
PY = REPO / "tools/xcheck/emit_py.py"
JS = REPO / "tools/xcheck/emit_js.mjs"


def rust_doors(text: str) -> dict[str, str]:
    body = re.search(
        r"pub fn library_door\(op: &str\)[^{]*\{\s*match op \{(.*?)\n\s*\}\n\}",
        text,
        re.S,
    )
    assert body, "library_door's match is not where the reader looks"
    out: dict[str, str] = {}
    for ops, door in re.findall(
        r"((?:\"\w+\"\s*\|?\s*)+)=>\s*Some\(\"(\w+)\"\)", body[1]
    ):
        for op in re.findall(r"\"(\w+)\"", ops):
            out[op] = door
    return out


def py_doors(text: str) -> dict[str, str]:
    for node in ast.parse(text).body:
        if isinstance(node, ast.Assign) and [
            getattr(t, "id", None) for t in node.targets
        ] == ["LIBRARY_DOORS"]:
            return ast.literal_eval(node.value)
    raise AssertionError("no LIBRARY_DOORS assignment in emit_py.py")


def js_doors(text: str) -> dict[str, str]:
    body = re.search(r"const LIBRARY_DOORS = \{(.*?)\};", text, re.S)
    assert body, "no `const LIBRARY_DOORS = {...};` in emit_js.mjs"
    return dict(re.findall(r"(\w+):\s*\"(\w+)\"", body[1]))


def disagreements(rust: str, py: str, js: str) -> list[str]:
    copies = {
        "xcheck_shared.rs": rust_doors(rust),
        "emit_py.py": py_doors(py),
        "emit_js.mjs": js_doors(js),
    }
    authority = copies["xcheck_shared.rs"]
    out = []
    for name, doors in copies.items():
        for op in sorted(set(authority) | set(doors)):
            if authority.get(op) != doors.get(op):
                out.append(
                    f"{name}: {op} -> {doors.get(op)!r}, "
                    f"xcheck_shared.rs says {authority.get(op)!r}"
                )
    return out


@pytest.fixture(scope="module")
def sources() -> tuple[str, str, str]:
    return tuple(p.read_text(encoding="utf-8") for p in (RUST, PY, JS))


def test_each_copy_is_read_and_not_empty(sources: tuple[str, str, str]) -> None:
    """Three empty maps agree; that is not the agreement this gate is for."""
    rust, py, js = sources
    for name, doors in (
        ("rust", rust_doors(rust)),
        ("python", py_doors(py)),
        ("node", js_doors(js)),
    ):
        assert doors, f"read no entry from the {name} copy"
        assert all(d.startswith("refuse_") for d in doors.values()), doors


def test_the_three_copies_agree(sources: tuple[str, str, str]) -> None:
    assert disagreements(*sources) == []


def _plant(text: str, old: str, new: str) -> str:
    assert old in text, f"the planted drift's anchor {old!r} is gone"
    return text.replace(old, new, 1)


@pytest.mark.parametrize(
    ("which", "old", "new"),
    [
        ("rust", '"diff_json" => Some("refuse_diff"),', ""),
        ("python", '"fix_json": "refuse_fix",', '"fix_json": "refuse_merge",'),
        (
            "node",
            'read_csv: "refuse_read",',
            'read_csv: "refuse_read",\n  extra_op: "refuse_read",',
        ),
    ],
)
def test_a_planted_drift_is_caught(
    sources: tuple[str, str, str], which: str, old: str, new: str
) -> None:
    rust, py, js = sources
    if which == "rust":
        rust = _plant(rust, old, new)
    elif which == "python":
        py = _plant(py, old, new)
    else:
        js = _plant(js, old, new)
    assert disagreements(rust, py, js), f"a drift planted in the {which} copy"
