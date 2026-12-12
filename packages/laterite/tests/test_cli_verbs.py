"""End-to-end tests for the ``lat`` Python CLI (``laterite._cli``) — the uvx
launcher (coverage campaign P2, see ``ags-wiki/concepts/coverage-campaign.md``).

The CLI's contract is its **exit code + output**, faithful to the Rust ``lat``
binary. So every test drives ``_cli.main([...])`` exactly as a shell would and
asserts the returned exit code and the captured output — never merely that a flag
parses (the surface census exists precisely because a flag can parse and be
dropped). Exit codes: 0 clean · 1 findings · 3 not-found/io · 4 not-utf8/parse ·
5 bad-args · 6 transport/merge-clash.
"""

from __future__ import annotations

import json
import shutil
from pathlib import Path
from typing import Any

import pytest
from laterite import _cli

_FIX = (
    Path(__file__).resolve().parents[3]
    / "rust-packages"
    / "laterite-ags4-validator"
    / "tests"
    / "fixtures"
)
_CLEAN = _FIX / "clean_minimal.ags"  # error-clean, certifiable
_DIRTY = _FIX / "rule5_unquoted.ags"  # carries a Rule 5 error


def _run(capsys: Any, *argv: str) -> tuple[int, str, str]:
    """Drive the CLI as a shell would; return (exit_code, stdout, stderr)."""
    code = _cli.main(list(argv))
    cap = capsys.readouterr()
    return code, cap.out, cap.err


# --- validate (the default verb) ------------------------------------------


def test_validate_clean_exits_0(capsys: Any) -> None:
    code, out, _ = _run(capsys, "validate", str(_CLEAN))
    assert code == 0
    assert "clean" in out.lower() or "0 finding" in out.lower()


def test_bare_file_is_validate_shorthand(capsys: Any) -> None:
    """`lat <file>` with no verb is `lat validate <file>`."""
    assert _run(capsys, str(_CLEAN))[0] == 0


def test_validate_dirty_exits_1(capsys: Any) -> None:
    code, out, _ = _run(capsys, "validate", str(_DIRTY))
    assert code == 1
    assert "finding" in out.lower() or "rule" in out.lower()


def test_validate_json_is_valid_json(capsys: Any) -> None:
    code, out, _ = _run(capsys, "validate", "--json", str(_DIRTY))
    assert code == 1
    payload = json.loads(out)  # must be a single valid JSON document
    assert isinstance(payload, (dict, list))


def test_validate_ndjson_lines_are_each_json(capsys: Any) -> None:
    code, out, _ = _run(capsys, "validate", "--ndjson", str(_DIRTY))
    assert code == 1
    lines = [ln for ln in out.splitlines() if ln.strip()]
    assert lines and all(json.loads(ln) for ln in lines)


def test_validate_missing_file_exits_3(capsys: Any, tmp_path: Any) -> None:
    code, _, err = _run(capsys, "validate", str(tmp_path / "nope.ags"))
    assert code == 3
    assert "error" in err.lower()


# --- main() dispatch + argument errors ------------------------------------


def test_json_and_ndjson_mutually_exclusive(capsys: Any) -> None:
    code, _, err = _run(capsys, "validate", "--json", "--ndjson", str(_CLEAN))
    assert code == 5
    assert "'--json' cannot be used with '--ndjson'" in err


def test_no_subcommand_exits_5(capsys: Any) -> None:
    code, _, err = _run(capsys)
    assert code == 5
    assert "required" in err.lower()


def test_unexpected_argument_exits_5(capsys: Any) -> None:
    code, _, _ = _run(capsys, "validate", str(_CLEAN), "--no-such-flag")
    assert code == 5


def test_readme_exits_0(capsys: Any) -> None:
    code, out, _ = _run(capsys, "--readme")
    assert code == 0
    assert out.strip()


def test_census_emits_verbs(capsys: Any) -> None:
    code, out, _ = _run(capsys, "census")
    assert code == 0
    payload = json.loads(out)
    # the census reflects the parser — validate/read/merge must be present.
    blob = json.dumps(payload)
    assert "validate" in blob and "merge" in blob


# --- rules ----------------------------------------------------------------


def test_rules_table(capsys: Any) -> None:
    code, out, _ = _run(capsys, "rules")
    assert code == 0
    assert "Rule" in out and "Severity" in out


def test_rules_json(capsys: Any) -> None:
    code, out, _ = _run(capsys, "rules", "--json")
    assert code == 0
    assert "rules" in json.loads(out)


# --- read -----------------------------------------------------------------


def test_read_lists_groups(capsys: Any) -> None:
    code, out, _ = _run(capsys, "read", str(_CLEAN))
    assert code == 0
    assert "PROJ" in out  # Rule 13 guarantees a PROJ group in a clean file


def test_read_groups_json(capsys: Any) -> None:
    code, out, _ = _run(capsys, "read", "--json", str(_CLEAN))
    assert code == 0
    assert "PROJ" in json.loads(out)


@pytest.mark.parametrize("flag", [None, "--json", "--csv"])
def test_read_single_group(capsys: Any, flag: str | None) -> None:
    argv = ["read", str(_CLEAN), "PROJ"] + ([flag] if flag else [])
    code, out, _ = _run(capsys, *argv)
    assert code == 0
    assert "PROJ_ID" in out


def test_read_unknown_group_exits_4(capsys: Any) -> None:
    code, _, err = _run(capsys, "read", str(_CLEAN), "ZZZZ")
    assert code == 4
    assert "not found" in err.lower()


def test_read_missing_file_exits_3(capsys: Any, tmp_path: Any) -> None:
    assert _run(capsys, "read", str(tmp_path / "no.ags"))[0] == 3


# --- diff -----------------------------------------------------------------


def test_diff_identical_files(capsys: Any) -> None:
    code, out, _ = _run(capsys, "diff", str(_CLEAN), str(_CLEAN))
    assert code == 0
    assert "total:" in out


def test_diff_json(capsys: Any) -> None:
    code, out, _ = _run(capsys, "diff", "--json", str(_CLEAN), str(_CLEAN))
    assert code == 0
    assert "groups" in json.loads(out)


def test_diff_missing_file_exits_3(capsys: Any, tmp_path: Any) -> None:
    assert _run(capsys, "diff", str(_CLEAN), str(tmp_path / "no.ags"))[0] == 3


# --- merge ----------------------------------------------------------------


def test_merge_two_files(capsys: Any, tmp_path: Any) -> None:
    out_ags = tmp_path / "merged.ags"
    code, _, _ = _run(capsys, "merge", str(_CLEAN), str(_CLEAN), "--out", str(out_ags))
    assert code == 0
    assert out_ags.exists() and out_ags.stat().st_size > 0


def test_merge_tran_description_and_remarks_reach_the_merged_file(
    capsys: Any, tmp_path: Any
) -> None:
    """``--tran-description`` / ``--tran-remarks`` on THIS launcher, not just the
    binary.

    The two are OTHER headings, so they sit outside ``_tran_from_args``'s
    all-five-or-none rule and travel a different arm of it. The census now pins
    that all three launchers DECLARE the flags; this pins that this one acts on
    them, by reading the bytes it wrote.
    """
    out_ags = tmp_path / "stamped.ags"
    code, _, _ = _run(
        capsys,
        "merge",
        str(_CLEAN),
        str(_CLEAN),
        "--out",
        str(out_ags),
        "--tran-issue",
        "9",
        "--tran-date",
        "2024-06-01",
        "--tran-producer",
        "Merger",
        "--tran-recipient",
        "Client",
        "--tran-status",
        "Merged",
        "--tran-description",
        "Combined ground investigation",
        "--tran-remarks",
        "Supersedes the first issue",
    )
    assert code == 0
    merged = out_ags.read_text(encoding="utf-8")
    assert "Combined ground investigation" in merged
    assert "Supersedes the first issue" in merged


def test_merge_a_partial_tran_stamp_exits_5_in_the_binarys_words(
    capsys: Any, tmp_path: Any
) -> None:
    """#1417: SystemExit's 1, in words the binary does not print. Now exit 5,
    the binary's two lines."""
    out = tmp_path / "m.ags"
    code, _, err = _run(
        capsys,
        "merge",
        str(_CLEAN),
        str(_CLEAN),
        "--out",
        str(out),
        "--tran-issue",
        "1",
    )
    assert code == 5
    assert err == (
        "error: incomplete TRAN: missing date, producer, recipient, status. All "
        "five are REQUIRED headings (TRAN_ISNO/DATE/PROD/RECV/STAT), so a partial "
        "stamp would emit a TRAN that fails Rule 10b. Supply all five, or none to "
        "omit TRAN and let Rule 14 report the gap.\n"
        "       flags: --tran-issue --tran-date --tran-producer --tran-recipient "
        "--tran-status\n"
    )
    assert not out.exists()


def test_read_a_data_row_before_any_group_exits_4(capsys: Any) -> None:
    """#1417: a structure the codec cannot walk is not AGS4 to read, exit 4, as
    the binary and the Rust crate number it. This said 6."""
    f = str(_FIX.parents[2] / "laterite-ags4-xcheck/cases/inputs/data_before_group.ags")
    for argv in (["read", f], ["read", f, "PROJ"]):
        code, out, err = _run(capsys, *argv)
        assert (code, out) == (4, ""), argv
        assert err == "error: schema error: DATA row before any GROUP\n"


def test_merge_revision_audit_renders_like_the_rust_binary(
    capsys: Any, tmp_path: Any
) -> None:
    """#373: the audit line's lists print Rust-``{:?}``-style — ``["X"]``, never
    Python's ``['X']``.

    This launcher's whole contract is byte-faithful output to the shipped
    binary, and this line is where it silently wasn't: no test ever merged two
    files that actually DIFFER, so the revision audit had never been rendered
    by anything, and an interpolated Python list repr sat there unobserved.
    The fixture pair changes one cell under the same KEY, which is exactly one
    revision."""
    base = tmp_path / "base.ags"
    rev = tmp_path / "rev.ags"
    base.write_bytes(_CLEAN.read_bytes())
    # The same file with one non-KEY cell changed, so the KEY matches and the
    # later file wins a content revision.
    revised = _CLEAN.read_bytes().replace(
        b"Clean minimal AGS4 fixture", b"Revised-title AGS4 fixture"
    )
    assert revised != _CLEAN.read_bytes(), "the edit missed — fixture changed?"
    rev.write_bytes(revised)
    out_ags = tmp_path / "merged.ags"

    code, out, _ = _run(capsys, "merge", str(base), str(rev), "--out", str(out_ags))
    assert code == 0
    assert "row revision(s):" in out, f"the merge produced no revision:\n{out}"

    audit = next(line for line in out.splitlines() if "changed" in line)
    assert '["' in audit and "['" not in audit, (
        "the audit must render lists the way the Rust binary's {:?} does "
        f"(#373): {audit!r}"
    )


def test_merge_needs_two_files_exits_5(capsys: Any, tmp_path: Any) -> None:
    code, _, err = _run(capsys, "merge", str(_CLEAN), "--out", str(tmp_path / "m.ags"))
    assert code == 5
    assert "2 values required by '<FILES> <FILES>...'" in err


