"""A DATA row with more fields than its group has headings is refused, as
`lat read` refuses it, unless `truncate_excess_fields=True` (#1308).

The extra values belong to no heading (AGS4 Rules 4/5), so the row cannot be
read faithfully. `read()` used to drop them without a word, and `.text` wrote
the row back without them. Now the file still opens, as it does for a group
that repeats a heading, and every door onto the group's rows, and every writer
of it, raises `Ags4Error` with exit code 6 in `lat read`'s sentence naming this
surface's option. With the option the row reads as `lat read
--truncate-excess-fields` prints it: held to that binary's output for one
synthetic file, which `laterite-cli`'s
`the_truncated_read_is_the_one_the_libraries_are_held_to` holds to the binary.
`validate` reports the row either way.
"""

from __future__ import annotations

import json
from pathlib import Path

import laterite as lat
import pytest

_INPUTS = (
    Path(__file__).resolve().parents[3]
    / "rust-packages"
    / "laterite-ags4-xcheck"
    / "cases"
    / "inputs"
)
EXCESS = _INPUTS / "excess_fields.ags"
# What `lat read <EXCESS> LOCA --truncate-excess-fields --json` prints.
EXCESS_TRUNCATED = _INPUTS / "excess_fields.LOCA.truncated.json"

# `lat read`'s sentence, with this surface's spelling of the option.
REFUSAL = (
    'row at line 11 in group "LOCA" has 3 field(s) but "LOCA" declares 2 '
    "heading(s) (AGS4 Rules 4/5) — the extra value(s) belong to no heading, so "
    "this row cannot be read faithfully; the usual cause is a value containing "
    "a comma that lost its quotes. Re-read with truncate_excess_fields=True to "
    "discard them deliberately."
)

# The file as it reads truncated: the row without its extra value.
FITTED = EXCESS.read_text().replace(',"Bloggs and Co"', "")


def _refused(run) -> lat.Ags4Error:
    with pytest.raises(lat.Ags4Error) as refused:
        run()
    assert str(refused.value) == REFUSAL
    assert refused.value.exit_code == 6
    return refused.value


# Every door the handle reads a group's rows through, and every writer.
DOORS = {
    "table": lambda ags, _: ags.table("LOCA"),
    "getitem": lambda ags, _: ags["LOCA"],
    "table(keys=True)": lambda ags, _: ags.table("LOCA", keys=True),
    "arrow": lambda ags, _: ags.arrow("LOCA"),
    "sql": lambda ags, _: ags.sql("SELECT * FROM LOCA").fetchall(),
    "connection": lambda ags, _: ags.connection,
    "at": lambda ags, _: ags.at("LOCA", ["BH01"])["LOCA"],
    "query": lambda ags, _: ags.query("SELECT * FROM LOCA").frame(),
    "to_duckdb": lambda ags, tmp: ags.to_duckdb(tmp / "out.duckdb"),
    "text": lambda ags, _: ags.text,
    "bytes": lambda ags, _: ags.bytes,
    "save": lambda ags, tmp: ags.save(tmp / "out.ags"),
    "to_excel": lambda ags, _: ags.to_excel(),
    "to_excel(groups=)": lambda ags, _: ags.to_excel(groups=["LOCA"]),
    "diff": lambda ags, _: lat.diff(ags, ags),
}


@pytest.mark.parametrize("door", DOORS.values(), ids=DOORS.keys())
def test_every_door_onto_the_group_refuses_it(door, tmp_path):
    ags = lat.read(EXCESS)
    _refused(lambda: door(ags, tmp_path))


@pytest.mark.parametrize(
    "source",
    [
        lambda: lat.read(EXCESS),
        lambda: lat.read(path=EXCESS),
        lambda: lat.read(text=EXCESS.read_text()),
        lambda: lat.read(data=EXCESS.read_bytes()),
        lambda: lat.source(EXCESS),
    ],
    ids=["read(path)", "read(path=)", "read(text=)", "read(data=)", "source"],
)
def test_the_file_opens_and_its_other_groups_read(source):
    ags = source()
    assert ags.groups == ["PROJ", "LOCA"]
    assert ags.headings("LOCA") == ["LOCA_ID", "LOCA_REM"]
    assert ags.table("PROJ").to_dicts() == [{"PROJ_ID": "P1", "PROJ_NAME": "Demo"}]
    _refused(lambda: ags.table("LOCA"))
    # A statement naming only the sound group runs.
    assert ags.sql("SELECT PROJ_ID FROM PROJ").fetchall() == [("P1",)]


def test_a_handle_keeping_only_the_sound_group_writes_it():
    ags = lat.read(EXCESS, groups=["PROJ"])
    assert ags.text.startswith('"GROUP","PROJ"')
    assert ags.to_excel()[:2] == b"PK"


