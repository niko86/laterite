"""A group whose HEADING row names one heading twice is refused, the same way
by every accessor (#1267).

Such a group cannot be a table: two columns would share a name. It used to
depend on the door. `ags["LOCA"]` raised a polars `DuplicateError`, `.arrow()`
handed back the two same-named columns, and everything that went through the
engine (`.sql()`, `.query()`, `.at()`, `.to_duckdb()`, `xn="numeric"`) returned
rows with the second column renamed `LOCA_ID_1`, a heading the file never wrote.

The file still opens, its other groups read, and nothing that works on the
file's text (validate, fix, save) is touched.

`.sql()` and `.query()` leave the group out of the engine where they load every
group, so a statement that never names it runs, as on Node (#1285).
"""

from __future__ import annotations

import duckdb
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
        '"GROUP","TRAN"',
        '"HEADING","TRAN_ISNO","PROJ_ID"',
        '"UNIT","",""',
        '"TYPE","X","ID"',
        '"DATA","1","P1"',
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
    "sql in another case": lambda h, _: h.sql("select loca_id from loca"),
    "sql with a schema": lambda h, _: h.sql("SELECT * FROM main.LOCA"),
    "sql joining a sound group": lambda h, _: h.sql(
        "SELECT * FROM PROJ JOIN LOCA ON TRUE"
    ),
    "sql in a subquery": lambda h, _: h.sql(
        "SELECT * FROM PROJ WHERE PROJ_ID IN (SELECT LOCA_ID FROM LOCA)"
    ),
    # The statements DuckDB cannot name the tables of, so the engine is what
    # finds the group missing.
    "sql, JOIN USING": lambda h, _: h.sql(
        "SELECT * FROM PROJ JOIN LOCA USING (PROJ_ID)"
    ),
    "sql, JOIN USING in another case": lambda h, _: h.sql(
        "select * from proj join loca using (proj_id)"
    ),
    "sql, JOIN USING with a schema": lambda h, _: h.sql(
        "SELECT * FROM PROJ JOIN main.LOCA USING (PROJ_ID)"
    ),
    "sql, JOIN USING beside sound groups": lambda h, _: h.sql(
        "SELECT * FROM TRAN JOIN PROJ USING (PROJ_ID) JOIN LOCA ON TRUE"
    ),
    "sql, quoted": lambda h, _: h.sql('SELECT * FROM "LOCA"'),
    "sql, DESCRIBE": lambda h, _: h.sql("DESCRIBE LOCA"),
    "sql, SUMMARIZE": lambda h, _: h.sql("SUMMARIZE LOCA"),
    "sql, INSERT": lambda h, _: h.sql("INSERT INTO LOCA VALUES (1)"),
    "sql, a table made from it": lambda h, _: h.sql(
        "CREATE TABLE COPY AS SELECT * FROM LOCA"
    ),
    "sql, a later statement": lambda h, _: h.sql("SELECT 1; SELECT * FROM LOCA"),
    "sql, an earlier statement": lambda h, _: h.sql("SELECT * FROM LOCA; SELECT 1"),
    "connection": lambda h, _: h.connection,
    "query.frame": lambda h, _: h.query("SELECT * FROM LOCA").frame(),
    "query.relation": lambda h, _: h.query("SELECT * FROM LOCA").relation(),
    "query.to_polars": lambda h, _: h.query("SELECT * FROM LOCA").to_polars(),
    "query.to_pandas": lambda h, _: h.query("SELECT * FROM LOCA").to_pandas(),
    "query, JOIN USING": lambda h, _: h.query(
        "SELECT * FROM PROJ JOIN LOCA USING (PROJ_ID)"
    ).frame(),
    "query, JOIN USING in a filter": lambda h, _: (
        h.query("SELECT * FROM PROJ")
        .filter("PROJ_ID IN (SELECT PROJ_ID FROM TRAN JOIN LOCA USING (PROJ_ID))")
        .frame()
    ),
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
    assert h.groups == ["PROJ", "LOCA", "TRAN"]
    assert h.headings("LOCA") == ["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]
    assert h["PROJ"].to_dicts() == [{"PROJ_ID": "P1", "PROJ_NAME": "Demo"}]
    assert h.arrow("PROJ").num_rows == 1
    # A statement that names only a sound group loads only that group.
    assert h.sql("SELECT PROJ_NAME FROM PROJ").fetchall() == [("Demo",)]
    assert h.query("SELECT * FROM PROJ").frame().height == 1
    assert h.at("PROJ", ["P1"])["PROJ"].height == 1


USING = "SELECT PROJ_NAME, TRAN_ISNO FROM PROJ JOIN TRAN USING (PROJ_ID)"


@pytest.mark.parametrize("read_options", [{}, {"xn": "numeric"}, {"u": "numeric"}])
def test_a_statement_that_loads_every_group_runs_on_the_sound_ones(read_options):
    """DuckDB cannot name the tables of these, so every group is loaded for
    them: every group that can be a table."""
    h = lat.read(text=TWICE, **read_options)
    assert h.sql(USING).fetchall() == [("Demo", "1")]
    assert h.sql("SELECT 1; SELECT PROJ_ID FROM PROJ").fetchall() == [("P1",)]
    assert h.sql("SELECT 42").fetchall() == [(42,)]
    assert h.query(USING).frame().rows() == [("Demo", "1")]
    assert h.query(USING).filter("TRAN_ISNO = '1'").select(
        "PROJ_NAME"
    ).to_polars().rows() == [("Demo",)]


def test_a_catalog_query_lists_the_sound_groups_only():
    h = lat.read(text=TWICE)
    assert h.sql("SHOW TABLES").fetchall() == [("PROJ",), ("TRAN",)]
    # A fresh handle, so this does not answer from what the first one loaded.
    h = lat.read(text=TWICE)
    assert h.query("SHOW TABLES").frame().rows() == [("PROJ",), ("TRAN",)]


def test_a_refusal_does_not_spoil_the_handle():
    h = lat.read(text=TWICE)
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        h.sql("SELECT * FROM LOCA")
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        _ = h.connection
    assert h.sql("SELECT PROJ_ID FROM PROJ").fetchall() == [("P1",)]
    assert h.sql(USING).fetchall() == [("Demo", "1")]
    # Refused again, not answered from what an earlier call left behind.
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        h.sql("SELECT * FROM PROJ JOIN LOCA USING (PROJ_ID)")
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        h.sql("SELECT * FROM LOCA")


@pytest.mark.parametrize("read_options", [{}, {"xn": "numeric"}, {"u": "numeric"}])
def test_a_table_the_caller_makes_under_the_groups_name_is_the_callers(
    read_options, tmp_path
):
    """The group is not in the engine, so its name is free there, as on Node.
    sql() refused the statement up front because it named the group, where Node
    ran it (#1296). Only a statement the engine cannot find a table for is
    refused."""
    h = lat.read(text=TWICE, **read_options)
    h.sql("CREATE TABLE LOCA AS SELECT 1 AS x")
    assert h.sql("SELECT * FROM LOCA").fetchall() == [(1,)]
    assert h.sql("select x from loca").fetchall() == [(1,)]
    assert h.query("SELECT * FROM LOCA").frame().rows() == [(1,)]
    h.sql("CREATE OR REPLACE TABLE LOCA AS SELECT 3 AS z")
    assert h.sql("SELECT * FROM LOCA").fetchall() == [(3,)]
    # The doors that read the group's own rows still refuse it.
    for door in ("ags[code]", "arrow", "at", "connection", "to_duckdb"):
        with pytest.raises(lat.Ags4Error, match=REFUSAL):
            ACCESSORS[door](h, tmp_path)
    h.sql("DROP TABLE LOCA")
    # Gone from the engine, so the statement is refused again.
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        h.sql("SELECT * FROM LOCA")


def test_the_engine_keeps_its_other_errors():
    """Only a table the engine lacks because the group was refused is
    laterite's to explain."""
    h = lat.read(text=TWICE)
    for statement in (
        "SELECT * FROM NOPE",
        "SELECT * FROM NOPE JOIN PROJ USING (PROJ_ID)",
    ):
        with pytest.raises(
            duckdb.CatalogException, match="Table with name NOPE does not exist"
        ):
            h.sql(statement)
    with pytest.raises(duckdb.ParserException):
        h.sql("SELEKT 1")


def test_to_duckdb_writes_the_groups_asked_for(tmp_path):
    h = lat.read(text=TWICE)
    out = h.to_duckdb(tmp_path / "proj.duckdb", groups=["PROJ"])
    assert out["tables_written"] == 1


# The workbook is written by the engine's read codec, which refused the file
# in words of its own, as a RuntimeError, and pointed at a recovery mode
# to_excel() does not offer (#1286). Each takes the file's path and a
# directory to write in.
EXCEL = {
    "Ags4File.to_excel()": lambda _, __: lat.read(text=TWICE).to_excel(),
    "Ags4File.to_excel(path)": lambda _, tmp: lat.read(text=TWICE).to_excel(
        tmp / "out.xlsx"
    ),
    "Ags4File.to_excel(), the group asked for": lambda _, __: lat.read(
        text=TWICE
    ).to_excel(groups=["PROJ", "LOCA"]),
    "a handle read from a path": lambda path, _: lat.read(path).to_excel(),
    "to_excel(path)": lambda path, _: lat.to_excel(path),
    "to_excel(path, output)": lambda path, tmp: lat.to_excel(path, tmp / "out.xlsx"),
    "to_excel(path, output), the group asked for": lambda path, tmp: lat.to_excel(
        path, tmp / "out.xlsx", groups=["LOCA"]
    ),
    "to_excel(text=)": lambda _, __: lat.to_excel(text=TWICE),
    "to_excel(data=, output)": lambda _, tmp: lat.to_excel(
        data=TWICE.encode(), output=tmp / "out.xlsx"
    ),
    "to_excel(handle)": lambda _, __: lat.to_excel(lat.read(text=TWICE)),
}


@pytest.mark.parametrize("door", EXCEL)
def test_to_excel_refuses_the_file_in_the_same_words(door, tmp_path):
    path = tmp_path / "twice.ags"
    path.write_bytes(TWICE.encode())
    with pytest.raises(lat.Ags4Error, match=REFUSAL) as refused:
        EXCEL[door](path, tmp_path)
    assert type(refused.value) is lat.Ags4Error
    assert refused.value.__cause__ is None
    assert refused.value.exit_code == 6
    # Refused before anything is written.
    assert not (tmp_path / "out.xlsx").exists()


# TWICE without the group that repeats a heading.
SOUND = TWICE.replace(
    TWICE[TWICE.index('"GROUP","LOCA"') : TWICE.index('"GROUP","TRAN"')], ""
)

# Every door that takes `groups`. Each takes the AGS4 text, the file holding it,
# a directory to write in and the groups, and returns the workbook's bytes.
GROUPS = {
    "Ags4File.to_excel(groups=)": lambda text, _, __, groups: lat.read(
        text=text
    ).to_excel(groups=groups),
    "Ags4File.to_excel(path, groups=)": lambda text, _, tmp, groups: (
        lat.read(text=text).to_excel(tmp / "out.xlsx", groups=groups),
        (tmp / "out.xlsx").read_bytes(),
    )[1],
    "a handle read from a path": lambda _, path, __, groups: lat.read(path).to_excel(
        groups=groups
    ),
    "to_excel(path, groups=)": lambda _, path, __, groups: lat.to_excel(
        path, groups=groups
    ),
    "to_excel(path, output, groups=)": lambda _, path, tmp, groups: (
        lat.to_excel(path, tmp / "out.xlsx", groups=groups),
        (tmp / "out.xlsx").read_bytes(),
    )[1],
    "to_excel(text=, groups=)": lambda text, _, __, groups: lat.to_excel(
        text=text, groups=groups
    ),
    "to_excel(data=, output, groups=)": lambda text, _, tmp, groups: (
        lat.to_excel(data=text.encode(), output=tmp / "out.xlsx", groups=groups),
        (tmp / "out.xlsx").read_bytes(),
    )[1],
    "to_excel(handle, groups=)": lambda text, _, __, groups: lat.to_excel(
        lat.read(text=text), groups=groups
    ),
}


@pytest.mark.parametrize("door", GROUPS)
def test_to_excel_writes_the_sound_groups_asked_for(door, tmp_path):
    """The group that repeats a heading refused the export whichever groups
    were asked for (#1296). Left out, it is nothing the export has to read."""

    def workbook(text, name):
        (tmp_path / name).mkdir()
        path = tmp_path / name / "in.ags"
        path.write_bytes(text.encode())
        return lat.from_excel(
            GROUPS[door](text, path, tmp_path / name, ["TRAN", "PROJ"])
        )

    written = workbook(TWICE, "twice")
    # Exactly the groups asked for, in the order asked for.
    assert written.groups == ["TRAN", "PROJ"]
    # Cell for cell what they are in a file without the bad group beside them.
    assert written.text == workbook(SOUND, "sound").text
    assert written["PROJ"].to_dicts() == [{"PROJ_ID": "P1", "PROJ_NAME": "Demo"}]


@pytest.mark.parametrize("door", GROUPS)
def test_to_excel_refuses_the_group_when_it_is_asked_for(door, tmp_path):
    path = tmp_path / "twice.ags"
    path.write_bytes(TWICE.encode())
    with pytest.raises(lat.Ags4Error, match=REFUSAL) as refused:
        GROUPS[door](TWICE, path, tmp_path, ["PROJ", "LOCA"])
    assert type(refused.value) is lat.Ags4Error
    assert refused.value.exit_code == 6
    assert not (tmp_path / "out.xlsx").exists()


def test_to_excel_keeps_the_converters_other_errors(tmp_path):
    """A file `read()` opens and the converter refuses for another reason: a
    workbook it cannot write. (A DATA row with more fields than headings was
    this example until #1308 made it the handle's refusal too.)"""
    sound = tmp_path / "sound.ags"
    sound.write_bytes(
        b'"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n'
        b'"DATA","P1"\r\n'
    )
    with pytest.raises(RuntimeError, match="laterite error") as refused:
        lat.to_excel(sound, tmp_path / "missing" / "out.xlsx")
    assert not isinstance(refused.value, lat.Ags4Error)


def test_the_risky_fix_makes_the_file_a_workbook():
    assert lat.read(text=TWICE).fix(risky=True).to_excel()[:2] == b"PK"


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
