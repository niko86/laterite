"""#1309 — what the native layer already had, now reachable from Python.

The diff row cap, ``editions()``, the SQL type per heading, merge's write mode
and which merge refusal a ``MergeConflictError`` is. Node's twin is
``rust-packages/laterite-node/test/native-passthroughs.test.ts``.
"""

from __future__ import annotations

import json
import re
import typing
from pathlib import Path

import laterite
import polars as pl
import pytest
from laterite import _errors

_ROOT = Path(__file__).resolve().parents[3]
_DICT = (
    _ROOT / "rust-packages" / "laterite-ags4-reference" / "data" / "ags_dictionary.json"
)
_NODE_ERRORS = _ROOT / "rust-packages" / "laterite-node" / "ts" / "errors.ts"


def _ags(*lines: str) -> str:
    return "\r\n".join([*lines, ""])


def _loca(type_: str, unit: str, *rows: str) -> bytes:
    """PROJ plus one LOCA_GL column under ``type_`` / ``unit``."""
    return _ags(
        '"GROUP","PROJ"',
        '"HEADING","PROJ_ID"',
        '"UNIT",""',
        '"TYPE","ID"',
        '"DATA","P1"',
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID","LOCA_GL"',
        f'"UNIT","","{unit}"',
        f'"TYPE","ID","{type_}"',
        *rows,
    ).encode()


# --- editions() ---------------------------------------------------------------


def test_editions_is_the_bundled_dictionary_list_in_order():
    assert laterite.editions() == json.loads(_DICT.read_text())["editions"]
    assert set(laterite.editions()) == set(typing.get_args(laterite.Edition))


# --- diff(max_rows_per_group=) ------------------------------------------------


_BASE = _loca(
    "2DP", "m", '"DATA","BH1","1.00"', '"DATA","BH2","2.00"', '"DATA","BH3","3.00"'
)
_REV = _loca(
    "2DP", "m", '"DATA","BH1","1.50"', '"DATA","BH2","2.50"', '"DATA","BH3","3.50"'
)


def _loca_delta(delta: dict) -> dict:
    (g,) = [g for g in delta["groups"] if g["code"] == "LOCA"]
    return g


def test_the_row_cap_bounds_the_rows_and_not_the_counts():
    full = _loca_delta(laterite.diff(_BASE, _REV))
    assert full["changed"] == 3 and len(full["rows"]) == 3

    capped = laterite.diff(_BASE, _REV, max_rows_per_group=1)
    loca = _loca_delta(capped)
    assert len(loca["rows"]) == 1
    assert loca["changed"] == 3
    assert capped["total_changed"] == 3

    assert _loca_delta(laterite.diff(_BASE, _REV, max_rows_per_group=0))["rows"] == []


def test_the_chained_diff_takes_the_row_cap_too():
    delta = laterite.read(_BASE).diff(_REV, max_rows_per_group=2)
    assert len(_loca_delta(delta)["rows"]) == 2


def test_a_negative_row_cap_is_refused():
    with pytest.raises(ValueError, match="max_rows_per_group"):
        laterite.diff(_BASE, _REV, max_rows_per_group=-1)


# --- Ags4File.sql_types -------------------------------------------------------


_TYPED = _ags(
    '"GROUP","PROJ"',
    '"HEADING","PROJ_ID"',
    '"UNIT",""',
    '"TYPE","ID"',
    '"DATA","P1"',
    '"GROUP","LOCA"',
    '"HEADING","LOCA_ID","LOCA_GL","LOCA_NUM","LOCA_STAR","LOCA_ETIM","LOCA_CKD"',
    '"UNIT","","m","","yyyy-mm-dd","hh:mm",""',
    '"TYPE","ID","2DP","0DP","DT","DT","YN"',
    '"DATA","BH1","1.00","3","2024-01-02","10:30","Y"',
)


