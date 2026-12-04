"""`read(..., xn="numeric")` — a read-side Float64 view of AGS `XN`-typed columns.

AGS `XN` ("numeric, may carry a non-numeric qualifier") is parsed byte-faithfully
as text by default. `xn="numeric"` reads every column the file's TYPE row declares
XN as Float64 across the whole handle (`ags[code]` / `sql` / `at`);
non-numeric tokens (NP, <5, >100, blank) become null. The conversion is the shared
Rust typing Node and the browser package use too (#1255). It is read-side only —
write-back stays byte-faithful from the retained parse.
"""

from __future__ import annotations

import json
import math
from pathlib import Path

import laterite as lat
import polars as pl
import pytest

# FRAC_FI / FRAC_IMAX are XN-typed in the dictionary; LOCA_ID is the parent KEY.
AGS = (
    '"GROUP","FRAC"\n'
    '"HEADING","LOCA_ID","FRAC_FI","FRAC_IMAX"\n'
    '"UNIT","","",""\n'
    '"TYPE","ID","XN","XN"\n'
    '"DATA","BH01","12.5","3.0"\n'
    '"DATA","BH02","NP","7.25"\n'
    '"DATA","BH03","<0.1","NP"\n'
)


def test_default_is_byte_faithful_string():
    frac = lat.read(text=AGS)["FRAC"]
    assert frac["FRAC_FI"].dtype == pl.String
    assert frac["FRAC_FI"].to_list() == ["12.5", "NP", "<0.1"]


def test_numeric_casts_xn_columns_to_float_with_null_qualifiers():
    frac = lat.read(text=AGS, xn="numeric")["FRAC"]
    assert frac["FRAC_FI"].dtype == pl.Float64
    assert frac["FRAC_IMAX"].dtype == pl.Float64
    # numeric → float; non-numeric qualifier (NP) and censored (<0.1) → null.
    assert frac["FRAC_FI"].to_list() == [12.5, None, None]
    assert frac["FRAC_IMAX"].to_list() == [3.0, 7.25, None]


def test_numeric_view_is_consistent_across_sql_and_at():
    ags = lat.read(text=AGS, xn="numeric")
    # the engine table is numeric, so SQL aggregates work without per-call casts.
    avg = ags.sql('SELECT AVG("FRAC_FI") AS a FROM "FRAC"').fetchall()[0][0]
    assert avg == pytest.approx(12.5)  # only BH01 is numeric
    # at() rides the same engine table → same numeric typing.
    sub = ags.at("LOCA", ["BH02"])["FRAC"]
    assert sub["FRAC_IMAX"].dtype == pl.Float64
    assert sub["FRAC_IMAX"].to_list() == [7.25]


def test_numeric_casts_a_column_the_file_declares_xn_against_the_dictionary():
    # LOCA_FDEP is `2DP` in the bundled dictionary. The file's own TYPE row is
    # what made it text, so that row is what has to name it for the cast.
    loca = (
        '"GROUP","LOCA"\n'
        '"HEADING","LOCA_ID","LOCA_FDEP","LOCA_GL"\n'
        '"UNIT","","m","m"\n'
        '"TYPE","ID","XN","2DP"\n'
        '"DATA","BH1","12.5","20.00"\n'
        '"DATA","BH2","dry","18.50"\n'
    )
    assert lat.read(text=loca)["LOCA"]["LOCA_FDEP"].dtype == pl.String
    frame = lat.read(text=loca, xn="numeric")["LOCA"]
    assert frame["LOCA_FDEP"].dtype == pl.Float64
    assert frame["LOCA_FDEP"].to_list() == [12.5, None]
    # The neighbours are untouched: an ID stays text, a 2DP was already a float.
    assert frame["LOCA_ID"].dtype == pl.String
    assert frame["LOCA_GL"].to_list() == [20.0, 18.5]


def test_numeric_reaches_a_group_the_dictionary_does_not_know():
    zzzz = (
        '"GROUP","ZZZZ"\n'
        '"HEADING","ZZZZ_ID","ZZZZ_VAL"\n'
        '"UNIT","",""\n'
        '"TYPE","ID","XN"\n'
        '"DATA","z1","1.5"\n'
        '"DATA","z2","NP"\n'
    )
    frame = lat.read(text=zzzz, xn="numeric")["ZZZZ"]
    assert frame["ZZZZ_VAL"].dtype == pl.Float64
    assert frame["ZZZZ_VAL"].to_list() == [1.5, None]
    assert frame["ZZZZ_ID"].dtype == pl.String


def test_numeric_reaches_a_user_defined_heading_in_a_standard_group():
    frac = (
        '"GROUP","FRAC"\n'
        '"HEADING","LOCA_ID","FRAC_FI","FRAC_XVAL"\n'
        '"UNIT","","",""\n'
        '"TYPE","ID","XN","XN"\n'
        '"DATA","BH01","12.5","3.0"\n'
        '"DATA","BH02","NP","<5"\n'
    )
    frame = lat.read(text=frac, xn="numeric")["FRAC"]
    assert frame["FRAC_FI"].to_list() == [12.5, None]
    assert frame["FRAC_XVAL"].dtype == pl.Float64
    assert frame["FRAC_XVAL"].to_list() == [3.0, None]


