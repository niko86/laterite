"""`lat validate --index <cert>` on the uvx launcher — the door this CLI never had.

The surface census's per-verb FLAG table is what surfaced this. Every earlier gate
compared VERB names, and `validate` is present on all three launchers, so they all
agreed — while the binary and npx took a `.ags.idx` certificate on that verb and uvx
simply had no `--index` at all. A script portable across the three launchers was not.

These tests assert the OUTPUT, never that the flag parses: a certificate that is
honoured says `report.certified`, and one that is not does not. The distinction is the
whole feature — the first implementation here PARSED `--index` perfectly and skipped
nothing, and only asserting on the outcome caught it.

`certified` used to be a *value of* `resolution` ("certified" instead of "exact"), which
conflated two facts: WHICH dictionary judged the file, and WHETHER the rule engine ran.
A certified read now reports both — the edition the cert recorded, and that the engine
was skipped — because a caller reading `resolution` to find out which edition applied
should not have that answer replaced by an unrelated one.
"""

from __future__ import annotations

import json
from pathlib import Path

import laterite
import pytest
from laterite import _cli

#: The shared hand-authored ERROR-clean fixture (CRLF, pinned by `.gitattributes`) —
#: the same one the Rust cert tests mint over. Referenced, not copied: a second copy
#: is a second thing to drift, which is the bug this whole census exists to catch.
_CLEAN = (
    Path(__file__).resolve().parents[3]
    / "rust-packages"
    / "laterite-ags4-validator"
    / "tests"
    / "fixtures"
    / "clean_minimal.ags"
).read_bytes()


def _certified(path, cert) -> bool:
    """Did the certificate stand in for the rule engine? — via the library's handle
    door, whose trust decision `_cli._with_cert`'s verdict door shares."""
    return (
        laterite.read(str(path), index=str(cert))
        .validate(warnings=False)
        .report.certified
    )


def _mint(tmp_path):
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN)
    cert = laterite.read(str(src)).certify()
    return src, cert


def test_cli_validate_accepts_index(tmp_path, capsys):
    """The flag exists at all — `--index` used to be an unknown-argument error here."""
    src, cert = _mint(tmp_path)
    assert _cli.main(["validate", str(src), "--index", str(cert), "--no-warnings"]) == 0
    capsys.readouterr()


def test_cli_index_skips_the_rule_engine(tmp_path, capsys):
    """A fresh cert must STAND IN for the rules pass, not merely be read and dropped.

    `report.certified` is the only proof of that; the finding count is 0 either way, so
    a `--index` that quietly did nothing would still exit 0 and print the same clean
    verdict.
    """
    src, cert = _mint(tmp_path)
    assert _certified(src, cert) is True

    assert _cli.main(["validate", str(src), "--index", str(cert), "--no-warnings"]) == 0
    err = capsys.readouterr().err
    assert "rule engine skipped" in err, f"the skip must be announced, got: {err!r}"


def test_cli_index_a_vouched_validate_never_parses_the_file(
    tmp_path, capsys, monkeypatch
):
    """A cert that vouches needs a hash of the file and nothing else (#1131). The flag
    used to build a handle first, so it parsed the whole file, and hashed it, before
    the validate hashed it again."""
    src, cert = _mint(tmp_path)
    parses: list[object] = []
    parse = laterite._laterite_native.parse_arrow

    def counted(*args, **kwargs):
        parses.append(args or kwargs)
        return parse(*args, **kwargs)

    monkeypatch.setattr(laterite._laterite_native, "parse_arrow", counted)
    laterite.read(str(src))
    assert len(parses) == 1, "the counter must see a parse"

    assert _cli.main(["validate", str(src), "--index", str(cert), "--no-warnings"]) == 0
    assert "rule engine skipped" in capsys.readouterr().err
    assert len(parses) == 1, "a vouched --index parsed the file"


def test_cli_index_auto_sentinel_does_not_disarm_the_skip(tmp_path, capsys):
    """`--dict-version` defaults to the STRING `"auto"`, the CLI's sentinel for "no pin".

    The library has no such value: hand it `"auto"` and the request looks like a FORCED
    edition, so a certificate minted without one stops covering it and the skip silently
    turns off. That is exactly what this flag did the first time it ran — it parsed, it
    exited 0, it printed a clean verdict, and it never once skipped the engine. Nothing
    but the resolution would have told you.
    """
    src, cert = _mint(tmp_path)

    assert (
        _cli.main(
            [
                "validate",
                str(src),
                "--index",
                str(cert),
                "--no-warnings",
                "--dict-version",
                "auto",
            ]
        )
        == 0
    )
    err = capsys.readouterr().err
    assert "rule engine skipped" in err, "the `auto` sentinel must not disarm the cert"


