"""`.at()` never filters silently-nothing, and can key on row identity (#1093).

`.at(group, values)` filters on `{group}_ID`. A file in which no group carries
that heading used to come back whole — every GEOL row for "the rows at X" — so
it raises instead. And because `{group}_ID` is often optional (SAMP_ID blank),
`by="_id"` keys on the synthetic identity: the group's own rows by `_id`, its
direct children by `_parent_id`.

A value that is simply absent used to select nothing and say nothing, so a
mistyped hole ID came back as empty frames (#1246). `.at()` now warns naming the
values no group carrying the key has a row for, and `strict=True` raises instead.
"""

from __future__ import annotations

import laterite as lat
import pytest

# SAMP_ID left blank (it is optional); LLPL, a DICT-declared XSMP and a
# DICT-declared keyless XNKY hang off SAMP; GEOL carries no GEOL_ID and is a
# child of LOCA, not SAMP.
AGS = "\r\n".join(
    [
        '"GROUP","PROJ"',
        '"HEADING","PROJ_ID"',
        '"UNIT",""',
        '"TYPE","ID"',
        '"DATA","P1"',
        "",
        '"GROUP","DICT"',
        '"HEADING","DICT_TYPE","DICT_GRP","DICT_HDNG","DICT_STAT","DICT_DTYP","DICT_DESC","DICT_UNIT","DICT_PGRP"',
        '"UNIT","","","","","","","",""',
        '"TYPE","X","X","X","X","X","X","X","X"',
        '"DATA","GROUP","XSMP","","","","Bespoke sample child","","SAMP"',
        '"DATA","HEADING","XSMP","LOCA_ID","KEY","ID","","",""',
        '"DATA","HEADING","XSMP","SAMP_TOP","KEY","2DP","","m",""',
        '"DATA","HEADING","XSMP","SAMP_REF","KEY","X","","",""',
        '"DATA","HEADING","XSMP","SAMP_TYPE","KEY","PA","","",""',
        '"DATA","HEADING","XSMP","SAMP_ID","KEY","ID","","",""',
        '"DATA","HEADING","XSMP","XSMP_REF","KEY","X","","",""',
        '"DATA","GROUP","XNKY","","","","Keyless sample child","","SAMP"',
        '"DATA","HEADING","XNKY","XNKY_TXT","OTHER","X","","",""',
        "",
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID"',
        '"UNIT",""',
        '"TYPE","ID"',
        '"DATA","BH01"',
        '"DATA","BH02"',
        "",
        '"GROUP","GEOL"',
        '"HEADING","LOCA_ID","GEOL_TOP","GEOL_BASE"',
        '"UNIT","","m","m"',
        '"TYPE","ID","2DP","2DP"',
        '"DATA","BH01","0.00","1.00"',
        '"DATA","BH02","0.00","2.00"',
        "",
        '"GROUP","SAMP"',
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID"',
        '"UNIT","","m","","",""',
        '"TYPE","ID","2DP","X","PA","ID"',
        '"DATA","BH01","1.00","1","U",""',
        '"DATA","BH01","2.00","2","U",""',
        '"DATA","BH02","1.00","1","U",""',
        "",
        '"GROUP","LLPL"',
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID","SPEC_REF","SPEC_DPTH","LLPL_LL"',
        '"UNIT","","m","","","","","m","%"',
        '"TYPE","ID","2DP","X","PA","ID","X","2DP","0DP"',
        '"DATA","BH01","1.00","1","U","","A","1.00","45"',
        '"DATA","BH01","1.00","1","U","","B","1.10","46"',
        '"DATA","BH01","2.00","2","U","","A","2.00","47"',
        '"DATA","BH02","1.00","1","U","","A","1.00","48"',
        "",
        '"GROUP","XSMP"',
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID","XSMP_REF"',
        '"UNIT","","m","","","",""',
        '"TYPE","ID","2DP","X","PA","ID","X"',
        '"DATA","BH01","1.00","1","U","","x1"',
        '"DATA","BH02","1.00","1","U","","x2"',
        "",
        '"GROUP","XNKY"',
        '"HEADING","XNKY_TXT"',
        '"UNIT",""',
        '"TYPE","X"',
        '"DATA","no identity"',
        "",
    ]
)