def test_merge_missing_file_exits_3(capsys: Any, tmp_path: Any) -> None:
    code, _, _ = _run(
        capsys,
        "merge",
        str(_CLEAN),
        str(tmp_path / "no.ags"),
        "--out",
        str(tmp_path / "m.ags"),
    )
    assert code == 3


def test_diff_and_merge_refuse_excess_fields_unless_truncated(
    capsys: Any, tmp_path: Any
) -> None:
    """#1423: `lat diff` and `lat merge` refuse a row with more fields than
    headings, exit 6 in `lat read`'s sentence naming the flag, as the binary
    does; `--truncate-excess-fields` compares or merges it without them."""
    from laterite import _laterite_native as native

    excess = str(
        _FIX.parents[2] / "laterite-ags4-xcheck/cases/inputs/excess_fields.ags"
    )
    refusal = native.excess_fields_refusal("LOCA", 11, 3, 2).replace(
        "truncate_excess_fields=True", "--truncate-excess-fields"
    )
    out = str(tmp_path / "m.ags")
    for argv in (["diff", excess, excess], ["merge", excess, excess, "--out", out]):
        code, _, err = _run(capsys, *argv)
        assert (code, err) == (6, f"error: {refusal}\n"), argv
        assert "truncate_excess_fields" not in err
        assert _run(capsys, *argv, "--truncate-excess-fields")[0] == 0, argv


# --- certify --------------------------------------------------------------


def test_certify_clean_writes_cert(capsys: Any, tmp_path: Any) -> None:
    src = tmp_path / "clean.ags"
    shutil.copyfile(_CLEAN, src)
    cert = tmp_path / "clean.ags.idx"
    code, out, _ = _run(capsys, "certify", str(src), "--out", str(cert))
    assert code == 0
    assert cert.exists()
    assert "certificate written" in out


def test_certify_dirty_refused_exits_1(capsys: Any, tmp_path: Any) -> None:
    src = tmp_path / "dirty.ags"
    shutil.copyfile(_DIRTY, src)
    code, _, err = _run(capsys, "certify", str(src), "--out", str(tmp_path / "d.idx"))
    assert code == 1
    assert "certify" in err.lower()


def test_certify_missing_file_exits_3(capsys: Any, tmp_path: Any) -> None:
    assert _run(capsys, "certify", str(tmp_path / "no.ags"))[0] == 3


def _bad_dictionaries(tmp_path: Any) -> dict[str, Path]:
    """One of each kind of dictionary a caller can hand over that is no dictionary."""
    not_utf8 = tmp_path / "not_utf8.ags"
    not_utf8.write_bytes(
        b'"GROUP","DICT"\r\n"HEADING","DICT_DESC"\r\n"DATA","\xb0"\r\n'
    )
    unparseable = tmp_path / "bad.json"
    unparseable.write_text("this is not a dictionary\n")
    return {
        "unparseable": unparseable,
        "not_utf8": not_utf8,
        "not_a_dictionary": _CLEAN,
    }


@pytest.mark.parametrize("kind", ["unparseable", "not_utf8", "not_a_dictionary"])
def test_certify_bad_dictionary_exits_5_as_validate_does(
    capsys: Any, tmp_path: Any, kind: str
) -> None:
    """#1389: a dictionary the call cannot use is the caller's argument (5, as
    `lat validate` answers it), not a file the mint declines to certify (1)."""
    d = str(_bad_dictionaries(tmp_path)[kind])
    assert _run(capsys, "validate", str(_CLEAN), "--dict", d)[0] == 5
    cert = tmp_path / "o.idx"
    code, _, err = _run(capsys, "certify", str(_CLEAN), "--dict", d, "--out", str(cert))
    assert code == 5
    assert "cannot certify" not in err
    assert not cert.exists()


def test_certify_bad_dictionary_is_bad_dict_error_in_the_library(tmp_path: Any) -> None:
    import laterite

    d = _bad_dictionaries(tmp_path)["unparseable"]
    with pytest.raises(laterite.BadDictError) as e:
        laterite.read(_CLEAN).certify_bytes(dictionary=d)
    assert e.value.exit_code == 5


# An AGS4-shaped file whose TRAN_AGS names AGS 3.1: it reads, and an edition
# nothing can judge it against is refused.
_TRAN_AGS3 = (
    _FIX.parents[2]
    / "laterite-ags4-xcheck"
    / "cases"
    / "inputs"
    / "refuse_tran_ags3.ags"
)


def test_certify_ags3_is_unsupported_edition_as_validate_says(
    capsys: Any, tmp_path: Any
) -> None:
    """#1394: the library raised a kindless `Ags4Error` and this `lat` exited 1;
    `validate` and the binary's `certify` say unsupported edition, exit 4."""
    import laterite

    for mint in (
        lambda f: f.certify_bytes(),
        lambda f: f.certify(tmp_path / "lib.ags.idx"),
    ):
        with pytest.raises(laterite.UnsupportedEditionError) as e:
            mint(laterite.read(_TRAN_AGS3))
        assert e.value.exit_code == 4
    assert _run(capsys, "validate", str(_TRAN_AGS3))[0] == 4
    cert = tmp_path / "o.ags.idx"
    code, _, err = _run(capsys, "certify", str(_TRAN_AGS3), "--out", str(cert))
    assert code == 4
    assert "cannot certify" not in err
    assert not cert.exists()


# --- fix ------------------------------------------------------------------


def test_fix_writes_sibling(capsys: Any, tmp_path: Any) -> None:
    src = tmp_path / "dirty.ags"
    shutil.copyfile(_DIRTY, src)
    code, _, _ = _run(capsys, "fix", str(src))
    assert code in (0, 1)  # 0 clean after fix, 1 residual
    assert (tmp_path / "dirty.fixed.ags").exists()


def test_fix_json(capsys: Any, tmp_path: Any) -> None:
    src = tmp_path / "dirty.ags"
    shutil.copyfile(_DIRTY, src)
    code, out, _ = _run(capsys, "fix", "--json", str(src))
    assert code in (0, 1)
    report = json.loads(out)
    assert set(report) >= {"file", "dest", "applied", "residual"}


def test_fix_in_place_and_fix_out_mutually_exclusive(
    capsys: Any, tmp_path: Any
) -> None:
    src = tmp_path / "dirty.ags"
    shutil.copyfile(_DIRTY, src)
    code, _, err = _run(
        capsys, "fix", str(src), "--in-place", "--fix-out", str(tmp_path / "o.ags")
    )
    assert code == 5
    assert "'--in-place' cannot be used with '--fix-out <PATH>'" in err
    assert src.read_bytes() == _DIRTY.read_bytes()


# --- pack / unpack round-trip ---------------------------------------------


def test_pack_unpack_round_trip(capsys: Any, tmp_path: Any) -> None:
    src = tmp_path / "in.ags"
    shutil.copyfile(_CLEAN, src)
    packed = tmp_path / "in.ags.zst"
    unpacked = tmp_path / "out.ags"
    assert _run(capsys, "pack", str(src), str(packed))[0] == 0
    assert packed.exists()
    assert _run(capsys, "unpack", str(packed), str(unpacked))[0] == 0
    assert unpacked.read_bytes() == src.read_bytes()


def test_pack_missing_file_exits_3(capsys: Any, tmp_path: Any) -> None:
    code, _, _ = _run(capsys, "pack", str(tmp_path / "no.ags"), str(tmp_path / "o.zst"))
    assert code == 3


# --- `--level` / `--log-n` values (#1283) ----------------------------------
# argparse's `type=int` refused a non-number but passed any integer on, so a level
# zstd does not have was clamped and packed at a level nobody asked for, exit 0.


@pytest.mark.parametrize("level", ["23", "999", "-131073", "abc", "1.5", ""])
def test_pack_refuses_a_level_zstd_does_not_have(
    capsys: Any, tmp_path: Any, level: str
) -> None:
    out = tmp_path / "o.zst"
    code, _, err = _run(capsys, "pack", str(_CLEAN), str(out), f"--level={level}")
    assert code == 5
    assert "--level" in err
    assert not out.exists()


@pytest.mark.parametrize(
    "flag", [["--level=22"], ["--level=0"], ["--level=-1"], ["--level", "-1"]]
)
def test_pack_accepts_every_level_zstd_has(
    capsys: Any, tmp_path: Any, flag: list[str]
) -> None:
    """Both ends of zstd's range, 0 (its own default) and a negative (fast) level."""
    packed, back = tmp_path / "o.zst", tmp_path / "back.ags"
    assert _run(capsys, "pack", str(_CLEAN), str(packed), *flag)[0] == 0
    assert _run(capsys, "unpack", str(packed), str(back))[0] == 0
    assert back.read_bytes() == _CLEAN.read_bytes()


def test_pack_accepts_zstds_minimum_level(capsys: Any, tmp_path: Any) -> None:
    out = tmp_path / "o.zst"
    assert _run(capsys, "pack", str(_CLEAN), str(out), "--level=-131072")[0] == 0


def test_lock_refuses_a_level_zstd_does_not_have(capsys: Any, tmp_path: Any) -> None:
    out = tmp_path / "o.age"
    code, _, err = _run(capsys, "lock", str(_CLEAN), str(out), "--level", "999")
    assert code == 5
    assert "--level" in err
    assert not out.exists()


@pytest.mark.parametrize(
    "log_n", ["abc", "1.5", "-1", "256", "300", "", "0", "21", "255"]
)
def test_lock_refuses_a_log_n_outside_the_usable_range(
    capsys: Any, tmp_path: Any, monkeypatch: Any, log_n: str
) -> None:
    """Refused as an argument (exit 5), before a passphrase is asked for. That
    includes a whole number scrypt cannot use (0, 21 to 255): those reached the
    library and exited 6, so one bad flag had two exit codes."""
    monkeypatch.delenv("LAT_TRANSPORT_PASSWORD", raising=False)
    out = tmp_path / "o.age"
    code, _, err = _run(capsys, "lock", str(_CLEAN), str(out), f"--log-n={log_n}")
    assert code == 5
    assert "--log-n" in err
    assert not out.exists()


# --- the text of a refused flag value (#1288) -------------------------------
# The three `lat` programs agreed these are exit 5 and each said so in its own
# parser's words. The lines below are the Rust binary's (clap's); its own
# `cli_verbs.rs` and the Node suite pin the same text.

_TIP = "\n\nFor more information, try '--help'.\n"
_OPERANDS = {"pack": 2, "lock": 2, "validate": 1}


