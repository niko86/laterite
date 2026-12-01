"""#1241 — date repairs by column, towards whatever format the UNIT declares.

``fix`` judges a ``DT`` column as a whole. Every value in one other form, each
read with certainty: one safe fix rewrites them all. Day and month not
tellable apart, or only some values off: nothing without ``risky=True``. A
value that is no real date is never changed. ``on_date_mismatch="unit"``
settles the same disagreement the other way, and ``validate(fyi=True)`` says
which case a column is in, once per column.
"""

from __future__ import annotations

import typing
from typing import Any

import laterite
import pytest
from laterite import _native

RULE8 = "AGS Format Rule 8"
RULE15 = "AGS Format Rule 15"
FYI8 = "FYI (Related to Rule 8)"


def _dated(unit: str, values: list[str], listed: tuple[str, ...] | None = None) -> str:
    """LOCA with a ``DT`` column under ``unit``, and a UNIT group listing
    ``listed`` (the declared unit when not given). Invented IDs and dates."""
    rows = "".join(
        f'"DATA","ZH{i:03}","{v}"\r\n' for i, v in enumerate(values, start=1)
    )
    units = "".join(f'"DATA","{u}","listed"\r\n' for u in listed or (unit,))
    return (
        '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_STAR"\r\n'
        f'"UNIT","","{unit}"\r\n"TYPE","ID","DT"\r\n{rows}\r\n'
        '"GROUP","UNIT"\r\n"HEADING","UNIT_UNIT","UNIT_DESC"\r\n'
        f'"UNIT","",""\r\n"TYPE","X","X"\r\n{units}'
    )


def _count(findings: list[dict], rule: str) -> int:
    return sum(1 for f in findings if f["rule"] == rule)


def _validate(src: str, fyi: bool = False) -> list[dict]:
    return laterite.validate(src, fyi=fyi).findings.to_dicts()


def test_iso_values_under_a_day_first_unit_are_rewritten_by_plain_fix():
    """The issue's file: the UNIT says dd/mm/yyyy and the value is ISO."""
    src = _dated("dd/mm/yyyy", ["2009-02-18"])
    assert _count(_validate(src), RULE8) == 1
    r = laterite.fix(text=src)
    assert '"ZH001","18/02/2009"' in r.text
    assert [(a["kind"], a["risk"]) for a in r.applied] == [
        ("canonicalize_datetime", "safe")
    ]
    assert _count(r.findings, RULE8) == 0


def test_a_whole_column_of_certain_day_first_dates_is_one_safe_fix():
    src = _dated("yyyy-mm-dd", ["18/02/2009", "25/12/2010", "", "13/01/2011"])
    r = laterite.fix(text=src)
    assert len(r.applied) == 1, "one fix for the column, not one per value"
    assert r.applied[0]["label"] == (
        "Rewrite the 3 dates in LOCA.LOCA_STAR from dd/mm/yyyy to yyyy-mm-dd (Rule 8)"
    )
    for iso in ("2009-02-18", "2010-12-25", "2011-01-13"):
        assert iso in r.text
    assert _count(r.findings, RULE8) == 0


def test_a_lone_odd_date_is_left_by_plain_fix_and_converted_under_risky():
    values = [f"2009-03-{i % 28 + 1:02}" for i in range(40)]
    values.insert(17, "18/02/2009")
    src = _dated("yyyy-mm-dd", values)

    plain = laterite.fix(text=src)
    assert plain.text == src
    assert plain.applied == []
    assert plain.risky_available == 1

    risky = laterite.fix(text=src, risky=True)
    assert risky.text == src.replace("18/02/2009", "2009-02-18")
    assert [(a["kind"], a["risk"]) for a in risky.applied] == [
        ("canonicalize_datetime", "risky")
    ]


def test_a_uniform_column_with_no_day_above_12_is_risky_only():
    src = _dated("yyyy-mm-dd", ["05/06/2009", "01/02/2010"])
    plain = laterite.fix(text=src)
    assert plain.text == src
    assert plain.risky_available == 1
    risky = laterite.fix(text=src, risky=True)
    assert len(risky.applied) == 1
    assert "2009-06-05" in risky.text and "2010-02-01" in risky.text


