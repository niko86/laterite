"""Duplicate HEADING names on the read path (AGS4 Rule 7).

The read surfaces (`lat read`, the excel export, node, `read_groups_raw`) never
run the rule engine, so Rule 7 does not fire for them. Rows are keyed by heading
name, which made a repeat worse than lossy: the second occurrence overwrote the
first, and consumers that walk `headings` positionally then read the survivor at
*both* positions. This file read back as ``["SECOND", "1.00", "SECOND"]`` --
``FIRST`` gone AND ``SECOND`` duplicated into its column, silently, so the column
looked fully populated and was wrong.

Fatal by default now; the recovery mode suffixes the repeats so nothing is lost.

Fatal for the group, not the file: `lat read` lists every group and prints the
ones that read, and refuses only the group that repeats a heading (#1296).
"""

import json

import pytest
from laterite import _cli
from laterite import _laterite_native as _native

DUP = (
    "\r\n".join(
        [
            '"GROUP","LOCA"',
            '"HEADING","LOCA_ID","LOCA_GL","LOCA_ID"',
            '"UNIT","","m",""',
            '"TYPE","ID","2DP","ID"',
            '"DATA","FIRST","1.00","SECOND"',
        ]
    )
    + "\r\n"
)


@pytest.fixture
def dup_file(tmp_path):
    p = tmp_path / "dup.ags"
    p.write_text(DUP, encoding="utf-8")
    return p


def test_read_groups_raw_sets_a_duplicate_heading_group_aside(dup_file):
    raw = _native.read_groups_raw(str(dup_file))
    # Listed, because the file holds it; never handed back as rows.
    assert raw["order"] == ["LOCA"]
    assert raw["groups"] == {}
    assert raw["refused"] == {"LOCA": "LOCA_ID"}


def test_recovery_keeps_every_cell_in_its_own_column(dup_file):
    raw = _native.read_groups_raw(str(dup_file), True)
    g = raw["groups"]["LOCA"]
    assert raw["refused"] == {}
    assert g["headings"] == ["LOCA_ID", "LOCA_GL", "LOCA_ID__2"]
    # The regression guard: positionally, both values survive.
    assert g["rows"] == [["FIRST", "1.00", "SECOND"]]


def test_cli_read_refuses_then_recovers(dup_file, capsys):
    assert _cli.main(["read", str(dup_file), "LOCA", "--json"]) == 6
    assert capsys.readouterr().err == READ_REFUSAL

    assert (
        _cli.main(
            [
                "read",
                str(dup_file),
                "LOCA",
                "--json",
                "--recover-duplicate-headings",
            ]
        )
        == 0
    )
    body = json.dumps(json.loads(capsys.readouterr().out))
    assert "LOCA_ID__2" in body
    assert "FIRST" in body and "SECOND" in body


READ_REFUSAL = (
    "error: group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it "
    "cannot be read as a table: two columns would share one name. `lat fix "
    "--risky` renames the repeat, and --recover-duplicate-headings reads the "
    "group with the repeat suffixed __2; the other groups in this file read as "
    "usual.\n"
)
EXCEL_REFUSAL = (
    "error: group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it "
    "cannot be written as a worksheet: two columns would share one name. `lat "
    "fix --risky` renames the repeat, and --recover-duplicate-headings writes "
    "the workbook with the repeat suffixed __2.\n"
)
PROJ = '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n"DATA","P1"\r\n'


@pytest.fixture
def beside_file(tmp_path):
    """A group that reads, then the one that repeats a heading."""
    p = tmp_path / "beside.ags"
    p.write_text(PROJ + "\r\n" + DUP, encoding="utf-8")
    return p


def test_cli_read_lists_every_group_and_prints_the_ones_that_read(
    beside_file, tmp_path, capsys
):
    assert _cli.main(["read", str(beside_file)]) == 0
    assert capsys.readouterr().out == "PROJ\nLOCA\n"
    assert _cli.main(["read", str(beside_file), "--json"]) == 0
    assert json.loads(capsys.readouterr().out) == ["PROJ", "LOCA"]

    # What the group reads as in a file of its own.
    alone = tmp_path / "proj.ags"
    alone.write_text(PROJ, encoding="utf-8")
    for mode in ([], ["--json"], ["--csv"]):
        assert _cli.main(["read", str(beside_file), "PROJ", *mode]) == 0
        beside = capsys.readouterr().out
        assert _cli.main(["read", str(alone), "PROJ", *mode]) == 0
        assert beside == capsys.readouterr().out
        assert beside

    for mode in ([], ["--json"], ["--csv"]):
        assert _cli.main(["read", str(beside_file), "LOCA", *mode]) == 6
        refused = capsys.readouterr()
        assert (refused.out, refused.err) == ("", READ_REFUSAL)

    assert _cli.main(["read", str(beside_file), "ZZZZ"]) == 4
    assert "(present: PROJ, LOCA)" in capsys.readouterr().err


def test_cli_excel_refuses_then_the_flag_it_names_writes_the_workbook(
    beside_file, tmp_path, capsys
):
    import laterite

    out = tmp_path / "out.xlsx"
    assert _cli.main(["excel", str(beside_file), str(out)]) == 6
    assert capsys.readouterr().err == EXCEL_REFUSAL
    assert not out.exists()

    assert (
        _cli.main(["excel", str(beside_file), str(out), "--recover-duplicate-headings"])
        == 0
    )
    # Both groups, and the workbook the library writes from the same recovery.
    assert laterite.from_excel(out).groups == ["PROJ", "LOCA"]
    want, _ = _native.ags4_bytes_to_xlsx(beside_file.read_bytes(), None, True)
    assert laterite.from_excel(out.read_bytes()).text == laterite.from_excel(want).text


def test_a_clean_file_is_unaffected_by_the_flag(tmp_path):
    """The guard must cost nothing for the overwhelmingly common case."""
    p = tmp_path / "clean.ags"
    p.write_text(
        '"GROUP","LOCA"\r\n"HEADING","LOCA_ID"\r\n"DATA","BH01"\r\n',
        encoding="utf-8",
    )
    strict = _native.read_groups_raw(str(p))
    recover = _native.read_groups_raw(str(p), True)
    assert strict["order"] == recover["order"]
    assert strict["groups"]["LOCA"] == recover["groups"]["LOCA"]
