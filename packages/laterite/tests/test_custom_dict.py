"""`--dict` custom-dictionary overlay (laterite-dev#568) on the Python surface.

The overlay lets a delivery carry a bespoke group (here `XTRA`, hung off the standard
`SAMP`) and still validate as first-class, instead of being flagged unknown. These tests
assert the OUTPUT — the count of `XTRA` findings, `report.certified`, and the
`revalidate_reason` token — never that the flag merely parses. The distinction is the
whole feature: a flag that is accepted and dropped looks identical to one that works,
right up until the findings differ.

Referenced, not copied: the dictionary + delivery fixtures are the same ones the Rust
E2E test (`custom_dict.rs`) exercises. A second copy is a second thing to drift.
"""

from __future__ import annotations

import json
from pathlib import Path

import laterite
import pytest
from laterite import _cli

_FIX = (
    Path(__file__).resolve().parents[3]
    / "rust-packages"
    / "laterite-ags4-validator"
    / "tests"
    / "fixtures"
)
_CUSTOM = _FIX / "custom_dict"
_DELIVERY = _CUSTOM / "delivery_with_xtra.ags"
_DICT_JSON = _CUSTOM / "xtra.dict.json"
_DICT_AGS = _CUSTOM / "xtra.dict.ags"
#: TRAN_AGS 4.2, validates error-clean — the file the cert round-trip mints over.
_CLEAN = _FIX / "clean_minimal.ags"


def _xtra_findings(report) -> int:
    """Findings that reference the bespoke XTRA group."""
    df = report.findings
    return df.filter((df["group"] == "XTRA") | df["desc"].str.contains("XTRA")).height


# --- library: the overlay makes a bespoke group first-class -----------------


def test_bundled_dictionary_flags_the_unknown_group():
    r = laterite.validate(str(_DELIVERY))
    assert _xtra_findings(r) > 0, (
        "the bundled dictionary must flag the unknown XTRA group"
    )


def test_dictionary_path_json_makes_xtra_valid():
    r = laterite.validate(str(_DELIVERY), dictionary=str(_DICT_JSON))
    assert _xtra_findings(r) == 0
    # A purely-additive dict overlays the latest edition; it does not become a replacement.
    assert r.dict_version == "4.2"


def test_dictionary_ags_and_json_and_bytes_agree():
    """The `.ags` spelling of the dict, its JSON twin, and raw bytes are one dictionary."""
    n_json = laterite.validate(str(_DELIVERY), dictionary=str(_DICT_JSON)).count
    n_ags = laterite.validate(str(_DELIVERY), dictionary=str(_DICT_AGS)).count
    n_bytes = laterite.validate(
        str(_DELIVERY), dictionary=_DICT_JSON.read_bytes()
    ).count
    assert n_json == n_ags == n_bytes
    # And the overlay strictly reduces findings vs the bundled dictionary.
    assert n_json < laterite.validate(str(_DELIVERY)).count


def test_dict_replace_contradicts_dict_version():
    with pytest.raises(laterite.BadDictError):
        laterite.validate(
            str(_DELIVERY),
            dictionary=str(_DICT_JSON),
            dict_replace=True,
            dict_version="4.1",
        )


def test_dict_replace_without_a_dictionary_is_refused():
    """A replacement with nothing to replace with was ignored, and the file
    judged against the bundled edition with no word said (#1416)."""
    handle = laterite.read(str(_DELIVERY))
    for call in (
        lambda: laterite.validate(str(_DELIVERY), dict_replace=True),
        lambda: laterite.fix(str(_DELIVERY), dict_replace=True),
        lambda: laterite.diff(str(_REV_A), str(_REV_B), dict_replace=True),
        lambda: laterite.merge(str(_REV_A), str(_REV_B), dict_replace=True),
        lambda: handle.validate(dict_replace=True),
        lambda: handle.fix(dict_replace=True),
        lambda: handle.certify_bytes(dict_replace=True),
    ):
        with pytest.raises(laterite.BadDictError, match="dict_replace needs --dict"):
            call()


def test_cli_dict_replace_without_dict_is_exit_5(capsys):
    assert _cli.main(["validate", str(_DELIVERY), "--dict-replace"]) == 5
    assert "needs --dict" in capsys.readouterr().err