def _samp_id(h: lat.Ags4File, loca: str, top: float) -> str:
    samp = h.table("SAMP", keys=True)
    row = samp.filter((samp["LOCA_ID"] == loca) & (samp["SAMP_TOP"] == top))
    return row["_id"].item()


# --- the default by: {group}_ID -------------------------------------------


def test_at_on_a_heading_no_group_carries_raises():
    # GEOL_ID is in no group of this file: filtering on it would keep everything.
    with pytest.raises(ValueError, match="GEOL_ID"):
        lat.read(text=AGS).at("GEOL", ["anything"])


def test_at_on_a_heading_unknown_to_the_dictionary_raises():
    with pytest.raises(ValueError, match="NOPE_ID"):
        lat.read(text=AGS).at("NOPE", ["x"])


def test_chained_at_on_an_absent_heading_raises():
    with pytest.raises(ValueError, match="GEOL_ID"):
        lat.read(text=AGS).at("LOCA", ["BH01"]).at("GEOL", ["anything"])


def test_at_on_a_heading_some_group_carries_still_filters():
    # SAMP_ID is present (blank), so the filter stands — and matches nothing.
    with pytest.warns(UserWarning, match="'S1'"):
        q = lat.read(text=AGS).at("SAMP", ["S1"])
    assert q["SAMP"].height == 0
    assert q["LLPL"].height == 0


def test_at_a_none_value_warns_toward_by_id():
    # A blank ID reads as null, which IN never matches: the rows exist, the
    # filter cannot reach them.
    with pytest.warns(UserWarning, match='by="_id"'):
        lat.read(text=AGS).at("SAMP", [None])


def test_at_a_none_value_warns_from_a_chain_too():
    with pytest.warns(UserWarning, match='by="_id"'):
        lat.read(text=AGS).at("LOCA", ["BH01"]).at("SAMP", [None])


def test_at_without_a_none_value_does_not_warn(recwarn):
    lat.read(text=AGS).at("LOCA", ["BH01"])
    lat.read(text=AGS).at("SAMP", [None], by="_id")
    assert not [w for w in recwarn if issubclass(w.category, UserWarning)]


# --- by="_id": the group's own rows, then its direct children --------------


def test_by_id_keeps_the_rows_and_their_direct_children():
    h = lat.read(text=AGS)
    q = h.at("SAMP", [_samp_id(h, "BH01", 1.0)], by="_id")
    samp = q["SAMP"]
    assert samp["LOCA_ID"].to_list() == ["BH01"]
    assert samp["SAMP_TOP"].to_list() == [1.0]
    assert q["LLPL"]["SPEC_REF"].to_list() == ["A", "B"]


def test_by_id_reaches_a_dict_declared_child():
    h = lat.read(text=AGS)
    q = h.at("SAMP", [_samp_id(h, "BH01", 1.0)], by="_id")
    assert q["XSMP"]["XSMP_REF"].to_list() == ["x1"]


def test_by_id_groups_are_the_group_and_its_keyed_direct_children():
    # XNKY is a direct child but carries no ids, so no row of it can be "at" one.
    h = lat.read(text=AGS)
    q = h.at("SAMP", [_samp_id(h, "BH01", 1.0)], by="_id")
    assert q.groups == ["SAMP", "LLPL", "XSMP"]
    assert set(q.frames()) == {"SAMP", "LLPL", "XSMP"}


def test_by_id_a_keyless_child_asked_for_by_name_has_no_rows():
    h = lat.read(text=AGS)
    q = h.at("SAMP", [_samp_id(h, "BH01", 1.0)], by="_id")
    assert q["XNKY"].height == 0


def test_by_id_raises_on_a_group_no_filter_reaches():
    # LOCA is SAMP's parent and GEOL its sibling: handing either back whole
    # would mix every borehole into "the rows at this sample".
    h = lat.read(text=AGS)
    q = h.at("SAMP", [_samp_id(h, "BH01", 1.0)], by="_id")
    for code in ("LOCA", "GEOL"):
        with pytest.raises(ValueError, match=code):
            _ = q[code]


