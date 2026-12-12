"""Stage F2b-4b: `laterite.ags4.read_typed` — direct AGS4 → typed PROJ.

Smoke-tests the one-shot helper. The heavy lifting is exercised by
F2b-4's read_db tests; here we just confirm the wrapper produces the
same tree shape from an AGS4 source as the explicit
``convert → read_db`` path would.
"""

from __future__ import annotations

from typing import TYPE_CHECKING

import pytest

if TYPE_CHECKING:
    from pathlib import Path

_TINY_AGS = (
    '"GROUP","PROJ"\n'
    '"HEADING","PROJ_ID","PROJ_NAME"\n'
    '"UNIT","",""\n'
    '"TYPE","ID","X"\n'
    '"DATA","P1","tiny project"\n'
    "\n"
    '"GROUP","LOCA"\n'
    '"HEADING","LOCA_ID","LOCA_TYPE","LOCA_GL"\n'
    '"UNIT","","","m"\n'
    '"TYPE","ID","PA","2DP"\n'
    '"DATA","BH01","CP","12.50"\n'
    '"DATA","BH02","CP","8.75"\n'
)


def test_read_typed_basic_tree(tmp_path: Path) -> None:
    """A 2-LOCA AGS4 → typed PROJ with both LOCAs present + scalar values
    preserved."""
    from laterite.ags4 import read_typed

    ags4 = tmp_path / "tiny.ags"
    ags4.write_text(_TINY_AGS, encoding="utf-8")

    proj = read_typed(ags4)
    assert type(proj).__name__ == "PROJ"
    assert proj.proj_id == "P1"
    assert proj.proj_name == "tiny project"
    assert len(proj.locas) == 2
    locas = sorted(proj.locas, key=lambda loc: loc.loca_id)
    assert locas[0].loca_id == "BH01"
    assert locas[0].loca_gl == 12.50
    assert locas[1].loca_id == "BH02"
    assert locas[1].loca_gl == 8.75


def test_read_typed_passthrough_attaches_dynamic_class(tmp_path: Path) -> None:
    """A custom group flows through the dynamic factory the same way it
    does for read_db — verifying the wrapper doesn't bypass the policy."""
    from laterite import dynamic
    from laterite.ags4 import read_typed

    dynamic.clear_cache()

    ags = (
        '"GROUP","PROJ"\n'
        '"HEADING","PROJ_ID"\n'
        '"UNIT",""\n'
        '"TYPE","ID"\n'
        '"DATA","P1"\n'
        "\n"
        '"GROUP","LOCA"\n'
        '"HEADING","LOCA_ID","LOCA_TYPE"\n'
        '"UNIT","",""\n'
        '"TYPE","ID","PA"\n'
        '"DATA","BH01","CP"\n'
        "\n"
        '"GROUP","ZZTS"\n'
        '"HEADING","LOCA_ID","ZZTS_REF","ZZTS_VAL"\n'
        '"UNIT","","","kPa"\n'
        '"TYPE","ID","X","1DP"\n'
        '"DATA","BH01","R1","123.4"\n'
    )
    ags_path = tmp_path / "custom.ags"
    ags_path.write_text(ags)

    proj = read_typed(ags_path)
    loca = proj.locas[0]
    zztss = getattr(loca, "zztss", None)
    assert zztss is not None
    assert len(zztss) == 1
    assert zztss[0].zzts_ref == "R1"
    assert zztss[0].zzts_val == 123.4
    from laterite.dynamic import ZZTS

    assert isinstance(zztss[0], ZZTS)


def test_read_typed_missing_source_raises(tmp_path: Path) -> None:
    """A path that doesn't exist surfaces an error, not a silent empty
    PROJ."""
    from laterite.ags4 import read_typed

    # Either a FileNotFoundError or the convert-side RuntimeError is
    # acceptable — both signal the missing source.
    with pytest.raises((FileNotFoundError, RuntimeError)):
        read_typed(tmp_path / "nope.ags")


