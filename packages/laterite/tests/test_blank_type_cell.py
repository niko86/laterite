"""A blank TYPE cell is an error on the native surface and withheld by compat (#1412, O-65)."""

from __future__ import annotations

import io
from pathlib import Path

import laterite

_CLEAN = (
    Path(__file__).resolve().parents[3]
    / "rust-packages"
    / "laterite-ags4-validator"
    / "tests"
    / "fixtures"
    / "clean_minimal.ags"
).read_bytes()  # bytes, so the fixture's CRLF line ends survive

LABEL = "Error (Related to Rule 2b)"
# PROJ_NAME's TYPE cell, on line 4, blanked; the rest of the file is clean.
_BLANK = _CLEAN.replace(b'"TYPE","ID","X"', b'"TYPE","ID",""', 1)
_SPACES = _CLEAN.replace(b'"TYPE","ID","X"', b'"TYPE","ID","  "', 1)


def _blank_type(report) -> list[dict]:
    return [d for d in report.findings.to_dicts() if d["rule"] == LABEL]


def test_a_clean_file_passes():
    rep = laterite.validate(_CLEAN)
    assert rep.is_valid
    assert _blank_type(rep) == []


def test_a_blank_type_cell_fails_the_file_and_names_the_heading():
    for text in (_BLANK, _SPACES):
        rep = laterite.validate(text)
        assert not rep.is_valid
        found = _blank_type(rep)
        assert [(d["line"], d["group"], d["severity"]) for d in found] == [
            (4, "PROJ", "error")
        ]
        assert found[0]["desc"].startswith("PROJ_NAME has a blank TYPE cell.")
        # It is the only finding: Rule 17 still skips the cell, so nothing
        # reports it twice.
        assert {d["rule"] for d in rep.findings.to_dicts()} == {LABEL}


def test_compat_withholds_it():
    from laterite import compat as AGS4

    errors = AGS4.check_file(io.StringIO(_BLANK.decode()))
    assert LABEL not in errors
    assert not [k for k in errors if k.startswith("AGS Format Rule")]