@pytest.mark.parametrize(
    ("verb", "flag", "first"),
    [
        (
            "pack",
            "--level=abc",
            "invalid value 'abc' for '--level <LEVEL>': invalid digit found in string",
        ),
        (
            "pack",
            "--level=1.5",
            "invalid value '1.5' for '--level <LEVEL>': invalid digit found in string",
        ),
        (
            "pack",
            "--level=999",
            "invalid value '999' for '--level <LEVEL>': 999 is not in -131072..=22",
        ),
        (
            "pack",
            "--level=",
            "invalid value '' for '--level <LEVEL>': "
            "cannot parse integer from empty string",
        ),
        (
            "pack",
            "--level=99999999999999999999",
            "invalid value '99999999999999999999' for '--level <LEVEL>': "
            "number too large to fit in target type",
        ),
        (
            "pack",
            "--level=-99999999999999999999",
            "invalid value '-99999999999999999999' for '--level <LEVEL>': "
            "number too small to fit in target type",
        ),
        (
            "lock",
            "--log-n=abc",
            "invalid value 'abc' for '--log-n <N>': invalid digit found in string",
        ),
        (
            "lock",
            "--log-n=0",
            "invalid value '0' for '--log-n <N>': 0 is not in 1..=20",
        ),
        (
            "lock",
            "--log-n=21",
            "invalid value '21' for '--log-n <N>': 21 is not in 1..=20",
        ),
        (
            "lock",
            "--log-n=300",
            "invalid value '300' for '--log-n <N>': 300 is not in 1..=20",
        ),
        (
            "validate",
            "--max-findings-per-rule=-1",
            "invalid value '-1' for '--max-findings-per-rule <N>': "
            "invalid digit found in string",
        ),
        (
            "validate",
            "--max-findings-per-rule=99999999999999999999999",
            "invalid value '99999999999999999999999' for "
            "'--max-findings-per-rule <N>': number too large to fit in target type",
        ),
        # After a space a negative number is still the flag's value, on a flag
        # no negative is valid for too.
        (
            "lock",
            "--log-n -1",
            "invalid value '-1' for '--log-n <N>': -1 is not in 1..=20",
        ),
        (
            "validate",
            "--max-findings-per-rule -1",
            "invalid value '-1' for '--max-findings-per-rule <N>': "
            "invalid digit found in string",
        ),
    ],
)
def test_an_invalid_number_is_refused_in_the_binarys_words(
    capsys: Any, tmp_path: Any, verb: str, flag: str, first: str
) -> None:
    operands = [str(_CLEAN), str(tmp_path / "never")][: _OPERANDS[verb]]
    code, _, err = _run(capsys, verb, *operands, *flag.split())
    assert code == 5
    assert err == f"error: {first}{_TIP}"
    assert not (tmp_path / "never").exists()


#: The name the binary shows each value flag's value with, as the surface census
#: records it (#1442): the launcher reads the same table through its binding, and
#: the census is what holds it to the binary.
_VALUE_NAMES = {
    key.split(" ", 1)[1]: name
    for key, name in json.loads(
        (Path(__file__).resolve().parents[3] / "surface-census.json").read_text("utf-8")
    )["surfaces"]["cli-native"]["value_names"].items()
}


def _value_flags() -> list[tuple[str, str]]:
    """Every (verb, flag) that takes a value, asked of the launcher's own parser."""
    return [
        (v["verb"], a["name"])
        for v in _cli.census()["verbs"]
        for a in v["args"]
        if a["takes_value"] and a["name"].startswith("--")
    ]


def test_every_value_flag_has_the_binarys_value_name() -> None:
    """A flag added without one would be refused under a name clap never prints."""
    assert {flag for _, flag in _value_flags()} == set(_VALUE_NAMES)


@pytest.mark.parametrize(("verb", "flag"), _value_flags())
@pytest.mark.parametrize("after", [[], ["--quiet"]], ids=["last", "before-a-flag"])
def test_a_value_flag_given_no_value_is_refused_in_the_binarys_words(
    capsys: Any, verb: str, flag: str, after: list[str]
) -> None:
    code, _, err = _run(capsys, verb, flag, *after)
    assert code == 5
    lines = err.split("\n")
    assert lines[0] == (
        f"error: a value is required for '{flag} <{_VALUE_NAMES[flag]}>' "
        "but none was supplied"
    )
    assert err.endswith(_TIP)


def test_a_mode_flag_given_no_value_lists_its_modes_and_an_edition_does_not(
    capsys: Any,
) -> None:
    """clap lists a closed set under the first line. `--dict-version` is text to
    clap, which leaves a bad edition to the engine, so it lists nothing."""
    _, _, err = _run(capsys, "merge", "--on-type-clash")
    assert err == (
        "error: a value is required for '--on-type-clash <MODE>' "
        "but none was supplied\n"
        f"  [possible values: error, promote, coerce, widen, round]{_TIP}"
    )
    _, _, err = _run(capsys, "validate", "--dict-version")
    assert err == (
        "error: a value is required for '--dict-version <V>' "
        f"but none was supplied{_TIP}"
    )


# --- a value outside a flag's closed set, and an empty value (#1296) ---------
# Exit 5 on all three already, in three sets of words; an empty value was worse,
# read as the flag being absent. The text is the Rust binary's, pinned in its
# own `cli_verbs.rs` and in the Node suite too.

#: The rule labels `fix --only` / `--exclude` take, in the order the binary lists
#: them (#1310).
_FIXABLE = "1, 2a, 4, 5, 6, 7, 8, 10a, 11a, 11b, 16"

#: Every flag with a closed set, and the set in the order the binary lists it.
_CLOSED_SETS = [
    ("fix", "--exclude", _FIXABLE),
    ("fix", "--on-code-case", "keep, standard"),
    ("fix", "--on-date-mismatch", "values, unit"),
    ("fix", "--only", _FIXABLE),
    ("merge", "--dict-rows", "keep, prune"),
    ("merge", "--mode", "autofix, report, strict"),
    ("merge", "--on-code-case", "keep, standard"),
    ("merge", "--on-missing-tran", "reconcile, error"),
    ("merge", "--on-type-clash", "error, promote, coerce, widen, round"),
    ("merge", "--row-order", "input, key"),
]


def _runnable(verb: str, tmp_path: Any) -> list[str]:
    """A command line for `verb` that would run, writing only under `tmp_path`."""
    if verb == "fix":
        return ["fix", str(_CLEAN), "--fix-out", str(tmp_path / "never.ags")]
    return ["merge", str(_CLEAN), str(_CLEAN), "--out", str(tmp_path / "never.ags")]


def test_every_closed_set_flag_is_pinned() -> None:
    """A mode flag added to the parser without a row above would go unpinned.
    `--dict-version` is not one: it is text to clap, refused by the engine."""
    assert sorted((verb, flag) for verb, flag, _ in _CLOSED_SETS) == sorted(
        (v["verb"], a["name"])
        for v in _cli.census()["verbs"]
        for a in v["args"]
        if a["values"] and a["name"] != "--dict-version"
    )


@pytest.mark.parametrize(("verb", "flag", "listed"), _CLOSED_SETS)
@pytest.mark.parametrize("value", ["bogus", "a b", "KEEP"])
def test_a_value_outside_the_set_is_refused_in_the_binarys_words(
    capsys: Any, tmp_path: Any, verb: str, flag: str, listed: str, value: str
) -> None:
    code, out, err = _run(capsys, *_runnable(verb, tmp_path), flag, value)
    assert code == 5
    assert err == (
        f"error: invalid value '{value}' for '{flag} <{_VALUE_NAMES[flag]}>'\n"
        f"  [possible values: {listed}]{_TIP}"
    )
    assert out == ""
    assert not (tmp_path / "never.ags").exists()


@pytest.mark.parametrize(
    ("verb", "flag", "value", "similar"),
    [
        ("merge", "--on-type-clash", "erro", "error"),
        ("merge", "--on-type-clash", "promot", "promote"),
        ("merge", "--on-type-clash", "rond", "round"),
        ("merge", "--on-type-clash", "coerse", "coerce"),
        ("merge", "--on-missing-tran", "reconcil", "reconcile"),
        ("merge", "--row-order", "keys", "key"),
        ("merge", "--dict-rows", "prun", "prune"),
        ("fix", "--on-code-case", "standrad", "standard"),
        ("fix", "--on-date-mismatch", "value", "values"),
        ("fix", "--on-date-mismatch", "units", "unit"),
    ],
)
def test_a_near_miss_gets_the_binarys_tip(
    capsys: Any, tmp_path: Any, verb: str, flag: str, value: str, similar: str
) -> None:
    """clap names the closest mode when one is close enough. The measure is its
    own (Jaro similarity above 0.7), so the tip appears for the same values."""
    listed = next(ls for v, f, ls in _CLOSED_SETS if (v, f) == (verb, flag))
    code, _, err = _run(capsys, *_runnable(verb, tmp_path), flag, value)
    assert code == 5
    assert err == (
        f"error: invalid value '{value}' for '{flag} <{_VALUE_NAMES[flag]}>'\n"
        f"  [possible values: {listed}]\n\n"
        f"  tip: a similar value exists: '{similar}'{_TIP}"
    )


_INTEGER_FLAGS = {
    "--level",
    "--log-n",
    "--max-findings-per-rule",
    "--max-rows-per-group",
}
#: The flags whose value is a comma-separated list: an empty one is an empty
#: item, refused as a value not supplied (#1310).
_LIST_FLAGS = {"--exclude", "--groups", "--only"}


@pytest.mark.parametrize(("verb", "flag"), _value_flags())
@pytest.mark.parametrize("form", ["=", " "], ids=["equals", "separate"])
def test_an_empty_value_is_refused_where_the_binary_refuses_it(
    capsys: Any, verb: str, flag: str, form: str
) -> None:
    """`--out=` and `--out ''`. clap refuses an empty path and an empty mode as a
    value not supplied, and an empty number as not a number. It takes empty
    text (`--encoding=`, `--tran-status=`), so those are not refused here."""
    argv = [f"{flag}="] if form == "=" else [flag, ""]
    code, out, err = _run(capsys, verb, *argv)
    name = _VALUE_NAMES[flag]
    listed = next((ls for v, f, ls in _CLOSED_SETS if (v, f) == (verb, flag)), None)
    if flag in _INTEGER_FLAGS:
        first = (
            f"invalid value '' for '{flag} <{name}>': "
            "cannot parse integer from empty string"
        )
    elif name == "PATH" or listed or flag in _LIST_FLAGS:
        first = f"a value is required for '{flag} <{name}>' but none was supplied"
    else:
        assert "a value is required for '--" not in err
        return
    assert code == 5
    assert err == (
        f"error: {first}"
        + (f"\n  [possible values: {listed}]" if listed else "")
        + _TIP
    )
    assert out == ""


def test_an_empty_path_is_refused_before_the_verb_runs(
    capsys: Any, tmp_path: Any
) -> None:
    """Each of these ran as if the flag were absent and exited 0."""
    src = tmp_path / "clean.ags"
    shutil.copyfile(_CLEAN, src)
    for argv in (
        ["validate", str(src), "--index="],
        ["validate", str(src), "--out", ""],
        ["certify", str(src), "--out="],
        ["fix", str(src), "--fix-out="],
        ["read", str(src), "--out="],
    ):
        code, out, _ = _run(capsys, *argv)
        assert (code, out) == (5, ""), argv
    assert sorted(p.name for p in tmp_path.iterdir()) == ["clean.ags"]


@pytest.mark.parametrize("flag", ["--dict-version=", "--encoding="])
def test_empty_text_is_a_value_as_on_the_binary(capsys: Any, flag: str) -> None:
    """clap takes these as text and the engine reads an empty one as not given.
    `--dict-version=` was refused here as an invalid choice."""
    assert _run(capsys, "validate", str(_CLEAN), flag)[0] == 0


