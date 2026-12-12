"""A typed date is written in its UNIT's layout on every emit path (#1448).

`read` hands a `DT` column back as a date or datetime, so the text a write puts
in the file is the library's choice. Under a UNIT such as `dd/mm/yyyy` it wrote
ISO, and Rule 8 then failed a file that was valid before the round trip. Only
`build_ags4`'s default autofix mode hid it, by repairing the cell afterwards."""

from __future__ import annotations

import datetime as dt

import laterite
import polars as pl
import pytest

RULE8 = "AGS Format Rule 8"

SRC = (
    '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n"DATA","P1"\r\n\r\n'
    '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_STAR"\r\n"UNIT","","dd/mm/yyyy"\r\n'
    '"TYPE","ID","DT"\r\n"DATA","BH1","18/02/2009"\r\n'
)


def _rule8(text: str) -> list[dict]:
    report = laterite.validate(text=text)
    return [d for d in report.findings.to_dicts() if d["rule"] == RULE8]


def test_with_group_round_trip_keeps_the_units_layout():
    ags = laterite.read(text=SRC)
    same = ags.with_group("LOCA", ags["LOCA"])
    assert '"DATA","BH1","18/02/2009"' in same.text
    assert _rule8(same.text) == []


@pytest.mark.parametrize(
    ("value", "unit", "written"),
    [
        (dt.date(2009, 2, 18), "dd/mm/yyyy", "18/02/2009"),
        (dt.datetime(2009, 2, 18), "dd/mm/yyyy", "18/02/2009"),
        (dt.date(2009, 2, 18), "mm/dd/yyyy", "02/18/2009"),
        (dt.datetime(2009, 2, 18, 14, 30), "dd/mm/yyyy hh:mm", "18/02/2009 14:30"),
    ],
)
def test_report_mode_build_writes_the_units_layout(value, unit, written):
    loca = pl.DataFrame({"LOCA_ID": ["BH1"], "LOCA_STAR": [value]})
    built = laterite.build_ags4(
        {"PROJ": pl.DataFrame({"PROJ_ID": ["P1"]}), "LOCA": loca},
        units={"LOCA": {"LOCA_STAR": unit}},
        mode="report",
    )
    assert f'"DATA","BH1","{written}"' in built.text
    assert _rule8(built.text) == []


def test_read_frame_through_report_mode_build_keeps_the_units_layout():
    ags = laterite.read(text=SRC)
    built = laterite.build_ags4(
        {"PROJ": ags["PROJ"], "LOCA": ags["LOCA"]},
        units={"LOCA": {"LOCA_STAR": "dd/mm/yyyy"}},
        mode="report",
    )
    assert '"DATA","BH1","18/02/2009"' in built.text
    assert _rule8(built.text) == []
