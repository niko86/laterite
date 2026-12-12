"""The launcher human-content gate's extractors (tools/xcheck/check_cli_content.py).

The gate compares FACTS parsed out of each launcher's human output (#542); these
tests pin the extractors over canned output copied from real runs, so an
extractor that quietly stops seeing a fact — the gate's own blind-spot mode —
goes red here rather than green-by-agreeing-on-None. The canned PRE-fix npx
outputs are kept as the A/B record: they must extract to fact dicts that
DISAGREE with the binary's, because that disagreement is the defect the gate
exists to catch.
"""

from pathlib import Path

from _tools import load_tool

_mod = load_tool("check_cli_content")
diff_facts_binary = _mod.diff_facts_binary
diff_facts_npx = _mod.diff_facts_npx
fix_facts_binary = _mod.fix_facts_binary
fix_facts_npx = _mod.fix_facts_npx
refusal_facts = _mod.refusal_facts
printed_facts = _mod.printed_facts
noted_facts = _mod.noted_facts
workbook_facts = _mod.workbook_facts
validate_facts_binary = _mod.validate_facts_binary
validate_facts_npx = _mod.validate_facts_npx

# --- validate ----------------------------------------------------------------

BINARY_CLEAN = "f.ags: clean (0 findings), dictionary 4.2 (exact)\n"
BINARY_FINDINGS = "f.ags: 5 finding(s), dictionary 4.1.1 (fallback)\n┌table┐\n"
NPX_CLEAN = "f.ags: 4.2 (exact)\n  clean: no findings\n"
NPX_FINDINGS = "f.ags: 4.1.1 (fallback)\n  5 finding(s)\n    8 (line 5, LOCA): bad\n"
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
        "usage": None,
        "listed": None,
    }
    assert refusal_facts(BINARY_NOTE)["line"].endswith("running the full check")


def test_refusal_carries_the_closed_set_and_the_near_miss():
    assert refusal_facts(BINARY_MODE_REFUSAL) == {
        "line": "error: invalid value 'erro' for '--on-type-clash <MODE>'",
        "possible": "[possible values: error, promote, coerce, widen, round]",
        "similar": "tip: a similar value exists: 'error'",
        "usage": None,
        "listed": None,
    }


def test_refusal_pre_fix_outputs_disagree_not_agree():
    """Each launcher's own words extract to a different line, and a launcher that
    printed no such line at all extracts to None, the gate's no-facts arm."""
    nothing = dict.fromkeys(("line", "possible", "similar", "usage", "listed"))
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


# --- the launcher leftovers (#1296) -------------------------------------------
# Canned from real runs. Each PRE-fix output must extract to facts that differ
# from the binary's, or to none: that is the split the gate's new checks hold.

#: `--out a --out b`: the binary refuses; the wheel and npx used the second.
BINARY_FLAG_TWICE = (
    "error: the argument '--out <PATH>' cannot be used multiple times\n"
    "\n"
    "Usage: lat validate [OPTIONS] <FILE>\n"
    "\n"
    "For more information, try '--help'.\n"
)
NPX_FLAG_TWICE_PRE_1296 = "written to b.json\n"
#: `--json --ndjson --quiet`: one sentence on the binary, another on the others.
BINARY_CONFLICT = (
    "error: the argument '--json' cannot be used with '--ndjson'\n"
    "\n"
    "Usage: lat validate --json --quiet <FILE>\n"
    "\n"
    "For more information, try '--help'.\n"
)
UVX_CONFLICT_PRE_1296 = "error: --json and --ndjson are mutually exclusive\n"
#: `excel --export --import` on the wheel BEFORE: argparse's block, no `error:`
#: line at the start of any line, and a lower-case usage that is not clap's.
UVX_EXCEL_CONFLICT_PRE_1296 = (
    "usage: lat excel [--quiet] [--export | --import] [--no-format-numeric]\n"
    "                 input output\n"
    "lat excel: error: argument --import: not allowed with argument --export\n"
)
BINARY_ENCODING = (
    'error: --encoding "bogus" not recognised (common: utf-8 / cp1252 / latin1 / '
    "iso-8859-1 / latin-9; any WHATWG encoding label is accepted)\n"
)
UVX_ENCODING_PRE_1296 = 'error: unknown encoding "bogus"\n'
BINARY_DICT = (
    "error: cannot read --dict no.ags: No such file or directory (os error 2)\n"
)
NPX_DICT_PRE_1296 = (
    "error: cannot read dict no.ags: No such file or directory (os error 2)\n"
)
BINARY_EXCEL_DONE = "exported in.ags → out.xlsx (4 sheet(s), 6 row(s))\n"
UVX_EXCEL_DONE_PRE_1296 = "exported in.ags → out.xlsx\n"
BINARY_IMPORT_DONE = (
    "imported in.xlsx → out.ags (3 sheet(s), 3 row(s))\n"
    "  warning: Column LOCA_ID__2 dropped as name does not conform to AGS4 Rule 19.\n"
)
BINARY_OUT_LINE = "wrote 5 finding(s) to o.txt\n"
UVX_OUT_LINE_PRE_1296 = "f.ags: 5 finding(s)\n"
#: Under the recovery flag: the usual sentence offered the flag in use, and the
#: wheel's and npx's `excel` named the heading as read without it.
BINARY_SUFFIX_TAKEN_PRE_1296 = (
    "error: group 'LOCA' repeats the heading 'LOCA_ID__2' (AGS4 Rule 7), so it "
    "cannot be written as a worksheet: two columns would share one name. `lat "
    "fix --risky` renames the repeat, and --recover-duplicate-headings writes "
    "the workbook with the repeat suffixed __2.\n"
)
UVX_SUFFIX_TAKEN_PRE_1296 = BINARY_SUFFIX_TAKEN_PRE_1296.replace(
    "'LOCA_ID__2'", "'LOCA_ID'"
)