def _assert_tiny_tree(proj: object) -> None:
    """The `_TINY_AGS` tree, however it was read."""
    assert type(proj).__name__ == "PROJ"
    assert proj.proj_id == "P1"  # type: ignore[attr-defined]
    locas = sorted(proj.locas, key=lambda loc: loc.loca_id)  # type: ignore[attr-defined]
    assert [loc.loca_id for loc in locas] == ["BH01", "BH02"]
    assert locas[0].loca_gl == 12.50


def test_read_typed_from_text_matches_path(tmp_path: Path) -> None:
    """#294 F#13: ``text=`` (and a positional AGS4 string) read the same tree
    a path does — read_typed is no longer path-only."""
    from laterite.ags4 import read_typed

    ags4 = tmp_path / "tiny.ags"
    ags4.write_text(_TINY_AGS, encoding="utf-8")

    _assert_tiny_tree(read_typed(ags4))
    _assert_tiny_tree(read_typed(text=_TINY_AGS))
    _assert_tiny_tree(read_typed(_TINY_AGS))  # positional str sniffs as AGS4 text


def test_read_typed_from_bytes(tmp_path: Path) -> None:
    """#294 F#13: ``data=`` raw bytes (and a positional bytes source) read the
    same tree."""
    from laterite.ags4 import read_typed

    raw = _TINY_AGS.encode("utf-8")
    _assert_tiny_tree(read_typed(data=raw))
    _assert_tiny_tree(read_typed(raw))


def test_read_typed_encoding_applies_to_bytes() -> None:
    """#294 F#13: ``encoding=`` governs how bytes / path input decode — a
    windows-1252 'é' (0xE9) round-trips only when the label is supplied."""
    from laterite.ags4 import read_typed

    src = (
        '"GROUP","PROJ"\n'
        '"HEADING","PROJ_ID","PROJ_NAME"\n'
        '"UNIT","",""\n'
        '"TYPE","ID","X"\n'
        '"DATA","P1","Pré"\n'
    )
    w1252 = src.encode("windows-1252")  # 'é' -> single byte 0xE9
    proj = read_typed(data=w1252, encoding="windows-1252")
    assert proj.proj_name == "Pré"  # type: ignore[attr-defined]


def test_read_typed_no_source_raises() -> None:
    """#294 F#13: calling with no input at all is a TypeError, same as read()."""
    from laterite.ags4 import read_typed

    with pytest.raises(TypeError):
        read_typed()


def test_read_typed_refuses_a_repeated_heading() -> None:
    """#1416: the tree binds cells by heading, so a repeat's values overwrote
    the first column's without a word. Refused as `read` refuses the group,
    without `read`'s claim that the other groups still read: here none do."""
    import laterite
    from laterite.ags4 import read_typed

    src = _TINY_AGS.replace(
        '"HEADING","LOCA_ID","LOCA_TYPE","LOCA_GL"',
        '"HEADING","LOCA_ID","LOCA_GL","LOCA_GL"',
    )
    with pytest.raises(laterite.Ags4Error) as refused:
        read_typed(text=src)
    assert refused.value.exit_code == 6
    assert str(refused.value) == (
        "group 'LOCA' repeats the heading 'LOCA_GL' (AGS4 Rule 7), so it cannot "
        "be read as a table: two columns would share one name. fix(risky=True) "
        "renames the repeat."
    )
    # `read` refuses the same group in the same words, plus its own tail.
    with pytest.raises(laterite.Ags4Error) as by_read:
        laterite.read(text=src).table("LOCA")
    assert str(by_read.value).startswith(str(refused.value)[:-1])


def test_read_typed_trims_a_padded_heading() -> None:
    """#1423: `read` trims the whitespace around a heading, and `read_typed`
    did not, so `" LOCA_GL "` bound no dictionary heading and every level read
    as absent. Trimmed before the repeat test, as `read` trims it."""
    import laterite
    from laterite.ags4 import read_typed

    padded = _TINY_AGS.replace('"LOCA_GL"', '" LOCA_GL "')
    locas = sorted(read_typed(text=padded).locas, key=lambda loc: loc.loca_id)
    assert [loc.loca_gl for loc in locas] == [12.50, 8.75]
    repeat = _TINY_AGS.replace('"LOCA_TYPE","LOCA_GL"', '"LOCA_GL"," LOCA_GL"')
    with pytest.raises(laterite.Ags4Error, match="repeats the heading 'LOCA_GL'"):
        read_typed(text=repeat)


