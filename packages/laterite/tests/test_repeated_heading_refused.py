"""A group whose HEADING row names one heading twice is refused, the same way
by every accessor (#1267).

Such a group cannot be a table: two columns would share a name. It used to
depend on the door. `ags["LOCA"]` raised a polars `DuplicateError`, `.arrow()`
handed back the two same-named columns, and everything that went through the
engine (`.sql()`, `.query()`, `.at()`, `.to_duckdb()`, `xn="numeric"`) returned
rows with the second column renamed `LOCA_ID_1`, a heading the file never wrote.

The file still opens, its other groups read, and nothing that works on the
file's text (validate, fix, save) is touched.
"""

from __future__ import annotations

import laterite as lat
import pytest

TWICE = "\r\n".join(
    [
        '"GROUP","PROJ"',
        '"HEADING","PROJ_ID","PROJ_NAME"',
        '"UNIT","",""',
        '"TYPE","ID","X"',
        '"DATA","P1","Demo"',
        "",
        '"GROUP","LOCA"',
        '"HEADING","LOCA_ID","LOCA_ID","LOCA_FDEP"',
        '"UNIT","","","m"',
        '"TYPE","ID","ID","2DP"',
        '"DATA","BH01","BH02","1.00"',
        "",
    ]
)

REFUSAL = (
    r"^group 'LOCA' repeats the heading 'LOCA_ID' \(AGS4 Rule 7\), so it cannot "
    r"be read as a table: two columns would share one name\. fix\(risky=True\) "
    r"renames the repeat; the other groups in this file read as usual\.$"
)

# Every door onto the group's rows. Each takes the handle and the directory a
# door that writes may use.
ACCESSORS = {
    "ags[code]": lambda h, _: h["LOCA"],
    "table": lambda h, _: h.table("LOCA"),
    "table(keys=True)": lambda h, _: h.table("LOCA", keys=True),
    "arrow": lambda h, _: h.arrow("LOCA"),
    "sql": lambda h, _: h.sql("SELECT * FROM LOCA"),
    "sql, every group loaded": lambda h, _: h.sql("SHOW TABLES"),
    "connection": lambda h, _: h.connection,
    "query.frame": lambda h, _: h.query("SELECT * FROM LOCA").frame(),
    "query.relation": lambda h, _: h.query("SELECT * FROM LOCA").relation(),
    "query.to_polars": lambda h, _: h.query("SELECT * FROM LOCA").to_polars(),
    "query.to_pandas": lambda h, _: h.query("SELECT * FROM LOCA").to_pandas(),
    "at": lambda h, _: h.at("LOCA", ["BH01"]),
    "at(by=_id)": lambda h, _: h.at("LOCA", ["x"], by="_id"),
    "query.at[code]": lambda h, _: lat.AgsQuery(h, filters=[("LOCA", None, ["BH01"])])[
        "LOCA"
    ],
    "query.at.frames": lambda h, _: lat.AgsQuery(
        h, filters=[("LOCA", None, ["BH01"])]
    ).frames(),
    "to_duckdb": lambda h, tmp: h.to_duckdb(tmp / "out.duckdb"),
}


@pytest.mark.parametrize("read_options", [{}, {"xn": "numeric"}, {"u": "numeric"}])
@pytest.mark.parametrize("accessor", ACCESSORS)
def test_every_accessor_refuses_the_group_in_the_same_words(
    accessor, read_options, tmp_path
):
    h = lat.read(text=TWICE, **read_options)
    with pytest.raises(lat.Ags4Error, match=REFUSAL) as refused:
        ACCESSORS[accessor](h, tmp_path)
    # The engine's own read codec classes a duplicate heading the same way.
    assert refused.value.exit_code == 6


def test_the_refusal_is_a_laterite_error_only():
    """Not a polars or DuckDB error with a laterite one chained behind it."""
    with pytest.raises(lat.Ags4Error) as refused:
        lat.read(text=TWICE)["LOCA"]
    assert type(refused.value) is lat.Ags4Error
    assert refused.value.__cause__ is None


@pytest.mark.parametrize("read_options", [{}, {"xn": "numeric"}, {"u": "numeric"}])
def test_the_file_opens_and_its_other_groups_read(read_options):
    h = lat.read(text=TWICE, **read_options)
    assert h.groups == ["PROJ", "LOCA"]
    assert h.headings("LOCA") == ["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]
    assert h["PROJ"].to_dicts() == [{"PROJ_ID": "P1", "PROJ_NAME": "Demo"}]
    assert h.arrow("PROJ").num_rows == 1
    # A statement that names only a sound group loads only that group.
    assert h.sql("SELECT PROJ_NAME FROM PROJ").fetchall() == [("Demo",)]
    assert h.query("SELECT * FROM PROJ").frame().height == 1
    assert h.at("PROJ", ["P1"])["PROJ"].height == 1


def test_a_refusal_does_not_spoil_the_handle():
    h = lat.read(text=TWICE)
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        h.sql("SELECT * FROM LOCA")
    assert h.sql("SELECT PROJ_ID FROM PROJ").fetchall() == [("P1",)]


def test_to_duckdb_writes_the_groups_asked_for(tmp_path):
    h = lat.read(text=TWICE)
    out = h.to_duckdb(tmp_path / "proj.duckdb", groups=["PROJ"])
    assert out["tables_written"] == 1


def test_validate_reports_the_repeat_as_before():
    report = lat.read(text=TWICE).validate().report
    assert not report.is_valid
    rule7 = report.findings.filter(
        (report.findings["rule"] == "AGS Format Rule 7")
        & (report.findings["group"] == "LOCA")
    )
    assert rule7.height == 1
    assert "LOCA_ID" in rule7["desc"][0]


def test_the_text_is_untouched(tmp_path):
    h = lat.read(text=TWICE)
    assert '"HEADING","LOCA_ID","LOCA_ID","LOCA_FDEP"' in h.text
    assert h.bytes == h.text.encode("utf-8")
    saved = h.save(tmp_path / "twice.ags")
    assert lat.read(saved).headings("LOCA") == ["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]


def test_the_safe_fix_leaves_the_repeat_and_the_risky_fix_makes_it_readable():
    h = lat.read(text=TWICE)
    safe = h.fix()
    assert safe.headings("LOCA") == ["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]
    assert [a["kind"] for a in safe.fix_report.applied] == []

    # What the refusal points the caller at.
    fixed = h.fix(risky=True)
    assert [a["kind"] for a in fixed.fix_report.applied] == ["rename_duplicate_heading"]
    assert fixed["LOCA"].to_dicts() == [
        {"LOCA_ID": "BH01", "LOCA_ID_1": "BH02", "LOCA_FDEP": 1.0}
    ]
    assert fixed.sql("SELECT LOCA_ID_1 FROM LOCA").fetchall() == [("BH02",)]
    assert fixed.at("LOCA", ["BH01"], strict=True)["LOCA"].height == 1
