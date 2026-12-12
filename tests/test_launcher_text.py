"""Launcher text from one source (#1442): the gates that hold it, each shown red
on a planted drift.

The three `lat` launchers name a flag's value the same way (`--out <PATH>`)
because each reads one table, `laterite-ags4-hostopts`' `FLAG_VALUE_NAMES`, and
the census records the name each launcher shows so a launcher that stops
reading it is a divergence. And they refuse in the same words because the
content gate (`tools/xcheck/check_cli_content.py`) compares what each prints.
"""

from __future__ import annotations

import copy
import json

from _tools import load_tool

census = load_tool("gen_census")


def _surfaces() -> dict:
    """The authority's recorded census tables, and an npx copy of them."""
    ssot = json.loads(census.SSOT.read_text(encoding="utf-8"))
    base = copy.deepcopy(ssot["surfaces"][census.AUTHORITY])
    return {census.AUTHORITY: base, "cli-npx": copy.deepcopy(base)}


# --- the census holds each flag's value name ---------------------------------


def test_the_census_records_a_value_name_for_every_value_flag() -> None:
    """The column the launchers are held to. Every flag that takes a value has
    one, and a bare switch has none."""
    auth = _surfaces()[census.AUTHORITY]
    names = auth["value_names"]
    for verb, flags in auth["args"].items():
        for flag, takes_value in flags.items():
            if flag.startswith("--") and takes_value:
                assert names.get(f"{verb} {flag}"), f"{verb} {flag} has no value name"
            else:
                assert f"{verb} {flag}" not in names
    assert names["validate --out"] == "PATH"
    assert names["pack --level"] == "LEVEL"


def test_a_launcher_showing_another_value_name_is_a_divergence() -> None:
    surfaces = _surfaces()
    surfaces["cli-npx"]["value_names"]["validate --out"] = "FILE"
    found = [(d["table"], d["surface"], d["key"]) for d in census.divergences(surfaces)]
    assert found == [("value-names", "cli-npx", "validate --out")]


def test_agreeing_value_names_are_no_divergence() -> None:
    assert census.divergences(_surfaces()) == []


# --- the content gate holds the launchers' words ------------------------------

gate = load_tool("check_cli_content")

#: The binary's refusal of `validate - --check-files`, as it prints it.
CHECK_FILES = (
    "error: --check-files cannot be used with '-': Rule 20 looks for a FILE "
    "folder beside the file, and stdin has none\n"
)


def _leg(stderr: str, code: int = 5) -> list[str]:
    """A stand-in launcher that refuses any command line with `stderr`: the
    shell prints its first argument and exits with its second, so the text
    needs no quoting."""
    return ["sh", "-c", 'printf "%s" "$0" >&2; exit "$1"', stderr, str(code)]


def _run(legs: dict[str, list[str]]) -> list[str]:
    check = next(c for c in gate.CHECKS if c[0] == "refusal.stdin_check_files")
    got = gate.run_check(*check, legs, census.REPO)
    return gate.judge(check[0], check[1], got)


def test_launchers_in_one_voice_pass_the_gate() -> None:
    legs = {name: _leg(CHECK_FILES) for name in ("cli-native", "cli-uvx", "cli-npx")}
    assert _run(legs) == []


def test_a_drift_in_one_launchers_text_turns_the_gate_red() -> None:
    drifted = CHECK_FILES.replace("stdin has none", "stdin has no folder")
    legs = {
        "cli-native": _leg(CHECK_FILES),
        "cli-uvx": _leg(CHECK_FILES),
        "cli-npx": _leg(drifted),
    }
    found = _run(legs)
    assert found[0] == "[content-split] refusal.stdin_check_files:"
    assert any("stdin has no folder" in line for line in found)


def test_the_same_words_under_another_exit_code_turn_the_gate_red() -> None:
    legs = {
        "cli-native": _leg(CHECK_FILES),
        "cli-uvx": _leg(CHECK_FILES, code=2),
    }
    assert _run(legs)[0] == "[content-split] refusal.stdin_check_files:"