def test_refusal_carries_claps_usage_line():
    """Under a repeated flag and under a refused pair the usage line is what
    differs between a launcher that reads the command line back and one that
    prints a fixed form, so the first line alone would agree over either."""
    twice = refusal_facts(BINARY_FLAG_TWICE)
    assert twice["line"] == (
        "error: the argument '--out <PATH>' cannot be used multiple times"
    )
    assert twice["usage"] == "Usage: lat validate [OPTIONS] <FILE>"
    pair = refusal_facts(BINARY_CONFLICT)
    assert pair["usage"] == "Usage: lat validate --json --quiet <FILE>"
    dropped = BINARY_CONFLICT.replace(" --quiet", "")
    assert refusal_facts(dropped)["line"] == pair["line"]
    assert refusal_facts(dropped) != pair


def test_leftover_pre_fix_refusals_disagree_not_agree():
    nothing = dict.fromkeys(("line", "possible", "similar", "usage", "listed"))
    # A launcher that ran the verb printed no refusal at all.
    assert refusal_facts(NPX_FLAG_TWICE_PRE_1296) == nothing
    assert refusal_facts(UVX_CONFLICT_PRE_1296) != refusal_facts(BINARY_CONFLICT)
    # argparse's lower-case usage block is not clap's `Usage:` line.
    assert refusal_facts(UVX_EXCEL_CONFLICT_PRE_1296) == nothing
    assert refusal_facts(UVX_ENCODING_PRE_1296) != refusal_facts(BINARY_ENCODING)
    assert refusal_facts(NPX_DICT_PRE_1296) != refusal_facts(BINARY_DICT)
    assert refusal_facts(UVX_SUFFIX_TAKEN_PRE_1296) != refusal_facts(
        BINARY_SUFFIX_TAKEN_PRE_1296
    )


def test_what_a_verb_notes_is_compared_whole_and_none_when_absent():
    assert noted_facts(BINARY_EXCEL_DONE) == {"stderr": BINARY_EXCEL_DONE}
    assert noted_facts(UVX_EXCEL_DONE_PRE_1296) != noted_facts(BINARY_EXCEL_DONE)
    # A warning under the line is content: a launcher that drops it disagrees.
    first_line_only = BINARY_IMPORT_DONE.splitlines(keepends=True)[0]
    assert noted_facts(first_line_only) != noted_facts(BINARY_IMPORT_DONE)
    assert noted_facts("") == {"stderr": None}
    assert printed_facts(UVX_OUT_LINE_PRE_1296) != printed_facts(BINARY_OUT_LINE)


def test_the_gate_runs_a_check_for_each_leftover():
    ids = {check_id for check_id, _, _ in _mod.CHECKS}
    assert {
        "refusal.flag_twice",
        "refusal.flag_twice_no_value",
        "refusal.conflict_json_ndjson",
        "refusal.conflict_warning_dials",
        "refusal.conflict_read_json_csv",
        "refusal.conflict_fix_destination",
        "refusal.conflict_excel_direction",
        "refusal.encoding_unknown",
        "refusal.dict_unreadable",
        "refusal.read_excess_fields",
        "refusal.read_suffix_taken",
        "refusal.excel_suffix_taken",
        "excel.export_line",
        "validate.out_line",
    } <= ids


def test_a_check_that_would_write_runs_on_a_copy():
    """A launcher that let a refused pair through would write: `fix --in-place`
    over its input. Such a check names its fixture by basename, which only
    resolves in the temp dir the gate copies it to."""
    for check_id in (
        "refusal.conflict_fix_destination",
        "refusal.conflict_excel_direction",
    ):
        argv = next(a for i, _, a in _mod.CHECKS if i == check_id)
        assert check_id in _mod.TEMPDIR_FIXTURES
        assert "/" not in argv[1]


def test_every_stdin_check_is_piped_an_existing_file():
    """A `-` check the gate pipes nothing to inherits the gate's own stdin, and
    would compare three launchers reading whatever that is. So every check that
    reads `-` names a file in STDIN_FIXTURES, and every file named exists (#1310)."""
    root = Path(__file__).resolve().parents[1]
    ids = {check_id for check_id, _, _ in _mod.CHECKS}
    reads_dash = {i for i, _, argv in _mod.CHECKS if "-" in argv}
    assert reads_dash, "the gate runs no `-` check"
    assert reads_dash == set(_mod.STDIN_FIXTURES)
    assert set(_mod.STDIN_FIXTURES) <= ids
    for check_id, rel in _mod.STDIN_FIXTURES.items():
        assert (root / rel).is_file(), check_id


def test_a_stdin_check_that_would_write_runs_on_a_copy():
    """`fix -` / `certify -` write where they are told, and a refusal would
    write if a launcher let it through: each runs in the gate's temp dir."""
    writers = {"fix", "certify", "merge", "excel", "pack", "unpack", "lock", "unlock"}
    for check_id, _, argv in _mod.CHECKS:
        if "-" in argv and argv[0] in writers:
            assert check_id in _mod.TEMPDIR_FIXTURES, check_id
