"""Every typed-class generator gives each heading the type the one table says.

The types leaf's `field_type`, beside `canonical_type`, is the field-type table
all four generators read (#1443): the Python binding's `#[pyclass]` codegen,
the `.pyi` stub generator, the Node class generator and the Rust crate's
`typed` structs. Four hand copies had drifted: three typed `RL` as a number
after `canonical_type` had made it text, so `read_typed` raised on any file
with a record link.

Each generator's output is read here, not its source, so a generator that
stopped asking the table, or a stale generated file, fails by heading.
"""

from __future__ import annotations

import datetime as dt
import functools
import re
from pathlib import Path

import pytest
from laterite import _laterite_native as _native
from laterite.registry import GROUPS

_ROOT = Path(__file__).resolve().parents[3]

_PYI = _ROOT / "packages" / "laterite" / "python" / "laterite" / "_laterite_native.pyi"
_NODE = _ROOT / "rust-packages" / "laterite-node" / "ts" / "typed-graph.generated.ts"
_FACADE = _ROOT / "tools" / "release" / "public-api" / "laterite.all-features.txt"


@functools.cache
def _expected() -> dict[tuple[str, str], dict[str, str]]:
    """(code, heading) -> the table's row for the heading's dictionary type."""
    return {
        (code, h.name): _native.field_type(h.type)
        for code, g in GROUPS.items()
        for h in g.headings
    }


def _mismatches(got: dict[tuple[str, str], str], column: str) -> list[str]:
    expected = _expected()
    assert got, f"no fields read for the {column} column: the parse is broken"
    missing = sorted(set(expected) - set(got))
    wrong = [
        f"{code}.{name}: {got[(code, name)]!r}, table says {row[column]!r}"
        for (code, name), row in sorted(expected.items())
        if (code, name) in got and got[(code, name)] != row[column]
    ]
    return [f"{c}.{n}: absent" for c, n in missing] + wrong


def test_the_pyi_stubs_type_each_field_as_the_table_does() -> None:
    got: dict[tuple[str, str], str] = {}
    code = None
    for line in _PYI.read_text(encoding="utf-8").splitlines():
        if m := re.match(r"class ([A-Z0-9]{4}):", line):
            code = m.group(1)
        elif code and (m := re.match(r"    ([a-z0-9_]+): (.+) \| None$", line)):
            heading = m.group(1).upper()
            if (code, heading) in _expected():
                got[(code, heading)] = m.group(2)
    assert _mismatches(got, "python") == []


def test_the_node_classes_type_each_field_as_the_table_does() -> None:
    got: dict[tuple[str, str], str] = {}
    code = None
    for line in _NODE.read_text(encoding="utf-8").splitlines():
        if m := re.match(r"export class ([A-Z0-9]{4}) ", line):
            code = m.group(1)
        elif code and (m := re.match(r"  ([A-Z0-9_]+): (.+) \| null = null;$", line)):
            got[(code, m.group(1))] = m.group(2)
    assert _mismatches(got, "typescript") == []


def test_the_rust_structs_type_each_field_as_the_table_does() -> None:
    """Read off the facade's all-features API snapshot, which its own gate
    holds to the crate."""
    short = {"alloc::string::String": "String"}
    got: dict[tuple[str, str], str] = {}
    pattern = (
        r"pub laterite::ags4::typed::([A-Z][a-z0-9]{3})::([a-z0-9_]+): "
        r"core::option::Option<(.+)>$"
    )
    for line in _FACADE.read_text(encoding="utf-8").splitlines():
        if m := re.match(pattern, line):
            ty = m.group(3)
            got[(m.group(1).upper(), m.group(2).upper())] = short.get(ty, ty)
    assert _mismatches(got, "rust") == []


#: A value of each type the table names for a PyO3 field.
_SAMPLES = {
    "String": "x",
    "i64": 7,
    "f64": 1.5,
    "bool": True,
    "NaiveDateTime": dt.datetime(2024, 3, 1, 9, 30),
}


@pytest.mark.parametrize("code", sorted(GROUPS))
def test_the_pyo3_classes_hold_each_field_as_the_table_does(code: str) -> None:
    """A class built with a value of the table's type for every field gives
    back a value of that type. A field typed otherwise refuses the value, or
    gives back another type (an `f64` field turns `7` into `7.0`)."""
    expected = _expected()
    names = {h.name: expected[(code, h.name)]["pyo3"] for h in GROUPS[code].headings}
    instance = getattr(_native, code)(
        **{name.lower(): _SAMPLES[pyo3] for name, pyo3 in names.items()}
    )
    for name, pyo3 in names.items():
        value = getattr(instance, name.lower())
        assert type(value) is type(_SAMPLES[pyo3]), f"{code}.{name}"