def test_an_edition_is_read_as_the_engine_reads_it(capsys: Any) -> None:
    """Text to clap, so the engine refuses a bad one, in its words and with the
    flag's name in front. It also trims, so ` 4.1 ` is an edition."""
    code, _, err = _run(capsys, "validate", str(_CLEAN), "--dict-version", "bogus")
    assert code == 5
    editions = "|".join(_cli.census()["editions"])
    assert err == (
        f'error: --dict-version: unknown edition "bogus"; expected auto|{editions}\n'
    )
    assert _run(capsys, "validate", str(_CLEAN), "--dict-version", " 4.1 ")[0] == 0


@pytest.mark.parametrize("flag", ["--level=+5", "--level=007"])
def test_pack_reads_a_level_as_the_binary_does(
    capsys: Any, tmp_path: Any, flag: str
) -> None:
    """Rust's integer parse takes a leading `+` and leading zeros, so the binary
    does. Refusing them here had no words of the binary's to use."""
    assert _run(capsys, "pack", str(_CLEAN), str(tmp_path / "o.zst"), flag)[0] == 0


# --- lock / unlock round-trip ---------------------------------------------


def test_lock_unlock_round_trip(capsys: Any, tmp_path: Any) -> None:
    src = tmp_path / "in.ags"
    shutil.copyfile(_CLEAN, src)
    pwfile = tmp_path / "pw.txt"
    pwfile.write_text("correct horse", encoding="utf-8")
    locked = tmp_path / "in.ags.age"
    unlocked = tmp_path / "out.ags"
    # --log-n 2 keeps scrypt cheap so the test stays fast.
    assert (
        _run(
            capsys,
            "lock",
            str(src),
            str(locked),
            "--password-file",
            str(pwfile),
            "--log-n",
            "2",
        )[0]
        == 0
    )
    assert locked.exists()
    assert (
        _run(
            capsys, "unlock", str(locked), str(unlocked), "--password-file", str(pwfile)
        )[0]
        == 0
    )
    assert unlocked.read_bytes() == src.read_bytes()


def test_lock_missing_file_exits_3(capsys: Any, tmp_path: Any) -> None:
    pwfile = tmp_path / "pw.txt"
    pwfile.write_text("x", encoding="utf-8")
    code, _, _ = _run(
        capsys,
        "lock",
        str(tmp_path / "no.ags"),
        str(tmp_path / "o.age"),
        "--password-file",
        str(pwfile),
    )
    assert code == 3


def test_missing_password_file_exits_3_in_the_binarys_words(
    capsys: Any, tmp_path: Any
) -> None:
    """#1426: a traceback and exit 1 here, exit 6 on Node; the binary's exit 3."""
    pw = tmp_path / "no-such.pw"
    for verb in ("lock", "unlock"):
        code, _, err = _run(
            capsys,
            verb,
            str(_CLEAN),
            str(tmp_path / "o.out"),
            "--password-file",
            str(pw),
        )
        assert code == 3
        assert err == (
            f"error: --password-file {pw}: No such file or directory (os error 2)\n"
        )


# --- excel round-trip + direction inference -------------------------------


def test_excel_export_then_import(capsys: Any, tmp_path: Any) -> None:
    xlsx = tmp_path / "out.xlsx"
    back = tmp_path / "back.ags"
    assert _run(capsys, "excel", str(_CLEAN), str(xlsx))[0] == 0  # → .xlsx = export
    assert xlsx.exists()
    assert _run(capsys, "excel", str(xlsx), str(back), "--import")[0] == 0
    assert back.exists()


def test_excel_undecidable_direction_exits_5(capsys: Any, tmp_path: Any) -> None:
    code, _, err = _run(capsys, "excel", str(_CLEAN), str(tmp_path / "out.dat"))
    assert code == 5
    assert "infer direction" in err


def test_excel_missing_file_exits_3(capsys: Any, tmp_path: Any) -> None:
    assert (
        _run(capsys, "excel", str(tmp_path / "no.ags"), str(tmp_path / "o.xlsx"))[0]
        == 3
    )


# --- a flag given twice, and two flags that cannot be used together (#1296) ---
# The binary refused both, exit 5. This launcher kept the last of a repeated flag
# and ran, and worded a refused pair its own way where it refused it at all. The
# text is the Rust binary's, pinned in the Node suite too and compared across
# the three by `tools/xcheck/check_cli_content.py`.

#: The operands of each verb as clap writes them in its usage line.
_USAGE_OPERANDS = {
    "certify": " <FILE>",
    "diff": " <FILE> <OTHER>",
    "excel": " <INPUT> <OUTPUT>",
    "fix": " <FILE>",
    "lock": " <INPUT> <OUTPUT>",
    "merge": " --out <PATH> <FILES> <FILES>...",
    "pack": " <INPUT> <OUTPUT>",
    "read": " <FILE> [GROUP]",
    "rules": "",
    "unlock": " <INPUT> <OUTPUT>",
    "unpack": " <INPUT> <OUTPUT>",
    "validate": " <FILE>",
}


def _every_flag() -> list[tuple[str, str, list[str]]]:
    """Every (verb, flag, a value it takes) the launcher's own parser declares,
    `--quiet` included: it is declared once and reaches every verb."""
    census = _cli.census()
    out = []
    for v in census["verbs"]:
        for a in [*v["args"], *census["global_args"]]:
            if not a["name"].startswith("--"):
                continue
            if not a["takes_value"]:
                value = []
            elif a["values"]:
                value = [a["values"][0]]
            else:
                value = ["3"] if a["name"] in _WHOLE_NUMBERS else ["x"]
            out.append((v["verb"], a["name"], value))
    return out


_WHOLE_NUMBERS = {
    "--level",
    "--log-n",
    "--max-findings-per-rule",
    "--max-rows-per-group",
}


def test_every_verb_has_its_usage_operands_pinned() -> None:
    assert set(_USAGE_OPERANDS) == set(_cli.verbs())


@pytest.mark.parametrize(("verb", "flag", "value"), _every_flag())
@pytest.mark.parametrize("form", ["separate", "equals"])
def test_a_flag_given_twice_is_refused_in_the_binarys_words(
    capsys: Any, verb: str, flag: str, value: list[str], form: str
) -> None:
    once = [f"{flag}={value[0]}"] if value and form == "equals" else [flag, *value]
    code, out, err = _run(capsys, verb, *once, *once)
    assert code == 5
    assert out == ""
    name = f"{flag} <{_VALUE_NAMES[flag]}>" if value else flag
    assert err == (
        f"error: the argument '{name}' cannot be used multiple times\n\n"
        f"Usage: lat {verb} [OPTIONS]{_USAGE_OPERANDS[verb]}{_TIP}"
    )


def test_a_flag_given_twice_does_not_run_the_verb(capsys: Any, tmp_path: Any) -> None:
    """The case that was reported: the second `--out` was used, exit 0."""
    a, b = tmp_path / "a.json", tmp_path / "b.json"
    code, out, _ = _run(
        capsys, "validate", str(_CLEAN), "--out", str(a), "--out", str(b)
    )
    assert code == 5
    assert out == ""
    assert not a.exists()
    assert not b.exists()


def test_a_flag_given_once_on_the_default_verb_still_runs(capsys: Any) -> None:
    assert _run(capsys, "--quiet", str(_CLEAN), "--json")[0] == 0


#: Every pair of flags clap declares as unusable together, with a command line
#: that carries the pair among other flags and the usage line the binary prints:
#: the line as written, less the second of the pair.
_CONFLICTS = [
    (
        ["validate", "F", "--json", "--ndjson"],
        "'--json' cannot be used with '--ndjson'",
        "lat validate --json <FILE>",
    ),
    (
        ["validate", "--ndjson", "F", "--quiet", "--json"],
        "'--ndjson' cannot be used with '--json'",
        "lat validate --ndjson --quiet <FILE>",
    ),
    (
        ["validate", "F", "--out=O", "--warnings-as-errors", "--no-warnings"],
        "'--warnings-as-errors' cannot be used with '--no-warnings'",
        "lat validate --out <PATH> --warnings-as-errors <FILE>",
    ),
    (
        [
            "validate",
            "F",
            "--no-warnings",
            "--warnings-as-errors",
            "--json",
            "--ndjson",
        ],
        "'--no-warnings' cannot be used with '--warnings-as-errors'",
        "lat validate --no-warnings --json --ndjson <FILE>",
    ),
    (
        ["read", "F", "--json", "--csv"],
        "'--json' cannot be used with '--csv'",
        "lat read --json <FILE> [GROUP]",
    ),
    (
        ["read", "F", "LOCA", "--csv", "--json", "--out", "O"],
        "'--csv' cannot be used with '--json'",
        "lat read --csv --out <PATH> <FILE> <GROUP>",
    ),
    (
        ["fix", "F", "--in-place", "--fix-out", "O"],
        "'--in-place' cannot be used with '--fix-out <PATH>'",
        "lat fix --in-place <FILE>",
    ),
    (
        [
            "fix",
            "F",
            "--fix-out",
            "O",
            "--in-place",
            "--risky",
            "--dict-version",
            "4.1",
        ],
        "'--fix-out <PATH>' cannot be used with '--in-place'",
        "lat fix --fix-out <PATH> --risky --dict-version <V> <FILE>",
    ),
    (
        ["excel", "F", "O", "--export", "--import"],
        "'--export' cannot be used with '--import'",
        "lat excel --export <INPUT> <OUTPUT>",
    ),
    (
        ["excel", "F", "O", "--import", "--export"],
        "'--import' cannot be used with '--export'",
        "lat excel --import <INPUT> <OUTPUT>",
    ),
]


@pytest.mark.parametrize(("argv", "first", "usage"), _CONFLICTS)
def test_two_flags_that_conflict_are_refused_in_the_binarys_words(
    capsys: Any, tmp_path: Any, argv: list[str], first: str, usage: str
) -> None:
    src = tmp_path / "in.ags"
    shutil.copyfile(_CLEAN, src)
    out_path = tmp_path / "never"
    line = [{"F": str(src), "O": str(out_path)}.get(a, a) for a in argv]
    line = [a.replace("=O", f"={out_path}") for a in line]
    code, out, err = _run(capsys, *line)
    assert code == 5
    assert out == ""
    assert err == f"error: the argument {first}\n\nUsage: {usage}{_TIP}"
    assert not out_path.exists()
    assert src.read_bytes() == _CLEAN.read_bytes()


def test_every_declared_conflict_is_pinned() -> None:
    """A pair added to a verb's parser without a row above would go unpinned."""
    declared = {
        (verb, frozenset(pair))
        for verb in _cli.verbs()
        for pair in _cli._verb_parser(_cli._build_parser(), verb).conflicts
    }
    flag = {"import_": "--import"}
    pinned = {
        (
            argv[0],
            frozenset(
                a.split("=")[0] for a in argv if a in first.replace("'", " ").split()
            ),
        )
        for argv, first, _ in _CONFLICTS
    }
    assert {
        (verb, frozenset(flag.get(d, "--" + d.replace("_", "-")) for d in pair))
        for verb, pair in declared
    } == pinned