_SAMP_WITH_LINK = (
    '"GROUP","PROJ"\n'
    '"HEADING","PROJ_ID"\n'
    '"UNIT",""\n'
    '"TYPE","ID"\n'
    '"DATA","P1"\n'
    '"GROUP","LOCA"\n'
    '"HEADING","LOCA_ID"\n'
    '"UNIT",""\n'
    '"TYPE","ID"\n'
    '"DATA","BH01"\n'
    '"GROUP","SAMP"\n'
    '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID","SAMP_LINK"\n'
    '"UNIT","","m","","","",""\n'
    '"TYPE","ID","2DP","X","PA","ID","RL"\n'
    '"DATA","BH01","1.00","1","B","S1","SAMP|BH01|1.00"\n'
)


def test_read_typed_reads_a_record_link_as_text() -> None:
    """#1443: an `RL` cell is a delimited reference (`GROUP|KEY|KEY`), text on
    every surface. The class field was typed `float`, so reading any file with
    a record link raised `TypeError` instead of returning the tree."""
    from laterite.ags4 import read_typed

    (samp,) = read_typed(text=_SAMP_WITH_LINK).locas[0].samps
    assert samp.samp_link == "SAMP|BH01|1.00"


def test_read_typed_refuses_a_file_with_no_proj_by_name() -> None:
    """#1443: no PROJ row is a named refusal, `NoProjError`. It is still the
    `RuntimeError` this raised before, so code catching that keeps working."""
    import laterite
    from laterite.ags4 import read_typed

    no_proj = _TINY_AGS.split("\n\n", 1)[1]
    with pytest.raises(laterite.NoProjError) as refused:
        read_typed(text=no_proj)
    assert isinstance(refused.value, RuntimeError)
    assert isinstance(refused.value, laterite.Ags4Error)
    assert refused.value.exit_code == 6
    assert "no PROJ row" in str(refused.value)


def test_read_typed_reports_what_the_typed_view_leaves_out() -> None:
    """#1443: with `with_report=True` the read hands back the root and, per
    group, the headings the dictionary does not give it, the cells that became
    null, the rows merged into an identical earlier one, and the orphans."""
    from laterite.ags4 import TypedRead, read_typed

    src = (
        '"GROUP","PROJ"\n'
        '"HEADING","PROJ_ID"\n'
        '"UNIT",""\n'
        '"TYPE","ID"\n'
        '"DATA","P1"\n'
        '"GROUP","LOCA"\n'
        '"HEADING","LOCA_ID","LOCA_ZZXX","LOCA_GL"\n'
        '"UNIT","","","m"\n'
        '"TYPE","ID","X","2DP"\n'
        '"DATA","BH01","a","12.50"\n'
        '"DATA","BH02","b","level"\n'
        '"DATA","BH01","c","12.50"\n'
        '"GROUP","SAMP"\n'
        '"HEADING","LOCA_ID","SAMP_TOP","SAMP_REF","SAMP_TYPE","SAMP_ID"\n'
        '"UNIT","","m","","",""\n'
        '"TYPE","ID","2DP","X","PA","ID"\n'
        '"DATA","BH99","1.00","1","B","S1"\n'
    )
    got = read_typed(text=src, with_report=True)
    assert isinstance(got, TypedRead)
    root, report, _ = got
    assert [loc.loca_id for loc in root.locas] == ["BH01", "BH02"]
    assert root.locas[1].loca_gl is None
    assert report == {
        "LOCA": {
            "headings_not_in_dictionary": ["LOCA_ZZXX"],
            "nulled_cells": [{"line": 11, "heading": "LOCA_GL", "value": "level"}],
            # Row 12 differs from row 10 only under a heading the typed view
            # does not keep, so it is the same row.
            "merged_rows": [{"line": 12, "into": 10}],
            "orphans": [],
        },
        "SAMP": {
            "headings_not_in_dictionary": [],
            "nulled_cells": [],
            "merged_rows": [],
            "orphans": [17],
        },
    }
    # Without the flag, the root alone, as before.
    assert type(read_typed(text=src)).__name__ == "PROJ"


