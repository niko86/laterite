"""The launcher human-content gate's extractors (tools/xcheck/check_cli_content.py).

The gate compares FACTS parsed out of each launcher's human output (#542); these
tests pin the extractors over canned output copied from real runs, so an
extractor that quietly stops seeing a fact — the gate's own blind-spot mode —
goes red here rather than green-by-agreeing-on-None. The canned PRE-fix npx
outputs are kept as the A/B record: they must extract to fact dicts that
DISAGREE with the binary's, because that disagreement is the defect the gate
exists to catch.
"""

from _tools import load_tool

_mod = load_tool("check_cli_content")
diff_facts_binary = _mod.diff_facts_binary
diff_facts_npx = _mod.diff_facts_npx
fix_facts_binary = _mod.fix_facts_binary
fix_facts_npx = _mod.fix_facts_npx
refusal_facts = _mod.refusal_facts
printed_facts = _mod.printed_facts
workbook_facts = _mod.workbook_facts
validate_facts_binary = _mod.validate_facts_binary
validate_facts_npx = _mod.validate_facts_npx

# --- validate ----------------------------------------------------------------

BINARY_CLEAN = "f.ags: clean (0 findings) — dictionary 4.2 (exact)\n"
BINARY_FINDINGS = "f.ags: 5 finding(s) — dictionary 4.1.1 (fallback)\n┌table┐\n"
NPX_CLEAN = "f.ags — 4.2 (exact)\n  clean — no findings\n"
NPX_FINDINGS = "f.ags — 4.1.1 (fallback)\n  5 finding(s)\n    8 (line 5, LOCA): bad\n"
#: The binary's output BEFORE #542 — no dictionary stated. Extracts to None
#: facts, which must not equal the npx extraction: that split was the finding.
BINARY_CLEAN_PRE_542 = "f.ags: clean (0 findings)\n"


def test_validate_binary_extracts_edition_resolution_count():
    assert validate_facts_binary(BINARY_CLEAN) == {
        "edition": "4.2",
        "resolution": "exact",
        "count": 0,
    }
    assert validate_facts_binary(BINARY_FINDINGS) == {
        "edition": "4.1.1",
        "resolution": "fallback",
        "count": 5,
    }


def test_validate_npx_extracts_the_same_facts():
    assert validate_facts_npx(NPX_CLEAN) == validate_facts_binary(BINARY_CLEAN)
    assert validate_facts_npx(NPX_FINDINGS) == validate_facts_binary(BINARY_FINDINGS)


def test_validate_pre_fix_output_disagrees_not_agrees():
    """An output missing the fact must extract to a DIFFERENT dict, never be
    absorbed — None-vs-None agreement would be the gate lying green."""
    facts = validate_facts_binary(BINARY_CLEAN_PRE_542)
    assert facts["edition"] is None
    assert facts != validate_facts_npx(NPX_CLEAN)


# --- diff --------------------------------------------------------------------

BINARY_DIFF = (
    "a.ags → b.ags\n"
    "  PROJ   +0 -0 ~0\n"
    "  LOCA   +1 -1 ~1\n"
    "  groups added:   SAMP\n"
    "  total: +1 added · −1 removed · ~1 changed\n"
)
BINARY_DIFF_REVERSED = (
    "b.ags → a.ags\n"
    "  PROJ   +0 -0 ~0\n"
    "  LOCA   +1 -1 ~1\n"
    "  groups removed: SAMP\n"
    "  total: +1 added · −1 removed · ~1 changed\n"
)
NPX_DIFF = (
    "a.ags → b.ags\n"
    "PROJ: +0 -0 ~0\n"
    "LOCA: +1 -1 ~1\n"
    "groups added: SAMP\n"
    "total: +1 -1 ~1\n"
)
#: npx BEFORE #542: changed groups only — no header, no heading-only PROJ, no
#: group add/remove lines, no totals.
NPX_DIFF_PRE_542 = "LOCA: +1 -1 ~1\n"


def test_diff_binary_extracts_all_fact_classes():
    facts = diff_facts_binary(BINARY_DIFF)
    assert facts == {
        "header": ["a.ags", "b.ags"],
        "groups": {"PROJ": [0, 0, 0], "LOCA": [1, 1, 1]},
        "groups_added": ["SAMP"],
        "groups_removed": [],
        "total": [1, 1, 1],
    }
    assert diff_facts_binary(BINARY_DIFF_REVERSED)["groups_removed"] == ["SAMP"]


