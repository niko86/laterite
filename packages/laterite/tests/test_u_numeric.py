"""`read(..., u="numeric")` — a read-side Float64 view of AGS `U`-typed columns.

AGS `U` ("value with a variable format") is always a number, but how it is
written states its accuracy: `12.50` and `12.5` are different readings that one
Float64 cannot tell apart. So it is read as text by default, and `u="numeric"`
is the opt-in that casts every column the file's TYPE row declares `U` to
Float64 across the whole handle. It follows `xn="numeric"` throughout — a value
that does not parse becomes null, every derived handle sees the same typing,
write-back still comes from the retained parse — and is independent of it.
"""

from __future__ import annotations

import duckdb
import laterite as lat
import polars as pl
import pytest

# The file from the report: LOCA_FDEP is declared `U` here, though the bundled
# dictionary types it `2DP` — the file's own TYPE row is what decides.
AGS = (
    '"GROUP","LOCA"\n'
    '"HEADING","LOCA_ID","LOCA_FDEP","LOCA_GL"\n'
    '"UNIT","","m","m"\n'
    '"TYPE","ID","U","2DP"\n'
    '"DATA","BH1","12.5","20.00"\n'
    '"DATA","BH2","9.25","18.50"\n'
)

# One `U` and one `XN` column side by side, each with a cell that is not a
# number, so the four option combinations are told apart by dtype AND by null.
BOTH = (
    '"GROUP","LLPL"\n'
    '"HEADING","LOCA_ID","LLPL_PL","LLPL_425"\n'
    '"UNIT","","%","%"\n'
    '"TYPE","ID","XN","U"\n'
    '"DATA","BH1","34","12.50"\n'
    '"DATA","BH2","NP","deep"\n'
)

# Two `U` cells that are the same number written to different accuracy.
PRECISION = (
    '"GROUP","LOCA"\r\n'
    '"HEADING","LOCA_ID","LOCA_FDEP"\r\n'
    '"UNIT","","m"\r\n'
    '"TYPE","ID","U"\r\n'
    '"DATA","BH1","12.5"\r\n'
    '"DATA","BH2","12.50"\r\n'
)


def test_default_reads_u_as_string():
    loca = lat.read(text=AGS)["LOCA"]
    assert loca["LOCA_FDEP"].dtype == pl.String
    assert loca["LOCA_FDEP"].to_list() == ["12.5", "9.25"]
    assert loca["LOCA_GL"].dtype == pl.Float64


def test_numeric_reads_u_as_float():
    loca = lat.read(text=AGS, u="numeric")["LOCA"]
    assert loca["LOCA_FDEP"].dtype == pl.Float64
    assert loca["LOCA_FDEP"].to_list() == [12.5, 9.25]
    # The neighbours are untouched: an ID stays text, a 2DP was already a float.
    assert loca["LOCA_ID"].dtype == pl.String
    assert loca["LOCA_GL"].to_list() == [20.0, 18.5]
    # ...and the frame still hides the synthetic keys, as the default read does.
    assert loca.columns == ["LOCA_ID", "LOCA_FDEP", "LOCA_GL"]


@pytest.mark.parametrize(
    ("xn", "u", "pl_dtype", "pl_cells", "u_dtype", "u_cells"),
    [
        ("string", "string", pl.String, ["34", "NP"], pl.String, ["12.50", "deep"]),
        ("numeric", "string", pl.Float64, [34.0, None], pl.String, ["12.50", "deep"]),
        ("string", "numeric", pl.String, ["34", "NP"], pl.Float64, [12.5, None]),
        ("numeric", "numeric", pl.Float64, [34.0, None], pl.Float64, [12.5, None]),
    ],
)
def test_xn_and_u_are_independent(xn, u, pl_dtype, pl_cells, u_dtype, u_cells):
    llpl = lat.read(text=BOTH, xn=xn, u=u)["LLPL"]
    assert llpl["LLPL_PL"].dtype == pl_dtype
    assert llpl["LLPL_PL"].to_list() == pl_cells
    assert llpl["LLPL_425"].dtype == u_dtype
    assert llpl["LLPL_425"].to_list() == u_cells


def test_unparseable_u_value_becomes_null():
    llpl = lat.read(text=BOTH, u="numeric")["LLPL"]
    assert llpl["LLPL_425"].to_list() == [12.5, None]


def test_numeric_comparison_works_in_sql():
    query = "SELECT LOCA_ID FROM LOCA WHERE LOCA_FDEP > 10"
    assert lat.read(text=AGS, u="numeric").sql(query).fetchall() == [("BH1",)]
    # The failure the option exists to remove: text against a number.
    with pytest.raises(duckdb.BinderException):
        lat.read(text=AGS).sql(query)


def test_numeric_view_reaches_a_group_the_dictionary_does_not_know():
    # The TYPE row drives it, so a user-defined group gets the same treatment.
    zzzz = (
        '"GROUP","ZZZZ"\n'
        '"HEADING","ZZZZ_ID","ZZZZ_VAL"\n'
        '"UNIT","",""\n'
        '"TYPE","ID","U"\n'
        '"DATA","z1","1.5"\n'
    )
    frame = lat.read(text=zzzz, u="numeric")["ZZZZ"]
    assert frame["ZZZZ_VAL"].dtype == pl.Float64