def test_read_typed_does_not_report_file_metadata_rows_as_orphans() -> None:
    """#1443: TRAN, UNIT, TYPE, ABBR, DICT and FILE have no parent in the
    standard, but they describe the file, not the project, so the report does
    not list their rows. A second PROJ row is still an orphan."""
    from laterite.ags4 import read_typed

    src = (
        '"GROUP","PROJ"\n'
        '"HEADING","PROJ_ID"\n'
        '"UNIT",""\n'
        '"TYPE","ID"\n'
        '"DATA","P1"\n'
        '"DATA","P2"\n'
        '"GROUP","TRAN"\n'
        '"HEADING","TRAN_AGS","TRAN_DLIM","TRAN_RCON"\n'
        '"UNIT","","",""\n'
        '"TYPE","X","X","X"\n'
        '"DATA","4.1.1","|","+"\n'
        '"GROUP","UNIT"\n'
        '"HEADING","UNIT_UNIT","UNIT_DESC"\n'
        '"UNIT","",""\n'
        '"TYPE","X","X"\n'
        '"DATA","m","metre"\n'
        '"GROUP","TYPE"\n'
        '"HEADING","TYPE_TYPE","TYPE_DESC"\n'
        '"UNIT","",""\n'
        '"TYPE","X","X"\n'
        '"DATA","ID","Unique identifier"\n'
        '"GROUP","ABBR"\n'
        '"HEADING","ABBR_HDNG","ABBR_CODE"\n'
        '"UNIT","",""\n'
        '"TYPE","X","X"\n'
        '"DATA","SAMP_TYPE","B"\n'
        '"GROUP","DICT"\n'
        '"HEADING","DICT_TYPE","DICT_GRP"\n'
        '"UNIT","",""\n'
        '"TYPE","PA","X"\n'
        '"DATA","GROUP","ZZTS"\n'
        '"GROUP","FILE"\n'
        '"HEADING","FILE_FSET","FILE_NAME"\n'
        '"UNIT","",""\n'
        '"TYPE","X","X"\n'
        '"DATA","FS1","log.pdf"\n'
    )
    report = read_typed(text=src, with_report=True).report
    assert report == {
        "PROJ": {
            "headings_not_in_dictionary": [],
            "nulled_cells": [],
            "merged_rows": [],
            "orphans": [6],
        },
    }


def test_read_typed_builds_the_other_roots_beside_proj() -> None:
    """#1443: LBSG, PREM and STND have no parent in the dictionary, so they are
    roots beside PROJ, each with its children (LBST under LBSG). With the
    report they come back as ``roots``; their rows are never orphans, while an
    LBST whose LBSG is missing is one. The PROJ root is unchanged."""
    from pathlib import Path

    from laterite.ags4 import TypedRead, read_typed

    fixture = (
        Path(__file__).resolve().parents[3]
        / "rust-packages/laterite-ags4-xcheck/cases/inputs/typed_roots.ags"
    )
    assert type(read_typed(fixture)).__name__ == "PROJ"
    got = read_typed(fixture, with_report=True)
    assert isinstance(got, TypedRead)
    root, report, roots = got
    assert root.proj_id == "P1"
    assert sorted(roots) == ["LBSG", "PREM", "STND"]
    assert [g.lbsg_ref for g in roots["LBSG"]] == ["SCHED1", "SCHED2"]
    assert [t.lbst_test for t in roots["LBSG"][0].lbsts] == ["MC"]
    assert roots["LBSG"][1].lbsts == []
    assert [p.prem_comp for p in roots["PREM"]] == ["Desk study"]
    assert [s.stnd_ref for s in roots["STND"]] == ["BS 5930"]
    assert report == {
        "LBST": {
            "headings_not_in_dictionary": [],
            "nulled_cells": [],
            "merged_rows": [],
            "orphans": [37],
        },
    }