def test_sql_types_name_each_headings_column_type():
    ags = laterite.read(_TYPED)
    assert ags.sql_types("LOCA") == [
        "VARCHAR",
        "DOUBLE",
        "BIGINT",
        "TIMESTAMP",
        "TIME",
        "BOOLEAN",
    ]


def test_sql_types_are_the_types_the_table_is_built_with():
    ags = laterite.read(_TYPED)
    described = ags.sql("DESCRIBE LOCA").pl()
    by_name = dict(zip(described["column_name"], described["column_type"], strict=True))
    assert [by_name[h] for h in ags.headings("LOCA")] == ags.sql_types("LOCA")


def test_sql_types_of_a_group_not_in_the_file_is_a_key_error():
    with pytest.raises(KeyError, match="NOPE"):
        laterite.read(_TYPED).sql_types("NOPE")


# --- merge(mode=) -------------------------------------------------------------


_A = _loca("1DP", "m", '"DATA","BH01","8.555"')
_B = _loca("1DP", "m", '"DATA","BH02","12.55"')


def test_merge_writes_as_given_without_a_mode():
    assert laterite.merge(_A, _B).bytes == laterite.merge(_A, _B, mode="report").bytes
    assert '"BH01","8.555"' in laterite.merge(_A, _B).text


def test_merge_autofix_applies_the_safe_repairs():
    text = laterite.merge(_A, _B, mode="autofix").text
    assert '"BH01","8.6"' in text
    assert '"BH02","12.6"' in text


def test_merge_strict_refuses_a_file_with_an_error():
    with pytest.raises(laterite.MergeConflictError) as ei:
        laterite.merge(_A, _B, mode="strict")
    assert ei.value.kind == "emit_error"
    assert ei.value.exit_code == 6


def test_an_unknown_merge_mode_is_refused():
    with pytest.raises(laterite.BadDictError, match="unknown mode"):
        laterite.merge(_A, _B, mode="bogus")  # ty: ignore[invalid-argument-type]


def test_an_empty_merge_mode_is_refused():
    """#1417: an empty mode read as `autofix`, so the merge repaired values the
    caller never asked it to. Refused as an unknown mode, as the launchers
    refuse an empty `--mode=`."""
    with pytest.raises(laterite.BadDictError, match='unknown mode ""'):
        laterite.merge(_A, _B, mode="")  # ty: ignore[invalid-argument-type]


# --- MergeConflictError.kind --------------------------------------------------


def _samp(samp_type: str) -> bytes:
    """SAMP keyed on SAMP_TYPE (PA) with its ABBR row, for a recode collision."""
    return laterite.build_ags4(
        {
            "PROJ": pl.DataFrame({"PROJ_ID": ["P1"]}),
            "LOCA": pl.DataFrame({"LOCA_ID": ["BH1"]}),
            "SAMP": pl.DataFrame(
                {
                    "LOCA_ID": ["BH1", "BH1"],
                    "SAMP_TOP": [1.0, 2.0],
                    "SAMP_REF": ["1", "2"],
                    "SAMP_TYPE": [samp_type, "D"],
                    "SAMP_ID": ["S1", "S2"],
                }
            ),
        },
        dict_version="4.1.1",
        synthesise_metadata=True,
    ).bytes


def _tran(isno: str) -> bytes:
    """A delivery carrying its own TRAN row, which ``on_missing_tran`` is about."""
    return (
        _loca("2DP", "m")
        + _ags(
            '"GROUP","TRAN"',
            '"HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON"',
            '"UNIT","","yyyy-mm-dd","","","","","",""',
            '"TYPE","X","DT","X","X","X","X","X","X"',
            f'"DATA","{isno}","2024-01-01","A","Draft","4.1.1","B","|","+"',
        ).encode()
    )


_REFUSALS = {
    "type_conflict": lambda: laterite.merge(_loca("2DP", "m"), _loca("X", "m")),
    "unit_conflict": lambda: laterite.merge(_loca("2DP", "m"), _loca("2DP", "mm")),
    "missing_tran": lambda: laterite.merge(
        _tran("1"), _tran("2"), on_missing_tran="error"
    ),
    "key_collision": lambda: laterite.merge(
        _samp("U"), _samp("u"), recode={"SAMP_TYPE": {"u": "U"}}
    ),
    "emit_error": lambda: laterite.merge(_A, _B, mode="strict"),
}