# --- wording that was the launcher's own (#1296) ----------------------------


@pytest.mark.parametrize("verb", ["validate", "fix", "diff", "merge", "certify"])
def test_an_unknown_encoding_is_refused_in_the_binarys_words(
    capsys: Any, tmp_path: Any, verb: str
) -> None:
    files = [str(_CLEAN)] * (2 if verb in ("diff", "merge") else 1)
    out = {"merge": ["--out"], "fix": ["--fix-out"], "certify": ["--out"]}.get(verb, [])
    code, _, err = _run(
        capsys,
        verb,
        *files,
        *out,
        *([str(tmp_path / "never")] if out else []),
        "--encoding",
        "cp1252x",
    )
    assert code == 5
    assert err == (
        'error: --encoding "cp1252x" not recognised (common: utf-8 / cp1252 / '
        "latin1 / iso-8859-1 / latin-9; any WHATWG encoding label is accepted)\n"
    )
    assert not (tmp_path / "never").exists()


def test_a_dictionary_that_cannot_be_read_names_the_flag(capsys: Any) -> None:
    code, _, err = _run(capsys, "validate", str(_CLEAN), "--dict", "no-such.ags")
    assert code == 5
    assert err.startswith("error: cannot read --dict no-such.ags: ")


# --- read: a codec refusal is exit 6 (#1296) --------------------------------

_EXCESS = (
    '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_FDEP"\r\n"UNIT","","m"\r\n'
    '"TYPE","ID","2DP"\r\n"DATA","BH01","1.00","extra"\r\n'
)


@pytest.mark.parametrize("group", [[], ["LOCA"]], ids=["listing", "group"])
def test_read_exits_6_for_a_row_with_more_fields_than_headings(
    capsys: Any, tmp_path: Any, group: list[str]
) -> None:
    """The class the binary and the Node `lat` give it. This said 4, which is
    the code for a group the file does not hold."""
    f = tmp_path / "excess.ags"
    f.write_bytes(_EXCESS.encode())
    code, out, err = _run(capsys, "read", str(f), *group)
    assert code == 6
    assert out == ""
    assert err.startswith('error: row at line 5 in group "LOCA" has 3 field(s)')
    assert _run(capsys, "read", str(f), "LOCA", "--truncate-excess-fields")[0] == 0
    assert _run(capsys, "read", str(_CLEAN), "ZZZZ")[0] == 4


# --- success lines the binary printed more in (#1296) -----------------------


def test_excel_says_how_much_it_wrote_and_what_it_dropped(
    capsys: Any, tmp_path: Any
) -> None:
    src = tmp_path / "twice.ags"
    src.write_bytes(_TWICE.encode())
    xlsx, back = tmp_path / "out.xlsx", tmp_path / "back.ags"
    code, out, err = _run(capsys, "excel", str(_CLEAN), str(xlsx))
    assert (code, out) == (0, "")
    assert err == f"exported {_CLEAN} → {xlsx} (4 sheet(s), 6 row(s))\n"
    code, out, err = _run(
        capsys, "excel", str(src), str(xlsx), "--recover-duplicate-headings"
    )
    assert (code, out) == (0, "")
    assert err == f"exported {src} → {xlsx} (1 sheet(s), 1 row(s))\n"
    # The import drops the suffixed column, and says so here and nowhere else.
    code, out, err = _run(capsys, "excel", str(xlsx), str(back))
    assert (code, out) == (0, "")
    assert err == (
        f"imported {xlsx} → {back} (1 sheet(s), 1 row(s))\n"
        "  warning: Column LOCA_ID__2 dropped as name does not conform to AGS4 "
        "Rule 19.\n"
    )


def test_validate_out_confirms_with_the_binarys_line(
    capsys: Any, tmp_path: Any
) -> None:
    out_path = tmp_path / "report.txt"
    code, out, err = _run(capsys, "validate", str(_DIRTY), "--out", str(out_path))
    assert code == 1
    report = json.loads(_run(capsys, "validate", str(_DIRTY), "--json")[1])
    n = sum(len(found) for found in report["findings"].values())
    assert n > 0
    assert out == f"wrote {n} finding(s) to {out_path}\n"
    assert err == ""
    code, out, _ = _run(capsys, "validate", str(_CLEAN), "--out", str(out_path))
    assert (code, out) == (0, f"wrote 0 finding(s) to {out_path}\n")


def test_validate_json_out_notes_where_the_json_went(
    capsys: Any, tmp_path: Any
) -> None:
    tee = tmp_path / "report.json"
    code, out, err = _run(capsys, "validate", str(_CLEAN), "--json-out", str(tee))
    assert code == 0
    assert err == f"note: JSON written to {tee}\n"
    assert out.startswith(f"{_CLEAN}: clean (0 findings)")
    assert json.loads(tee.read_text())["findings"] == {}


# --- the recovery flag's refusal does not offer the recovery flag (#1296) ----

_TWICE = (
    '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_ID"\r\n"UNIT","",""\r\n'
    '"TYPE","ID","ID"\r\n"DATA","BH01","BH02"\r\n'
)
#: The name the flag would give the second `LOCA_ID` is a heading already.
_TAKEN = (
    _TWICE.replace('"LOCA_ID","LOCA_ID"', '"LOCA_ID","LOCA_ID","LOCA_ID__2"')
    .replace('"","ID"', '"","ID","X"')
    .replace('"UNIT","",""', '"UNIT","","",""')
    .replace('"BH02"', '"BH02","x"')
)


def test_a_refusal_under_the_recovery_flag_does_not_offer_that_flag(
    capsys: Any, tmp_path: Any
) -> None:
    f = tmp_path / "taken.ags"
    f.write_bytes(_TAKEN.encode())
    flag = "--recover-duplicate-headings"
    code, out, err = _run(capsys, "read", str(f), "LOCA", flag)
    assert (code, out) == (6, "")
    assert err == (
        f"error: group 'LOCA' cannot be read as a table even with {flag}: the "
        "name that flag gives a repeated heading, 'LOCA_ID__2', is already a "
        "heading of the group (AGS4 Rule 7). `lat fix --risky` renames the "
        "repeat; the other groups in this file read as usual.\n"
    )
    xlsx = tmp_path / "out.xlsx"
    code, out, err = _run(capsys, "excel", str(f), str(xlsx), flag)
    assert (code, out) == (6, "")
    assert err == (
        f"error: group 'LOCA' cannot be written as a worksheet even with {flag}: "
        "the name that flag gives a repeated heading, 'LOCA_ID__2', is already "
        "a heading of the group (AGS4 Rule 7). `lat fix --risky` renames the "
        "repeat.\n"
    )
    assert not xlsx.exists()
    # Without the flag the refusal is the usual one, which does offer it.
    _, _, err = _run(capsys, "read", str(f), "LOCA")
    assert "repeats the heading 'LOCA_ID' " in err
    assert f"and {flag} reads the group" in err


# --- the flags #1310 added --------------------------------------------------
# The binary's tests (`cli_verbs.rs`) pin the same outcomes, and the content gate
# holds the three launchers' words equal.

_INPUTS = (
    Path(__file__).resolve().parents[3]
    / "rust-packages"
    / "laterite-ags4-xcheck"
    / "cases"
    / "inputs"
)
_CP1252 = _INPUTS / "cp1252_cell.ags"


def test_read_encoding_reads_a_file_the_default_refuses(capsys: Any) -> None:
    # Not AGS4 to read, exit 4, as `lat validate` refuses it (#1374).
    code, out, err = _run(capsys, "read", str(_CP1252), "PROJ", "--csv")
    assert (code, out) == (4, "")
    assert err == "error: input is not valid UTF-8\n"
    code, out, err = _run(
        capsys, "read", str(_CP1252), "PROJ", "--csv", "--encoding", "cp1252"
    )
    assert (code, err) == (0, "")
    assert out == "PROJ_ID,PROJ_NAME\nP1,Café at 5°\n"


def test_excel_groups_writes_only_the_named_groups_in_their_order(
    capsys: Any, tmp_path: Any
) -> None:
    xlsx, back = tmp_path / "out.xlsx", tmp_path / "back.ags"
    src = _INPUTS / "diff_base.ags"
    code, _, err = _run(
        capsys, "excel", str(src), str(xlsx), "--groups", "LOCA,NOPE,PROJ"
    )
    assert code == 0, err
    assert err.endswith(
        "(2 sheet(s), 3 row(s))\n  warning: skip NOPE: not in parsed AGS4 input\n"
    )
    assert _run(capsys, "excel", str(xlsx), str(back))[0] == 0
    body = back.read_text()
    assert body.index('"LOCA"') < body.index('"PROJ"')


def test_excel_groups_refuses_only_a_named_group_that_repeats_a_heading(
    capsys: Any, tmp_path: Any
) -> None:
    f = tmp_path / "twice.ags"
    shutil.copyfile(_INPUTS / "repeated_heading.ags", f)
    xlsx = tmp_path / "out.xlsx"
    assert _run(capsys, "excel", str(f), str(xlsx), "--groups", "PROJ,SAMP")[0] == 0
    code, _, err = _run(capsys, "excel", str(f), str(xlsx), "--groups", "SAMP,LOCA")
    assert code == 6
    assert err.startswith("error: group 'LOCA' repeats the heading 'LOCA_ID'")


def test_excel_encoding_decodes_the_source_before_export(
    capsys: Any, tmp_path: Any
) -> None:
    xlsx, back = tmp_path / "out.xlsx", tmp_path / "back.ags"
    assert _run(capsys, "excel", str(_CP1252), str(xlsx))[0] == 4
    code, _, err = _run(
        capsys, "excel", str(_CP1252), str(xlsx), "--encoding", "cp1252"
    )
    assert code == 0, err
    assert _run(capsys, "excel", str(xlsx), str(back))[0] == 0
    body = back.read_text(encoding="utf-8")
    assert "Café at 5°" in body
    assert "½ m below" in body


@pytest.mark.parametrize(("flag", "value"), [("--groups", "LOCA"), ("--encoding", "x")])
def test_excel_refuses_the_export_flags_on_an_import(
    capsys: Any, tmp_path: Any, flag: str, value: str
) -> None:
    code, out, err = _run(
        capsys, "excel", str(_CLEAN), str(tmp_path / "never.ags"), flag, value
    )
    assert (code, out) == (5, "")
    if flag == "--encoding":
        # An unknown label is refused first, as on every verb.
        assert err.startswith('error: --encoding "x" not recognised')
        return
    assert err == (
        f"error: {flag} applies only to an export (→ .xlsx), and this is an "
        "import (→ .ags)\n"
    )
    code, _, err = _run(
        capsys,
        "excel",
        str(_CLEAN),
        str(tmp_path / "never.ags"),
        "--encoding",
        "cp1252",
    )
    assert code == 5
    assert err.startswith("error: --encoding applies only to an export")
    assert not (tmp_path / "never.ags").exists()


_RULE8 = _FIX / "rule8_dp_wrong_precision.ags"