def test_numeric_leaves_a_dictionary_xn_heading_the_file_declares_otherwise():
    # The file's TYPE row alone decides (#1255): FRAC_FI is `XN` in the
    # dictionary, but this file declares it `X`, so it stays text. A blank
    # TYPE cell reads as text too. A file declaring `2DP` is already a float.
    as_text = AGS.replace('"TYPE","ID","XN","XN"', '"TYPE","ID","X","2DP"').replace(
        '"DATA","BH02","NP","7.25"\n"DATA","BH03","<0.1","NP"\n',
        '"DATA","BH02","NP","7.25"\n',
    )
    frame = lat.read(text=as_text, xn="numeric")["FRAC"]
    assert frame["FRAC_FI"].dtype == pl.String
    assert frame["FRAC_FI"].to_list() == ["12.5", "NP"]
    assert frame["FRAC_IMAX"].dtype == pl.Float64
    assert frame["FRAC_IMAX"].to_list() == [3.0, 7.25]
    blank = AGS.replace('"TYPE","ID","XN","XN"', '"TYPE","ID","","XN"')
    frame = lat.read(text=blank, xn="numeric")["FRAC"]
    assert frame.dtypes == [pl.String, pl.String, pl.Float64]


def test_numeric_reaches_the_sql_types_and_the_engine_but_not_arrow():
    # The Rust build applies the option, so the declared SQL types agree with
    # the frame and the engine. `.arrow()` is the door `build_ags4` consumes,
    # which the option does not reach, so a read → build round trip keeps text.
    ags = lat.read(text=AGS, xn="numeric")
    arrow = pl.DataFrame(ags.arrow("FRAC"))
    assert arrow["FRAC_FI"].to_list() == ["12.5", "NP", "<0.1"]
    assert ags.sql_types("FRAC") == ["VARCHAR", "DOUBLE", "DOUBLE"]
    assert lat.read(text=AGS).sql_types("FRAC") == ["VARCHAR", "VARCHAR", "VARCHAR"]
    described = {row[0]: row[1] for row in ags.sql('DESCRIBE "FRAC"').fetchall()}
    assert described["FRAC_FI"] == "DOUBLE"


def test_xn_declared_against_the_dictionary_stays_independent_of_u():
    # One file-declared XN and one U, neither typed so by the dictionary.
    loca = (
        '"GROUP","LOCA"\n'
        '"HEADING","LOCA_ID","LOCA_FDEP","LOCA_GL"\n'
        '"UNIT","","m","m"\n'
        '"TYPE","ID","XN","U"\n'
        '"DATA","BH1","dry","20.00"\n'
    )
    only_xn = lat.read(text=loca, xn="numeric")["LOCA"]
    assert only_xn.dtypes == [pl.String, pl.Float64, pl.String]
    only_u = lat.read(text=loca, u="numeric")["LOCA"]
    assert only_u.dtypes == [pl.String, pl.String, pl.Float64]
    both = lat.read(text=loca, xn="numeric", u="numeric")["LOCA"]
    assert both.dtypes == [pl.String, pl.Float64, pl.Float64]
    assert both["LOCA_FDEP"].to_list() == [None]


def test_write_back_stays_byte_faithful_under_numeric():
    # `save`/`text`/`bytes` come from the retained parse, not the engine, so the
    # numeric view must not perturb round-trip fidelity.
    assert lat.read(text=AGS, xn="numeric").text == lat.read(text=AGS).text


_INPUTS = (
    Path(__file__).resolve().parents[3]
    / "rust-packages"
    / "laterite-ags4-xcheck"
    / "cases"
    / "inputs"
)


def test_awkward_xn_and_u_cells_read_as_every_surface_reads_them():
    # The agreement case (#1255): one fixture of awkward cells and one held
    # answer, which Node (xn-u-numeric.test.ts), the browser build's JSON and
    # Arrow doors (laterite-ags4-wasm, web/src/lib/xn-u-numeric.test.ts) and
    # this surface are each held to.
    source = (_INPUTS / "xn_u_awkward.ags").read_bytes()
    held = json.loads((_INPUTS / "xn_u_awkward.LOCA.numeric.json").read_text())
    ags = lat.read(data=source, xn="numeric", u="numeric")
    rows = ags["LOCA"].to_dicts()
    assert rows == held
    # `-0` keeps its sign, which `==` alone would not tell.
    signs = [math.copysign(1, r["LOCA_XNV"]) for r in rows if r["LOCA_XNV"] == 0]
    assert signs == [
        math.copysign(1, r["LOCA_XNV"]) for r in held if r["LOCA_XNV"] == 0
    ]
    # Written back, the file is the source byte for byte.
    assert ags.bytes == source


def test_invalid_xn_mode_rejected():
    with pytest.raises(ValueError, match="xn must be one of"):
        lat.read(text=AGS, xn="float")


def test_source_alias_accepts_xn():
    # the `source` alias is the same callable, so it takes xn= too.
    frac = lat.source(text=AGS, xn="numeric")["FRAC"]
    assert frac["FRAC_FI"].dtype == pl.Float64


@pytest.mark.parametrize(
    "value", ["nan", "NaN", "-nan", "inf", "-inf", "Infinity", "1e999", "-1e999"]
)
def test_numeric_gives_null_for_a_value_that_is_not_a_finite_number(value):
    # A float cast reads these as numbers. In an XN cell they are text, like
    # NP, and `u="numeric"` gives null for the same cells.
    ags = lat.read(text=AGS.replace('"<0.1"', f'"{value}"'), xn="numeric")
    assert ags["FRAC"]["FRAC_FI"].to_list() == [12.5, None, None]
    # The cell is written back as the file had it.
    assert f'"{value}"' in ags.text
