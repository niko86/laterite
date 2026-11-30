"""#1266 — a `U` value must be a finite number.

Rule 8 asked only whether a `U` cell parsed as a float, and a float parser reads
`nan`, `inf` and `infinity` as numbers, so a `U` column was the one numeric
column that took them. Pinned on an otherwise clean file, where the cell is the
only thing that can move the verdict:

* each spelling, in any letter case and with either sign, is one Rule 8 error;
* so is a literal too large to represent, which a float rounds to infinity;
* every finite form that passed before still passes;
* `u="numeric"` is a cast and not this check, so it still reads those cells.
"""

from __future__ import annotations

import math

import laterite
import polars as pl
import pytest

RULE_8 = "AGS Format Rule 8"

HEAD = (
    '"GROUP","PROJ"\r\n'
    '"HEADING","PROJ_ID","PROJ_NAME"\r\n'
    '"UNIT","",""\r\n'
    '"TYPE","ID","X"\r\n'
    '"DATA","P1","u finite"\r\n'
    "\r\n"
    '"GROUP","TRAN"\r\n'
    '"HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS",'
    '"TRAN_RECV","TRAN_DLIM","TRAN_RCON"\r\n'
    '"UNIT","","yyyy-mm-dd","","","","","",""\r\n'
    '"TYPE","X","DT","X","X","X","X","X","X"\r\n'
    '"DATA","1","2020-08-18","A","Draft","4.1","B","|","+"\r\n'
    "\r\n"
    '"GROUP","UNIT"\r\n'
    '"HEADING","UNIT_UNIT","UNIT_DESC"\r\n'
    '"UNIT","",""\r\n'
    '"TYPE","X","X"\r\n'
    '"DATA","yyyy-mm-dd","year month day"\r\n'
    "\r\n"
    '"GROUP","TYPE"\r\n'
    '"HEADING","TYPE_TYPE","TYPE_DESC"\r\n'
    '"UNIT","",""\r\n'
    '"TYPE","X","X"\r\n'
    '"DATA","ID","Unique identifier"\r\n'
    '"DATA","X","Text"\r\n'
    '"DATA","DT","Date and time"\r\n'
    '"DATA","U","Variable"\r\n'
    "\r\n"
    '"GROUP","LOCA"\r\n'
    '"HEADING","LOCA_ID","LOCA_GL"\r\n'
    '"UNIT","",""\r\n'
    '"TYPE","ID","U"\r\n'
)

NON_FINITE = [
    "nan",
    "NaN",
    "NAN",
    "+nan",
    "-nan",
    "inf",
    "Inf",
    "INF",
    "+inf",
    "-inf",
    "infinity",
    "Infinity",
    "INFINITY",
    "-infinity",
    "1e999",
    "-1e999",
]

FINITE = ["1e5", "1E-3", "+1.5", ".5", "5.", " 1.5 ", "12.50", "1e-999"]


def _file(value: str) -> bytes:
    return (HEAD + f'"DATA","BH1","{value}"\r\n').encode()


def _rule8(report) -> list[dict]:
    return [d for d in report.findings.to_dicts() if d["rule"] == RULE_8]


@pytest.mark.parametrize("value", NON_FINITE)
def test_non_finite_u_value_is_a_rule_8_error(value):
    report = laterite.validate(_file(value))
    found = _rule8(report)
    assert len(found) == 1, found
    assert repr(value).replace("'", '"') in found[0]["desc"]
    assert "LOCA_GL" in found[0]["desc"]
    # The cell is the file's only fault, so it is what fails the file.
    assert not report.is_valid
    assert report.errors == 1


@pytest.mark.parametrize("value", FINITE)
def test_finite_u_value_still_passes(value):
    report = laterite.validate(_file(value))
    assert _rule8(report) == []
    assert report.is_valid


def _numeric(value: str):
    frame = laterite.read(_file(value), u="numeric")["LOCA"]
    assert frame.schema["LOCA_GL"] == pl.Float64
    return frame["LOCA_GL"].to_list()[0]


@pytest.mark.parametrize("value", NON_FINITE)
def test_numeric_read_gives_null_for_a_non_finite_u_value(value):
    # The read agrees with Rule 8: what is not a U value is not a number here.
    assert _numeric(value) is None


@pytest.mark.parametrize("value", FINITE)
def test_numeric_read_still_reads_a_finite_u_value(value):
    got = _numeric(value)
    assert got is not None
    assert math.isfinite(got)
    assert got == float(value)


def test_numeric_read_leaves_the_bytes_alone():
    # The null is in the frame only. The file is written back as it was.
    handle = laterite.read(_file("inf"), u="numeric")
    assert b'"BH1","inf"' in handle.bytes