def test_by_id_does_not_reach_grandchildren_through_the_parent():
    # LOCA's direct children are SAMP and GEOL; LLPL is a grandchild.
    h = lat.read(text=AGS)
    loca = h.table("LOCA", keys=True)
    bh01 = loca.filter(loca["LOCA_ID"] == "BH01")["_id"].item()
    q = h.at("LOCA", [bh01], by="_id")
    assert q.groups == ["LOCA", "GEOL", "SAMP"]
    assert q["SAMP"].height == 2
    with pytest.raises(ValueError, match="LLPL"):
        _ = q["LLPL"]


def test_by_id_with_a_heading_filter_reaches_what_either_reaches():
    h = lat.read(text=AGS)
    q = h.at("LOCA", ["BH01"]).at("SAMP", [_samp_id(h, "BH01", 1.0)], by="_id")
    assert q["GEOL"].height == 1  # reached by the LOCA_ID filter
    with pytest.raises(ValueError, match="PROJ"):
        _ = q["PROJ"]  # reached by neither


def test_heading_filters_alone_still_pass_unreached_groups_through():
    assert lat.read(text=AGS).at("LOCA", ["BH01"])["PROJ"].height == 1


def test_by_id_chains_with_a_heading_filter():
    h = lat.read(text=AGS)
    ids = [_samp_id(h, "BH01", 1.0), _samp_id(h, "BH02", 1.0)]
    q = h.at("SAMP", ids, by="_id").at("LOCA", ["BH02"])
    assert q["LLPL"]["LLPL_LL"].to_list() == [48]
    assert q["LOCA"]["LOCA_ID"].to_list() == ["BH02"]


def test_by_id_empty_values_selects_nothing():
    q = lat.read(text=AGS).at("SAMP", [], by="_id")
    assert q["SAMP"].height == 0
    assert q["LLPL"].height == 0


def test_by_id_honours_the_frame_key_default():
    h = lat.read(text=AGS)
    sid = _samp_id(h, "BH01", 1.0)
    assert "_id" not in h.at("SAMP", [sid], by="_id")["SAMP"].columns
    keyed = lat.read(text=AGS, keys=True).at("SAMP", [sid], by="_id")["LLPL"]
    assert set(keyed["_parent_id"].to_list()) == {sid}


def test_a_dict_declared_groups_frame_follows_the_key_default_too():
    # XSMP is keyed by the file's DICT, not the dictionary: its frame drops the
    # identity columns as a dictionary group's does, as Node's does (#1444).
    h = lat.read(text=AGS)
    sid = _samp_id(h, "BH01", 1.0)
    frame = h.at("SAMP", [sid], by="_id")["XSMP"]
    assert "_id" not in frame.columns
    assert "_parent_id" not in frame.columns
    keyed = lat.read(text=AGS, keys=True).at("SAMP", [sid], by="_id")["XSMP"]
    assert set(keyed["_parent_id"].to_list()) == {sid}


def test_by_id_on_a_group_absent_with_its_children_raises():
    with pytest.raises(ValueError, match="NOPE"):
        lat.read(text=AGS).at("NOPE", ["x"], by="_id")


def test_by_id_rejects_an_unknown_by():
    with pytest.raises(ValueError, match="by="):
        lat.read(text=AGS).at("SAMP", ["x"], by="SAMP_REF")


def test_by_id_does_not_narrow_a_single_result_query():
    # A .query() base has no group to tell `_id` from `_parent_id` by.
    h = lat.read(text=AGS)
    q = h.query("SELECT * FROM LLPL").at("SAMP", [_samp_id(h, "BH01", 1.0)], by="_id")
    with pytest.raises(TypeError, match='by="_id"'):
        q.frame()


def test_by_id_without_a_base_names_the_missing_base():
    h = lat.read(text=AGS)
    q = h.at("SAMP", [_samp_id(h, "BH01", 1.0)], by="_id")
    with pytest.raises(TypeError, match="no base"):
        q.frame()


# --- a value no group carrying the key has a row for (#1246) ---------------