def test_a_month_first_column_is_repaired_under_risky_only():
    """#1342: every second number is above 12, so no value can be day-first."""
    src = _dated("yyyy-mm-dd", ["02/18/2009", "", "03/25/2009"])
    plain = laterite.fix(text=src)
    assert plain.text == src
    assert plain.applied == []
    assert plain.risky_available == 1

    risky = laterite.fix(text=src, risky=True)
    assert [(a["kind"], a["risk"]) for a in risky.applied] == [
        ("canonicalize_datetime", "risky")
    ]
    assert risky.applied[0]["label"] == (
        "Rewrite the 2 dates in LOCA.LOCA_STAR from mm/dd/yyyy to yyyy-mm-dd, "
        "reading each month-first (Rule 8)"
    )
    assert risky.text == src.replace("02/18/2009", "2009-02-18").replace(
        "03/25/2009", "2009-03-25"
    )
    assert _count(risky.findings, RULE8) == 0


@pytest.mark.parametrize(
    "values",
    [["02/18/2009", "03/25/2009", "03/05/2009"], ["2009-03-01", "02/18/2009"]],
)
def test_a_column_only_partly_month_first_is_left_at_both_tiers(values: list[str]):
    src = _dated("yyyy-mm-dd", values)
    for kwargs in ({}, {"risky": True}):
        r = laterite.fix(text=src, **kwargs)
        assert r.text == src
        assert r.applied == []


def test_the_month_first_note_says_so_and_moves_no_error():
    src = _dated("yyyy-mm-dd", ["02/18/2009", "03/25/2009"])
    quiet = _validate(src)
    loud = _validate(src, fyi=True)
    assert _count(quiet, RULE8) == _count(loud, RULE8) == 2
    (note,) = [f["desc"] for f in loud if f["rule"] == FYI8]
    assert "The column looks month-first: no value can be read day-first." in note
    assert (
        "a risky fix rewrites the values as yyyy-mm-dd, reading each month-first"
        in (note)
    )
    (unsure,) = [
        f["desc"]
        for f in _validate(_dated("yyyy-mm-dd", ["02/18/2009", "03/05/2009"]), fyi=True)
        if f["rule"] == FYI8
    ]
    assert "looks month-first, but 1 of them could be read day-first" in unsure


@pytest.mark.parametrize(
    "values",
    [["2009-18-02"], ["2009-02-18", "2009-18-02"], ["18/02/2009", "2009-18-02"]],
)
def test_a_value_that_is_no_real_date_is_never_changed(values: list[str]):
    src = _dated("yyyy-mm-dd", values)
    for kwargs in (
        {},
        {"risky": True},
        {"risky": True, "on_date_mismatch": "unit"},
    ):
        assert '"2009-18-02"' in laterite.fix(text=src, **kwargs).text


def test_unit_rewrites_the_unit_cell_and_lists_the_new_unit():
    src = _dated("yyyy-mm-dd", ["18/02/2009", "05/06/2010"])
    r = laterite.fix(text=src, risky=True, on_date_mismatch="unit")
    assert [(a["kind"], a["risk"]) for a in r.applied] == [
        ("rewrite_datetime_unit", "risky")
    ]
    assert r.text == (
        src.replace('"UNIT","","yyyy-mm-dd"', '"UNIT","","dd/mm/yyyy"')
        + '"DATA","dd/mm/yyyy","Day month year"\r\n'
    )
    assert _count(r.findings, RULE8) == 0
    assert _count(r.findings, RULE15) == 0


def test_unit_offers_nothing_on_a_mixed_column():
    src = _dated("yyyy-mm-dd", ["2009-02-17", "18/02/2009"])
    r = laterite.fix(text=src, risky=True, on_date_mismatch="unit")
    assert r.text == src
    assert r.applied == []