def test_bad_dictionary_raises_bad_dict():
    with pytest.raises(laterite.BadDictError):
        laterite.validate(str(_DELIVERY), dictionary=str(_CUSTOM / "nope.json"))


#: `xtra.dict.ags` with a degree sign in one description, written in
#: windows-1252: one byte that is not UTF-8. The xcheck refusal cases' fixture.
_DICT_CP1252 = (
    Path(__file__).resolve().parents[3]
    / "rust-packages/laterite-ags4-xcheck/cases/inputs/refuse_dict_cp1252.ags"
)


@pytest.mark.parametrize("encoding", [None, "utf-8"])
def test_a_dictionary_that_is_not_utf8_is_refused(encoding):
    """It was read as U+FFFD, and the file judged against a definition the
    dictionary never held (#1385). Naming utf-8 refuses it too."""
    enc = {} if encoding is None else {"encoding": encoding}
    for call in (
        lambda: laterite.validate(str(_DELIVERY), dictionary=str(_DICT_CP1252), **enc),
        lambda: laterite.fix(str(_DELIVERY), dictionary=str(_DICT_CP1252), **enc),
        lambda: laterite.diff(
            str(_REV_A), str(_REV_B), dictionary=str(_DICT_CP1252), **enc
        ),
        lambda: laterite.merge(
            str(_REV_A), str(_REV_B), dictionary=str(_DICT_CP1252), **enc
        ),
    ):
        with pytest.raises(laterite.BadDictError, match="not valid UTF-8"):
            call()


def test_a_dictionary_is_read_in_the_encoding_the_call_names():
    """There is no separate option: the call's encoding is the dictionary's."""
    r = laterite.validate(
        str(_DELIVERY), dictionary=str(_DICT_CP1252), encoding="windows-1252"
    )
    assert _xtra_findings(r) == 0


def test_cli_a_dictionary_that_is_not_utf8_is_exit_5(capsys):
    args = ["validate", str(_DELIVERY), "--dict", str(_DICT_CP1252)]
    assert _cli.main(args) == 5
    assert "not valid UTF-8" in capsys.readouterr().err
    assert _cli.main([*args, "--encoding", "utf-8"]) == 5
    capsys.readouterr()
    assert _cli.main([*args, "--encoding", "windows-1252"]) in (0, 1)


# --- Report.revalidate_reason: the cert records which dictionary judged ------
# (O-48 record-not-contract — a dict mismatch REVALIDATES, it never hard-fails.)


def test_revalidate_reason_is_none_without_a_certificate():
    r = laterite.validate(str(_DELIVERY), dictionary=str(_DICT_JSON))
    assert r.revalidate_reason is None


def test_matching_config_uses_the_certificate(tmp_path):
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN.read_bytes())
    cert = laterite.read(str(src)).certify()
    r = laterite.read(str(src), index=str(cert)).validate().report
    assert r.certified is True
    assert r.revalidate_reason is None


def test_adding_a_dict_to_a_bare_cert_revalidates(tmp_path):
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN.read_bytes())
    cert = laterite.read(str(src)).certify()  # minted WITHOUT a custom dict
    r = (
        laterite.read(str(src), index=str(cert))
        .validate(dictionary=str(_DICT_JSON))
        .report
    )
    assert r.certified is False
    assert r.revalidate_reason == "dictionary_changed"


def test_certify_stamps_the_dict_and_a_matching_read_is_certified(tmp_path):
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN.read_bytes())
    # Mint a cert AGAINST the custom dict, then read back with the same dict.
    cert = laterite.read(str(src)).certify(dictionary=str(_DICT_JSON))
    same = (
        laterite.read(str(src), index=str(cert))
        .validate(dictionary=str(_DICT_JSON))
        .report
    )
    assert same.certified is True
    # A bare read of a dict-stamped cert cannot inherit the verdict — it revalidates.
    bare = laterite.read(str(src), index=str(cert)).validate().report
    assert bare.certified is False
    assert bare.revalidate_reason == "dictionary_changed"


# --- uvx CLI: --dict / --dict-replace, faithful to the native binary --------


