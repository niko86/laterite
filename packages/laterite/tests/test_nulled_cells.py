"""`Ags4File.nulled_cells`: the cells `read` turned into null (#1458).

A typed column holds null where a cell's text does not read as the column's
TYPE (`n/a` under `0DP`, `1,5` under `2DP`). `nulled_cells(code)` lists each
such cell by file line, heading and text as written, so a caller can tell a
blank cell from a value that was there and could not be read.

The file below is written out literally, so every expected line number is
counted off the text, not computed by the code under test.
"""

from __future__ import annotations

import csv

import laterite
import pytest

_SRC = (
    '"GROUP","PROJ"\r\n'  # 1
    '"HEADING","PROJ_ID"\r\n'  # 2
    '"UNIT",""\r\n'  # 3
    '"TYPE","ID"\r\n'  # 4
    '"DATA","P"\r\n'  # 5
    "\r\n"  # 6
    '"GROUP","LNMC"\r\n'  # 7
    '"HEADING","LOCA_ID","LNMC_TEMP","LNMC_MC"\r\n'  # 8
    '"UNIT","","DegC","%"\r\n'  # 9
    '"TYPE","ID","0DP","2DP"\r\n'  # 10
    '"DATA","BH1","20","1.5"\r\n'  # 11
    '"DATA","BH1","n/a","1,5"\r\n'  # 12
    '"DATA","BH1","",""\r\n'  # 13
    "\r\n"  # 14
    '"GROUP","ZTST"\r\n'  # 15
    '"HEADING","ZTST_ID","ZTST_DATE","ZTST_FLAG","ZTST_NOTE"\r\n'  # 16
    '"UNIT","","yyyy-mm","",""\r\n'  # 17
    '"TYPE","ID","DT","YN","XN"\r\n'  # 18
    '"DATA","T1","2026-03","Y","5"\r\n'  # 19
    '"DATA","T2","2026-03-04","maybe","<5"\r\n'  # 20
)


def test_unparseable_numbers_are_listed_and_blanks_are_not():
    ags = laterite.read(text=_SRC)
    assert ags.nulled_cells("LNMC") == [
        {"line": 12, "heading": "LNMC_TEMP", "value": "n/a"},
        {"line": 12, "heading": "LNMC_MC", "value": "1,5"},
    ]


def test_a_date_outside_its_unit_and_a_yn_outside_its_tokens_are_listed():
    # `2026-03-04` is a full date under a month UNIT; `maybe` is no YN token.
    # XN is text by default, so `<5` is not lost and is not listed.
    ags = laterite.read(text=_SRC)
    assert ags.nulled_cells("ZTST") == [
        {"line": 20, "heading": "ZTST_DATE", "value": "2026-03-04"},
        {"line": 20, "heading": "ZTST_FLAG", "value": "maybe"},
    ]


def test_xn_read_as_numbers_lists_the_qualifier_it_nulls():
    ags = laterite.read(text=_SRC, xn="numeric")
    assert ags.nulled_cells("ZTST") == [
        {"line": 20, "heading": "ZTST_DATE", "value": "2026-03-04"},
        {"line": 20, "heading": "ZTST_FLAG", "value": "maybe"},
        {"line": 20, "heading": "ZTST_NOTE", "value": "<5"},
    ]


def test_a_group_with_nothing_nulled_lists_nothing():
    assert laterite.read(text=_SRC).nulled_cells("PROJ") == []


def _source_cells(code: str) -> dict[tuple[int, str], str]:
    """`{(line, heading): text}` for every non-blank DATA cell of `code`, read
    from `_SRC` with the csv module, independently of laterite."""
    cells: dict[tuple[int, str], str] = {}
    group, headings = None, []
    for line, row in enumerate(csv.reader(_SRC.splitlines()), start=1):
        if not row:
            continue
        if row[0] == "GROUP":
            group = row[1]
        elif row[0] == "HEADING":
            headings = row[1:]
        elif row[0] == "DATA" and group == code:
            for heading, text in zip(headings, row[1:], strict=True):
                if text.strip():
                    cells[(line, heading)] = text
    return cells


@pytest.mark.parametrize("xn", ["string", "numeric"])
@pytest.mark.parametrize("code", ["PROJ", "LNMC", "ZTST"])
def test_listed_cells_are_exactly_the_non_blank_cells_the_table_holds_as_null(code, xn):
    # The positive control: the report and the typed table must agree, in
    # both directions, or the report names cells a caller cannot find.
    ags = laterite.read(text=_SRC, xn=xn)
    frame = ags[code]
    lines = ags.line_numbers(code)
    null_in_table = {
        (line, heading): text
        for (line, heading), text in _source_cells(code).items()
        if frame[heading][lines.index(line)] is None
    }
    listed = {(c["line"], c["heading"]): c["value"] for c in ags.nulled_cells(code)}
    assert listed == null_in_table


def test_a_group_not_in_the_file_raises_as_line_numbers_does():
    ags = laterite.read(text=_SRC)
    with pytest.raises(KeyError) as lines:
        ags.line_numbers("SAMP")
    with pytest.raises(KeyError) as nulled:
        ags.nulled_cells("SAMP")
    assert str(nulled.value) == str(lines.value)


def test_a_group_that_cannot_be_a_table_is_refused_as_reading_it_is():
    src = (
        '"GROUP","PROJ"\r\n"HEADING","PROJ_ID","PROJ_ID"\r\n'
        '"UNIT","",""\r\n"TYPE","ID","ID"\r\n"DATA","P","Q"\r\n'
    )
    ags = laterite.read(text=src)
    with pytest.raises(laterite.Ags4Error) as table:
        ags["PROJ"]
    with pytest.raises(laterite.Ags4Error) as nulled:
        ags.nulled_cells("PROJ")
    assert str(nulled.value) == str(table.value)