def test_a_launcher_listing_another_operand_under_clap_s_line_is_red() -> None:
    """clap lists the operands not given straight under its line (#1442); a
    launcher that names another, or none, said something else."""
    said = (
        "error: the following required arguments were not provided:\n  <OUTPUT>\n\n"
        "Usage: lat pack <INPUT> <OUTPUT>\n"
    )
    facts = gate.refusal_facts(said)
    assert facts["listed"] == "<OUTPUT>"
    assert gate.refusal_facts(said.replace("<OUTPUT>\n\n", "<INPUT>\n\n")) != facts
    assert gate.refusal_facts(said.replace("  <OUTPUT>\n", "")) != facts


def test_a_progress_line_after_a_note_is_not_listed() -> None:
    noted = "note: --index not used; running the full check\nvalidating f.ags...\n"
    assert gate.refusal_facts(noted)["listed"] is None


# --- every class of refusal has a check or a register row ---------------------

#: The refusal classes as a binary's census names them, cut to a few.
CLASSES = {
    "sentences": {"stdin_check_files": CHECK_FILES[len("error: ") :].strip()},
    "clap": ["ArgumentConflict"],
}
CASES = {
    "sentence:stdin_check_files": ("refusal.stdin_check_files",),
    "clap:ArgumentConflict": ("refusal.flag_twice", "register:a-row"),
}
CHECK_IDS = {"refusal.stdin_check_files", "refusal.flag_twice"}


def test_classes_each_read_by_a_check_or_held_by_a_row_pass() -> None:
    assert gate.class_problems(CLASSES, CASES, CHECK_IDS, {"a-row"}) == []


def test_a_class_the_binary_raises_with_nothing_holding_it_is_red() -> None:
    classes = {**CLASSES, "clap": ["ArgumentConflict", "TooFewValues"]}
    assert gate.class_problems(classes, CASES, CHECK_IDS, {"a-row"}) == [
        "clap:TooFewValues: the binary raises it, and no check reads it and no "
        "register row holds it"
    ]


def test_a_class_the_binary_no_longer_raises_is_red() -> None:
    classes = {**CLASSES, "clap": []}
    assert gate.class_problems(classes, CASES, CHECK_IDS, {"a-row"}) == [
        "clap:ArgumentConflict: the binary no longer raises it"
    ]


def test_a_class_held_by_a_missing_check_or_row_is_red() -> None:
    assert gate.class_problems(CLASSES, CASES, {"refusal.flag_twice"}, set()) == [
        "clap:ArgumentConflict: register:a-row is not a row of surface-differences.json",
        "sentence:stdin_check_files: refusal.stdin_check_files is not a check",
    ]


def test_a_check_filed_under_a_class_its_line_is_not_is_red() -> None:
    line = CHECK_FILES.strip()
    assert gate.class_of_line("refusal.stdin_check_files", line, CLASSES, CASES) is None
    other = "error: the argument '--out <PATH>' cannot be used multiple times"
    assert gate.class_of_line("refusal.flag_twice", other, CLASSES, CASES) is None
    why = gate.class_of_line("refusal.flag_twice", line, CLASSES, CASES)
    assert why is not None
    assert why.startswith("refusal.flag_twice is filed under clap:ArgumentConflict")


def test_a_sentence_template_matches_its_changing_parts() -> None:
    classes = {
        "sentences": {
            "stdin_not_read": "'-' reads stdin only on validate, read, fix and "
            "certify; {verb} needs a file path"
        },
        "clap": [],
    }
    cases = {"sentence:stdin_not_read": ("refusal.stdin_diff",)}
    line = (
        "error: '-' reads stdin only on validate, read, fix and certify; "
        "diff needs a file path"
    )
    assert gate.class_of_line("refusal.stdin_diff", line, classes, cases) is None
    assert gate.class_of_line("refusal.stdin_diff", line + ".", classes, cases)


def test_the_gate_files_every_check_it_names_and_the_register_rows_exist() -> None:
    """The class table names only checks the gate runs and rows the register
    has: what the gate itself would fail on, held here where no launcher is
    built."""
    rows = json.loads((census.REPO / gate.REGISTER).read_text(encoding="utf-8"))
    raised = {
        "sentences": {
            c.removeprefix("sentence:"): ""
            for c in gate.CLASS_CASES
            if c.startswith("sentence:")
        },
        "clap": [
            c.removeprefix("clap:") for c in gate.CLASS_CASES if c.startswith("clap:")
        ],
    }
    assert (
        gate.class_problems(
            raised,
            gate.CLASS_CASES,
            {c[0] for c in gate.CHECKS},
            {r["id"] for r in rows["rows"]},
        )
        == []
    )