@pytest.mark.parametrize(
    ("selection", "applied"),
    [
        ([], 1),
        (["--only", "8"], 1),
        (["--only", "4,16"], 0),
        (["--exclude", "8"], 0),
        (["--exclude", "4"], 1),
    ],
)
def test_fix_only_and_exclude_choose_the_rules_fixed(
    capsys: Any, tmp_path: Any, selection: list[str], applied: int
) -> None:
    out_path = tmp_path / "out.ags"
    code, out, _ = _run(
        capsys, "fix", str(_RULE8), "--fix-out", str(out_path), "--json", *selection
    )
    assert code == 1
    assert len(json.loads(out)["applied"]) == applied


def test_fix_refuses_a_repair_its_selection_leaves_out(
    capsys: Any, tmp_path: Any
) -> None:
    src = tmp_path / "dirty.ags"
    shutil.copyfile(_RULE8, src)
    code, out, err = _run(
        capsys, "fix", str(src), "--only", "8", "--on-code-case", "standard"
    )
    assert (code, out) == (5, "")
    assert err == (
        "error: --recode / --on-code-case standard ask for an ABBR code rewrite, "
        'which is a rule "16" repair, but --only / --exclude leave rule "16" out\n'
    )
    args = ["fix", str(src), "--exclude", "8", "--on-date-mismatch", "unit"]
    code, out, err = _run(capsys, *args, "--risky")
    assert (code, out) == (5, "")
    assert err == (
        'error: --on-date-mismatch unit is a rule "8" repair, but --only / '
        '--exclude leave rule "8" out\n'
    )
    # Without --risky the engine's refusal comes first, as on the binary.
    code, _, err = _run(capsys, *args)
    assert code == 5
    assert "ask for the risky fixes as well" in err
    assert sorted(p.name for p in tmp_path.iterdir()) == ["dirty.ags"]


def test_fix_only_names_the_item_outside_the_set(capsys: Any) -> None:
    code, _, err = _run(capsys, "fix", str(_CLEAN), "--only", "8,9")
    assert code == 5
    assert err == (
        f"error: invalid value '9' for '--only <RULES>'\n"
        f"  [possible values: {_FIXABLE}]{_TIP}"
    )


def test_diff_max_rows_per_group_caps_the_rows_listed_not_the_counts(
    capsys: Any,
) -> None:
    a, b = _INPUTS / "diff_base.ags", _INPUTS / "diff_rev_facts.ags"

    def loca(*extra: str) -> dict:
        code, out, err = _run(capsys, "diff", str(a), str(b), "--json", *extra)
        assert code == 0, err
        return next(g for g in json.loads(out)["groups"] if g["code"] == "LOCA")

    whole = loca()
    assert len(whole["rows"]) == 3
    for cap, listed in (("1", 1), ("0", 0)):
        capped = loca("--max-rows-per-group", cap)
        assert len(capped["rows"]) == listed
        for count in ("added", "removed", "changed"):
            assert capped[count] == whole[count]


# --- stdin (#1310) ------------------------------------------------------------
# `-` reads stdin on validate, read, fix and certify. The binary's tests pin the
# same outcomes and words, and the content gate holds the three launchers equal.

_RULE8 = _FIX / "rule8_dp_wrong_precision.ags"


def _piped(
    capsys: Any, monkeypatch: Any, data: bytes, *argv: str
) -> tuple[int, str, str]:
    """`_run` with `data` on stdin, as a shell pipe hands it over."""
    import io
    import sys

    monkeypatch.setattr(sys, "stdin", io.TextIOWrapper(io.BytesIO(data)))
    return _run(capsys, *argv)


def test_validate_reads_stdin_and_names_it(capsys: Any, monkeypatch: Any) -> None:
    _, named, _ = _run(capsys, "validate", str(_RULE8), "--json")
    code, out, err = _piped(
        capsys, monkeypatch, _RULE8.read_bytes(), "validate", "-", "--json"
    )
    assert code == 1, err
    piped = json.loads(out)
    assert piped["file"] == "<stdin>"
    assert piped["findings"] == json.loads(named)["findings"]
    # A bare `-` is the default verb's file, as a bare path is.
    code, out, _ = _piped(capsys, monkeypatch, _RULE8.read_bytes(), "-")
    assert code == 1
    assert out.startswith("<stdin>: 5 finding(s), dictionary")


def test_read_stdin_decodes_with_encoding_as_a_file(
    capsys: Any, monkeypatch: Any
) -> None:
    data = _CP1252.read_bytes()
    code, _, _ = _piped(capsys, monkeypatch, data, "read", "-", "PROJ", "--csv")
    assert code == 4
    code, out, err = _piped(
        capsys, monkeypatch, data, "read", "-", "PROJ", "--csv", "--encoding", "cp1252"
    )
    assert (code, err) == (0, "")
    assert out == "PROJ_ID,PROJ_NAME\nP1,Café at 5°\n"
    code, _, err = _piped(
        capsys, monkeypatch, data, "read", "-", "NOPE", "--encoding", "cp1252"
    )
    assert code == 4
    assert "not found in <stdin> (present: " in err


@pytest.mark.parametrize("flags", [[], ["--encoding", "utf-8"]])
def test_fix_diff_and_merge_refuse_bytes_read_refuses(
    capsys: Any, monkeypatch: Any, tmp_path: Any, flags: list[str]
) -> None:
    # They read the cp1252 byte as U+FFFD and fix and merge wrote it out; each
    # now exits 4 as `lat read` does, stdin included, and writes nothing (#1382).
    out_ags = tmp_path / "out.ags"
    cp, clean = str(_CP1252), str(_CLEAN)
    for argv in (
        ["fix", cp, "--fix-out", str(out_ags)],
        ["diff", clean, cp],
        ["merge", clean, cp, "--out", str(out_ags)],
    ):
        code, _, err = _run(capsys, *argv, *flags)
        assert code == 4, (argv, err)
        assert not out_ags.exists(), argv
    code, _, err = _piped(
        capsys,
        monkeypatch,
        _CP1252.read_bytes(),
        "fix",
        "-",
        "--fix-out",
        str(out_ags),
        *flags,
    )
    assert code == 4, err
    assert not out_ags.exists()


def test_merge_reads_the_byte_once_cp1252_is_named(capsys: Any, tmp_path: Any) -> None:
    out_ags = tmp_path / "out.ags"
    code, _, err = _run(
        capsys,
        "merge",
        str(_CLEAN),
        str(_CP1252),
        "--out",
        str(out_ags),
        "--encoding",
        "cp1252",
    )
    assert code == 0, err
    merged = out_ags.read_text(encoding="utf-8")
    assert "Café at 5°" in merged and "�" not in merged


def test_fix_and_certify_read_stdin_into_the_named_destination(
    capsys: Any, monkeypatch: Any, tmp_path: Any
) -> None:
    out_ags, cert = tmp_path / "out.ags", tmp_path / "c.ags.idx"
    code, out, err = _piped(
        capsys,
        monkeypatch,
        _RULE8.read_bytes(),
        "fix",
        "-",
        "--fix-out",
        str(out_ags),
        "--json",
    )
    assert code == 1, err
    report = json.loads(out)
    assert (report["file"], report["dest"]) == ("<stdin>", str(out_ags))
    assert '"10.50"' in out_ags.read_text()

    code, out, err = _piped(
        capsys, monkeypatch, _CLEAN.read_bytes(), "certify", "-", "--out", str(cert)
    )
    assert (code, out) == (0, f"certificate written to {cert}\n"), err
    # A certificate of the piped bytes vouches for the file they came from.
    code, _, err = _run(capsys, "validate", str(_CLEAN), "--index", str(cert))
    assert code == 0
    assert "rule engine skipped" in err


@pytest.mark.parametrize(
    ("argv", "why"),
    [
        (
            ("validate", "-", "--check-files"),
            "--check-files cannot be used with '-': Rule 20 looks for a FILE "
            "folder beside the file, and stdin has none",
        ),
        (
            ("fix", "-"),
            "fix needs --fix-out <PATH> to read '-': there is no file to write "
            "the repair beside",
        ),
        (
            ("fix", "-", "--in-place"),
            "--in-place cannot be used with '-': there is no file to overwrite; "
            "give --fix-out <PATH>",
        ),
        (
            ("certify", "-"),
            "certify needs --out <PATH> to read '-': there is no file to write "
            "the certificate beside",
        ),
    ],
)
def test_stdin_refusals_name_what_stdin_lacks(
    capsys: Any, monkeypatch: Any, tmp_path: Any, argv: tuple[str, ...], why: str
) -> None:
    monkeypatch.chdir(tmp_path)
    code, out, err = _piped(capsys, monkeypatch, _CLEAN.read_bytes(), *argv)
    assert (code, out, err) == (5, "", f"error: {why}\n")
    assert list(tmp_path.iterdir()) == []


@pytest.mark.parametrize(
    "argv",
    [
        ("diff", "-", "a.ags"),
        ("diff", "a.ags", "-"),
        ("merge", "a.ags", "-", "--out", "m.ags"),
        ("pack", "-", "out.bin"),
        ("unpack", "a.ags", "-"),
        ("lock", "-", "out.bin"),
        ("unlock", "a.ags", "-"),
        ("excel", "-", "out.xlsx"),
        ("excel", "a.ags", "-"),
    ],
)
def test_verbs_that_do_not_read_stdin_refuse_dash(
    capsys: Any, monkeypatch: Any, tmp_path: Any, argv: tuple[str, ...]
) -> None:
    monkeypatch.chdir(tmp_path)
    shutil.copyfile(_CLEAN, tmp_path / "a.ags")
    code, out, err = _piped(capsys, monkeypatch, _CLEAN.read_bytes(), *argv)
    assert (code, out) == (5, "")
    assert err == (
        "error: '-' reads stdin only on validate, read, fix and certify; "
        f"{argv[0]} needs a file path\n"
    )
    assert [p.name for p in tmp_path.iterdir()] == ["a.ags"]


_CONCAT = (
    _FIX.parents[2]
    / "laterite-ags4-xcheck"
    / "cases"
    / "inputs"
    / "undeclared_concatenator.ags"
)


def test_an_undeclared_concatenator_is_hinted_and_declared_only_under_risky(
    capsys: Any, tmp_path: Any
) -> None:
    """#1243 / O-64, as on the binary: `--show-fyi` names the parts, plain
    `fix` adds no column, `fix --risky` declares both and leaves it clean."""
    code, out, _ = _run(capsys, "validate", str(_CONCAT), "--show-fyi", "--json")
    assert code == 1
    fyi = json.loads(out)["findings"]["FYI (Related to Rule 16)"]
    assert any('would be defined as "CP" and "RC"' in f["desc"] for f in fyi)

    out_path = tmp_path / "out.ags"
    args = ["fix", str(_CONCAT), "--fix-out", str(out_path), "--json"]
    code, out, _ = _run(capsys, *args)
    assert (code, json.loads(out)["applied"]) == (1, [])
    assert b"TRAN_RCON" not in out_path.read_bytes()
    code, out, _ = _run(capsys, *args, "--risky")
    applied = json.loads(out)["applied"]
    assert code == 0
    assert [(a["kind"], a["risk"]) for a in applied] == [("insert_tran_rcon", "risky")]
    assert b'"B","|","+",""\r\n' in out_path.read_bytes()