# BH03 is in SAMP and LLPL but not LOCA, and the LLPL row at BH02 2.00 has no
# SAMP row above it: both are found only in a child of the group named.
ORPHANS = "\r\n".join(
    [
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID"',
        '"UNIT",""',
        '"TYPE","ID"',
        '"DATA","BH01"',
        '"DATA","BH02"',
        "",
        '"GROUP","SAMP"',
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID"',
        '"UNIT","","m","","",""',
        '"TYPE","ID","2DP","X","PA","ID"',
        '"DATA","BH01","1.00","1","U",""',
        '"DATA","BH03","1.00","1","U",""',
        "",
        '"GROUP","LLPL"',
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID","SPEC_REF","SPEC_DPTH","LLPL_LL"',
        '"UNIT","","m","","","","","m","%"',
        '"TYPE","ID","2DP","X","PA","ID","X","2DP","0DP"',
        '"DATA","BH01","1.00","1","U","","A","1.00","45"',
        '"DATA","BH02","2.00","2","U","","A","2.00","47"',
        "",
    ]
)


def _user_warnings(recwarn) -> list[str]:
    return [str(w.message) for w in recwarn if issubclass(w.category, UserWarning)]


def test_at_a_value_in_no_group_warns_and_keeps_the_rest():
    with pytest.warns(UserWarning, match="'BH99'") as caught:
        q = lat.read(text=AGS).at("LOCA", ["BH01", "BH99"])
    (w,) = caught
    assert "1 of 2" in str(w.message)
    assert "LOCA_ID" in str(w.message)
    assert "'BH01'" not in str(w.message)
    assert q["LOCA"]["LOCA_ID"].to_list() == ["BH01"]
    assert q["SAMP"].height == 2


def test_at_strict_raises_naming_the_value():
    with pytest.raises(ValueError, match="'BH99'"):
        lat.read(text=AGS).at("LOCA", ["BH01", "BH99"], strict=True)


def test_at_strict_raises_from_a_chain_too():
    q = lat.read(text=AGS).at("LOCA", ["BH01"])
    with pytest.raises(ValueError, match="'BH99'"):
        q.at("LOCA", ["BH99"], strict=True)


def test_at_strict_says_what_the_warning_says():
    h = lat.read(text=AGS)
    with pytest.warns(UserWarning, match="BH99") as caught:
        h.at("LOCA", ["BH01", "BH99"])
    with pytest.raises(ValueError, match="BH99") as raised:
        h.at("LOCA", ["BH01", "BH99"], strict=True)
    assert str(raised.value) == str(caught[0].message)


def test_at_a_value_only_a_child_group_carries_does_not_warn(recwarn):
    # The group named picks the key column; every group carrying it is filtered,
    # so a hole LOCA lacks and SAMP has still selects rows.
    q = lat.read(text=ORPHANS).at("LOCA", ["BH03"], strict=True)
    assert q["LOCA"].height == 0
    assert q["SAMP"]["LOCA_ID"].to_list() == ["BH03"]
    assert not _user_warnings(recwarn)


def test_at_every_value_found_does_not_warn(recwarn):
    lat.read(text=AGS).at("LOCA", ["BH01", "BH02"])
    lat.read(text=AGS).at("LOCA", ["BH01", "BH02"], strict=True)
    assert not _user_warnings(recwarn)


def test_at_an_empty_selection_does_not_warn(recwarn):
    # Documented as matching no rows: a deliberate "select nothing".
    lat.read(text=AGS).at("LOCA", [], strict=True)
    lat.read(text=AGS).at("SAMP", [], by="_id", strict=True)
    assert not _user_warnings(recwarn)


def test_chained_at_checks_the_file_not_the_filtered_result(recwarn):
    # BH02 is in the file; that the first filter already dropped it is not a
    # value "not found".
    q = lat.read(text=AGS).at("LOCA", ["BH01"]).at("LOCA", ["BH02"], strict=True)
    assert q["LOCA"].height == 0
    assert not _user_warnings(recwarn)


def test_chained_at_reports_its_own_values():
    q = lat.read(text=AGS).at("LOCA", ["BH01"])
    with pytest.warns(UserWarning, match="'BH99'") as caught:
        q.at("LOCA", ["BH02", "BH99"])
    assert "1 of 2" in str(caught[0].message)


def test_at_names_a_repeated_value_once():
    with pytest.warns(UserWarning, match="1 of 2") as caught:
        lat.read(text=AGS).at("LOCA", ["BH99", "BH01", "BH99"])
    assert str(caught[0].message).count("'BH99'") == 1