@pytest.mark.parametrize("kind", list(_REFUSALS))
def test_each_refusal_names_its_kind_and_is_still_a_merge_conflict(kind):
    # Code written before `kind` existed catches the one class, by its exit code.
    with pytest.raises(laterite.MergeConflictError) as ei:
        _REFUSALS[kind]()
    assert type(ei.value) is laterite.MergeConflictError
    assert ei.value.kind == kind
    assert ei.value.exit_code == 6
    assert isinstance(ei.value, laterite.Ags4Error)


def _samp_top(top: str, code: str) -> bytes:
    """One SAMP row, SAMP_TOP under 2DP written as ``top``, SAMP_TYPE ``code``."""
    return _ags(
        '"GROUP","ABBR"',
        '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"',
        '"UNIT","","",""',
        '"TYPE","X","X","X"',
        f'"DATA","SAMP_TYPE","{code}","d"',
        '"GROUP","SAMP"',
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID"',
        '"UNIT","","m","","",""',
        '"TYPE","ID","2DP","X","PA","ID"',
        f'"DATA","BH1","{top}","1","{code}","S1"',
    ).encode()


def test_a_code_rewrite_folding_two_rows_by_value_is_a_key_collision(tmp_path, capsys):
    # #1332: once `u` is `U`, the rows differ only in 1.5 / 1.50, one value
    # to merge. The guard compared the KEY as text and the merge wrote one row.
    a, b = _samp_top("1.5", "u"), _samp_top("1.50", "U")
    with pytest.raises(laterite.MergeConflictError) as ei:
        laterite.merge(a, b, on_code_case="standard")
    assert ei.value.kind == "key_collision"
    assert "1.50" in str(ei.value)

    from laterite import _cli

    pa, pb, out = tmp_path / "a.ags", tmp_path / "b.ags", tmp_path / "m.ags"
    pa.write_bytes(a)
    pb.write_bytes(b)
    argv = ["merge", str(pa), str(pb), "--out", str(out), "--on-code-case", "standard"]
    assert _cli.main(argv) == 6
    assert "key collision in SAMP" in capsys.readouterr().err
    assert not out.exists()


def test_a_hand_built_merge_conflict_has_no_kind():
    e = laterite.MergeConflictError("x")
    assert e.kind is None and e.exit_code == 6


def test_the_kind_literal_is_every_token_the_class_is_raised_for():
    raised_for = {
        token
        for token, exc in _errors._KIND_TO_EXC.items()
        if exc is laterite.MergeConflictError
    }
    assert set(typing.get_args(laterite.MergeConflictKind)) == raised_for


def test_node_spells_the_kinds_as_python_does():
    src = _NODE_ERRORS.read_text(encoding="utf-8")
    m = re.search(r"export type MergeConflictKind =(.*?);", src, re.DOTALL)
    assert m, "MergeConflictKind not found in ts/errors.ts"
    node = set(re.findall(r'"(\w+)"', m.group(1)))
    assert node == set(typing.get_args(laterite.MergeConflictKind))


def test_dict_for_refuses_an_ags3_declaration_as_unsupported():
    """#1417: a `TRAN_AGS` naming AGS3 raised a bare `ValueError`, where Node's
    `dictFor`, `read` and `validate` raise `UnsupportedEditionError`."""
    ags3 = _ags(
        '"GROUP","TRAN"',
        '"HEADING","TRAN_ISNO","TRAN_AGS"',
        '"UNIT","",""',
        '"TYPE","X","X"',
        '"DATA","1","3.1"',
    )
    with pytest.raises(laterite.UnsupportedEditionError) as ei:
        laterite.dict_for(text=ags3)
    assert ei.value.exit_code == 4
