"""Coverage campaign (P3 residue): the remaining `laterite/__init__.py` arms.

The public surface's less-trodden branches — the `xn="numeric"` no-op cases
(a group with no XN headings, a passthrough group absent from the dictionary,
XN headings not present in the frame), the pandas / Arrow-capsule variants of
the synthetic-key drop, and certifying a handle read from raw `data=` bytes.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import laterite as L
import pandas as pd
import polars as pl
import pytest

_ROOT = Path(__file__).resolve().parents[3]
_CLEAN = (
    _ROOT
    / "rust-packages"
    / "laterite-ags4-validator"
    / "tests"
    / "fixtures"
    / "clean_minimal.ags"
)


def _ags(*lines: str) -> str:
    return "\r\n".join(lines) + "\r\n"


_PROJ = _ags(
    '"GROUP","PROJ"',
    '"HEADING","PROJ_ID"',
    '"UNIT",""',
    '"TYPE","ID"',
    '"DATA","P1"',
)


# --- xn="numeric": the `_xn_select` no-op arms ------------------------------


def test_xn_numeric_group_without_xn_headings() -> None:
    # PROJ has no XN-typed headings, so the numeric projection is a plain `*`.
    out = L.read(text=_PROJ, xn="numeric").query("SELECT * FROM PROJ").to_polars()
    assert out.height == 1


def test_xn_numeric_passthrough_group_absent_from_dictionary() -> None:
    # A non-standard group code isn't in the registry (`_GROUPS.get` is None), so
    # there's no XN info to cast against — the projection stays `*`.
    zzzz = _ags(
        '"GROUP","ZZZZ"',
        '"HEADING","ZZZZ_ID"',
        '"UNIT",""',
        '"TYPE","ID"',
        '"DATA","z1"',
    )
    out = L.read(text=zzzz, xn="numeric").query("SELECT * FROM ZZZZ").to_polars()
    assert out.height == 1


def test_xn_numeric_group_missing_its_xn_column() -> None:
    # FRAC declares an XN heading (FRAC_FI) but this file omits it, so the set of
    # XN columns actually present is empty — again a `*` no-op.
    frac = _ags(
        '"GROUP","FRAC"',
        '"HEADING","LOCA_ID"',
        '"UNIT",""',
        '"TYPE","ID"',
        '"DATA","BH1"',
    )
    out = L.read(text=frac, xn="numeric").query("SELECT * FROM FRAC").to_polars()
    assert out.height == 1


# --- synthetic-key drop across frame kinds ----------------------------------


def test_build_drops_synth_key_columns_pandas() -> None:
    # The pandas branch of _drop_synth_keys (the polars branch is covered
    # elsewhere): a `_id` synthetic column must never reach the emitted AGS4.
    frame = pd.DataFrame({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"], "_id": [0]})
    br = L.build_ags4({"PROJ": frame}, synthesise_metadata=True)
    assert "_id" not in br.text


class _CapsuleOnly:
    """A frame that exposes only the Arrow C-stream capsule (no `.columns`) —
    the non-columnar branch of _drop_synth_keys returns it untouched."""

    def __init__(self, frame: Any) -> None:
        self._f = frame

    def __arrow_c_stream__(self, requested_schema: Any = None) -> Any:
        return self._f.__arrow_c_stream__(requested_schema)


def test_build_from_capsule_only_frame() -> None:
    frame = _CapsuleOnly(pl.DataFrame({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"]}))
    br = L.build_ags4({"PROJ": frame}, synthesise_metadata=True)
    assert '"GROUP","PROJ"' in br.text


# --- a `.columns` property that RAISES (#852) --------------------------------
#
# `getattr(frame, "columns", None)` only swallows AttributeError, but a property
# can raise anything: pyo3-arrow's `PyTable.columns` raises ModuleNotFoundError
# without its arro3 companion package installed. The probes' answer was going to
# be discarded for a non-columnar input anyway, so a raising `.columns` must
# read as "no columns", not crash the build with a foreign import error.


class _RaisingColumns(_CapsuleOnly):
    """A capsule-bearing frame whose `.columns` raises a non-AttributeError —
    the deterministic stand-in for a pyo3-arrow PyTable in an arro3-free venv."""

    @property
    def columns(self) -> Any:
        raise ModuleNotFoundError("No module named 'arro3'")


def test_build_from_frame_with_raising_columns_property() -> None:
    inner = pl.DataFrame({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"]})
    br = L.build_ags4({"PROJ": _RaisingColumns(inner)}, synthesise_metadata=True)
    # The capsule path is the only thing consulted — output matches the plain frame's.
    assert br.bytes == L.build_ags4({"PROJ": inner}, synthesise_metadata=True).bytes


def test_build_from_raw_pyo3_arrow_table() -> None:
    # The #852 repro, now through the PUBLIC seam (#860): the handle's own
    # raw Arrow table, passed straight back in — the private two-hop reach
    # this test used to carry existed only because no public door did.
    handle = L.read(str(_CLEAN))
    table = handle.arrow("PROJ")
    br = L.build_ags4({"PROJ": table}, synthesise_metadata=True)
    assert (
        br.bytes
        == L.build_ags4({"PROJ": handle["PROJ"]}, synthesise_metadata=True).bytes
    )


def test_units_heading_validation_skips_unreadable_columns() -> None:
    # The accepted cost of treating a raising `.columns` as "no columns": the
    # units=/types= heading check can only vouch for frames it can read, so a
    # capsule-only input's headings go unchecked (as they already did for
    # `_CapsuleOnly`) — but the unknown-group check still fires.
    frame = _RaisingColumns(pl.DataFrame({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"]}))
    br = L.build_ags4(
        {"PROJ": frame}, units={"PROJ": {"PROJ_ID": ""}}, synthesise_metadata=True
    )
    assert '"GROUP","PROJ"' in br.text
    with pytest.raises(ValueError, match="unknown group"):
        L.build_ags4({"PROJ": frame}, units={"ZZZZ": {"ZZZZ_ID": ""}})


# --- a `.columns` that is not the names (#1000) -------------------------------
#
# On a pyarrow.Table `.columns` is the column ARRAYS; the names are
# `.column_names`. The heading probe used to `set()` the arrays and crash every
# build handed a pyarrow table, whether or not units=/types= were passed.


class _ArrayColumns(_CapsuleOnly):
    """A capsule-bearing frame whose `.columns` answers with non-name objects."""

    @property
    def columns(self) -> Any:
        return [object(), object()]


def test_build_from_pyarrow_table() -> None:
    pa = pytest.importorskip("pyarrow")
    inner = pl.DataFrame({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"]})
    table = pa.table({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"]})
    want = L.build_ags4({"PROJ": inner}, synthesise_metadata=True).bytes
    assert L.build_ags4({"PROJ": table}, synthesise_metadata=True).bytes == want
    assert L.build_ags4_unchecked({"PROJ": table}) == L.build_ags4_unchecked(
        {"PROJ": inner}
    )


def test_units_heading_validation_reads_pyarrow_column_names() -> None:
    # Reading the names, not just not crashing: the typo check now vouches for
    # a pyarrow table exactly as it does for polars.
    pa = pytest.importorskip("pyarrow")
    table = pa.table({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"]})
    with pytest.raises(ValueError, match="has no heading 'PROJ_NOPE'"):
        L.build_ags4({"PROJ": table}, units={"PROJ": {"PROJ_NOPE": ""}})


def test_pyarrow_table_synth_keys_are_dropped() -> None:
    # Readable names now send a pyarrow table through the `_id`/`_parent_id`
    # strip, a path it never reached before; pin that it still drops them.
    pa = pytest.importorskip("pyarrow")
    keyed = pa.table({"_id": [1], "PROJ_ID": ["P1"], "PROJ_NAME": ["X"]})
    plain = pa.table({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"]})
    assert L.build_ags4_unchecked({"PROJ": keyed}) == L.build_ags4_unchecked(
        {"PROJ": plain}
    )


def test_non_name_columns_read_as_unknown() -> None:
    inner = pl.DataFrame({"PROJ_ID": ["P1"], "PROJ_NAME": ["X"]})
    br = L.build_ags4(
        {"PROJ": _ArrayColumns(inner)},
        units={"PROJ": {"PROJ_ID": ""}},
        synthesise_metadata=True,
    )
    assert br.bytes == L.build_ags4({"PROJ": inner}, synthesise_metadata=True).bytes


# --- certify from a data= handle --------------------------------------------


def test_certify_data_handle_uses_original_bytes(tmp_path: Path) -> None:
    # A handle read from raw bytes returns those bytes as its cert source
    # (the `data is not None` arm of _source_bytes), not a re-emit.
    handle = L.read(data=_CLEAN.read_bytes())
    dest = handle.certify(str(tmp_path / "clean.ags.idx"))
    assert Path(dest).exists()


# --- to_excel error translation (No valid AGS4 data -> NotAgs4Error) --------


def test_to_excel_file_output_on_non_ags_raises(tmp_path: Path) -> None:
    # The file-writing converter maps the engine's no-data RuntimeError to
    # NotAgs4Error (the _excel_convert arm).
    garbage = tmp_path / "garbage.ags"
    garbage.write_text("not ags4 at all\r\n")

    with pytest.raises(L.NotAgs4Error):
        L.to_excel(str(garbage), str(tmp_path / "out.xlsx"))


def test_to_excel_bytes_mode_on_non_ags_raises(tmp_path: Path) -> None:
    # The in-memory twin (_excel_bytes_convert) makes the same translation.
    garbage = tmp_path / "garbage.ags"
    garbage.write_text("not ags4 at all\r\n")

    with pytest.raises(L.NotAgs4Error):
        L.to_excel(str(garbage))


@pytest.mark.parametrize(
    ("body", "exc"),
    [
        ("", L.NotAgs4Error),
        ('"**PROJ"\r\n"*PROJ_ID"\r\n"P1"\r\n', L.UnsupportedEditionError),
    ],
)
def test_to_excel_refuses_what_read_refuses(
    tmp_path: Path, body: str, exc: type[L.Ags4Error]
) -> None:
    # The file-writing converter raised a RuntimeError for an AGS3 file; it now
    # raises what `read` raises for the same bytes, exit 4, as `lat excel`
    # exits (#1374). Both forms, and nothing is written.
    src = tmp_path / "unreadable.ags"
    src.write_text(body)
    out = tmp_path / "out.xlsx"
    for call in (lambda: L.to_excel(str(src), str(out)), lambda: L.to_excel(str(src))):
        with pytest.raises(exc) as raised:
            call()
        assert raised.value.exit_code == 4
        assert not isinstance(raised.value, RuntimeError)
    assert not out.exists()


_CLEAN_PROJ = b'"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n'
_DEGREE = _CLEAN_PROJ + b'"DATA","P\xb0"\r\n'


@pytest.mark.parametrize(
    ("body", "exc"),
    [
        (_DEGREE, L.NotAgs4Error),
        (b"", L.NotAgs4Error),
        (b'"**PROJ"\r\n"*PROJ_ID"\r\n"P1"\r\n', L.UnsupportedEditionError),
    ],
)
@pytest.mark.parametrize("encoding", [None, "utf-8"])
def test_fix_diff_and_merge_refuse_what_read_refuses(
    body: bytes, exc: type[L.Ags4Error], encoding: str | None
) -> None:
    # fix, diff and merge read a byte that is not UTF-8 as U+FFFD, and fix and
    # merge wrote it into their output. Each now raises what `read` raises,
    # exit 4, whether or not utf-8 is named (#1382).
    clean = _CLEAN_PROJ + b'"DATA","P1"\r\n'
    with pytest.raises(exc) as raised:
        L.read(body, encoding=encoding)
    assert raised.value.exit_code == 4
    for door, call in (
        ("fix", lambda: L.fix(data=body, encoding=encoding)),
        ("diff", lambda: L.diff(clean, body, encoding=encoding)),
        ("merge", lambda: L.merge(clean, body, encoding=encoding)),
    ):
        with pytest.raises(exc) as raised:
            call()
        assert raised.value.exit_code == 4, door


def test_fix_and_merge_read_the_byte_once_its_encoding_is_named() -> None:
    clean = _CLEAN_PROJ + b'"DATA","P1"\r\n'
    assert "P°" in L.fix(data=_DEGREE, encoding="cp1252").text
    merged = L.merge(clean, _DEGREE, encoding="cp1252").text
    assert "P°" in merged and "�" not in merged
    L.diff(clean, _DEGREE, encoding="cp1252")


def test_from_excel_non_xlsx_path_reraises(tmp_path: Path) -> None:
    # A file that isn't a workbook fails to open with a RuntimeError that is not
    # "No valid AGS4 data", so _excel_convert re-raises it unchanged.
    bad = tmp_path / "bad.xlsx"
    bad.write_text("not a workbook\r\n")
    with pytest.raises(RuntimeError):
        L.from_excel(str(bad), str(tmp_path / "out.ags"))


def test_from_excel_non_xlsx_bytes_reraises(tmp_path: Path) -> None:
    # The bytes twin (_excel_bytes_convert) re-raises the same open error.
    with pytest.raises(RuntimeError):
        L.from_excel(b"not a workbook", str(tmp_path / "out.ags"))