def test_unit_without_risky_or_without_rule_8_is_refused():
    src = _dated("yyyy-mm-dd", ["18/02/2009"])
    with pytest.raises(ValueError, match="risky=True"):
        laterite.fix(text=src, on_date_mismatch="unit")
    with pytest.raises(ValueError, match='rule "8"'):
        laterite.fix(text=src, risky=True, on_date_mismatch="unit", only=["2a"])
    with pytest.raises(ValueError, match='rule "8"'):
        laterite.fix(text=src, risky=True, on_date_mismatch="unit", exclude=["8"])
    with pytest.raises(laterite.BadDictError, match="values, unit"):
        laterite.fix(text=src, risky=True, on_date_mismatch="flip")  # ty: ignore[invalid-argument-type]


def test_only_and_exclude_select_the_date_repairs_as_rule_8():
    src = _dated("yyyy-mm-dd", ["18/02/2009"])
    assert laterite.fix(text=src, exclude=["8"]).text == src
    assert "2009-02-18" in laterite.fix(text=src, only=["8"]).text


def test_the_handle_takes_the_same_argument():
    src = _dated("yyyy-mm-dd", ["18/02/2009"])
    fixed = laterite.read(src).fix(risky=True, on_date_mismatch="unit")
    assert '"UNIT","","dd/mm/yyyy"' in fixed.text


def test_each_note_appears_once_per_column_and_never_on_a_clean_one():
    def notes(values: list[str]) -> list[str]:
        found = _validate(_dated("yyyy-mm-dd", values), fyi=True)
        return [f["desc"] for f in found if f["rule"] == FYI8]

    assert notes(["2009-02-18", "", "2010-12-25"]) == []
    (a,) = notes(["18/02/2009", "25/12/2010"])
    assert a.startswith("LOCA.LOCA_STAR: all 2 values are written as dd/mm/yyyy")
    # In words, not one surface's spelling: Node, the CLI and the browser show
    # this text too.
    assert 'the date-mismatch option set to "unit"' in a
    assert "on_date_mismatch" not in a
    (b,) = notes(["05/06/2009", "18/02/2010"])
    assert "day and month cannot be told apart in 1 of them" in b
    (c,) = notes(["2009-02-18", "18/02/2009", "2009-18-02"])
    assert c.startswith("LOCA.LOCA_STAR: 2 of 3 values do not follow")
    assert "1 written as dd/mm/yyyy, 1 not readable as a date" in c


def test_the_note_never_changes_the_error_count():
    src = _dated("yyyy-mm-dd", ["18/02/2009", "25/12/2010"])
    quiet = _validate(src)
    loud = _validate(src, fyi=True)
    assert _count(quiet, RULE8) == _count(loud, RULE8) == 2
    assert _count(quiet, FYI8) == 0
    assert _count(loud, FYI8) == 1


def test_lat_fix_on_date_mismatch(capsys: Any, tmp_path: Any) -> None:
    from laterite import _cli

    src = tmp_path / "dates.ags"
    text = _dated("yyyy-mm-dd", ["18/02/2009", "25/12/2010"])
    src.write_bytes(text.encode())
    out = tmp_path / "out.ags"
    base = ["fix", str(src), "--fix-out", str(out)]

    _cli.main(base)
    assert "2009-02-18" in out.read_text()
    _cli.main([*base, "--risky", "--on-date-mismatch", "unit"])
    assert '"UNIT","","dd/mm/yyyy"' in out.read_bytes().decode()
    capsys.readouterr()

    assert _cli.main([*base, "--on-date-mismatch", "unit"]) == 5
    assert "risky" in capsys.readouterr().err
    assert _cli.main([*base, "--on-date-mismatch", "flip"]) == 5
    assert "--on-date-mismatch" in capsys.readouterr().err


def test_the_literal_and_the_cli_choices_match_the_engine():
    """`DateMismatchMode` cannot derive itself, so it is pinned to the engine's."""
    from laterite import _cli

    authority = list(_native.registry_date_mismatch_modes())
    assert authority == ["values", "unit"]
    assert list(typing.get_args(laterite.DateMismatchMode)) == authority
    assert list(_cli._DATE_MISMATCH_CHOICES) == authority