def test_at_caps_the_values_it_names_and_counts_the_rest():
    missing = [f"X{i:02d}" for i in range(15)]
    with pytest.warns(UserWarning, match="15 of 16") as caught:
        lat.read(text=AGS).at("LOCA", ["BH01", *missing])
    message = str(caught[0].message)
    assert "'X00'" in message
    assert "'X09'" in message
    assert "'X10'" not in message
    assert "and 5 more" in message


def test_at_a_value_of_another_type_is_not_found():
    # LOCA_ID reads as text and no cell of it reads as the number 5. The text
    # value beside it still selects its rows: the engine used to refuse the
    # whole filter, because it could not read `BH01` as a number.
    with pytest.warns(UserWarning, match="1 of 2 values.*: 5$"):
        q = lat.read(text=AGS).at("LOCA", ["BH01", 5])
    assert q["LOCA"]["LOCA_ID"].to_list() == ["BH01"]
    assert q["SAMP"].height == 2


def test_at_a_none_value_warns_once_and_is_left_out_of_the_check(recwarn):
    # The None warning already says it matches no row; naming it again as a
    # value not found would be the same news twice.
    lat.read(text=AGS).at("SAMP", [None])
    (only,) = _user_warnings(recwarn)
    assert only.startswith("a None in")


@pytest.mark.filterwarnings("ignore:a None in:UserWarning")
def test_at_strict_does_not_raise_for_a_none_and_names_only_the_rest():
    h = lat.read(text=AGS)
    h.at("LOCA", [None], strict=True)
    h.at("SAMP", [None], by="_id", strict=True)
    with pytest.raises(ValueError, match=r"1 of 1 values.*: 'BH99'$"):
        h.at("LOCA", [None, "BH99"], strict=True)


def test_at_the_not_found_warning_points_at_the_caller():
    h = lat.read(text=AGS)
    with pytest.warns(UserWarning, match="'BH99'") as from_the_file:
        q = h.at("LOCA", ["BH99"])
    with pytest.warns(UserWarning, match="'BH99'") as from_a_chain:
        q.at("LOCA", ["BH99"])
    assert [w.filename for w in (*from_the_file, *from_a_chain)] == [__file__] * 2


class _CountingHandle:
    """Stands in for the parse handle to record which groups `.at()`'s check
    read the cells of."""

    def __init__(self, inner):
        self._inner = inner
        self.read: list[str] = []

    def query_at(self, *args, **kwargs):
        kind, payload = self._inner.query_at(*args, **kwargs)
        if kind == "ok":
            self.read.extend(payload[-1])
        return kind, payload

    def __getattr__(self, name):
        return getattr(self._inner, name)


def test_at_reads_only_the_group_named_when_it_holds_every_value():
    # The check is the one read `.at()` forces, so it stops at the first group
    # that settles it, and leaves the engine alone.
    h = lat.read(text=AGS)
    spy = h._p["_handle"] = _CountingHandle(h._p["_handle"])
    h.at("LOCA", ["BH01", "BH02"])
    assert spy.read == ["LOCA"]
    assert h._con is None


def test_at_reads_on_through_the_groups_carrying_the_key_for_a_missing_value():
    h = lat.read(text=AGS)
    spy = h._p["_handle"] = _CountingHandle(h._p["_handle"])
    with pytest.warns(UserWarning, match="'BH99'"):
        h.at("LOCA", ["BH99"])
    assert spy.read == ["LOCA", "GEOL", "SAMP", "LLPL", "XSMP"]
    assert h._con is None


def _numeric_key(ags_type: str) -> str:
    """A LOCA whose key column is declared ``ags_type`` and written as numbers,
    with one cell that is not a number."""
    return "\r\n".join(
        [
            '"GROUP","LOCA"',
            '"HEADING","LOCA_ID","LOCA_FDEP"',
            '"UNIT","","m"',
            f'"TYPE","{ags_type}","2DP"',
            '"DATA","12.50","1.00"',
            '"DATA","7","2.00"',
            '"DATA","NR","3.00"',
            "",
        ]
    )


