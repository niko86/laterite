"""`.at()` matches the same rows, and reports the same values not found, in
Python as in Node.

The rule is stated twice, once per surface (`_comparand` here, `comparand` in
laterite-node's `ts/subset.ts`), because Node's `at()` is synchronous and
cannot ask the engine. Two statements can drift, so one table of cases,
`fixtures/at_cases.json`, is run through both: this file is the Python half
and laterite-node's `test/at-cases.test.ts` the other. The table's answers
were taken from the surfaces, not written by hand; what it holds is that the
two give the same ones.
"""

from __future__ import annotations

import json
import re
import warnings
from pathlib import Path

import laterite as lat
import pytest

_TABLE = json.loads((Path(__file__).parent / "fixtures" / "at_cases.json").read_text())
_VALUES = _TABLE["values"]


def _keyed(ags_type: str, cells: list[str], unit: str) -> str:
    return "\r\n".join(
        [
            '"GROUP","LOCA"',
            '"HEADING","LOCA_ID","LOCA_FDEP"',
            f'"UNIT","{unit}","m"',
            f'"TYPE","{ags_type}","2DP"',
            *(f'"DATA","{cell}","{row}.00"' for row, cell in enumerate(cells)),
            "",
        ]
    )


def _runs() -> list:
    return [
        pytest.param(
            variant["type"],
            variant["read"],
            case,
            id=f"{variant['type']}-{variant['read']}-{case['cells']}",
        )
        for case in _TABLE["cases"]
        for variant in (
            {"type": case["type"], "read": {}},
            *case.get("python_twins", []),
        )
    ]


def _ask(h: lat.Ags4File, values: list) -> tuple[list[int], list[str]]:
    """The rows `.at("LOCA", values)` selects, and the warnings it gave."""
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        frame = h.at("LOCA", values)["LOCA"]
    rows = sorted(round(depth) for depth in frame["LOCA_FDEP"].to_list())
    return rows, [str(w.message) for w in caught]


@pytest.mark.parametrize(("ags_type", "read_options", "case"), _runs())
def test_at_answers_as_the_shared_table_says(ags_type, read_options, case):
    h = lat.read(
        text=_keyed(ags_type, case["cells"], case.get("unit", "")), **read_options
    )
    values = case.get("values", _VALUES)
    missing = []
    for position, value in enumerate(values):
        rows, warned = _ask(h, [value])
        # A value is reported not found exactly when it selects no row.
        assert bool(warned) == (not rows), repr(value)
        if warned:
            missing.append(position)
    assert missing == case["missing"]
    rows, warned = _ask(h, values)
    assert rows == case["rows"]
    count = f": {len(missing)} of {len(values)} values matched no row"
    assert [count in message for message in warned] == [True] * bool(missing)


def test_the_number_pattern_is_the_one_node_uses():
    # The two surfaces must read the same text as a number, in their own code
    # and in the SQL each hands the engine.
    source = (
        Path(__file__).parents[3] / "rust-packages/laterite-node/ts/subset.ts"
    ).read_text()
    (number,) = re.findall(r"^const NUMBER =\s*/(.+)/;$", source, flags=re.M)
    (whole,) = re.findall(r"^const WHOLE =\s*/(.+)/;$", source, flags=re.M)
    assert lat._NUMBER.pattern == number
    assert lat._WHOLE.pattern == whole