# --- the wheel's `lat` says what the binary says (#1418) ---------------------


@pytest.mark.parametrize(
    ("lead", "usage"),
    [
        (["--json"], "lat [OPTIONS] <COMMAND>"),
        (["--quiet", "--json"], "lat --quiet <COMMAND>"),
    ],
    ids=["alone", "after-quiet"],
)
def test_a_verbs_flag_before_the_verb_is_refused(
    capsys: Any, lead: list[str], usage: str
) -> None:
    """Only the global `--quiet` goes before a written verb, as on the binary;
    a verb's own flag there is refused, naming the verb that takes it."""
    code, out, err = _run(capsys, *lead, "validate", str(_CLEAN))
    assert (code, out) == (5, "")
    assert err == (
        "error: unexpected argument '--json' found\n\n"
        "  tip: 'validate --json' exists\n\n"
        f"Usage: {usage}{_TIP}"
    )
    assert _run(capsys, "--quiet", "validate", str(_CLEAN))[0] == 0


def test_an_abbreviated_flag_is_refused(capsys: Any, tmp_path: Any) -> None:
    """clap takes no prefix of a long flag; argparse took `--ou` for `--out`."""
    out_path = tmp_path / "x.txt"
    code, _, err = _run(capsys, "validate", str(_CLEAN), "--ou", str(out_path))
    assert code == 5
    assert err.startswith("error: unexpected argument '--ou'")
    assert not out_path.exists()


@pytest.mark.parametrize("verb", ["validate", "merge"])
def test_dict_replace_with_a_forced_base_is_refused_in_the_flags_spelling(
    capsys: Any, tmp_path: Any, verb: str
) -> None:
    operands = [str(_CLEAN)]
    if verb == "merge":
        operands += [str(_CLEAN), "--out", str(tmp_path / "m.ags")]
    dictionary = str(_FIX / "custom_dict" / "xtra.dict.json")
    code, _, err = _run(
        capsys, verb, *operands, "--dict", dictionary, "--dict-replace",
        "--dict-version", "4.1",
    )  # fmt: skip
    assert (code, err) == (
        5,
        "error: --dict-replace cannot be combined with --dict-version "
        "(a forced base contradicts a full replacement)\n",
    )


def test_a_transport_failure_carries_no_exit_label(capsys: Any, tmp_path: Any) -> None:
    """The library labels the failure for a Python caller; the binary prints
    the sentence alone."""
    code, _, err = _run(
        capsys, "excel", str(_CLEAN), str(tmp_path / "o.ags"), "--import"
    )
    assert code == 6
    assert err.startswith("error: ")
    assert "laterite error" not in err
    code, _, err = _run(capsys, "unpack", str(_CLEAN), str(tmp_path / "o.ags"))
    assert code == 6
    assert err.startswith("error: ")
    assert "laterite error" not in err


def test_cannot_certify_is_one_error_line_with_the_hint(
    capsys: Any, tmp_path: Any
) -> None:
    src = tmp_path / "dirty.ags"
    shutil.copyfile(_DIRTY, src)
    code, _, err = _run(capsys, "certify", str(src))
    assert code == 1
    assert err.startswith("error: cannot certify")
    assert err.endswith(" (run `lat validate dirty.ags` to see them)\n")
    assert err.count("\n") == 1


def test_json_out_beside_json_or_out_goes_where_the_binary_sends_it(
    capsys: Any, tmp_path: Any
) -> None:
    tee, out_path = tmp_path / "o.json", tmp_path / "o.txt"
    code, out, err = _run(
        capsys, "validate", str(_CLEAN), "--json-out", str(tee), "--json"
    )
    assert code == 0
    assert json.loads(out) == json.loads(tee.read_text())
    assert err == f"note: JSON written to {tee}\n"
    code, out, err = _run(
        capsys, "validate", str(_CLEAN), "--json-out", str(tee), "--out", str(out_path)
    )
    assert code == 0
    assert out == f"wrote 0 finding(s) to {out_path}\n"
    assert err == f"note: JSON written to {tee}\n"
    assert out_path.read_text().startswith(f"{_CLEAN}: clean (0 findings)")
    assert json.loads(tee.read_text())["findings"] == {}


def test_reads_excess_field_refusal_names_the_flag(capsys: Any, tmp_path: Any) -> None:
    f = tmp_path / "excess.ags"
    f.write_bytes(_EXCESS.encode())
    code, _, err = _run(capsys, "read", str(f), "LOCA")
    assert code == 6
    assert "--truncate-excess-fields" in err
    assert "ExcessFields" not in err


def test_excel_import_refuses_the_recovery_flag(capsys: Any, tmp_path: Any) -> None:
    out_path = tmp_path / "o.ags"
    code, _, err = _run(
        capsys, "excel", str(_CLEAN), str(out_path), "--recover-duplicate-headings"
    )
    assert (code, err) == (
        5,
        "error: --recover-duplicate-headings applies only to an export (→ .xlsx), "
        "and this is an import (→ .ags)\n",
    )
    assert not out_path.exists()


def test_a_missing_group_is_double_quoted(capsys: Any) -> None:
    code, _, err = _run(capsys, "read", str(_CLEAN), "NOPE")
    assert code == 4
    assert err.startswith('error: group "NOPE" not found in ')


def test_the_certificate_notes_are_the_binarys(capsys: Any, tmp_path: Any) -> None:
    """Who minted the certificate and when, and the binary's stale sentence."""
    src = tmp_path / "c.ags"
    shutil.copyfile(_CLEAN, src)
    cert = tmp_path / "c.ags.idx"
    assert _run(capsys, "certify", str(src), "--out", str(cert))[0] == 0
    v = json.loads(cert.read_text())["validation"]
    code, _, err = _run(capsys, "validate", str(src), "--index", str(cert))
    assert code == 0
    assert err == (
        f"note: certified clean by {v['validator']} at {v['checked_at']}"
        ": rule engine skipped\n"
    )
    code, _, err = _run(
        capsys, "validate", str(src), "--index", str(cert), "--check-files"
    )
    assert err.endswith(
        "rule engine skipped (the on-disk FILE/ check still ran: a certificate "
        "cannot vouch for it)\n"
    )
    with src.open("ab") as f:
        f.write(b"\r\n")
    code, _, err = _run(capsys, "validate", str(src), "--index", str(cert))
    assert code == 0
    assert err == (
        "note: --index not used (the certificate is stale: the file changed "
        "since it was minted); running the full check\n"
    )


# --- the last launcher gaps (#1417) -----------------------------------------


def test_excel_names_its_truncate_flag_and_takes_it(capsys: Any, tmp_path: Any) -> None:
    """`lat excel` refuses a row with more fields than headings naming its own
    flag, as `lat read` does, writes the row shortened with it, and refuses it
    on an import."""
    excess = str(_FIX / "rule4_field_count.ags")
    book = tmp_path / "o.xlsx"
    code, _, err = _run(capsys, "excel", excess, str(book))
    assert code == 6
    assert err.endswith(
        "Re-read with --truncate-excess-fields to discard them deliberately.\n"
    )
    code, _, err = _run(capsys, "excel", excess, str(book), "--truncate-excess-fields")
    assert (code, book.is_file()) == (0, True), err
    code, _, err = _run(
        capsys,
        "excel",
        str(_CLEAN),
        str(tmp_path / "o.ags"),
        "--truncate-excess-fields",
    )
    assert (code, err) == (
        5,
        "error: --truncate-excess-fields applies only to an export (→ .xlsx), "
        "and this is an import (→ .ags)\n",
    )


def test_a_certificate_that_cannot_answer_is_noted_with_why(
    capsys: Any, tmp_path: Any
) -> None:
    """A certificate minted against another edition loads and matches the
    bytes, and cannot answer: the binary notes why, and so does this."""
    src = tmp_path / "c.ags"
    shutil.copyfile(_CLEAN, src)
    cert = tmp_path / "c.ags.idx"
    certify = ["certify", str(src), "--out", str(cert), "--dict-version", "4.1"]
    assert _run(capsys, *certify)[0] == 0
    code, _, err = _run(capsys, "validate", str(src), "--index", str(cert))
    assert code == 0
    assert err == (
        "note: --index not used (the certificate judged the file against a "
        "different dictionary than this request asks for (--dict-version)); "
        "running the full check\n"
    )


def test_dict_replace_without_dict_names_the_flags(capsys: Any) -> None:
    code, _, err = _run(capsys, "validate", str(_CLEAN), "--dict-replace")
    assert (code, err) == (
        5,
        "error: --dict-replace needs --dict (a full replacement needs a "
        "dictionary to replace the edition with)\n",
    )


def test_a_transport_failure_exits_the_code_its_label_carries(
    capsys: Any, tmp_path: Any, monkeypatch: Any
) -> None:
    """The engine labels a failure with the code the binary exits it with;
    this exited 6 whatever the label said."""
    from laterite import transport

    def missing(*_a: Any, **_k: Any) -> None:
        raise RuntimeError("laterite error (exit 3): file not found: gone.ags")

    monkeypatch.setattr(transport, "pack", missing)
    code, _, err = _run(capsys, "pack", str(_CLEAN), str(tmp_path / "o.zst"))
    assert (code, err) == (3, "error: file not found: gone.ags\n")


def test_a_valued_flag_before_the_verb_reads_as_the_binary_reads_it(
    capsys: Any, tmp_path: Any
) -> None:
    """`lat --out x validate f`: `x` is the first operand, so `validate` is the
    file and `f` one operand too many, refused in clap's words."""
    code, out, err = _run(capsys, "--out", str(tmp_path / "x"), "validate", str(_CLEAN))
    assert (code, out) == (5, "")
    assert err == (
        f"error: unexpected argument '{_CLEAN}' found\n\n"
        f"Usage: lat validate [OPTIONS] <FILE>{_TIP}"
    )
    assert not (tmp_path / "x").exists()


# --- merge --mode (#1419) ---------------------------------------------------


def test_merge_mode_is_the_libraries_mode_with_its_default(
    capsys: Any, tmp_path: Any
) -> None:
    """`report` writes `300.0` under `2DP` as given and is the default,
    `autofix` pads it, and `strict` refuses a merged file with errors in the
    binary's words, writing nothing."""
    inputs = _FIX.parents[2] / "laterite-ags4-xcheck/cases/inputs"
    a, b = str(inputs / "merge_mode_a.ags"), str(inputs / "merge_mode_b.ags")

    def written(*mode: str) -> str:
        out = tmp_path / f"{'-'.join(mode) or 'default'}.ags"
        code, _, err = _run(capsys, "merge", a, b, "--out", str(out), *mode)
        assert code == 0, err
        return out.read_text()

    report = written("--mode", "report")
    assert '"BH03","300.0"\n' in report
    assert written() == report
    assert '"BH03","300.00"\n' in written("--mode", "autofix")
    out = tmp_path / "strict.ags"
    code, _, err = _run(capsys, "merge", a, b, "--out", str(out), "--mode", "strict")
    assert code == 6
    assert err.startswith(
        "error: emitting merged file: ags4 emit: strict mode rejected output"
    )
    assert not out.exists()