def test_cli_validate_dict_overlay_removes_xtra_findings(tmp_path, capsys):
    rc = _cli.main(["validate", str(_DELIVERY), "--dict", str(_DICT_JSON), "--json"])
    out = capsys.readouterr().out
    findings = json.loads(out)["findings"]
    xtra = sum(1 for vs in findings.values() for f in vs if f.get("group") == "XTRA")
    assert xtra == 0
    # exit reflects the residual (non-XTRA) findings, not a parse failure.
    assert rc in (0, 1)


def test_cli_dict_replace_contradicts_dict_version(capsys):
    rc = _cli.main(
        [
            "validate",
            str(_DELIVERY),
            "--dict",
            str(_DICT_JSON),
            "--dict-replace",
            "--dict-version",
            "4.1",
        ]
    )
    assert rc == 5
    assert "replace" in capsys.readouterr().err.lower()


def test_cli_bad_dict_is_exit_5(capsys):
    rc = _cli.main(["validate", str(_DELIVERY), "--dict", str(_CUSTOM / "nope.json")])
    assert rc == 5


def test_cli_fix_accepts_dict(tmp_path, capsys):
    out = tmp_path / "fixed.ags"
    rc = _cli.main(
        ["fix", str(_DELIVERY), "--dict", str(_DICT_JSON), "--fix-out", str(out)]
    )
    # 0 clean / 1 residual — either way the fix ran and wrote a file, not a dict refusal.
    assert rc in (0, 1)
    assert out.is_file()


# --- fix: judged against the same dictionary as validate (#1306) -------------

#: The delivery with its one XTRA row written twice. Only the custom dictionary
#: gives XTRA a KEY, so only with it is the repeat a Rule 10a duplicate to remove.
_TWICE = _CUSTOM / "delivery_with_xtra_twice.ags"


def _rows_removed(result) -> list[int]:
    return [a["line"] for a in result.applied if a["kind"] == "remove_duplicate_row"]


def test_fix_takes_the_dictionary_validate_takes():
    assert _rows_removed(laterite.fix(str(_TWICE))) == []
    assert _rows_removed(laterite.fix(str(_TWICE), dictionary=str(_DICT_AGS))) == [26]
    assert _rows_removed(
        laterite.fix(str(_TWICE), dictionary=_DICT_JSON.read_bytes())
    ) == [26]


def test_fix_dict_replace_contradicts_dict_version():
    with pytest.raises(laterite.BadDictError):
        laterite.fix(
            str(_TWICE),
            dictionary=str(_DICT_JSON),
            dict_replace=True,
            dict_version="4.1",
        )


def test_handle_fix_takes_the_dictionary():
    ags = laterite.read(str(_TWICE))
    assert _rows_removed(ags.fix().fix_report) == []
    assert _rows_removed(ags.fix(dictionary=str(_DICT_AGS)).fix_report) == [26]


def test_handle_fix_uses_the_dictionary_the_handle_was_validated_against():
    ags = laterite.read(str(_TWICE)).validate(dictionary=str(_DICT_AGS))
    assert _rows_removed(ags.fix().fix_report) == [26]
    # A later validate without one is what the handle then carries.
    assert _rows_removed(ags.validate().fix().fix_report) == []


def test_handle_fix_uses_the_edition_a_plain_validate_used():
    """#1416: `fix` took the last validate's edition only when that run had a
    dictionary too. `certify` takes it either way, and so does `fix` now."""
    ags = laterite.read(str(_CLEAN))
    assert ags.fix().fix_report.dict_version == "4.2"  # the file's TRAN_AGS
    ags.validate(dict_version="4.1")
    assert ags.fix().fix_report.dict_version == "4.1"
    # An explicit edition still wins.
    assert ags.fix(dict_version="4.0.4").fix_report.dict_version == "4.0.4"


def test_cli_fix_dict_changes_the_fixes(tmp_path, capsys):
    def applied(*extra: str) -> list[tuple[str, int | None]]:
        out = tmp_path / "fixed.ags"
        _cli.main(["fix", str(_TWICE), *extra, "--json", "--fix-out", str(out)])
        report = json.loads(capsys.readouterr().out)
        return [(a["kind"], a["line"]) for a in report["applied"]]

    assert applied() == []
    assert applied("--dict", str(_DICT_AGS)) == [("remove_duplicate_row", 26)]