# The check must judge a value as the filter will. Under `u="numeric"` /
# `xn="numeric"` the filter runs on the engine's cast column, where the cell
# written `12.50` is the number 12.5. The check used to read the text cells, so
# it warned about values the filter went on to match (#1267).
@pytest.mark.parametrize(
    ("ags_type", "read_options"),
    [("U", {"u": "numeric"}), ("XN", {"xn": "numeric"})],
)
@pytest.mark.parametrize("value", [12.5, "12.5", "12.50", 7, 7.0, "7"])
def test_at_a_cast_key_column_is_silent_for_a_value_the_filter_matches(
    ags_type, read_options, value, recwarn
):
    h = lat.read(text=_numeric_key(ags_type), **read_options)
    assert h.at("LOCA", [value], strict=True)["LOCA"].height == 1
    assert not _user_warnings(recwarn)


@pytest.mark.parametrize(
    ("ags_type", "read_options"),
    [("U", {"u": "numeric"}), ("XN", {"xn": "numeric"})],
)
@pytest.mark.parametrize("value", [99.0, 99, "99", "12.51"])
def test_at_a_cast_key_column_warns_for_a_value_matching_no_row(
    ags_type, read_options, value
):
    h = lat.read(text=_numeric_key(ags_type), **read_options)
    with pytest.warns(UserWarning, match="1 of 1 values matched no row"):
        q = h.at("LOCA", [value])
    assert q["LOCA"].height == 0


@pytest.mark.parametrize(
    ("ags_type", "read_options"),
    [("U", {"u": "numeric"}), ("XN", {"xn": "numeric"})],
)
def test_at_a_cast_key_column_does_not_find_a_cell_that_was_not_a_number(
    ags_type, read_options
):
    # `NR` reads as null in the cast column, and `IN` never matches a null.
    h = lat.read(text=_numeric_key(ags_type), **read_options)
    with pytest.raises(ValueError, match=r"1 of 1 values.*: 'NR'$"):
        h.at("LOCA", ["NR"], strict=True)


@pytest.mark.parametrize("ags_type", ["U", "XN"])
def test_at_a_text_key_column_is_judged_on_the_text_as_before(ags_type, recwarn):
    # Without the option the column is text, the filter compares text, and the
    # check agrees with it: the written form is found, another spelling is not.
    h = lat.read(text=_numeric_key(ags_type))
    assert h.at("LOCA", ["12.50"], strict=True)["LOCA"].height == 1
    assert not _user_warnings(recwarn)
    with pytest.warns(UserWarning, match="'12.5'$"):
        q = h.at("LOCA", ["12.5"])
    assert q["LOCA"].height == 0


def test_at_a_key_column_typed_as_a_number_finds_a_value_given_as_text(recwarn):
    # A key the file declares `2DP` is a number in every mode, and the filter
    # reads "12.5" against it as 12.5.
    h = lat.read(text=_numeric_key("2DP"))
    assert h.at("LOCA", ["12.5"], strict=True)["LOCA"].height == 1
    assert not _user_warnings(recwarn)


def test_at_an_unhashable_value_is_not_found():
    with pytest.warns(UserWarning, match=r"1 of 2 values.*: \['BH01'\]$"):
        q = lat.read(text=AGS).at("LOCA", ["BH01", ["BH01"]])
    assert q["LOCA"]["LOCA_ID"].to_list() == ["BH01"]


# --- the check and the filter are one comparison ---------------------------


def _keyed(ags_type: str, *cells: str) -> str:
    """A LOCA whose key column is declared ``ags_type`` and holds ``cells``."""
    return "\r\n".join(
        [
            '"GROUP","LOCA"',
            '"HEADING","LOCA_ID","LOCA_FDEP"',
            '"UNIT","","m"',
            f'"TYPE","{ags_type}","2DP"',
            *(f'"DATA","{cell}","{row}.00"' for row, cell in enumerate(cells)),
            "",
        ]
    )


# The filter is the engine's `IN`, which reads a text cell as a number when the
# value given is one. The check compared the text itself, so it reported a
# value not found while the filter returned its row, and `strict=True` raised
# for a row that was there.
@pytest.mark.parametrize("ags_type", ["ID", "U", "XN", "X"])
@pytest.mark.parametrize(("value", "cell"), [(101, "101"), (12.5, "12.50")])
def test_at_a_number_the_filter_matches_in_a_text_key_column_is_found(
    ags_type, value, cell, recwarn
):
    h = lat.read(text=_keyed(ags_type, "101", "12.50", "7"))
    q = h.at("LOCA", [value], strict=True)
    assert q["LOCA"]["LOCA_ID"].to_list() == [cell]
    assert not _user_warnings(recwarn)