def test_cli_index_a_forced_edition_correctly_refuses_the_cert(tmp_path, capsys):
    """The other half: a cert minted WITHOUT a forced edition must not cover a request
    that forces one. Proving the skip is a real profile check, not an unconditional yes."""
    src, cert = _mint(tmp_path)

    assert (
        _cli.main(
            [
                "validate",
                str(src),
                "--index",
                str(cert),
                "--no-warnings",
                "--dict-version",
                "4.2",
            ]
        )
        == 0
    )
    err = capsys.readouterr().err
    assert "rule engine skipped" not in err, (
        "a forced edition is more than the cert vouches for"
    )


def test_cli_index_stale_cert_is_a_note_not_an_error(tmp_path, capsys):
    """A cert that went stale must NOT stop the tool: the binary notes it and runs the
    full check. Refusing to validate because a sidecar aged out would be the worse
    failure — the file itself is still perfectly checkable."""
    src, cert = _mint(tmp_path)
    # Append a broken group, so the cert no longer matches AND the file now has findings.
    src.write_bytes(_CLEAN + b'\r\n"GROUP","EXTRA"\r\n')

    code = _cli.main(["validate", str(src), "--index", str(cert)])
    out = capsys.readouterr()

    assert code == 1, "the full check must run and report the new findings"
    assert "--index not used" in out.err, (
        f"the stale cert must be explained: {out.err!r}"
    )
    assert "finding(s)" in out.out


def test_cli_index_wrong_file_cert_is_caught(tmp_path, capsys):
    """A certificate for a DIFFERENT file must be rejected on its bytes. This is the
    case npx got wrong in the most complete way possible: it accepted `--index`, read
    nothing, and validated as if the flag were absent."""
    _src, cert = _mint(tmp_path)
    other = tmp_path / "other.ags"
    # Still error-clean, but not the same bytes — so the cert's SHA-256 cannot match.
    other.write_bytes(_CLEAN + b"\r\n")

    assert (
        _cli.main(["validate", str(other), "--index", str(cert), "--no-warnings"]) == 0
    )
    err = capsys.readouterr().err
    assert "--index not used" in err, (
        "a cert minted for another file must not be trusted"
    )


def test_cli_index_json_output_is_unchanged_by_the_cert(tmp_path, capsys):
    """`--json` is a wire contract shared with the binary and npx. The certified path
    synthesises its verdict rather than running the engine, so it must still produce
    the same JSON shape a clean engine run does."""
    src, cert = _mint(tmp_path)

    assert (
        _cli.main(
            ["validate", str(src), "--index", str(cert), "--no-warnings", "--json"]
        )
        == 0
    )
    certified = json.loads(capsys.readouterr().out)

    assert _cli.main(["validate", str(src), "--no-warnings", "--json"]) == 0
    engine = json.loads(capsys.readouterr().out)

    assert certified == engine, (
        "a certificate must not change what the verdict LOOKS like"
    )


# --- a certificate that cannot be used at all (#1283) ------------------------
# The two cases below used to end in a traceback and exit 1: the library raised a
# builtin FileNotFoundError / ValueError for the CERTIFICATE, and `_with_cert` caught
# only the stale case. The binary notes the certificate and validates the file.


def test_cli_index_missing_cert_is_a_note_and_the_full_check_runs(tmp_path, capsys):
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN)
    missing = tmp_path / "no-such.ags.idx"

    code = _cli.main(["validate", str(src), "--index", str(missing), "--no-warnings"])
    out = capsys.readouterr()

    assert code == 0, out.err
    # The whole note, because it is the Rust binary's and Node's too (#1288): a
    # missing certificate is "not found", not the OS error text each runtime
    # words its own way.
    assert out.err == (
        f"note: --index not used (cannot read certificate {missing}: not found); "
        "running the full check\n"
    )
    assert "clean" in out.out, "the verdict still goes to stdout"