# --- clap's own refusals, in its words (#1442) --------------------------------
#
# A missing operand, one file to `merge`, a value given to a flag that takes
# none, and `--quiet` with no verb. Each was argparse's usage block, or a line
# of this launcher's own; the text is the binary's, pinned in the Node suite
# too and compared across the three by `tools/xcheck/check_cli_content.py`.
# `{F}` is a file that exists.

_MISSING = "error: the following required arguments were not provided:\n"

#: argv -> the whole of stderr, less clap's closing tip.
_CLAP_KINDS = {
    ("pack", "{F}"): f"{_MISSING}  <OUTPUT>\n\nUsage: lat pack <INPUT> <OUTPUT>",
    ("pack",): f"{_MISSING}  <INPUT>\n  <OUTPUT>\n\nUsage: lat pack <INPUT> <OUTPUT>",
    ("read",): f"{_MISSING}  <FILE>\n\nUsage: lat read <FILE> [GROUP]",
    ("validate", "--json", "--quiet"): (
        f"{_MISSING}  <FILE>\n\nUsage: lat validate --json --quiet <FILE>"
    ),
    # The root's `--quiet` is not the verb's, and clap does not list it.
    ("--quiet", "validate", "--json"): (
        f"{_MISSING}  <FILE>\n\nUsage: lat validate --json <FILE>"
    ),
    ("read", "--out", "x", "--csv"): (
        f"{_MISSING}  <FILE>\n\nUsage: lat read --out <PATH> --csv <FILE> [GROUP]"
    ),
    ("diff", "--json", "{F}"): (
        f"{_MISSING}  <OTHER>\n\nUsage: lat diff --json <FILE> <OTHER>"
    ),
    ("merge",): (
        f"{_MISSING}  --out <PATH>\n  <FILES> <FILES>...\n\n"
        "Usage: lat merge --out <PATH> <FILES> <FILES>..."
    ),
    ("merge", "--tran-issue", "1", "--json"): (
        f"{_MISSING}  --out <PATH>\n  <FILES> <FILES>...\n\n"
        "Usage: lat merge --out <PATH> --tran-issue <ISNO> --json <FILES> <FILES>..."
    ),
    ("merge", "--json", "--out", "o.ags", "--mode", "strict"): (
        f"{_MISSING}  <FILES> <FILES>...\n\n"
        "Usage: lat merge --out <PATH> --json --mode <MODE> <FILES> <FILES>..."
    ),
    ("lock", "--password-file", "p", "--level", "3"): (
        f"{_MISSING}  <INPUT>\n  <OUTPUT>\n\n"
        "Usage: lat lock --password-file <PATH> --level <LEVEL> <INPUT> <OUTPUT>"
    ),
    ("excel", "--groups", "LOCA", "--import"): (
        f"{_MISSING}  <INPUT>\n  <OUTPUT>\n\n"
        "Usage: lat excel --groups <CODES> --import <INPUT> <OUTPUT>"
    ),
    # Two flags that cannot be used together are refused first, as clap does.
    ("validate", "--json", "--ndjson"): (
        "error: the argument '--json' cannot be used with '--ndjson'\n\n"
        "Usage: lat validate --json <FILE>"
    ),
    ("merge", "{F}", "--out", "o.ags"): (
        "error: 2 values required by '<FILES> <FILES>...'; only 1 was provided\n\n"
        "Usage: lat merge [OPTIONS] --out <PATH> <FILES> <FILES>..."
    ),
    ("merge", "{F}"): (
        "error: 2 values required by '<FILES> <FILES>...'; only 1 was provided\n\n"
        "Usage: lat merge [OPTIONS] --out <PATH> <FILES> <FILES>..."
    ),
    # The run of files ends at the flag, and is refused there.
    ("merge", "{F}", "--mode", "bogus"): (
        "error: 2 values required by '<FILES> <FILES>...'; only 1 was provided\n\n"
        "Usage: lat merge [OPTIONS] --out <PATH> <FILES> <FILES>..."
    ),
    ("read", "{F}", "--json=1"): (
        "error: unexpected value '1' for '--json' found; no more were expected\n\n"
        "Usage: lat read --json <FILE> [GROUP]"
    ),
    ("read", "{F}", "--json="): (
        "error: unexpected value '' for '--json' found; no more were expected\n\n"
        "Usage: lat read --json <FILE> [GROUP]"
    ),
    ("read", "--quiet", "{F}", "--json=1"): (
        "error: unexpected value '1' for '--json' found; no more were expected\n\n"
        "Usage: lat read --quiet --json <FILE> [GROUP]"
    ),
    ("validate", "--out", "o.txt", "{F}", "--json=1"): (
        "error: unexpected value '1' for '--json' found; no more were expected\n\n"
        "Usage: lat validate --out <PATH> --json <FILE>"
    ),
    # A flag whose value was the word just before is not yet counted by clap.
    ("validate", "{F}", "--out", "o.txt", "--json=1"): (
        "error: unexpected value '1' for '--json' found; no more were expected\n\n"
        "Usage: lat validate --json <FILE>"
    ),
    ("validate", "{F}", "--json", "--json=1"): (
        "error: unexpected value '1' for '--json' found; no more were expected\n\n"
        "Usage: lat validate --json <FILE>"
    ),
    ("validate", "{F}", "--quiet=1"): (
        "error: unexpected value '1' for '--quiet' found; no more were expected\n\n"
        "Usage: lat validate --quiet <FILE>"
    ),
    ("rules", "--json=1"): (
        "error: unexpected value '1' for '--json' found; no more were expected\n\n"
        "Usage: lat rules --json"
    ),
    ("--quiet=1", "validate", "{F}"): (
        "error: unexpected value '1' for '--quiet' found; no more were expected\n\n"
        "Usage: lat --quiet <COMMAND>"
    ),
    ("--quiet=1",): (
        "error: unexpected value '1' for '--quiet' found; no more were expected\n\n"
        "Usage: lat --quiet <COMMAND>"
    ),
    ("--quiet",): (
        "error: 'lat' requires a subcommand but one was not provided\n"
        "  [subcommands: validate, read, fix, diff, merge, certify, rules, census, "
        "pack, unpack, lock, unlock, excel, help]\n\n"
        "Usage: lat [OPTIONS] <COMMAND>"
    ),
    ("--quiet", "--quiet"): (
        "error: the argument '--quiet' cannot be used multiple times\n\n"
        "Usage: lat [OPTIONS] <COMMAND>"
    ),
    ("--json",): (
        "error: unexpected argument '--json' found\n\nUsage: lat [OPTIONS] <COMMAND>"
    ),
    ("--quiet", "--json"): (
        "error: unexpected argument '--json' found\n\nUsage: lat --quiet <COMMAND>"
    ),
    # The binary declares no argument group, so its usage line lists the
    # flags read, never `<FILE|GROUP|--json|...>` (#1442).
    ("read", "--csv", "{F}", "--json=1"): (
        "error: unexpected value '1' for '--json' found; no more were expected\n\n"
        "Usage: lat read --csv --json <FILE> [GROUP]"
    ),
    ("fix", "{F}", "--in-place", "--risky=1"): (
        "error: unexpected value '1' for '--risky' found; no more were expected\n\n"
        "Usage: lat fix --in-place --risky <FILE>"
    ),
    ("validate", "--dict", "d", "{F}", "--json=1"): (
        "error: unexpected value '1' for '--json' found; no more were expected\n\n"
        "Usage: lat validate --dict <PATH> --json <FILE>"
    ),
    ("pack", "{F}", "o.zst", "--level", "3", "--quiet=1"): (
        "error: unexpected value '1' for '--quiet' found; no more were expected\n\n"
        "Usage: lat pack --quiet <INPUT> <OUTPUT>"
    ),
    # A `--quiet` ahead of the verb is the root's, under a refused pair too.
    ("--quiet", "validate", "{F}", "--json", "--ndjson"): (
        "error: the argument '--json' cannot be used with '--ndjson'\n\n"
        "Usage: lat validate --json <FILE>"
    ),
    # Each run of files between flags is two or more.
    ("merge", "{F}", "--json", "{F}"): (
        "error: 2 values required by '<FILES> <FILES>...'; only 1 was provided\n\n"
        "Usage: lat merge [OPTIONS] --out <PATH> <FILES> <FILES>..."
    ),
    ("merge", "{F}", "{F}", "--json", "{F}", "--out", "o.ags"): (
        "error: 2 values required by '<FILES> <FILES>...'; only 1 was provided\n\n"
        "Usage: lat merge [OPTIONS] --out <PATH> <FILES> <FILES>..."
    ),
    # A flag the verb does not know, met before a run of one file closes, is
    # refused first, as clap reads it; a known flag closing the run first
    # leaves the run's refusal (above).
    ("merge", "--ot", "{F}"): (
        "error: unexpected argument '--ot' found\n\n"
        "  tip: a similar argument exists: '--on-type-clash'\n\n"
        "Usage: lat merge --out <PATH> --on-type-clash <MODE> <FILES> <FILES>..."
    ),
    ("merge", "{F}", "--ot"): (
        "error: unexpected argument '--ot' found\n\n"
        "  tip: a similar argument exists: '--on-type-clash'\n\n"
        "Usage: lat merge --out <PATH> --on-type-clash <MODE> <FILES> <FILES>..."
    ),
    ("merge", "{F}", "-x"): (
        "error: unexpected argument '-x' found\n\n"
        "  tip: to pass '-x' as a value, use '-- -x'\n\n"
        "Usage: lat merge [OPTIONS] --out <PATH> <FILES> <FILES>..."
    ),
    # Under a short flag clap prints the verb's general usage, whatever it read.
    ("validate", "--json", "-x"): (
        "error: unexpected argument '-x' found\n\n"
        "  tip: to pass '-x' as a value, use '-- -x'\n\n"
        "Usage: lat validate [OPTIONS] <FILE>"
    ),
}


@pytest.mark.parametrize(("argv", "said"), list(_CLAP_KINDS.items()))
def test_clap_refuses_these_and_so_does_this_launcher(
    capsys: Any, monkeypatch: Any, tmp_path: Any, argv: tuple[str, ...], said: str
) -> None:
    monkeypatch.chdir(tmp_path)
    code, out, err = _run(capsys, *(a.replace("{F}", str(_CLEAN)) for a in argv))
    assert (code, out, err) == (5, "", said + _TIP)
    assert list(tmp_path.iterdir()) == []


def test_files_in_two_runs_are_merged_as_on_the_binary(
    capsys: Any, tmp_path: Any
) -> None:
    """clap takes `merge`'s files in runs between flags, each two or more, and
    merges them all; this launcher refused the second run (#1442)."""
    out = tmp_path / "m.ags"
    f = str(_CLEAN)
    code, stdout, err = _run(capsys, "merge", f, f, "--json", f, f, "--out", str(out))
    assert code == 0, err
    assert out.is_file()
    assert json.loads(stdout)["out"] == str(out)