def test_at_a_number_no_cell_of_a_text_key_column_reads_as_is_not_found():
    h = lat.read(text=_keyed("ID", "101", "12.50", "7"))
    with pytest.warns(UserWarning, match=r"1 of 2 values.*: 99$"):
        q = h.at("LOCA", [7, 99])
    assert q["LOCA"]["LOCA_ID"].to_list() == ["7"]


class _Opaque:
    """A value the engine has no type for."""

    def __repr__(self) -> str:
        return "<opaque>"


# A value the engine cannot compare with the key column matches no row. It used
# to stop the terminal with the engine's own conversion error instead.
@pytest.mark.parametrize(
    ("text", "read_options", "bad", "good", "kept"),
    [
        (_keyed("U", "12.50", "7"), {"u": "numeric"}, "abc", "7", [7.0]),
        (_keyed("XN", "12.50", "7"), {"xn": "numeric"}, "abc", "7", [7.0]),
        (_keyed("2DP", "12.50", "7.00"), {}, "abc", "7", [7.0]),
        (_keyed("2DP", "12.50", "7.00"), {}, [7], 7, [7.0]),
        (_keyed("ID", "BH01", "101"), {}, 5, "BH01", ["BH01"]),
        (_keyed("ID", "BH01", "101"), {}, True, "101", ["101"]),
        (_keyed("ID", "BH01", "101"), {}, _Opaque(), "BH01", ["BH01"]),
        (_keyed("ID", "BH01", "101"), {}, 10**60, "BH01", ["BH01"]),
    ],
)
def test_at_a_value_the_key_column_cannot_be_compared_with_matches_no_row(
    text, read_options, bad, good, kept
):
    h = lat.read(text=text, **read_options)
    with pytest.warns(UserWarning, match="1 of 1 values matched no row") as caught:
        alone = h.at("LOCA", [bad])
    assert str(caught[0].message).endswith(repr(bad))
    assert alone["LOCA"].height == 0
    with pytest.raises(ValueError, match="1 of 1 values matched no row"):
        h.at("LOCA", [bad], strict=True)
    # It does not take a value beside it down with it.
    with pytest.warns(UserWarning, match="1 of 2 values matched no row"):
        both = h.at("LOCA", [good, bad])
    assert both["LOCA"]["LOCA_ID"].to_list() == kept
    assert both.frames()["LOCA"].height == 1


def test_chained_at_filters_on_one_key_each_compare_on_their_own():
    # Two filters reading the same column as the same type must not share that
    # reading outside the guard each has.
    h = lat.read(text=_keyed("ID", "BH01", "101", "7"))
    q = h.at("LOCA", [101, 7], strict=True).at("LOCA", [7], strict=True)
    assert q["LOCA"]["LOCA_ID"].to_list() == ["7"]


def test_by_id_a_value_that_is_not_text_matches_no_row():
    h = lat.read(text=AGS)
    sid = _samp_id(h, "BH01", 1.0)
    with pytest.warns(UserWarning, match=r"1 of 2 values.*: 5$"):
        q = h.at("SAMP", [sid, 5], by="_id")
    assert q["SAMP"].height == 1
    assert q["LLPL"].height == 2


def test_at_a_value_that_cannot_be_compared_does_not_stop_a_single_result_query():
    h = lat.read(text=_keyed("2DP", "12.50", "7.00"))
    with pytest.warns(UserWarning, match="'abc'"):
        q = h.query("SELECT * FROM LOCA").at("LOCA", ["7", "abc"])
    assert q.to_polars()["LOCA_ID"].to_list() == [7.0]


# One statement of the rule for every read mode: a value is reported not found
# exactly when a filter on that value alone selects no row, and a list selects
# what its values select one by one.
_MIXED_VALUES = [
    "101",
    101,
    "12.5",
    "12.50",
    12.5,
    13,
    "7",
    7,
    " 7",
    "BH01",
    "NR",
    "abc",
    99,
    True,
    b"7",
    ["7"],
]


