#!/usr/bin/env python3
"""The launcher-contract CONTENT gate: the same facts from every `lat` launcher.

The tiered contract (`ags-wiki/design/dec-launcher-contract.md`, #542) frees each
launcher's *human* layout but binds its *content*: a reader must not learn less
from one launcher than another. Byte gates cannot hold that tier — the layouts
differ by design — so this gate parses each launcher's human output into a FACTS
dict and compares the dicts. It found real holes on day one: `validate` stated
the dictionary edition on npx only, and `npx diff` dropped the header, the
heading-only groups, the group add/remove lines and the totals.

Reuses `emit_cli.py`'s launcher resolution (the three-launcher subprocess
harness) rather than growing a second one. A launcher whose executable is absent
is REPORTED on every run — never silently skipped — and `--require-legs all`
(CI) turns absence into failure, mirroring `xcheck` itself.

Scope — printed on every run, because a filter nobody can see is a blind spot
with a green tick on it: this gate reads the human forms of `validate`,
`diff` and `fix`, the line a launcher refuses a flag value, a repeated flag,
a pair of flags, a missing input, a row it cannot read or a group that repeats
a heading with, and the line it notes an unused `--index` with. For a file
holding such a group it also reads what `read` prints for the groups beside it
and the workbook `excel --recover-duplicate-headings` writes. It reads what
`read --encoding`, `diff --json --max-rows-per-group` and `fix --only` /
`--exclude` print, and the workbook `excel --groups` / `--encoding` writes
(#1310), what `fix --risky` prints for a month-first date column (#1342), and what `validate`, `read`, `fix` and `certify` print with a file
piped to stdin as `-`, and each refusal of `-`. And it reads the
line `excel` and `validate --out` / `--json-out` and `read --out` confirm what
they wrote with, and the `merge --json` report under a custom `--dict`, the one
merge fact a dropped dictionary changes. It reads the workbook `excel
--truncate-excess-fields` writes and the line a transport verb fails with
(#1417), and what `merge --mode` prints (#1419). Every class of refusal the
binary raises, each sentence `lat` words itself and each clap error kind, has a
check here or a row of the register of differences, and each run prints the
classes it holds by a row and so does not read (#1442). Other machine forms (`--json`/`--ndjson`/`--csv`) are the
byte-exact tier, held by `emit_cli.py` + `xcheck`. Not read: what `pack`,
`unpack`, `lock` and `unlock` say on success (the binary's line carries the
time it took, which no two runs share), and the other verbs' human facts,
which have no recorded divergence and no extractor yet.

    python tools/xcheck/check_cli_content.py [--repo-root <dir>] [--require-legs all|present]
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from emit_cli import launchers

_CLEAN = "rust-packages/laterite-ags4-validator/tests/fixtures/clean_minimal.ags"
_DIRTY = (
    "rust-packages/laterite-ags4-validator/tests/fixtures/rule8_dp_wrong_precision.ags"
)
_DIFF_A = "rust-packages/laterite-ags4-xcheck/cases/inputs/diff_base.ags"
#: Carries every diff fact class at once: a heading-only group (PROJ — the one
#: npx's `added || removed || changed` filter dropped), a row-changed group
#: (LOCA), and a whole group present on one side only (SAMP). Run reversed, the
#: same pair exercises `groups removed`.
_DIFF_B = "rust-packages/laterite-ags4-xcheck/cases/inputs/diff_rev_facts.ags"
#: A sound group either side of one whose HEADING row names a heading twice:
#: the group `read` refuses, beside the ones it must still print (#1296).
_REPEAT = "rust-packages/laterite-ags4-xcheck/cases/inputs/repeated_heading.ags"
#: The same file with its third LOCA heading renamed `LOCA_ID__2`: the name the
#: recovery flag would give the repeat, so the flag cannot read the group either.
_TAKEN = "rust-packages/laterite-ags4-xcheck/cases/inputs/suffix_taken.ags"
#: A DATA row with one field more than its HEADING row.
_EXCESS = "rust-packages/laterite-ags4-validator/tests/fixtures/rule4_field_count.ags"
#: A DATA row before the first GROUP row, with a GROUP after it (#1417).
_STRUCTURE = "rust-packages/laterite-ags4-xcheck/cases/inputs/data_before_group.ags"
#: Two revisions of one LOCA group, the newer with a `2DP` value written
#: `300.0`: `merge --mode autofix` pads it, `report` keeps it, and `strict`
#: refuses the merged file, which has errors (#1419).
_MODE = "rust-packages/laterite-ags4-xcheck/cases/inputs/merge_mode_"
_MODE_A, _MODE_B = _MODE + "a.ags", _MODE + "b.ags"
#: A certificate of `_CLEAN` whose engine fingerprint no build has: it loads,
#: matches the bytes, and cannot answer, on every engine to come (#1417).
_OTHER_ENGINE = (
    "rust-packages/laterite-ags4-xcheck/cases/inputs/clean_minimal.other_engine.ags.idx"
)
#: Two revisions of one bespoke `XTRA` test, and the custom dictionary that is
#: the only thing giving XTRA a KEY (#1305): under it the revised row is one
#: changed row, without it a removal and an addition.
_XTRA = "rust-packages/laterite-ags4-validator/tests/fixtures/custom_dict/"
_XTRA_A, _XTRA_B = _XTRA + "xtra_rev_a.ags", _XTRA + "xtra_rev_b.ags"
_XTRA_DICT = _XTRA + "xtra.dict.json"
#: One SAMP sample whose `SAMP_TOP` KEY is `1.5` under 1DP, then `1.50` under
#: 2DP with a different remark: diff pairs it by value, as merge does (#1331).
_NUMKEY = "rust-packages/laterite-ags4-xcheck/cases/inputs/merge_numeric_key_"
_NUMKEY_A, _NUMKEY_B = _NUMKEY + "a.ags", _NUMKEY + "b.ags"
#: Two groups whose text cells hold cp1252 bytes that are not UTF-8: read only
#: under `--encoding cp1252`, and refused without it (#1310).
_CP1252 = "rust-packages/laterite-ags4-xcheck/cases/inputs/cp1252_cell.ags"
#: A `DT` column under `yyyy-mm-dd` whose every value is month-first with a
#: second number above 12: `fix --risky` rewrites it in one fix (#1342).
_MONTH_FIRST = "rust-packages/laterite-ags4-xcheck/cases/inputs/month_first_dates.ags"


# --- extractors --------------------------------------------------------------
# One per launcher family per verb. An extractor never guesses: a fact its
# layout should carry but doesn't comes back as None / absent, and the compare
# fails showing both dicts — that IS the finding.


def validate_facts_binary(stdout: str) -> dict:
    """The `lat` binary and the wheel launcher (byte-identical layouts):
    `<file>: clean (0 findings), dictionary <ed> (<res>)` or
    `<file>: <n> finding(s), dictionary <ed> (<res>)` + a table."""
    head = stdout.splitlines()[0] if stdout else ""
    m = re.search(r", dictionary (\S+) \((\w+)\)", head)
    n = None
    if "clean (0 findings)" in head:
        n = 0
    elif cm := re.search(r": (\d+) finding\(s\)", head):
        n = int(cm.group(1))
    return {
        "edition": m.group(1) if m else None,
        "resolution": m.group(2) if m else None,
        "count": n,
    }


def validate_facts_npx(stdout: str) -> dict:
    """npx: `<file>: <ed> (<res>)` head, then `  clean: no findings` or
    `  <n> finding(s)` + finding lines."""
    lines = stdout.splitlines()
    head = lines[0] if lines else ""
    m = re.search(r": (\S+) \((\w+)\)$", head)
    body = lines[1] if len(lines) > 1 else ""
    n = None
    if "clean: no findings" in body:
        n = 0
    elif cm := re.search(r"(\d+) finding\(s\)", body):
        n = int(cm.group(1))
    return {
        "edition": m.group(1) if m else None,
        "resolution": m.group(2) if m else None,
        "count": n,
    }


def diff_facts_binary(stdout: str) -> dict:
    """The binary / wheel layout: `a → b` header, `  CODE   +x -y ~z` per delta
    group, `  groups added:   …` / `  groups removed: …`, and
    `  total: +A added · −R removed · ~C changed` (U+2212 minus)."""
    facts: dict = {
        "header": None,
        "groups": {},
        "groups_added": [],
        "groups_removed": [],
        "total": None,
    }
    for line in stdout.splitlines():
        if m := re.fullmatch(r"(\S+) → (\S+)", line.strip()):
            if facts["header"] is None:
                facts["header"] = [m.group(1), m.group(2)]
        elif m := re.fullmatch(r"\s+(\S+)\s+\+(\d+) -(\d+) ~(\d+)", line):
            facts["groups"][m.group(1)] = [
                int(m.group(2)),
                int(m.group(3)),
                int(m.group(4)),
            ]
        elif m := re.match(r"\s+groups added:\s+(.*)", line):
            facts["groups_added"] = [g.strip() for g in m.group(1).split(",")]
        elif m := re.match(r"\s+groups removed:\s+(.*)", line):
            facts["groups_removed"] = [g.strip() for g in m.group(1).split(",")]
        elif m := re.match(
            r"\s+total: \+(\d+) added · −(\d+) removed · ~(\d+) changed", line
        ):
            facts["total"] = [int(m.group(1)), int(m.group(2)), int(m.group(3))]
    return facts


def diff_facts_npx(stdout: str) -> dict:
    """npx: `a → b` header, `CODE: +x -y ~z` per delta group,
    `groups added: …` / `groups removed: …`, `total: +A -R ~C`."""
    facts: dict = {
        "header": None,
        "groups": {},
        "groups_added": [],
        "groups_removed": [],
        "total": None,
    }
    for line in stdout.splitlines():
        # `total:` and the group lines share a `<word>: +a -r ~c` shape, so the
        # specific matches run first — a generic-first chain filed the totals
        # under a group named "total" on this gate's own first run.
        if m := re.fullmatch(r"(\S+) → (\S+)", line.strip()):
            if facts["header"] is None:
                facts["header"] = [m.group(1), m.group(2)]
        elif m := re.match(r"groups added: (.*)", line):
            facts["groups_added"] = [g.strip() for g in m.group(1).split(",")]
        elif m := re.match(r"groups removed: (.*)", line):
            facts["groups_removed"] = [g.strip() for g in m.group(1).split(",")]
        elif m := re.match(r"total: \+(\d+) -(\d+) ~(\d+)", line):
            facts["total"] = [int(m.group(1)), int(m.group(2)), int(m.group(3))]
        elif m := re.fullmatch(r"(\S+): \+(\d+) -(\d+) ~(\d+)", line.strip()):
            facts["groups"][m.group(1)] = [
                int(m.group(2)),
                int(m.group(3)),
                int(m.group(4)),
            ]
    return facts


def fix_facts_binary(stdout: str) -> dict:
    """The binary / wheel layout:
    `applied N fix(es) [kind, kind] → dest` + `dest: M finding(s) remain (…)`."""
    facts: dict = {"applied": None, "kinds": None, "dest": None, "residual": None}
    if m := re.search(r"applied (\d+) fix\(es\) \[(.*?)\] → (\S+)", stdout):
        facts["applied"] = int(m.group(1))
        facts["kinds"] = sorted(k.strip() for k in m.group(2).split(","))
        facts["dest"] = m.group(3)
    if m := re.search(r"(\d+) finding\(s\) remain", stdout):
        facts["residual"] = int(m.group(1))
    return facts


def fix_facts_npx(stdout: str) -> dict:
    """npx: `<FixResult N bytes, N fix(es) applied, M residual finding(s)>
    [kind, kind] → dest` — its own one-liner, same facts (#542)."""
    facts: dict = {"applied": None, "kinds": None, "dest": None, "residual": None}
    if m := re.search(
        r"(\d+) fix\(es\) applied, (\d+) residual finding\(s\)>"
        r"(?: \[(.*?)\])? → (\S+)",
        stdout,
    ):
        facts["applied"] = int(m.group(1))
        facts["residual"] = int(m.group(2))
        if m.group(3) is not None:
            facts["kinds"] = sorted(k.strip() for k in m.group(3).split(","))
        facts["dest"] = m.group(4)
    return facts


def refusal_facts(stderr: str) -> dict:
    """The line a launcher refuses a command line with, or notes a certificate
    it did not use: the first `error:` or `note:` line on stderr, whole.

    The whole line, not parts of it, because here the words ARE the content:
    the launchers agreed on the exit code and each said why in its own parser's
    voice (#1288). Two lines under it are content as well, where a launcher
    prints them: the closed set a mode flag takes, and the near miss it
    suggests. A value outside the set gets the same first line with or without
    them, so the line alone would agree over a launcher that dropped either
    (#1296). So is clap's `Usage:` line: under a flag given twice it is the
    verb's general form, and under a pair of flags that cannot be used together
    it is the command line read back, less one of the pair. So are the lines
    clap lists straight under its own (the operands not given, the verbs
    there are) (#1442). The rest (clap's closing `--help` tip, argparse's
    lower-case usage block) is layout.
    """
    lines = [ln.strip() for ln in stderr.splitlines()]
    # Indented under the `error:` line, up to the first line that is not: a
    # progress line after a `note:` is no part of it.
    raw = stderr.splitlines()
    at = next((i for i, ln in enumerate(raw) if ln.startswith("error: ")), len(raw))
    under = []
    for ln in raw[at + 1 :]:
        if not ln.startswith("  "):
            break
        if not ln.strip().startswith("[possible values: "):
            under.append(ln.strip())

    def first(*starts: str) -> str | None:
        return next((ln for ln in lines if ln.startswith(starts)), None)

    return {
        "line": first("error: ", "note: "),
        "possible": first("[possible values: "),
        "similar": first("tip: "),
        "usage": first("Usage: "),
        "listed": "\n".join(under) or None,
    }


def noted_facts(stderr: str) -> dict:
    """What a launcher said on stderr, whole: the line a verb confirms what it
    wrote with, and any warning under it. Compared whole because that line is
    one format on every launcher. An empty stderr is no fact."""
    return {"stderr": stderr or None}


def printed_facts(stdout: str) -> dict:
    """What a launcher printed, whole. For the forms that are one format on
    every launcher (the group listing, `--json`, `--csv`), where any difference
    is a finding. An empty stdout is no fact: a run that failed prints none."""
    return {"stdout": stdout or None}


def workbook_facts(xlsx: bytes | None) -> dict:
    """The sheets and cells of the workbook a launcher wrote: a digest of each
    part under `xl/`, which is where both live. `docProps/` carries the time
    the file was made, so it is left out. No workbook is no fact."""
    if xlsx is None:
        return {"parts": None}
    with zipfile.ZipFile(io.BytesIO(xlsx)) as book:
        return {
            "parts": {
                name: hashlib.sha256(book.read(name)).hexdigest()
                for name in sorted(book.namelist())
                if name.startswith("xl/")
            }
            or None
        }


#: Families read off stderr rather than stdout.
STDERR_FAMILIES = frozenset({"refusal", "noted"})
#: Families read off the file a launcher wrote, by the name the check gives it.
#: One reader for every launcher: the file is the same format from each.
FILE_FAMILIES = {"workbook": "out.xlsx"}

_EXTRACTORS = {
    # (check, launcher family) → extractor. cli-native and cli-uvx share a
    # deliberately byte-identical human layout (test_cli_human_table_rust_binary
    # _byte_parity), so they share extractors; npx's layout is its own.
    "validate": {
        "cli-native": validate_facts_binary,
        "cli-uvx": validate_facts_binary,
        "cli-npx": validate_facts_npx,
    },
    "diff": {
        "cli-native": diff_facts_binary,
        "cli-uvx": diff_facts_binary,
        "cli-npx": diff_facts_npx,
    },
    "fix": {
        "cli-native": fix_facts_binary,
        "cli-uvx": fix_facts_binary,
        "cli-npx": fix_facts_npx,
    },
    "refusal": {
        "cli-native": refusal_facts,
        "cli-uvx": refusal_facts,
        "cli-npx": refusal_facts,
    },
    "printed": {
        "cli-native": printed_facts,
        "cli-uvx": printed_facts,
        "cli-npx": printed_facts,
    },
    "noted": {
        "cli-native": noted_facts,
        "cli-uvx": noted_facts,
        "cli-npx": noted_facts,
    },
}

#: Facts a launcher's output must actually CARRY, per family. Guards the gate's
#: own blind spot: if every leg failed the same way (a bad fixture path, say),
#: the extractors would all return all-None dicts that AGREE, and equality alone
#: would tick green over three broken runs. The contract says the facts must be
#: there, not merely equal.
REQUIRED_FACTS = {
    "validate": ("edition", "resolution", "count"),
    "diff": ("header", "total"),
    "fix": ("applied", "kinds", "dest", "residual"),
    "refusal": ("line",),
    "printed": ("stdout",),
    "noted": ("stderr",),
    "workbook": ("parts",),
}

#: check name → (verb argv, which extractor family). Validate runs a clean and a
#: findings fixture; diff runs its fact-rich pair both ways so `groups added`
#: and `groups removed` are each exercised.
CHECKS: list[tuple[str, str, list[str]]] = [
    ("validate.clean", "validate", ["validate", _CLEAN]),
    ("validate.findings", "validate", ["validate", _DIRTY]),
    ("diff.facts", "diff", ["diff", _DIFF_A, _DIFF_B]),
    ("diff.facts_reversed", "diff", ["diff", _DIFF_B, _DIFF_A]),
    # `--dict` on diff and merge (#1305): it was parsed by the binary and dropped
    # by the other two. Agreement alone would pass three launchers that all drop
    # it, so the tests own "the result differs with it"; this owns "the three
    # say the same thing with it". merge prints its `--json` report, which
    # names the revised XTRA row only when the dictionary keyed it.
    ("diff.dict", "diff", ["diff", _XTRA_A, _XTRA_B, "--dict", _XTRA_DICT]),
    # A numeric KEY paired by value (#1331). The tests own "one changed row";
    # this owns the three launchers agreeing on it, in the counts and in the
    # `--json` document that names the changed cell.
    ("diff.numeric_key", "diff", ["diff", _NUMKEY_A, _NUMKEY_B]),
    ("diff.numeric_key_json", "printed", ["diff", _NUMKEY_A, _NUMKEY_B, "--json"]),
    (
        "merge.dict_json",
        "printed",
        [
            "merge",
            "xtra_rev_a.ags",
            "xtra_rev_b.ags",
            "--out",
            "m.ags",
            "--json",
            "--dict",
            "xtra.dict.json",
        ],
    ),
    # fix WRITES a sibling file, so it runs in a per-leg temp dir (see main) —
    # the fixture has one mechanical fix and four residual findings, so every
    # fact is non-trivial.
    ("fix.result_line", "fix", ["fix", "rule8_dp_wrong_precision.ags"]),
    # Refused before anything is opened or written, so the output paths are
    # never created.
    ("refusal.not_a_number", "refusal", ["pack", _CLEAN, "never.zst", "--level=abc"]),
    ("refusal.out_of_range", "refusal", ["lock", _CLEAN, "never.age", "--log-n=0"]),
    # A negative number after a space, on flags no negative is valid for: each
    # parser has to take it as the flag's value before it can refuse it as one.
    (
        "refusal.negative_after_space",
        "refusal",
        ["lock", _CLEAN, "never.age", "--log-n", "-1"],
    ),
    (
        "refusal.negative_after_space_unsigned",
        "refusal",
        ["validate", _CLEAN, "--max-findings-per-rule", "-1"],
    ),
    ("refusal.no_value", "refusal", ["validate", _CLEAN, "--out"]),
    ("refusal.no_value_mode", "refusal", ["fix", _CLEAN, "--on-code-case"]),
    # A near miss, so the set and the suggestion are both there to compare.
    (
        "refusal.outside_the_set",
        "refusal",
        ["merge", _CLEAN, _CLEAN, "--out", "never.ags", "--on-type-clash=erro"],
    ),
    # An empty value is none supplied. Read as the flag being absent, this one
    # ran the full check and exited 0.
    ("refusal.empty_value", "refusal", ["validate", _CLEAN, "--index="]),
    # A relative path, so the note names the certificate the same way on each.
    (
        "note.index_missing",
        "refusal",
        ["validate", _CLEAN, "--index", "no-such.ags.idx"],
    ),
    # A group that repeats a heading is refused by name; the listing and the
    # groups beside it are printed. Each used to fail the whole file.
    ("read.repeat_listing", "printed", ["read", _REPEAT]),
    ("read.repeat_listing_json", "printed", ["read", _REPEAT, "--json"]),
    ("read.repeat_sound_csv", "printed", ["read", _REPEAT, "PROJ", "--csv"]),
    ("read.repeat_sound_json", "printed", ["read", _REPEAT, "SAMP", "--json"]),
    ("refusal.read_repeated_heading", "refusal", ["read", _REPEAT, "LOCA"]),
    (
        "refusal.read_repeated_heading_csv",
        "refusal",
        ["read", _REPEAT, "LOCA", "--csv"],
    ),
    # Refused before anything is written, in words that name a flag: the same
    # flag on every launcher, and the same workbook from it.
    ("refusal.excel_repeated_heading", "refusal", ["excel", _REPEAT, "never.xlsx"]),
    (
        "excel.recover_duplicate_headings",
        "workbook",
        ["excel", "repeated_heading.ags", "out.xlsx", "--recover-duplicate-headings"],
    ),
    # A missing input is "not found", exit 3, in both directions.
    ("refusal.excel_missing_ags", "refusal", ["excel", "no-such.ags", "never.xlsx"]),
    ("refusal.excel_missing_xlsx", "refusal", ["excel", "no-such.xlsx", "never.ags"]),
    # A flag given twice was the last one's value on two launchers, and the verb
    # ran. A flag that takes a value, one that takes none, and the verb whose
    # usage line carries a required flag and a repeating operand.
    (
        "refusal.flag_twice",
        "refusal",
        ["validate", _CLEAN, "--out", "never.txt", "--out", "never-2.txt"],
    ),
    ("refusal.flag_twice_no_value", "refusal", ["read", _CLEAN, "--csv", "--csv"]),
    (
        "refusal.flag_twice_merge",
        "refusal",
        ["merge", _CLEAN, _CLEAN, "--out", "never.ags", "--out=never-2.ags"],
    ),
    # Every pair clap declares as unusable together, each among other flags so
    # the usage line has something to read back. The two that would write if a
    # launcher let the pair through run in a temp dir, on a copy.
    (
        "refusal.conflict_json_ndjson",
        "refusal",
        ["validate", _CLEAN, "--quiet", "--ndjson", "--json"],
    ),
    (
        "refusal.conflict_warning_dials",
        "refusal",
        ["validate", _CLEAN, "--no-warnings", "--warnings-as-errors", "--json"],
    ),
    (
        "refusal.conflict_read_json_csv",
        "refusal",
        ["read", _CLEAN, "PROJ", "--csv", "--json"],
    ),
    (
        "refusal.conflict_fix_destination",
        "refusal",
        ["fix", "clean_minimal.ags", "--fix-out", "o.ags", "--in-place", "--risky"],
    ),
    (
        "refusal.conflict_excel_direction",
        "refusal",
        ["excel", "clean_minimal.ags", "out.dat", "--export", "--import"],
    ),
    # Exit 5 on all three already, in two sets of words each.
    (
        "refusal.encoding_unknown",
        "refusal",
        ["validate", _CLEAN, "--encoding", "cp1252x"],
    ),
    (
        "refusal.dict_unreadable",
        "refusal",
        ["validate", _CLEAN, "--dict", "no-such-dict.ags"],
    ),
    (
        "refusal.dict_unreadable_diff",
        "refusal",
        ["diff", _XTRA_A, _XTRA_B, "--dict", "no-such-dict.ags"],
    ),
    (
        "refusal.dict_unreadable_merge",
        "refusal",
        ["merge", _XTRA_A, _XTRA_B, "--out", "never.ags", "--dict", "no-such-dict.ags"],
    ),
    # A row with more fields than headings is the codec's refusal, exit 6, for
    # the listing as for the group. The wheel said 4.
    ("refusal.read_excess_fields", "refusal", ["read", _EXCESS]),
    ("refusal.read_excess_fields_group", "refusal", ["read", _EXCESS, "PROJ"]),
    # diff and merge refuse the same row in the same words, naming the flag
    # that reads it shortened (#1423); with the flag, the delta is compared.
    ("refusal.diff_excess_fields", "refusal", ["diff", _EXCESS, _EXCESS]),
    (
        "refusal.merge_excess_fields",
        "refusal",
        ["merge", _EXCESS, _EXCESS, "--out", "never.ags"],
    ),
    (
        "diff.truncate_excess_fields",
        "diff",
        ["diff", _EXCESS, _EXCESS, "--truncate-excess-fields"],
    ),
    # A structure the codec cannot walk is not AGS4 to read: exit 4, as the
    # Rust crate numbers it (#1417). The binary said 6.
    ("refusal.read_structure", "refusal", ["read", _STRUCTURE]),
    # A partial transmission stamp is a bad argument: exit 5 and one text. The
    # three launchers exited 2, 1 and 6 in three sets of words (#1417).
    (
        "refusal.merge_tran_incomplete",
        "refusal",
        ["merge", _CLEAN, _CLEAN, "--out", "never.ags", "--tran-issue", "1"],
    ),
    # The last launcher gaps (#1417). `lat excel` refuses a row with more
    # fields than headings naming its own flag, writes it shortened with the
    # flag, and refuses the flag on an import.
    ("refusal.excel_excess_fields", "refusal", ["excel", _EXCESS, "never.xlsx"]),
    (
        "excel.truncate_excess_fields",
        "workbook",
        ["excel", "rule4_field_count.ags", "out.xlsx", "--truncate-excess-fields"],
    ),
    (
        "refusal.excel_truncate_on_import",
        "refusal",
        ["excel", _CLEAN, "never.ags", "--truncate-excess-fields"],
    ),
    # A certificate that loads and cannot answer for a reason other than
    # staleness is noted; the wheel and Node noted only staleness.
    (
        "note.index_other_engine",
        "refusal",
        ["validate", _CLEAN, "--index", _OTHER_ENGINE],
    ),
    # A full replacement with nothing to replace with, in the flags' spelling.
    ("refusal.dict_replace_no_dict", "refusal", ["validate", _CLEAN, "--dict-replace"]),
    # A transport failure: the binary's `schema error:` label and its code.
    ("refusal.unpack_not_zstd", "refusal", ["unpack", _CLEAN, "never.ags"]),
    # A `--password-file` that is not there: exit 3 and the binary's line. The
    # wheel crashed with a traceback and Node exited 6 (#1426).
    (
        "refusal.lock_password_file_missing",
        "refusal",
        ["lock", _CLEAN, "never.age", "--password-file", "no-such.pw"],
    ),
    (
        "refusal.unlock_password_file_missing",
        "refusal",
        ["unlock", _CLEAN, "never.ags", "--password-file", "no-such.pw"],
    ),
    # A valued flag ahead of a written verb takes the next token as the first
    # operand, so the verb is the file and the real file one operand too many.
    (
        "refusal.flag_value_before_verb",
        "refusal",
        ["--out", "never.txt", "validate", _CLEAN],
    ),
    ("refusal.extra_operand", "refusal", ["validate", _CLEAN, _CLEAN]),
    # clap's own refusals, which the launchers word as it does (#1442): an
    # operand not given, `merge` given one file, a value given to a flag that
    # takes none, and `--quiet` with no verb.
    ("refusal.missing_operand", "refusal", ["pack", _CLEAN]),
    ("refusal.missing_operands", "refusal", ["diff", "--json"]),
    ("refusal.merge_missing_out", "refusal", ["merge", "--json"]),
    ("refusal.merge_one_file", "refusal", ["merge", _CLEAN, "--out", "never.ags"]),
    ("refusal.value_for_a_switch", "refusal", ["read", _CLEAN, "--json=1"]),
    (
        "refusal.value_for_a_switch_after_a_value",
        "refusal",
        ["validate", _CLEAN, "--out", "never.txt", "--json=1"],
    ),
    (
        "refusal.value_for_quiet_before_verb",
        "refusal",
        ["--quiet=1", "validate", _CLEAN],
    ),
    ("refusal.no_verb", "refusal", ["--quiet"]),
    # The binary declares no argument group, so a usage line lists the flags
    # read; a root `--quiet` is not listed under a refused pair; and each run
    # of `merge`'s files between flags is two or more (#1442).
    (
        "refusal.value_for_a_switch_after_a_flag",
        "refusal",
        ["read", "--csv", _CLEAN, "--json=1"],
    ),
    (
        "refusal.conflict_after_root_quiet",
        "refusal",
        ["--quiet", "validate", _CLEAN, "--json", "--ndjson"],
    ),
    ("refusal.merge_run_of_one", "refusal", ["merge", _CLEAN, "--json", _CLEAN]),
    # A flag the verb does not know, on a line missing an operand or `--out`:
    # clap's whole refusal, its tip and the usage line of what it read before
    # the flag. The flag is named without its `=value`, and a near miss is
    # suggested and read as given (#1440).
    ("refusal.unknown_flag_missing_operand", "refusal", ["validate", "--bogus=1"]),
    (
        "refusal.unknown_flag_near_miss_missing_operand",
        "refusal",
        ["validate", "--quiet", "--jsno"],
    ),
    (
        "refusal.unknown_flag_missing_out",
        "refusal",
        ["merge", _CLEAN, _CLEAN, "--bogus=1"],
    ),
    # clap meets the unknown flag before a run of one file closes, so refuses
    # it first; and a short flag is a flag, refused, never read as a file.
    ("refusal.unknown_flag_before_one_file", "refusal", ["merge", "--ot", _CLEAN]),
    ("refusal.unknown_short_flag", "refusal", ["validate", "-x"]),
    (
        "refusal.unknown_short_flag_before_verb",
        "refusal",
        ["-x", "validate", _CLEAN],
    ),
    # `merge --mode`, as the libraries' `mode` (#1419): the report under
    # `autofix`, whose byte count is the padded value's, and the refusal
    # under `strict`.
    (
        "merge.mode_autofix_json",
        "printed",
        [
            "merge",
            "merge_mode_a.ags",
            "merge_mode_b.ags",
            "--out",
            "m.ags",
            "--mode",
            "autofix",
            "--json",
        ],
    ),
    (
        "refusal.merge_mode_strict",
        "refusal",
        ["merge", _MODE_A, _MODE_B, "--out", "never.ags", "--mode", "strict"],
    ),
    (
        "refusal.merge_mode_outside_the_set",
        "refusal",
        ["merge", _MODE_A, _MODE_B, "--out", "never.ags", "--mode=reprot"],
    ),
    # The launchers matching the binary (#1418). Before a written verb only the
    # global flag is accepted; a verb's own flag there is refused, with the
    # verb it belongs to named.
    ("refusal.flag_before_verb", "refusal", ["--json", "validate", _CLEAN]),
    (
        "refusal.flag_before_verb_after_quiet",
        "refusal",
        ["--quiet", "--json", "validate", _CLEAN],
    ),
    # The pair refused in the flags' spelling, not a library's keywords.
    (
        "refusal.dict_replace_forced_base",
        "refusal",
        [
            "validate",
            _CLEAN,
            "--dict",
            _XTRA_DICT,
            "--dict-replace",
            "--dict-version",
            "4.1",
        ],
    ),
    (
        "refusal.dict_replace_forced_base_merge",
        "refusal",
        [
            "merge",
            _CLEAN,
            _CLEAN,
            "--out",
            "never.ags",
            "--dict",
            _XTRA_DICT,
            "--dict-replace",
            "--dict-version",
            "4.1",
        ],
    ),
    # A file with findings is not certified, in one line with one hint.
    (
        "refusal.certify_findings",
        "refusal",
        ["certify", "rule8_dp_wrong_precision.ags"],
    ),
    # `--json-out` beside `--json` or `--out`: the report goes where the binary
    # sends it, and the notes say so.
    (
        "validate.json_out_and_json",
        "printed",
        ["validate", "clean_minimal.ags", "--json-out", "o.json", "--json", "--quiet"],
    ),
    (
        "validate.json_out_and_out",
        "printed",
        [
            "validate",
            "clean_minimal.ags",
            "--json-out",
            "o.json",
            "--out",
            "o.txt",
            "--quiet",
        ],
    ),
    (
        "refusal.excel_recover_on_import",
        "refusal",
        ["excel", _CLEAN, "never.ags", "--recover-duplicate-headings"],
    ),
    ("refusal.read_missing_group", "refusal", ["read", _CLEAN, "NOPE"]),
    # An output whose extension names no direction, and no flag naming one.
    ("refusal.excel_direction_unknown", "refusal", ["excel", _CLEAN, "never.dat"]),
    # A workbook that is not one: the converter's words, without a label.
    (
        "refusal.excel_not_a_workbook",
        "refusal",
        ["excel", _CLEAN, "never.ags", "--import"],
    ),
    # A revision under a KEY of several headings: each list as the binary's
    # `{:?}` prints it, a space after every comma.
    (
        "merge.revision_line",
        "printed",
        [
            "merge",
            "merge_numeric_key_a.ags",
            "merge_numeric_key_b.ags",
            "--out",
            "m.ags",
            "--on-type-clash",
            "promote",
        ],
    ),
    # A bad flag value is refused before the file is looked for.
    (
        "refusal.flag_value_before_file",
        "refusal",
        ["validate", "no-such.ags", "--max-findings-per-rule", "x"],
    ),
    # Under the recovery flag the refusal must not offer the recovery flag.
    (
        "refusal.read_suffix_taken",
        "refusal",
        ["read", _TAKEN, "LOCA", "--recover-duplicate-headings"],
    ),
    (
        "refusal.excel_suffix_taken",
        "refusal",
        ["excel", _TAKEN, "never.xlsx", "--recover-duplicate-headings"],
    ),
    # What a verb says once it has written: the counts `excel` wrote, and the
    # line `--out` / `--json-out` confirm with. Relative paths, so the line names
    # the same file on each launcher. `--quiet`, so the binary's progress line is
    # not in what is compared.
    ("excel.export_line", "noted", ["excel", "clean_minimal.ags", "out.xlsx"]),
    (
        "excel.export_line_recovered",
        "noted",
        ["excel", "repeated_heading.ags", "out.xlsx", "--recover-duplicate-headings"],
    ),
    (
        "validate.out_line",
        "printed",
        ["validate", "rule8_dp_wrong_precision.ags", "--out", "o.txt", "--quiet"],
    ),
    (
        "validate.json_out_note",
        "noted",
        ["validate", "clean_minimal.ags", "--json-out", "o.json", "--quiet"],
    ),
    ("read.out_note", "noted", ["read", "clean_minimal.ags", "--out", "o.txt"]),
    # The flags #1310 added. Each refusal is one the parser or the verb makes
    # before anything is opened; the ones that would write if a launcher let
    # them through run in a temp dir.
    ("read.encoding_listing", "printed", ["read", _CP1252, "--encoding", "cp1252"]),
    (
        "read.encoding_csv",
        "printed",
        ["read", _CP1252, "PROJ", "--encoding", "cp1252", "--csv"],
    ),
    # What `--encoding` is for: without it the file is refused.
    ("refusal.read_not_utf8", "refusal", ["read", _CP1252, "PROJ"]),
    ("refusal.read_encoding_unknown", "refusal", ["read", _CLEAN, "--encoding", "x"]),
    (
        "excel.groups",
        "workbook",
        ["excel", "diff_base.ags", "out.xlsx", "--groups", "LOCA,NOPE,PROJ"],
    ),
    # The group the file lacks is named in a warning under the counts.
    (
        "excel.groups_line",
        "noted",
        ["excel", "diff_base.ags", "out.xlsx", "--groups", "LOCA,NOPE,PROJ"],
    ),
    (
        "excel.encoding",
        "workbook",
        ["excel", "cp1252_cell.ags", "out.xlsx", "--encoding", "cp1252"],
    ),
    # Only a group asked for is refused for repeating a heading.
    (
        "refusal.excel_groups_repeated_heading",
        "refusal",
        ["excel", _REPEAT, "never.xlsx", "--groups", "SAMP,LOCA"],
    ),
    (
        "refusal.excel_groups_empty_item",
        "refusal",
        ["excel", _CLEAN, "never.xlsx", "--groups", "PROJ,"],
    ),
    (
        "refusal.excel_groups_twice",
        "refusal",
        ["excel", _CLEAN, "never.xlsx", "--groups", "PROJ", "--groups=LOCA"],
    ),
    (
        "refusal.excel_groups_on_import",
        "refusal",
        ["excel", _CLEAN, "never.ags", "--groups", "PROJ"],
    ),
    (
        "refusal.excel_encoding_on_import",
        "refusal",
        ["excel", _CLEAN, "never.ags", "--encoding", "cp1252"],
    ),
    (
        "refusal.excel_encoding_unknown",
        "refusal",
        ["excel", _CLEAN, "never.xlsx", "--encoding", "cp1252x"],
    ),
    ("fix.only", "fix", ["fix", "rule8_dp_wrong_precision.ags", "--only", "4,8"]),
    (
        "fix.exclude_json",
        "printed",
        ["fix", "rule8_dp_wrong_precision.ags", "--exclude", "8", "--json"],
    ),
    # A month-first date column, read so only by a risky fix (#1342): the
    # human facts, and the JSON whose label names the month-first reading.
    (
        "fix.month_first_risky",
        "fix",
        ["fix", "month_first_dates.ags", "--fix-out", "o.ags", "--risky"],
    ),
    (
        "fix.month_first_risky_json",
        "printed",
        ["fix", "month_first_dates.ags", "--fix-out", "o.ags", "--risky", "--json"],
    ),
    # A label outside the fixable set, one item of a list; and a near miss,
    # so the suggestion is there to compare.
    ("refusal.fix_only_unknown", "refusal", ["fix", _CLEAN, "--only", "8,9"]),
    ("refusal.fix_exclude_near_miss", "refusal", ["fix", _CLEAN, "--exclude=1a"]),
    ("refusal.fix_only_empty_item", "refusal", ["fix", _CLEAN, "--only", "8,"]),
    ("refusal.fix_only_no_value", "refusal", ["fix", _CLEAN, "--only"]),
    (
        "refusal.fix_only_twice",
        "refusal",
        ["fix", _CLEAN, "--only", "8", "--only", "4"],
    ),
    # A repair asked for while the selection leaves its rule out.
    (
        "refusal.fix_recode_left_out",
        "refusal",
        ["fix", "clean_minimal.ags", "--only", "8", "--on-code-case", "standard"],
    ),
    (
        "refusal.fix_unit_left_out",
        "refusal",
        [
            "fix",
            "clean_minimal.ags",
            "--exclude",
            "8",
            "--on-date-mismatch",
            "unit",
            "--risky",
        ],
    ),
    (
        "diff.max_rows_json",
        "printed",
        ["diff", _DIFF_A, _DIFF_B, "--json", "--max-rows-per-group", "1"],
    ),
    (
        "refusal.diff_max_rows_negative",
        "refusal",
        ["diff", _DIFF_A, _DIFF_B, "--max-rows-per-group", "-1"],
    ),
    (
        "refusal.diff_max_rows_not_a_number",
        "refusal",
        ["diff", _DIFF_A, _DIFF_B, "--max-rows-per-group=1.5"],
    ),
    (
        "refusal.diff_max_rows_no_value",
        "refusal",
        ["diff", _DIFF_A, _DIFF_B, "--max-rows-per-group"],
    ),
    # `-` reads stdin (#1310): each check below is piped the file STDIN_FIXTURES
    # names. The human facts, and the machine forms whose `file` names the
    # input, so the label stdin is given is compared too.
    ("validate.stdin_clean", "validate", ["validate", "-"]),
    ("validate.stdin_findings", "validate", ["-"]),
    ("validate.stdin_json", "printed", ["validate", "-", "--json"]),
    (
        "validate.stdin_encoding_json",
        "printed",
        ["validate", "-", "--encoding", "cp1252", "--json"],
    ),
    ("read.stdin_listing", "printed", ["read", "-"]),
    (
        "read.stdin_encoding_csv",
        "printed",
        ["read", "-", "PROJ", "--encoding", "cp1252", "--csv"],
    ),
    ("fix.stdin", "fix", ["fix", "-", "--fix-out", "o.ags"]),
    ("fix.stdin_json", "printed", ["fix", "-", "--fix-out", "o.ags", "--json"]),
    ("certify.stdin", "printed", ["certify", "-", "--out", "o.ags.idx"]),
    # What stdin cannot do, and the verbs that do not read it: each refused
    # before anything is read or written.
    ("refusal.stdin_check_files", "refusal", ["validate", "-", "--check-files"]),
    ("refusal.stdin_fix_no_destination", "refusal", ["fix", "-"]),
    ("refusal.stdin_fix_in_place", "refusal", ["fix", "-", "--in-place"]),
    ("refusal.stdin_certify_no_out", "refusal", ["certify", "-"]),
    ("refusal.stdin_diff", "refusal", ["diff", "-", _CLEAN]),
    ("refusal.stdin_merge", "refusal", ["merge", _CLEAN, "-", "--out", "never.ags"]),
    ("refusal.stdin_excel", "refusal", ["excel", "-", "never.xlsx"]),
    ("refusal.stdin_pack", "refusal", ["pack", "-", "never.zst"]),
    ("refusal.stdin_unpack", "refusal", ["unpack", _CLEAN, "-"]),
    ("refusal.stdin_lock", "refusal", ["lock", "-", "never.age"]),
    ("refusal.stdin_unlock", "refusal", ["unlock", _CLEAN, "-"]),
]

#: Fixtures a check needs copied beside it when it runs in a temp dir (the ops
#: that write files); path is repo-relative, the argv above names the basename.
TEMPDIR_FIXTURES = {
    "fix.result_line": [_DIRTY],
    "excel.recover_duplicate_headings": [_REPEAT],
    "excel.truncate_excess_fields": [_EXCESS],
    "merge.mode_autofix_json": [_MODE_A, _MODE_B],
    "refusal.conflict_fix_destination": [_CLEAN],
    "refusal.conflict_excel_direction": [_CLEAN],
    "excel.export_line": [_CLEAN],
    "excel.export_line_recovered": [_REPEAT],
    "validate.out_line": [_DIRTY],
    "validate.json_out_note": [_CLEAN],
    "read.out_note": [_CLEAN],
    "refusal.certify_findings": [_DIRTY],
    "validate.json_out_and_json": [_CLEAN],
    "validate.json_out_and_out": [_CLEAN],
    "merge.revision_line": [_NUMKEY_A, _NUMKEY_B],
    "merge.dict_json": [_XTRA_A, _XTRA_B, _XTRA_DICT],
    "excel.groups": [_DIFF_A],
    "excel.groups_line": [_DIFF_A],
    "excel.encoding": [_CP1252],
    "fix.only": [_DIRTY],
    "fix.exclude_json": [_DIRTY],
    "fix.month_first_risky": [_MONTH_FIRST],
    "fix.month_first_risky_json": [_MONTH_FIRST],
    "refusal.fix_recode_left_out": [_CLEAN],
    "refusal.fix_unit_left_out": [_CLEAN],
    # The stdin checks that write, or would if a launcher let them through.
    "fix.stdin": [_DIRTY],
    "fix.stdin_json": [_DIRTY],
    "certify.stdin": [_CLEAN],
    "refusal.stdin_fix_no_destination": [_CLEAN],
    "refusal.stdin_fix_in_place": [_CLEAN],
    "refusal.stdin_certify_no_out": [_CLEAN],
    "refusal.stdin_merge": [_CLEAN],
    "refusal.stdin_excel": [_CLEAN],
    "refusal.stdin_pack": [_CLEAN],
    "refusal.stdin_unpack": [_CLEAN],
    "refusal.stdin_lock": [_CLEAN],
    "refusal.stdin_unlock": [_CLEAN],
}

#: The file each `-` check is piped on stdin, repo-relative (#1310). A check not
#: named here inherits this script's stdin, as it always has. A refusal is piped
#: a sound file too, so a launcher that read it rather than refusing would print
#: something else.
STDIN_FIXTURES = {
    "validate.stdin_clean": _CLEAN,
    "validate.stdin_findings": _DIRTY,
    "validate.stdin_json": _DIRTY,
    "validate.stdin_encoding_json": _CP1252,
    "read.stdin_listing": _CLEAN,
    "read.stdin_encoding_csv": _CP1252,
    "fix.stdin": _DIRTY,
    "fix.stdin_json": _DIRTY,
    "certify.stdin": _CLEAN,
    "refusal.stdin_check_files": _CLEAN,
    "refusal.stdin_fix_no_destination": _CLEAN,
    "refusal.stdin_fix_in_place": _CLEAN,
    "refusal.stdin_certify_no_out": _CLEAN,
    "refusal.stdin_diff": _CLEAN,
    "refusal.stdin_merge": _CLEAN,
    "refusal.stdin_excel": _CLEAN,
    "refusal.stdin_pack": _CLEAN,
    "refusal.stdin_unpack": _CLEAN,
    "refusal.stdin_lock": _CLEAN,
    "refusal.stdin_unlock": _CLEAN,
}


#: The register of differences (#1440): where a class of refusal is worded
#: differently by the launchers, a row there records it, and this gate does not
#: read that class as agreement.
REGISTER = "surface-differences.json"

#: Every class of refusal the binary raises, as its census names them under
#: `refusals` (#1442): each sentence `lat` words itself (`hostopts`' `Refusal`,
#: `sentence:<id>`), and each clap error kind (`clap:<kind>`). Each names the
#: checks above that read it, or `register:<row id>` for a class the launchers
#: word differently, held by that row. A class the binary raises with nothing
#: here fails the gate, and so does one it no longer raises.
CLASS_CASES: dict[str, tuple[str, ...]] = {
    "sentence:stdin_not_read": (
        "refusal.stdin_diff",
        "refusal.stdin_merge",
        "refusal.stdin_excel",
        "refusal.stdin_pack",
        "refusal.stdin_unpack",
        "refusal.stdin_lock",
        "refusal.stdin_unlock",
    ),
    "sentence:stdin_check_files": ("refusal.stdin_check_files",),
    "sentence:stdin_in_place": ("refusal.stdin_fix_in_place",),
    "sentence:stdin_fix_no_destination": ("refusal.stdin_fix_no_destination",),
    "sentence:stdin_certify_no_out": ("refusal.stdin_certify_no_out",),
    "sentence:dict_replace_no_dict": ("refusal.dict_replace_no_dict",),
    "sentence:dict_replace_forced_base": (
        "refusal.dict_replace_forced_base",
        "refusal.dict_replace_forced_base_merge",
    ),
    "sentence:unknown_encoding": (
        "refusal.encoding_unknown",
        "refusal.read_encoding_unknown",
        "refusal.excel_encoding_unknown",
    ),
    "sentence:fix_recode_left_out": ("refusal.fix_recode_left_out",),
    "sentence:fix_unit_left_out": ("refusal.fix_unit_left_out",),
    "sentence:excel_direction_unknown": ("refusal.excel_direction_unknown",),
    "sentence:excel_export_only": (
        "refusal.excel_truncate_on_import",
        "refusal.excel_recover_on_import",
        "refusal.excel_groups_on_import",
        "refusal.excel_encoding_on_import",
    ),
    "sentence:not_found": (
        "refusal.excel_missing_ags",
        "refusal.excel_missing_xlsx",
    ),
    "sentence:read_repeated_heading": (
        "refusal.read_repeated_heading",
        "refusal.read_repeated_heading_csv",
    ),
    "sentence:read_suffix_taken": ("refusal.read_suffix_taken",),
    "sentence:excel_repeated_heading": (
        "refusal.excel_repeated_heading",
        "refusal.excel_groups_repeated_heading",
    ),
    "sentence:excel_suffix_taken": ("refusal.excel_suffix_taken",),
    "sentence:read_group_not_found": ("refusal.read_missing_group",),
    "sentence:merge_tran_incomplete": ("refusal.merge_tran_incomplete",),
    "clap:ArgumentConflict": (
        "refusal.conflict_json_ndjson",
        "refusal.conflict_after_root_quiet",
        "refusal.conflict_warning_dials",
        "refusal.conflict_read_json_csv",
        "refusal.conflict_fix_destination",
        "refusal.conflict_excel_direction",
        "refusal.flag_twice",
        "refusal.flag_twice_no_value",
        "refusal.flag_twice_merge",
        "refusal.excel_groups_twice",
        "refusal.fix_only_twice",
    ),
    "clap:InvalidValue": (
        "refusal.outside_the_set",
        "refusal.merge_mode_outside_the_set",
        "refusal.fix_only_unknown",
        "refusal.fix_exclude_near_miss",
        "refusal.no_value",
        "refusal.no_value_mode",
        "refusal.empty_value",
        "refusal.fix_only_empty_item",
        "refusal.fix_only_no_value",
        "refusal.excel_groups_empty_item",
        "refusal.diff_max_rows_no_value",
    ),
    "clap:ValueValidation": (
        "refusal.not_a_number",
        "refusal.out_of_range",
        "refusal.negative_after_space",
        "refusal.negative_after_space_unsigned",
        "refusal.diff_max_rows_negative",
        "refusal.diff_max_rows_not_a_number",
        "refusal.flag_value_before_file",
    ),
    "clap:UnknownArgument": (
        "refusal.flag_before_verb",
        "refusal.flag_before_verb_after_quiet",
        "refusal.flag_value_before_verb",
        "refusal.extra_operand",
        "refusal.unknown_flag_missing_operand",
        "refusal.unknown_flag_near_miss_missing_operand",
        "refusal.unknown_flag_missing_out",
        "refusal.unknown_flag_before_one_file",
        "refusal.unknown_short_flag",
        "refusal.unknown_short_flag_before_verb",
        "register:unknown-flag-wording",
    ),
    "clap:MissingRequiredArgument": (
        "refusal.missing_operand",
        "refusal.missing_operands",
        "refusal.merge_missing_out",
    ),
    "clap:TooFewValues": ("refusal.merge_one_file", "refusal.merge_run_of_one"),
    "clap:TooManyValues": (
        "refusal.value_for_a_switch",
        "refusal.value_for_a_switch_after_a_value",
        "refusal.value_for_quiet_before_verb",
        "refusal.value_for_a_switch_after_a_flag",
    ),
    "clap:MissingSubcommand": ("refusal.no_verb",),
    "clap:DisplayHelpOnMissingArgumentOrSubcommand": ("register:bare-lat-wording",),
}

#: The first line clap words each kind the checks above read with, after its
#: `error: `. A check filed under a kind whose line is another kind's would
#: leave the kind it claims unread, so the binary's line is held to the kind.
CLAP_LINES = {
    "ArgumentConflict": r"the argument '.+' cannot be used (with '.+'|multiple times)",
    "InvalidValue": (
        r"(invalid value '.*' for '[^']+'|"
        r"a value is required for '.+' but none was supplied)"
    ),
    "ValueValidation": r"invalid value '.*' for '[^']+': .+",
    "UnknownArgument": r"unexpected argument '.+' found",
    "MissingRequiredArgument": r"the following required arguments were not provided:",
    "TooFewValues": r"\d+ values required by '.+'; only \d+ (was|were) provided",
    "TooManyValues": r"unexpected value '.*' for '.+' found; no more were expected",
    "MissingSubcommand": r"'.+' requires a subcommand but one was not provided",
}


def _template_line(template: str) -> re.Pattern[str]:
    """A sentence's first line as a pattern: each changing part, written
    `{name}` in the template, matches any text."""
    first = template.split("\n", 1)[0]
    parts = re.split(r"\{\w+\}", first)
    return re.compile("error: " + ".+".join(re.escape(p) for p in parts))


def class_problems(
    classes: dict,
    cases: dict[str, tuple[str, ...]],
    check_ids: set[str],
    row_ids: set[str],
) -> list[str]:
    """Every way the class table falls short of the classes the binary raises
    (its census' `refusals`). Empty means each class is read by a check here
    or held by a row of the register."""
    raised = {f"sentence:{k}" for k in classes.get("sentences", {})} | {
        f"clap:{k}" for k in classes.get("clap", [])
    }
    out = [
        f"{c}: the binary raises it, and no check reads it and no register row holds it"
        for c in sorted(raised - set(cases))
    ]
    out += [f"{c}: the binary no longer raises it" for c in sorted(set(cases) - raised)]
    for c, held in sorted(cases.items()):
        for h in held:
            if h.startswith("register:"):
                if h.removeprefix("register:") not in row_ids:
                    out.append(f"{c}: {h} is not a row of {REGISTER}")
            elif h not in check_ids:
                out.append(f"{c}: {h} is not a check")
    return out


def class_of_line(
    check_id: str, line: str | None, classes: dict, cases: dict[str, tuple[str, ...]]
) -> str | None:
    """Why the binary's refusal `line` is not the class `check_id` is filed
    under, or None when it is (or the check is filed under none)."""
    for c, held in cases.items():
        if check_id not in held:
            continue
        kind, _, name = c.partition(":")
        if kind == "sentence":
            pattern = _template_line(classes.get("sentences", {}).get(name, ""))
        else:
            pattern = re.compile("error: " + CLAP_LINES.get(name, "$^"))
        if line is None or not pattern.fullmatch(line):
            return f"{check_id} is filed under {c}, and the binary refused it with {line!r}"
    return None


def authority_classes(argv0: list[str]) -> dict | None:
    """The refusal classes the binary's census names, or None when it names none
    (a binary built before #1442)."""
    r = subprocess.run([*argv0, "census"], capture_output=True, text=True)
    try:
        return json.loads(r.stdout).get("refusals")
    except json.JSONDecodeError:
        return None


def run_check(
    check_id: str,
    family: str,
    argv: list[str],
    present: dict[str, list[str]],
    root: Path,
) -> dict[str, dict]:
    """One check on every leg present: leg name -> the facts it gave."""
    got: dict[str, dict] = {}
    for name, argv0 in present.items():
        written: bytes | None = None
        # A file handle, so the bytes reach the launcher as they are on
        # disk (a cp1252 fixture is not text); None inherits ours.
        piped = STDIN_FIXTURES.get(check_id)
        stdin = (root / piped).open("rb") if piped else None
        if fixtures := TEMPDIR_FIXTURES.get(check_id):
            with tempfile.TemporaryDirectory() as tmp:
                for rel in fixtures:
                    shutil.copyfile(root / rel, Path(tmp) / Path(rel).name)
                r = subprocess.run(
                    [*argv0, *argv],
                    cwd=tmp,
                    stdin=stdin,
                    capture_output=True,
                    text=True,
                )
                out = Path(tmp) / FILE_FAMILIES.get(family, "")
                if family in FILE_FAMILIES and out.is_file():
                    written = out.read_bytes()
        else:
            r = subprocess.run(
                [*argv0, *argv],
                cwd=root,
                stdin=stdin,
                capture_output=True,
                text=True,
            )
        if stdin is not None:
            stdin.close()
        if family in FILE_FAMILIES:
            facts = workbook_facts(written)
        else:
            facts = _EXTRACTORS[family][name](
                r.stderr if family in STDERR_FAMILIES else r.stdout
            )
        # The exit code is a fact too — the launchers must agree on the verdict.
        facts["exit"] = r.returncode
        got[name] = facts
    return got


def judge(check_id: str, family: str, got: dict[str, dict]) -> list[str]:
    """What is wrong with one check's facts, as the lines the gate prints:
    empty when every leg carried the facts and they agree."""
    missing = [
        f"{name}.{k}"
        for name, facts in got.items()
        for k in REQUIRED_FACTS[family]
        if facts[k] is None
    ]
    if missing:
        return [
            f"[no-facts] {check_id}: {', '.join(missing)} — "
            "output carried no such fact",
            *(f"  {name}: {facts}" for name, facts in got.items()),
        ]
    vals = list(got.values())
    if any(v != vals[0] for v in vals[1:]):
        return [
            f"[content-split] {check_id}:",
            *(f"  {name}: {facts}" for name, facts in got.items()),
        ]
    return []


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--repo-root", type=Path, default=Path(__file__).resolve().parents[2]
    )
    ap.add_argument("--require-legs", choices=["all", "present"], default="present")
    args = ap.parse_args()
    root = args.repo_root

    legs = launchers(root)
    present = {name: argv for name, argv in legs.items() if argv is not None}
    absent = sorted(set(legs) - set(present))
    # Reported every run, pass or fail — an unavailable leg is a scope cut.
    for name in absent:
        print(f"leg {name}: UNAVAILABLE (executable not built) — not compared")
    print(
        f"scope: human `validate` + `diff` + `fix` facts, `merge --json` under "
        f"`--dict`, `diff --json` on a numeric KEY, the refusal / "
        f"`--index` note line, `read` / `excel` on a file with a repeated "
        f"heading, and the line `excel`, `--out` and `--json-out` confirm a "
        f"write with, the flags #1310 added (`read --encoding`, `excel --groups` "
        f"/ `--encoding`, `fix --only` / `--exclude`, `diff --max-rows-per-group`), "
        f"`fix --risky` on a month-first date column, a `merge` revision line, "
        f"`excel --truncate-excess-fields`, a transport failure, `merge --mode`, "
        f"{len(STDIN_FIXTURES)} check(s) piped a file to stdin as `-`, "
        f"across {len(present)} leg(s); "
        "other machine forms, what the four transport verbs say on success "
        "(the binary's line carries a timing) and the other verbs' human output "
        "are NOT examined here (the byte tier is emit_cli.py + xcheck's)"
    )

    failures = 0
    if args.require_legs == "all" and absent:
        print(f"FAIL: --require-legs all, but absent: {', '.join(absent)}")
        failures += 1

    # Every class of refusal the binary raises is read here or held by a row
    # of the register. Asked of the binary, so a sentence or a clap kind added
    # there cannot go unread in silence (#1442).
    rows = json.loads((root / REGISTER).read_text(encoding="utf-8"))["rows"]
    classes = (
        authority_classes(present["cli-native"]) if "cli-native" in present else None
    )
    if classes is None:
        print(
            "classes: NOT checked, the binary is absent or names no refusal classes "
            "in its census"
        )
        if "cli-native" in present:
            failures += 1
    else:
        found = class_problems(
            classes,
            CLASS_CASES,
            {check_id for check_id, _, _ in CHECKS},
            {r["id"] for r in rows},
        )
        held = sorted(
            c
            for c, cases in CLASS_CASES.items()
            if all(h.startswith("register:") for h in cases)
        )
        print(
            f"classes: {len(classes.get('sentences', {}))} sentence(s) and "
            f"{len(classes.get('clap', []))} clap error kind(s); "
            f"{len(held)} worded differently by the launchers and held by a "
            f"register row, so NOT read here: {', '.join(held) or 'none'}"
        )
        for p in found:
            failures += 1
            print(f"[class] {p}")

    for check_id, family, argv in CHECKS:
        got = run_check(check_id, family, argv, present, root)
        if classes is not None and family == "refusal" and "cli-native" in got:
            why = class_of_line(
                check_id, got["cli-native"]["line"], classes, CLASS_CASES
            )
            if why:
                failures += 1
                print(f"[class] {why}")
        lines = judge(check_id, family, got)
        if lines:
            failures += 1
            print("\n".join(lines))
        else:
            print(f"ok {check_id} ({len(got)} legs agree)")

    if failures:
        print(f"check_cli_content: {failures} FAILURE(S)")
        sys.exit(1)
    print("check_cli_content: OK")


if __name__ == "__main__":
    main()
