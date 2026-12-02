"""#1243 — a PA value that fails Rule 16 only because no concatenator is declared.

With no ``TRAN_RCON`` column (or an empty one) a value such as ``CP+RC`` is
checked whole (O-54), and an absent column raises no Rule 11a/11b (O-23), so the
Rule 16 error is the only finding. Two halves, pinned on the issue's own file:

* the advisory: a separate ``FYI (Related to Rule 16)`` naming the parts the
  default ``+`` would split it into (O-64), the error itself left word-for-word;
* the repair: the RISKY tier of ``fix`` declares ``TRAN_DLIM`` and ``TRAN_RCON``
  with their defaults; the safe tier and a file with no ``TRAN`` group get none.
"""

from __future__ import annotations

import io

import laterite
import pytest

FYI16 = "FYI (Related to Rule 16)"
R16 = "AGS Format Rule 16"

TRAN = (
    '"GROUP","TRAN"\r\n"HEADING","TRAN_ISNO","TRAN_AGS"\r\n'
    '"UNIT","",""\r\n"TYPE","X","X"\r\n"DATA","1","4.1"\r\n\r\n'
)
REST = (
    '"GROUP","ABBR"\r\n"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"\r\n'
    '"UNIT","","",""\r\n"TYPE","X","X","X"\r\n'
    '"DATA","LOCA_TYPE","CP","Cable percussion"\r\n'
    '"DATA","LOCA_TYPE","RC","Rotary cored"\r\n\r\n'
    '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_TYPE"\r\n'
    '"UNIT","",""\r\n"TYPE","ID","PA"\r\n"DATA","BH1","CP+RC"\r\n'
)
WITH_TRAN = (TRAN + REST).encode()
NO_TRAN = REST.encode()


def _rows(report, rule: str) -> list[str]:
    return [d["desc"] for d in report.findings.to_dicts() if d["rule"] == rule]


def _hints(report) -> list[str]:
    return [d for d in _rows(report, FYI16) if "default concatenator" in d]


def test_the_error_stands_and_the_fyi_names_the_parts():
    rep = laterite.validate(WITH_TRAN, fyi=True)
    assert _rows(rep, R16) == [
        'Abbreviation "CP+RC" under LOCA_TYPE is not defined in the ABBR group.'
    ]
    assert _hints(rep) == [
        '"CP+RC" under LOCA_TYPE would be defined as "CP" and "RC" if TRAN_RCON '
        'declared the default concatenator "+"; the file has no TRAN_RCON column, '
        "so the value is checked whole."
    ]


def test_without_fyi_there_is_no_hint():
    assert _hints(laterite.validate(WITH_TRAN)) == []


def test_an_empty_tran_rcon_is_named_as_empty():
    data = WITH_TRAN.replace(b'"TRAN_AGS"', b'"TRAN_AGS","TRAN_RCON"', 1)
    data = data.replace(
        b'"UNIT","",""\r\n"TYPE","X","X"', b'"UNIT","","",""\r\n"TYPE","X","X","X"', 1
    )
    data = data.replace(b'"DATA","1","4.1"', b'"DATA","1","4.1",""', 1)
    hints = _hints(laterite.validate(data, fyi=True))
    assert len(hints) == 1 and "TRAN_RCON is empty" in hints[0], hints


def test_the_safe_tier_adds_no_column():
    fixed = laterite.fix(data=WITH_TRAN)
    assert fixed.bytes == WITH_TRAN
    assert fixed.risky_available == 1


@pytest.mark.parametrize("handle", [False, True])
def test_the_risky_tier_declares_both_columns(handle):
    if handle:
        fixed = laterite.read(data=WITH_TRAN).fix(risky=True)
        applied, out = fixed.fix_report.applied, fixed.fix_report.bytes
    else:
        res = laterite.fix(data=WITH_TRAN, risky=True)
        applied, out = res.applied, res.bytes
    assert [(a["kind"], a["rule"], a["risk"]) for a in applied] == [
        ("insert_tran_rcon", R16, "risky")
    ]
    assert b'"HEADING","TRAN_ISNO","TRAN_AGS","TRAN_DLIM","TRAN_RCON"\r\n' in out
    assert b'"DATA","1","4.1","|","+"\r\n' in out
    after = laterite.validate(out, fyi=True)
    assert _rows(after, R16) == [] and _hints(after) == []


def test_no_tran_group_gets_the_hint_but_no_insertion():
    assert len(_hints(laterite.validate(NO_TRAN, fyi=True))) == 1
    fixed = laterite.fix(data=NO_TRAN, risky=True)
    assert not any(a["kind"] == "insert_tran_rcon" for a in fixed.applied)
    assert b"TRAN_RCON" not in fixed.bytes


def test_compat_keeps_python_ags4_rule_16_wording():
    from laterite import compat

    out = compat.check_file(io.StringIO(WITH_TRAN.decode()))
    assert [d["desc"] for d in out[R16]] == [
        '"CP+RC" under LOCA_TYPE in LOCA not found in ABBR group.'
    ]