# --- diff / merge: the dictionary decides which rows are the same row (#1305) ---
#
# Two revisions of one bespoke XTRA test. Only the dictionary gives XTRA a KEY, so
# without it the revised row reads as one removal and one addition (diff) or two
# rows (merge); with it, as one changed row. Every test runs both ways and asserts
# they differ: these flags were once accepted and dropped, and a test that only
# checked a result came back could not tell.

_REV_A = _CUSTOM / "xtra_rev_a.ags"
_REV_B = _CUSTOM / "xtra_rev_b.ags"


def _xtra_delta(delta: dict) -> tuple:
    g = next(g for g in delta["groups"] if g["code"] == "XTRA")
    return g["keyed"], g["added"], g["removed"], g["changed"]


def _xtra_rows(text: str) -> int:
    section = next(s for s in text.split('"GROUP"') if s.startswith(',"XTRA"'))
    return section.count('"DATA"')


def test_diff_dictionary_keys_a_user_defined_group():
    assert _xtra_delta(laterite.diff(str(_REV_A), str(_REV_B))) == (False, 1, 1, 0)
    with_path = laterite.diff(str(_REV_A), str(_REV_B), dictionary=str(_DICT_JSON))
    assert _xtra_delta(with_path) == (True, 0, 0, 1)
    with_bytes = laterite.diff(
        str(_REV_A), str(_REV_B), dictionary=_DICT_AGS.read_bytes()
    )
    assert _xtra_delta(with_bytes) == (True, 0, 0, 1)


def test_ags4file_diff_takes_the_dictionary():
    handle = laterite.read(str(_REV_A))
    assert _xtra_delta(handle.diff(str(_REV_B))) == (False, 1, 1, 0)
    assert _xtra_delta(handle.diff(str(_REV_B), dictionary=str(_DICT_JSON))) == (
        True,
        0,
        0,
        1,
    )


def test_merge_dictionary_keys_a_user_defined_group():
    bare = laterite.merge(str(_REV_A), str(_REV_B))
    assert _xtra_rows(bare.text) == 2
    assert not any(r["group"] == "XTRA" for r in bare.revisions)

    with_dict = laterite.merge(str(_REV_A), str(_REV_B), dictionary=str(_DICT_JSON))
    assert _xtra_rows(with_dict.text) == 1
    assert any(r["group"] == "XTRA" for r in with_dict.revisions)


def test_diff_and_merge_refuse_a_dictionary_they_cannot_read():
    for call in (
        lambda: laterite.diff(str(_REV_A), str(_REV_B), dictionary="nosuch.ags"),
        lambda: laterite.merge(str(_REV_A), str(_REV_B), dictionary="nosuch.ags"),
    ):
        with pytest.raises(laterite.BadDictError):
            call()


def test_cli_diff_dict_keys_a_user_defined_group(capsys):
    args = ["diff", str(_REV_A), str(_REV_B), "--json"]
    assert _cli.main(args) == 0
    assert _xtra_delta(json.loads(capsys.readouterr().out)) == (False, 1, 1, 0)
    assert _cli.main([*args, "--dict", str(_DICT_JSON)]) == 0
    assert _xtra_delta(json.loads(capsys.readouterr().out)) == (True, 0, 0, 1)


def test_cli_merge_dict_keys_a_user_defined_group(tmp_path, capsys):
    bare, with_dict = tmp_path / "bare.ags", tmp_path / "with.ags"
    args = ["merge", str(_REV_A), str(_REV_B)]
    assert _cli.main([*args, "--out", str(bare)]) == 0
    assert _cli.main([*args, "--out", str(with_dict), "--dict", str(_DICT_JSON)]) == 0
    capsys.readouterr()
    assert _xtra_rows(bare.read_text()) == 2
    assert _xtra_rows(with_dict.read_text()) == 1


@pytest.mark.parametrize("verb", ["diff", "merge"])
def test_cli_diff_and_merge_refuse_an_unreadable_dict(verb, tmp_path, capsys):
    args = [verb, str(_REV_A), str(_REV_B), "--dict", str(_CUSTOM / "nope.json")]
    if verb == "merge":
        args += ["--out", str(tmp_path / "m.ags")]
    assert _cli.main(args) == 5
    assert "nope.json" in capsys.readouterr().err