def test_cli_index_not_a_cert_is_a_note_and_the_full_check_runs(tmp_path, capsys):
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN)
    bogus = tmp_path / "bogus.ags.idx"
    bogus.write_text("not a certificate\n", encoding="utf-8")

    code = _cli.main(["validate", str(src), "--index", str(bogus), "--no-warnings"])
    err = capsys.readouterr().err

    assert code == 0, err
    assert f"note: --index not used ({bogus} is not a valid .ags.idx certificate" in err
    assert "running the full check" in err


def test_cli_index_unusable_cert_does_not_decide_the_exit_code(tmp_path, capsys):
    """The note must not become a pass: the verdict is the engine's, on the file."""
    src = tmp_path / "broken.ags"
    src.write_bytes(_CLEAN + b'\r\n"GROUP","EXTRA"\r\n')

    code = _cli.main(["validate", str(src), "--index", str(tmp_path / "no.idx")])
    out = capsys.readouterr()

    assert code == 1
    assert "--index not used" in out.err
    assert "finding(s)" in out.out


def test_cli_index_missing_source_is_an_error_not_a_note_about_the_cert(
    tmp_path, capsys
):
    """The cert is fine here; the FILE is missing. Blaming the certificate would send
    the user to rebuild the wrong thing — and this, too, used to be a traceback."""
    _src, cert = _mint(tmp_path)

    code = _cli.main(["validate", str(tmp_path / "gone.ags"), "--index", str(cert)])
    err = capsys.readouterr().err

    assert code == 3
    assert "--index not used" not in err


# --- the library doors (#1283) ------------------------------------------------


@pytest.mark.parametrize("door", [laterite.read, laterite.validate])
def test_library_missing_cert_names_the_certificate(tmp_path, door):
    """A missing file is the builtin FileNotFoundError on this surface (so callers can
    `except FileNotFoundError`); what was missing is which of the two paths it was."""
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN)
    missing = tmp_path / "no-such.ags.idx"

    with pytest.raises(FileNotFoundError, match="cannot read certificate") as e:
        door(str(src), index=str(missing))
    assert str(missing) in str(e.value)


@pytest.mark.parametrize("door", [laterite.read, laterite.validate])
def test_library_missing_cert_is_an_ags4_error_too(tmp_path, door):
    """It was the bare builtin, so `except laterite.Ags4Error` missed the one
    failure a caller of `index=` should expect, where Node's caught it (#1288)."""
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN)
    missing = tmp_path / "no-such.ags.idx"

    with pytest.raises(laterite.Ags4Error) as e:
        door(str(src), index=str(missing))
    assert isinstance(e.value, FileNotFoundError)
    assert e.value.exit_code == 3, "the launchers' not-found code"
    assert str(e.value) == f"cannot read certificate {missing}: not found"


def test_library_unreadable_cert_keeps_the_os_reason(tmp_path):
    """Only a missing certificate is reworded. Any other failure to read one still
    says what the OS said, and is the same class."""
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN)
    a_dir = tmp_path / "dir.ags.idx"
    a_dir.mkdir()

    with pytest.raises(laterite.Ags4Error) as e:
        laterite.validate(str(src), index=str(a_dir))
    assert isinstance(e.value, FileNotFoundError)
    assert str(e.value).startswith(f"cannot read certificate {a_dir}: ")
    assert not str(e.value).endswith("not found")


@pytest.mark.parametrize("door", [laterite.read, laterite.validate])
def test_library_not_a_cert_is_an_ags4_error(tmp_path, door):
    """A file that is not a certificate used to escape as a bare ValueError, so
    `except laterite.Ags4Error` missed the failure a caller of `index=` should expect."""
    src = tmp_path / "clean.ags"
    src.write_bytes(_CLEAN)
    bogus = tmp_path / "bogus.ags.idx"
    bogus.write_text("not a certificate\n", encoding="utf-8")

    with pytest.raises(laterite.Ags4Error) as e:
        door(str(src), index=str(bogus))
    assert e.value.exit_code == 6
    assert f"{bogus} is not a valid .ags.idx certificate" in str(e.value)


def test_cli_index_missing_source_wins_over_an_unusable_cert(tmp_path, capsys):
    """Both are wrong: the binary opens the file first, so the file is what it reports."""
    code = _cli.main(
        ["validate", str(tmp_path / "gone.ags"), "--index", str(tmp_path / "no.idx")]
    )
    err = capsys.readouterr().err

    assert code == 3
    assert "--index not used" not in err
