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
    assert "mutually exclusive" in err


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
    assert "two files" in err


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
    assert "mutually exclusive" in err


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


#: clap's value name for each value flag, as the binary prints it in a refusal.
_VALUE_NAMES = {
    "--dict": "PATH",
    "--dict-rows": "MODE",
    "--dict-version": "V",
    "--encoding": "NAME",
    "--fix-out": "PATH",
    "--index": "PATH",
    "--json-out": "PATH",
    "--level": "LEVEL",
    "--log-n": "N",
    "--max-findings-per-rule": "N",
    "--on-code-case": "MODE",
    "--on-date-mismatch": "SIDE",
    "--on-missing-tran": "MODE",
    "--on-type-clash": "MODE",
    "--out": "PATH",
    "--password-file": "PATH",
    "--recode": "PATH",
    "--row-order": "ORDER",
    "--tran-date": "DATE",
    "--tran-description": "TEXT",
    "--tran-issue": "ISNO",
    "--tran-producer": "NAME",
    "--tran-recipient": "NAME",
    "--tran-remarks": "TEXT",
    "--tran-status": "STATUS",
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

#: Every flag with a closed set, and the set in the order the binary lists it.
_CLOSED_SETS = [
    ("fix", "--on-code-case", "keep, standard"),
    ("fix", "--on-date-mismatch", "values, unit"),
    ("merge", "--dict-rows", "keep, prune"),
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


_INTEGER_FLAGS = {"--level", "--log-n", "--max-findings-per-rule"}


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
    elif name == "PATH" or listed:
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
