"""`read` and `to_excel` take the read recoveries `lat read` has (#1308).

`lat read --recover-duplicate-headings` reads a group whose HEADING row names
one heading twice with the repeats suffixed `__2`, `__3`, …. `read()` takes the
same option and must name and fill the columns as the Rust binary does, so it
is held to that binary's output for one synthetic file; `laterite-cli`'s
`the_recovered_read_is_the_one_the_libraries_are_held_to` holds the file to the
binary. `groups=` keeps only the groups named, as the Rust crate's `Read::only`.

Without the options nothing changes: `test_repeated_heading_refused.py` is the
refusal they leave as it was.
"""

from __future__ import annotations

import io
import json
import re
import zipfile
from pathlib import Path

import laterite as lat
import pytest

_INPUTS = (
    Path(__file__).resolve().parents[3]
    / "rust-packages"
    / "laterite-ags4-xcheck"
    / "cases"
    / "inputs"
)
THRICE = _INPUTS / "repeated_heading_thrice.ags"
# What `lat read <THRICE> LOCA --recover-duplicate-headings --json` prints.
THRICE_RECOVERED = _INPUTS / "repeated_heading_thrice.LOCA.recovered.json"

TAKEN = THRICE.read_text().replace("LOCA_STAT", "LOCA_REM__2")

SUFFIX_TAKEN = (
    r"^group 'LOCA' cannot be read as a table even with "
    r"recover_duplicate_headings=True: the name it gives a repeated heading, "
    r"'LOCA_REM__2', is already a heading of the group \(AGS4 Rule 7\)\. "
    r"fix\(risky=True\) renames the repeat; the other groups in this file read "
    r"as usual\.$"
)
REFUSAL = r"^group 'LOCA' repeats the heading 'LOCA_REM' \(AGS4 Rule 7\)"


def test_a_recovered_read_is_what_lat_read_prints():
    held = json.loads(THRICE_RECOVERED.read_text())
    ags = lat.read(THRICE, recover_duplicate_headings=True)
    # The names, in the binary's order: a dict comparison would not see it.
    assert ags.headings("LOCA") == list(held[0])
    # Every cell under its heading. The columns are all text, so the typed
    # frame's values are the binary's strings.
    assert ags.table("LOCA").to_dicts() == held


@pytest.mark.parametrize(
    "door",
    [
        lambda ags: ags.arrow("LOCA").column_names,
        lambda ags: ags.table("LOCA", keys=True).columns[2:],
        lambda ags: [c[0] for c in ags.sql("SELECT * FROM LOCA").description][2:],
    ],
    ids=["arrow", "table(keys=True)", "sql"],
)
def test_every_accessor_reads_the_recovered_names(door):
    ags = lat.read(THRICE, recover_duplicate_headings=True)
    assert door(ags) == ags.headings("LOCA")


def test_the_file_itself_is_untouched_by_the_recovery():
    ags = lat.read(THRICE, recover_duplicate_headings=True)
    # Written and judged as the file says, repeats and all.
    assert '"LOCA_REM","LOCA_REM"' in ags.text
    rules = ags.validate().report.findings["rule"].to_list()
    assert "AGS Format Rule 7" in rules


def test_a_recovery_that_would_repeat_a_name_is_refused_without_offering_itself():
    ags = lat.read(text=TAKEN, recover_duplicate_headings=True)
    with pytest.raises(lat.Ags4Error, match=SUFFIX_TAKEN) as refused:
        ags.table("LOCA")
    assert refused.value.exit_code == 6
    # Nothing renamed, and the sound group reads.
    assert ags.headings("LOCA").count("LOCA_REM") == 3
    assert ags.table("PROJ").height == 1
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        lat.read(text=TAKEN).table("LOCA")


def test_groups_keeps_the_groups_named():
    ags = lat.read(THRICE, groups=["LOCA", "ZZZZ"], recover_duplicate_headings=True)
    assert ags.groups == ["LOCA"]
    assert "PROJ" not in ags
    assert ags.text.startswith('"GROUP","LOCA"')
    assert '"GROUP","PROJ"' not in ags.text
    # Judged as the whole source, not as the groups kept.
    whole = lat.read(THRICE).validate().report.findings
    assert ags.validate().report.findings.equals(whole)


def test_a_group_left_out_does_not_stop_the_ones_named():
    ags = lat.read(THRICE, groups=["PROJ"])
    assert ags.connection.sql("SHOW TABLES").fetchall() == [("PROJ",)]
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        _ = lat.read(THRICE).connection


RECOVERED = list(json.loads(THRICE_RECOVERED.read_text())[0])


def _wrote_recovered(workbook: bytes) -> bool:
    """Whether the workbook's LOCA header is the recovered names, in order.
    Read off the cell strings: `from_excel` would drop the suffixed names, as
    they are not AGS4 headings. The writer stores each string once, in the
    order it first meets them, so LOCA's header is a run of them."""
    with zipfile.ZipFile(io.BytesIO(workbook)) as book:
        strings = re.findall(
            r"<t>([^<]*)</t>", book.read("xl/sharedStrings.xml").decode()
        )
    start = strings.index(RECOVERED[0])
    return strings[start : start + len(RECOVERED)] == RECOVERED


@pytest.mark.parametrize(
    "door",
    [
        lambda o: lat.read(THRICE).to_excel(**o),
        lambda o: lat.to_excel(THRICE, **o),
        lambda o: lat.to_excel(text=THRICE.read_text(), **o),
    ],
    ids=["Ags4File.to_excel", "to_excel(path)", "to_excel(text=)"],
)
def test_to_excel_takes_the_recovery(door):
    assert _wrote_recovered(door({"recover_duplicate_headings": True}))
    with pytest.raises(lat.Ags4Error, match=REFUSAL):
        door({})


def test_to_excel_over_a_file_passes_both_options_through(tmp_path):
    out = tmp_path / "out.xlsx"
    stats = lat.to_excel(THRICE, out, recover_duplicate_headings=True)
    assert stats["sheets_written"] == 2
    assert _wrote_recovered(out.read_bytes())

    wide = tmp_path / "wide.ags"
    wide.write_bytes(
        b'"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n'
        b'"DATA","P1","extra"\r\n'
    )
    # The file's own bytes reach the converter, so the extra field is there
    # to refuse, whichever other option is given: in the handle's words, as
    # `test_excess_fields.py` has it since #1308.
    with pytest.raises(lat.Ags4Error, match="belong to no heading"):
        lat.to_excel(wide, tmp_path / "wide.xlsx", recover_duplicate_headings=True)
    assert not (tmp_path / "wide.xlsx").exists()
    lat.to_excel(wide, tmp_path / "wide.xlsx", truncate_excess_fields=True)
    back = lat.from_excel((tmp_path / "wide.xlsx").read_bytes())
    assert back["PROJ"].to_dicts() == [{"PROJ_ID": "P1"}]


def test_to_excel_names_a_taken_suffix_in_the_handles_words(tmp_path):
    path = tmp_path / "taken.ags"
    path.write_text(TAKEN)
    for door in (
        lambda: lat.read(path).to_excel(recover_duplicate_headings=True),
        lambda: lat.to_excel(
            path, tmp_path / "out.xlsx", recover_duplicate_headings=True
        ),
    ):
        with pytest.raises(lat.Ags4Error, match=SUFFIX_TAKEN):
            door()
    assert not (tmp_path / "out.xlsx").exists()