def test_group_without_a_u_column_is_untouched():
    proj = (
        '"GROUP","PROJ"\n'
        '"HEADING","PROJ_ID","PROJ_NAME"\n'
        '"UNIT","",""\n'
        '"TYPE","ID","X"\n'
        '"DATA","P1","Site"\n'
    )
    frame = lat.read(text=proj, u="numeric")["PROJ"]
    assert frame.dtypes == [pl.String, pl.String]


# --- every handle the `xn` option reaches, the `u` option reaches too --------


def test_table_and_getitem_and_keys():
    ags = lat.read(text=AGS, u="numeric")
    assert ags.table("LOCA")["LOCA_FDEP"].dtype == pl.Float64
    keyed = ags.table("LOCA", keys=True)
    assert keyed["LOCA_FDEP"].dtype == pl.Float64
    assert "_id" in keyed.columns


def test_pandas_backend():
    loca = lat.read(text=AGS, u="numeric", backend="pandas")["LOCA"]
    assert loca["LOCA_FDEP"].tolist() == [12.5, 9.25]


def test_at_carries_the_numeric_view():
    sub = lat.read(text=AGS, u="numeric").at("LOCA", ["BH2"])
    assert sub["LOCA"]["LOCA_FDEP"].dtype == pl.Float64
    assert sub["LOCA"]["LOCA_FDEP"].to_list() == [9.25]
    assert sub.frames()["LOCA"]["LOCA_FDEP"].dtype == pl.Float64


def test_query_carries_the_numeric_view():
    q = lat.read(text=AGS, u="numeric").query("SELECT * FROM LOCA")
    deep = q.filter("LOCA_FDEP > 10")
    assert deep.to_polars()["LOCA_ID"].to_list() == ["BH1"]
    assert deep.frame()["LOCA_FDEP"].dtype == pl.Float64
    assert deep.to_pandas()["LOCA_FDEP"].tolist() == [12.5]
    assert deep.select("LOCA_ID").relation().fetchall() == [("BH1",)]


def test_connection_carries_the_numeric_view():
    con = lat.read(text=AGS, u="numeric").connection
    assert con.execute("SELECT max(LOCA_FDEP) FROM LOCA").fetchall() == [(12.5,)]


@pytest.mark.parametrize("spelling", ["fluent", "free"])
def test_to_duckdb_store_carries_the_numeric_view(tmp_path, spelling):
    handle = lat.read(text=AGS, u="numeric")
    out = tmp_path / "store.duckdb"
    if spelling == "fluent":
        handle.to_duckdb(out)
    else:
        lat.to_duckdb(handle, out)
    got = duckdb.connect(str(out), read_only=True)
    try:
        kinds = dict(
            got.execute(
                "SELECT column_name, column_type FROM (DESCRIBE LOCA)"
            ).fetchall()
        )
    finally:
        got.close()
    assert kinds["LOCA_FDEP"] == "DOUBLE"


def test_fix_result_inherits_the_option():
    repaired = lat.read(text=AGS, u="numeric").fix()
    assert repaired["LOCA"]["LOCA_FDEP"].dtype == pl.Float64
    # ...and inherits the default as the default.
    assert lat.read(text=AGS).fix()["LOCA"]["LOCA_FDEP"].dtype == pl.String


def test_from_excel_passes_the_option_through():
    xlsx = lat.read(text=AGS).to_excel()
    assert isinstance(xlsx, bytes)
    numeric = lat.from_excel(xlsx, u="numeric")
    assert isinstance(numeric, lat.Ags4File)
    assert numeric["LOCA"]["LOCA_FDEP"].dtype == pl.Float64
    default = lat.from_excel(xlsx)
    assert isinstance(default, lat.Ags4File)
    assert default["LOCA"]["LOCA_FDEP"].dtype == pl.String


def test_source_alias_accepts_u():
    assert lat.source(text=AGS, u="numeric")["LOCA"]["LOCA_FDEP"].dtype == pl.Float64


def test_arrow_stays_the_raw_parse():
    # `.arrow()` is the engine-free door `build_ags4` consumes; like `xn`, the
    # option does not reach it, so a read → build round trip keeps the text.
    table = lat.read(text=AGS, u="numeric").arrow("LOCA")
    assert pl.DataFrame(table)["LOCA_FDEP"].dtype == pl.String


# --- write-back --------------------------------------------------------------


def test_save_reproduces_the_source_text_of_u_cells(tmp_path):
    ags = lat.read(text=PRECISION, u="numeric")
    # Read as numbers the two cells are indistinguishable...
    assert ags["LOCA"]["LOCA_FDEP"].to_list() == [12.5, 12.5]
    # ...and written back each is what the source said.
    saved = ags.save(tmp_path / "out.ags").read_bytes()
    assert b'"DATA","BH1","12.5"\r\n' in saved
    assert b'"DATA","BH2","12.50"\r\n' in saved
    assert saved == lat.read(text=PRECISION).bytes
    assert ags.text == lat.read(text=PRECISION).text


# --- refusal -----------------------------------------------------------------


def test_invalid_u_mode_rejected():
    with pytest.raises(ValueError, match="u must be one of"):
        lat.read(text=AGS, u="float")
