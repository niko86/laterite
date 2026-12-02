"""`Ags4File.with_group` (#1244): replace one group, keep every other byte.

The untouched groups are the source's own bytes, the edited group is written
in dictionary order against the file's own UNIT and TYPE rows, a blank UNIT
stays blank unless `units=` asks otherwise, and a group the file does not have
is refused.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import laterite
import polars as pl
import pytest

if TYPE_CHECKING:
    from pathlib import Path


def _ags(*groups: list[str]) -> str:
    return "\r\n\r\n".join("\r\n".join(g) for g in groups) + "\r\n"


PROJ = [
    '"GROUP","PROJ"',
    '"HEADING","PROJ_ID"',
    '"UNIT",""',
    '"TYPE","ID"',
    '"DATA","P1"',
]
TRAN = [
    '"GROUP","TRAN"',
    '"HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON"',
    '"UNIT","","yyyy-mm-dd","","","","","",""',
    '"TYPE","X","DT","X","X","X","X","X","X"',
    '"DATA","1","2026-06-24","Producer","Draft","4.1.1","Recipient","|","+"',
]
UNIT = [
    '"GROUP","UNIT"',
    '"HEADING","UNIT_UNIT","UNIT_DESC"',
    '"UNIT","",""',
    '"TYPE","X","X"',
    '"DATA","m","metres"',
    '"DATA","yyyy-mm-dd","date"',
]
TYPE = [
    '"GROUP","TYPE"',
    '"HEADING","TYPE_TYPE","TYPE_DESC"',
    '"UNIT","",""',
    '"TYPE","X","X"',
    '"DATA","ID","Unique id"',
    '"DATA","X","Text"',
    '"DATA","PA","Abbreviation"',
    '"DATA","0DP","0 dp"',
    '"DATA","1DP","1 dp"',
    '"DATA","2DP","2 dp"',
    '"DATA","DT","Date"',
]
ABBR = [
    '"GROUP","ABBR"',
    '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
    '"UNIT","","",""',
    '"TYPE","X","X","X"',
    '"DATA","LOCA_TYPE","CP","Cable percussion"',
]
# LOCA_GL is second: out of dictionary order, the Rule 7 finding a re-emit
# would silently clear and a byte-for-byte copy keeps.
LOCA_OUT_OF_ORDER = [
    '"GROUP","LOCA"',
    '"HEADING","LOCA_ID","LOCA_GL","LOCA_TYPE"',
    '"UNIT","","m",""',
    '"TYPE","ID","1DP","PA"',
    '"DATA","BH01","23.7","CP"',
]
LOCA = [
    '"GROUP","LOCA"',
    '"HEADING","LOCA_ID","LOCA_TYPE","LOCA_GL"',
    '"UNIT","","","m"',
    '"TYPE","ID","PA","1DP"',
    '"DATA","BH01","CP","23.7"',
]
# ISPT_NPEN's UNIT is blank: the build door fills it with `mm`.
ISPT = [
    '"GROUP","ISPT"',
    '"HEADING","LOCA_ID","ISPT_TOP","ISPT_NPEN"',
    '"UNIT","","m",""',
    '"TYPE","ID","2DP","0DP"',
    '"DATA","BH01","1.50","300"',
]

CLEAN = _ags(PROJ, TRAN, UNIT, TYPE, ABBR, LOCA, ISPT)


def _section(data: bytes, group: str) -> bytes:
    start = data.index(f'"GROUP","{group}"'.encode())
    end = data.find(b'"GROUP"', start + 1)
    return data[start : None if end < 0 else end]


def test_the_untouched_groups_are_the_source_bytes() -> None:
    source = _ags(PROJ, TRAN, UNIT, TYPE, ABBR, LOCA_OUT_OF_ORDER, ISPT)
    ags = laterite.read(text=source)
    edited = ags.with_group("ISPT", ags["ISPT"].with_columns(pl.col("ISPT_NPEN") + 1))
    out = edited._source_bytes()
    cut = source.index('"GROUP","ISPT"')
    assert out[:cut] == source.encode()[:cut]
    # Not re-emitted: LOCA keeps its own heading order, and its Rule 7 finding.
    assert edited.headings("LOCA") == ["LOCA_ID", "LOCA_GL", "LOCA_TYPE"]
    assert "AGS Format Rule 7" in edited.validate().report.by_rule()
    assert edited["ISPT"]["ISPT_NPEN"].to_list() == [301]


def test_the_edited_group_is_written_in_dictionary_order() -> None:
    source = _ags(PROJ, TRAN, UNIT, TYPE, ABBR, LOCA_OUT_OF_ORDER, ISPT)
    ags = laterite.read(text=source)
    edited = ags.with_group("LOCA", ags["LOCA"])
    assert _section(edited._source_bytes(), "LOCA") == (
        b'"GROUP","LOCA"\r\n'
        b'"HEADING","LOCA_ID","LOCA_TYPE","LOCA_GL"\r\n'
        b'"UNIT","","","m"\r\n'
        b'"TYPE","ID","PA","1DP"\r\n'
        b'"DATA","BH01","CP","23.7"\r\n'
        b"\r\n"
    )
    assert "AGS Format Rule 7" not in edited.validate().report.by_rule()


def test_user_defined_headings_follow_the_files_dict_order() -> None:
    dict_group = [
        '"GROUP","DICT"',
        '"HEADING","DICT_TYPE","DICT_GRP","DICT_HDNG","DICT_STAT","DICT_DTYP","DICT_DESC","DICT_UNIT","DICT_EXMP","DICT_PGRP","DICT_REM","DICT_FILE"',
        '"UNIT","","","","","","","","","","",""',
        '"TYPE","PA","X","X","PA","PA","X","X","X","X","X","X"',
        '"DATA","HEADING","LOCA","LOCA_ZZB","OTHER","X","second","","","","",""',
        '"DATA","HEADING","LOCA","LOCA_ZZA","OTHER","X","first","","","","",""',
    ]
    ags = laterite.read(text=_ags(PROJ, TRAN, UNIT, TYPE, ABBR, dict_group, LOCA, ISPT))
    frame = ags["LOCA"].with_columns(LOCA_ZZA=pl.lit("a"), LOCA_ZZB=pl.lit("b"))
    edited = ags.with_group("LOCA", frame)
    assert edited.headings("LOCA") == [
        "LOCA_ID",
        "LOCA_TYPE",
        "LOCA_GL",
        "LOCA_ZZB",
        "LOCA_ZZA",
    ]


def test_a_blank_unit_stays_blank_by_default() -> None:
    ags = laterite.read(text=CLEAN)
    assert ags.with_group("ISPT", ags["ISPT"]).units("ISPT") == ["", "m", ""]


def test_units_dictionary_fills_a_blank_from_the_dictionary() -> None:
    ags = laterite.read(text=CLEAN)
    filled = ags.with_group("ISPT", ags["ISPT"], units="dictionary")
    assert filled.units("ISPT") == ["", "m", "mm"]
    # The file's own TYPE row is still kept.
    assert filled.types("ISPT") == ["ID", "2DP", "0DP"]


def test_a_mapping_sets_units_and_types_by_hand() -> None:
    ags = laterite.read(text=CLEAN)
    edited = ags.with_group(
        "ISPT",
        ags["ISPT"],
        units={"ISPT_NPEN": "blows", "ISPT_TOP": ""},
        types={"ISPT_TOP": "1DP"},
    )
    assert edited.units("ISPT") == ["", "", "blows"]
    assert edited.types("ISPT") == ["ID", "1DP", "0DP"]
    assert edited["ISPT"]["ISPT_TOP"].to_list() == [1.5]
    assert '"DATA","BH01","1.5","300"' in edited.text


def test_the_result_reads_back_and_validates() -> None:
    ags = laterite.read(text=CLEAN)
    assert ags.validate().report.is_valid
    loca = ags["LOCA"].with_columns(pl.col("LOCA_GL") + 1)
    edited = ags.with_group("LOCA", loca)
    report = edited.validate().report
    assert report.is_valid and report.count == 0, report.by_rule()
    assert edited["LOCA"]["LOCA_GL"].to_list() == [pytest.approx(24.7)]
    assert laterite.read(data=edited.bytes)["LOCA"].equals(edited["LOCA"])


def test_a_group_the_file_does_not_have_is_refused() -> None:
    ags = laterite.read(text=CLEAN)
    with pytest.raises(ValueError, match="no group 'SAMP'"):
        ags.with_group("SAMP", ags["LOCA"])
    # Nor one `read(groups=…)` left out of the handle.
    only = laterite.read(text=CLEAN, groups=["PROJ", "LOCA"])
    with pytest.raises(ValueError, match="no group 'ISPT'"):
        only.with_group("ISPT", ags["ISPT"])


def test_bad_units_and_types_are_refused() -> None:
    ags = laterite.read(text=CLEAN)
    with pytest.raises(ValueError, match='no heading "ISPT_NOPE"'):
        ags.with_group("ISPT", ags["ISPT"], units={"ISPT_NOPE": "m"})
    with pytest.raises(ValueError, match="'dictionary' or a mapping"):
        ags.with_group("ISPT", ags["ISPT"], types="source")  # type: ignore[arg-type]


def test_columns_may_be_dropped_and_added() -> None:
    ags = laterite.read(text=CLEAN)
    frame = ags["LOCA"].drop("LOCA_GL").with_columns(LOCA_NATE=pl.lit(451105.8))
    edited = ags.with_group("LOCA", frame)
    assert edited.headings("LOCA") == ["LOCA_ID", "LOCA_TYPE", "LOCA_NATE"]
    # LOCA_NATE is new to the file: the dictionary's UNIT and TYPE.
    assert edited.units("LOCA") == ["", "", "m"]
    assert edited.types("LOCA") == ["ID", "PA", "2DP"]
    assert '"DATA","BH01","CP","451105.80"' in edited.text


def test_path_bytes_and_text_sources_agree(tmp_path: Path) -> None:
    path = tmp_path / "f.ags"
    path.write_text(CLEAN, newline="")
    handles = [
        laterite.read(path),
        laterite.read(data=CLEAN.encode()),
        laterite.read(text=CLEAN),
    ]
    outs = [
        ags.with_group("ISPT", ags["ISPT"], units="dictionary").text for ags in handles
    ]
    assert outs[0] == outs[1] == outs[2]


def test_a_cp1252_file_stays_cp1252() -> None:
    source = CLEAN.replace('"Producer"', '"Café Ltd"').encode("cp1252")
    ags = laterite.read(data=source, encoding="cp1252")
    abbr = ags["ABBR"].with_columns(ABBR_DESC=pl.lit("Percussion à câble"))
    edited = ags.with_group("ABBR", abbr)
    out = edited._source_bytes()
    assert b"Caf\xe9 Ltd" in out and "Percussion à câble".encode("cp1252") in out
    assert edited["TRAN"]["TRAN_PROD"].to_list() == ["Café Ltd"]
    with pytest.raises(ValueError, match=r"encoding \(windows-1252\)"):
        ags.with_group("ABBR", abbr.with_columns(ABBR_DESC=pl.lit("一")))


def test_a_pandas_frame_is_taken() -> None:
    ags = laterite.read(text=CLEAN, backend="pandas")
    edited = ags.with_group("LOCA", ags["LOCA"])
    assert edited.backend == "pandas"
    assert edited.text == ags.text