def test_diff_npx_extracts_the_same_facts():
    assert diff_facts_npx(NPX_DIFF) == diff_facts_binary(BINARY_DIFF)


def test_diff_npx_total_line_is_not_a_group():
    """Regression: `total: +1 -1 ~1` shares the group-line shape, and a
    generic-first match chain filed it under a group named "total" on the
    gate's first run — the specific matches must win."""
    facts = diff_facts_npx(NPX_DIFF)
    assert "total" not in facts["groups"]
    assert facts["total"] == [1, 1, 1]


def test_diff_pre_fix_output_disagrees_not_agrees():
    facts = diff_facts_npx(NPX_DIFF_PRE_542)
    assert facts["header"] is None and facts["total"] is None
    assert facts != diff_facts_binary(BINARY_DIFF)


# --- fix ---------------------------------------------------------------------

BINARY_FIX = (
    "applied 1 fix(es) [reformat_numeric] → d.fixed.ags\n"
    "d.fixed.ags: 4 finding(s) remain (not mechanically fixable)\n"
)
NPX_FIX = (
    "<FixResult 106 bytes, 1 fix(es) applied, 4 residual finding(s)>"
    " [reformat_numeric] → d.fixed.ags\n"
)
#: npx BEFORE #542: the result line went to stderr, so stdout was EMPTY — the
#: no-facts arm of the gate is what catches that world, not a value split.
NPX_FIX_PRE_542_STDOUT = ""
#: npx after the stream fix but before the kinds joined the line — the gap the
#: content gate's first fix run caught live.
NPX_FIX_NO_KINDS = (
    "<FixResult 106 bytes, 1 fix(es) applied, 4 residual finding(s)> → d.fixed.ags\n"
)


def test_fix_extractors_agree_on_the_same_facts():
    facts = fix_facts_binary(BINARY_FIX)
    assert facts == {
        "applied": 1,
        "kinds": ["reformat_numeric"],
        "dest": "d.fixed.ags",
        "residual": 4,
    }
    assert fix_facts_npx(NPX_FIX) == facts


def test_fix_pre_fix_outputs_extract_to_missing_facts():
    empty = fix_facts_npx(NPX_FIX_PRE_542_STDOUT)
    assert all(v is None for v in empty.values())
    no_kinds = fix_facts_npx(NPX_FIX_NO_KINDS)
    assert no_kinds["applied"] == 1 and no_kinds["kinds"] is None


# --- refusals and the --index note -------------------------------------------

BINARY_REFUSAL = (
    "error: invalid value 'abc' for '--level <LEVEL>': invalid digit found in string\n"
    "\n"
    "For more information, try '--help'.\n"
)
#: The wheel and npx BEFORE #1288: the same exit code, each parser's own words.
UVX_REFUSAL_PRE_1288 = (
    "usage: lat pack [--quiet] [--level LEVEL] input output\n"
    "lat pack: error: argument --level: expected an integer from -131072 to 22, "
    "not abc\n"
)
NPX_REFUSAL_PRE_1288 = "error: --level expects an integer from -131072 to 22, not abc\n"
#: The binary's progress line follows its note; it is not the note.
BINARY_NOTE = (
    "note: --index not used (cannot read certificate c.idx: not found); "
    "running the full check\n"
    "validating f.ags...\n"
)


#: A value outside a closed set: the set and the near miss are content too.
BINARY_MODE_REFUSAL = (
    "error: invalid value 'erro' for '--on-type-clash <MODE>'\n"
    "  [possible values: error, promote, coerce, widen, round]\n"
    "\n"
    "  tip: a similar value exists: 'error'\n"
    "\n"
    "For more information, try '--help'.\n"
)
#: The wheel and npx BEFORE #1296. npx named the modes on its one line, in
#: words of its own; neither suggested the near miss.
UVX_MODE_REFUSAL_PRE_1296 = (
    "usage: lat merge [--quiet] --out PATH [--on-type-clash MODE] files [files ...]\n"
    "lat merge: error: argument --on-type-clash: invalid choice: 'erro' "
    "(choose from error, promote, coerce, widen, round)\n"
)
NPX_MODE_REFUSAL_PRE_1296 = "error: --on-type-clash: unknown mode 'erro' (error, promote, coerce, widen, round)\n"
#: `--index=`: the binary refuses it; npx BEFORE #1296 ran the full check under
#: a note, and the wheel printed nothing and ran it too.
BINARY_EMPTY_VALUE = (
    "error: a value is required for '--index <PATH>' but none was supplied\n"
    "\n"
    "For more information, try '--help'.\n"
)
NPX_EMPTY_VALUE_PRE_1296 = (
    "note: --index not used (cannot read certificate : not found); "
    "running the full check\n"
)