def test_a_truncated_read_is_what_lat_read_prints():
    held = json.loads(EXCESS_TRUNCATED.read_text())
    ags = lat.read(EXCESS, truncate_excess_fields=True)
    assert ags.headings("LOCA") == list(held[0])
    assert ags.table("LOCA").to_dicts() == held
    assert ags.arrow("LOCA").column_names == list(held[0])
    assert ags.sql("SELECT LOCA_ID, LOCA_REM FROM LOCA").fetchall() == [
        tuple(row.values()) for row in held
    ]


def test_a_truncated_handle_writes_the_row_without_its_extra_value(tmp_path):
    ags = lat.read(EXCESS, truncate_excess_fields=True)
    assert ags.text == lat.read(text=FITTED).text
    assert ags.save(tmp_path / "out.ags").read_bytes() == ags.bytes
    assert lat.from_excel(ags.to_excel())["LOCA"].to_dicts() == json.loads(
        EXCESS_TRUNCATED.read_text()
    )


@pytest.mark.parametrize(
    "door",
    [
        lambda o: lat.read(EXCESS).to_excel(**o),
        lambda o: lat.to_excel(EXCESS, **o),
        lambda o: lat.to_excel(text=EXCESS.read_text(), **o),
        lambda o: lat.to_excel(data=EXCESS.read_bytes(), **o),
    ],
    ids=["Ags4File.to_excel", "to_excel(path)", "to_excel(text=)", "to_excel(data=)"],
)
def test_to_excel_refuses_it_unless_told_to_truncate(door):
    _refused(lambda: door({}))
    workbook = door({"truncate_excess_fields": True})
    assert lat.from_excel(workbook)["LOCA"].to_dicts() == json.loads(
        EXCESS_TRUNCATED.read_text()
    )


def test_to_excel_from_a_path_to_a_path_refuses_it_in_the_handles_words(tmp_path):
    out = tmp_path / "out.xlsx"
    _refused(lambda: lat.to_excel(EXCESS, out))
    # This pass refuses it in a group not asked for too, as `lat` does.
    _refused(lambda: lat.to_excel(EXCESS, out, groups=["PROJ"]))
    assert not out.exists()
    lat.to_excel(EXCESS, out, truncate_excess_fields=True)
    assert lat.from_excel(out.read_bytes())["LOCA"].to_dicts() == json.loads(
        EXCESS_TRUNCATED.read_text()
    )


def test_validate_still_reports_the_row_and_refuses_nothing():
    for report in (
        lat.validate(EXCESS),
        lat.read(EXCESS).validate().report,
        lat.read(EXCESS, truncate_excess_fields=True).validate().report,
    ):
        assert not report.is_valid
        rule4 = report.findings.filter(report.findings["rule"] == "AGS Format Rule 4")
        assert 11 in rule4["line"].to_list()


def test_certify_still_refuses_the_file_for_its_findings(tmp_path):
    # The mint judges the source, not a truncated reading of it (#776).
    with pytest.raises(lat.Ags4Error, match="cannot certify"):
        lat.read(EXCESS, truncate_excess_fields=True).certify(tmp_path / "x.idx")


def test_read_typed_refuses_it_unless_told_to_truncate():
    from laterite.ags4 import read_typed

    _refused(lambda: read_typed(EXCESS))
    root = read_typed(EXCESS, truncate_excess_fields=True)
    held = json.loads(EXCESS_TRUNCATED.read_text())
    assert [
        {"LOCA_ID": loca.loca_id, "LOCA_REM": loca.loca_rem} for loca in root.locas
    ] == held


# The free doors given a path or bytes parsed the file themselves, and compared
# or merged the row without its extra value (#1416). They refuse it as `read`
# does, and `truncate_excess_fields=True` does as `read`'s option does.
FREE = {
    "diff(path)": lambda **k: lat.diff(EXCESS, EXCESS, **k),
    "diff(bytes)": lambda **k: lat.diff(EXCESS.read_bytes(), FITTED.encode(), **k),
    "merge(path)": lambda **k: lat.merge(EXCESS, EXCESS, **k),
    "merge(bytes)": lambda **k: lat.merge(FITTED.encode(), EXCESS.read_bytes(), **k),
}


@pytest.mark.parametrize("door", FREE.values(), ids=FREE.keys())
def test_free_diff_and_merge_refuse_it_unless_told_to_truncate(door):
    _refused(door)
    door(truncate_excess_fields=True)


def test_a_truncated_diff_compares_the_file_as_a_truncated_read_has_it():
    delta = lat.diff(EXCESS, FITTED.encode(), truncate_excess_fields=True)
    assert delta["total_changed"] == 0


def test_the_launchers_diff_and_merge_refuse_it_as_the_binary_does(tmp_path):
    # The binary is the launchers' reference, and its `lat diff` / `lat merge`
    # refuse the row unless told to truncate it (#1423), as the library does.
    from laterite import _cli

    out = tmp_path / "merged.ags"
    for argv in (
        ["diff", str(EXCESS), str(EXCESS)],
        ["merge", str(EXCESS), str(EXCESS), "--out", str(out)],
    ):
        assert _cli.main(argv) == 6, argv
        assert _cli.main([*argv, "--truncate-excess-fields"]) == 0, argv