@pytest.mark.parametrize(
    ("ags_type", "read_options"),
    [
        ("ID", {}),
        ("U", {}),
        ("U", {"u": "numeric"}),
        ("XN", {}),
        ("XN", {"xn": "numeric"}),
        ("2DP", {}),
        ("0DP", {}),
    ],
)
@pytest.mark.parametrize("cells", [("101", "12.50", "7"), ("101", "BH01", "NR")])
def test_at_reports_not_found_exactly_the_values_that_select_no_row(
    ags_type, read_options, cells, recwarn
):
    h = lat.read(text=_keyed(ags_type, *cells), **read_options)
    rows: set[float] = set()
    missing = 0
    for value in _MIXED_VALUES:
        recwarn.clear()
        selected = h.at("LOCA", [value])["LOCA"]["LOCA_FDEP"].to_list()
        assert bool(_user_warnings(recwarn)) == (not selected), repr(value)
        rows.update(selected)
        missing += not selected
    recwarn.clear()
    whole = h.at("LOCA", _MIXED_VALUES)
    (message,) = _user_warnings(recwarn)
    assert f": {missing} of {len(_MIXED_VALUES)} values matched no row" in message
    assert set(whole["LOCA"]["LOCA_FDEP"].to_list()) == rows


# --- the same check under by="_id" ----------------------------------------


def test_by_id_a_value_in_no_row_warns_and_keeps_the_rest():
    h = lat.read(text=AGS)
    sid = _samp_id(h, "BH01", 1.0)
    with pytest.warns(UserWarning, match="'not-an-id'") as caught:
        q = h.at("SAMP", [sid, "not-an-id"], by="_id")
    (w,) = caught
    assert "1 of 2" in str(w.message)
    assert 'by="_id"' in str(w.message)
    assert sid not in str(w.message)
    assert w.filename == __file__
    assert q["SAMP"].height == 1
    assert q["LLPL"].height == 2


def test_by_id_strict_raises_naming_the_value():
    h = lat.read(text=AGS)
    with pytest.raises(ValueError, match="'not-an-id'"):
        h.at("SAMP", [_samp_id(h, "BH01", 1.0), "not-an-id"], by="_id", strict=True)


def test_by_id_every_value_found_does_not_warn(recwarn):
    h = lat.read(text=AGS)
    ids = [_samp_id(h, "BH01", 1.0), _samp_id(h, "BH02", 1.0)]
    h.at("SAMP", ids, by="_id", strict=True)
    assert not _user_warnings(recwarn)


def test_by_id_a_value_only_a_child_points_at_does_not_warn(recwarn):
    # The LLPL row at BH02 2.00 has no SAMP row, so its `_parent_id` is no
    # SAMP `_id` — and the filter still keeps that LLPL row.
    h = lat.read(text=ORPHANS)
    llpl = h.table("LLPL", keys=True)
    orphan = llpl.filter(llpl["LOCA_ID"] == "BH02")["_parent_id"].item()
    q = h.at("SAMP", [orphan], by="_id", strict=True)
    assert q["SAMP"].height == 0
    assert q["LLPL"]["LOCA_ID"].to_list() == ["BH02"]
    assert not _user_warnings(recwarn)


def test_by_id_finds_a_value_in_a_child_whose_parent_group_is_not_in_the_file(
    recwarn,
):
    sid = _samp_id(lat.read(text=AGS), "BH01", 1.0)
    samp = AGS[AGS.index('"GROUP","SAMP"') : AGS.index('"GROUP","LLPL"')]
    h = lat.read(text=AGS.replace(samp, ""))
    assert "SAMP" not in h
    assert h.at("SAMP", [sid], by="_id", strict=True)["LLPL"].height == 2
    assert not _user_warnings(recwarn)


def test_by_id_chained_checks_the_file_not_the_filtered_result(recwarn):
    h = lat.read(text=AGS)
    bh02 = _samp_id(h, "BH02", 1.0)
    q = h.at("LOCA", ["BH01"]).at("SAMP", [bh02], by="_id", strict=True)
    assert q["SAMP"].height == 0
    assert not _user_warnings(recwarn)