def test_refusal_is_the_whole_first_error_or_note_line():
    assert refusal_facts(BINARY_REFUSAL) == {
        "line": "error: invalid value 'abc' for '--level <LEVEL>': "
        "invalid digit found in string",
        "possible": None,
        "similar": None,
    }
    assert refusal_facts(BINARY_NOTE)["line"].endswith("running the full check")


def test_refusal_carries_the_closed_set_and_the_near_miss():
    assert refusal_facts(BINARY_MODE_REFUSAL) == {
        "line": "error: invalid value 'erro' for '--on-type-clash <MODE>'",
        "possible": "[possible values: error, promote, coerce, widen, round]",
        "similar": "tip: a similar value exists: 'error'",
    }


def test_refusal_pre_fix_outputs_disagree_not_agree():
    """Each launcher's own words extract to a different line, and a launcher that
    printed no such line at all extracts to None, the gate's no-facts arm."""
    nothing = {"line": None, "possible": None, "similar": None}
    assert refusal_facts(NPX_REFUSAL_PRE_1288) != refusal_facts(BINARY_REFUSAL)
    assert refusal_facts(UVX_REFUSAL_PRE_1288) == nothing
    assert refusal_facts("") == nothing
    # #1296: a mode outside its set, and an empty value.
    binary = refusal_facts(BINARY_MODE_REFUSAL)
    assert refusal_facts(NPX_MODE_REFUSAL_PRE_1296) != binary
    assert refusal_facts(UVX_MODE_REFUSAL_PRE_1296) == nothing
    assert refusal_facts(NPX_EMPTY_VALUE_PRE_1296) != refusal_facts(BINARY_EMPTY_VALUE)


def test_a_first_line_alone_does_not_agree_when_the_set_or_the_tip_differ():
    """The first line of a mode refusal is the same whether or not the modes and
    the suggestion follow, so the line alone would tick green over a launcher
    that dropped either."""
    binary = refusal_facts(BINARY_MODE_REFUSAL)
    lines = BINARY_MODE_REFUSAL.splitlines(keepends=True)
    no_tip = "".join(ln for ln in lines if "tip:" not in ln)
    no_set = "".join(ln for ln in lines if "possible values" not in ln)
    assert refusal_facts(no_tip)["line"] == binary["line"]
    assert refusal_facts(no_tip) != binary
    assert refusal_facts(no_set) != binary


def test_the_gate_runs_a_mode_refusal_and_an_empty_value():
    ids = {check_id for check_id, _, _ in _mod.CHECKS}
    assert {"refusal.outside_the_set", "refusal.empty_value"} <= ids


# --- read / excel on a file with a repeated heading (#1296) --------------------


def test_printed_output_is_compared_whole_and_none_when_absent():
    assert printed_facts("PROJ\nLOCA\n") == {"stdout": "PROJ\nLOCA\n"}
    assert printed_facts("PROJ\nLOCA\n") != printed_facts("PROJ\n")
    # A launcher that failed prints nothing, and three that failed alike must
    # not agree: the gate requires the fact.
    assert printed_facts("") == {"stdout": None}


def _workbook(parts: dict[str, bytes]) -> bytes:
    import io
    import zipfile

    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for name, body in parts.items():
            z.writestr(name, body)
    return buf.getvalue()


def test_a_workbook_is_its_sheets_and_cells_not_the_time_it_was_made():
    sheet = {"xl/worksheets/sheet1.xml": b"<c>LOCA_ID__2</c>"}
    a = _workbook({**sheet, "docProps/core.xml": b"made at one time"})
    b = _workbook({**sheet, "docProps/core.xml": b"made at another"})
    assert workbook_facts(a) == workbook_facts(b)
    assert list(workbook_facts(a)["parts"]) == ["xl/worksheets/sheet1.xml"]
    # A cell that differs is a different workbook.
    other = _workbook({"xl/worksheets/sheet1.xml": b"<c>LOCA_ID</c>"})
    assert workbook_facts(a) != workbook_facts(other)


def test_no_workbook_is_no_fact():
    assert workbook_facts(None) == {"parts": None}
    assert workbook_facts(_workbook({"docProps/core.xml": b"x"})) == {"parts": None}
