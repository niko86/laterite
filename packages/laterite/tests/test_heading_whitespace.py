"""`read` trims the whitespace around a heading, as `lat read` does (#1416).

A HEADING cell written `" LOCA_NATE "` read as a column named with its spaces,
so no dictionary lookup found it, while `lat read` calls it `LOCA_NATE`. The
names a group is read under are trimmed before anything tests them for a
repeat, so a padded name and a plain one are one name, as they are to `lat
read`. `.text` still writes the file as it was, and `validate` still judges
the headings as written.
"""

from __future__ import annotations

import laterite as lat
import pytest

PADDED = (
    '"GROUP","LOCA"\r\n'
    '"HEADING","LOCA_ID"," LOCA_NATE "\r\n'
    '"UNIT","","m"\r\n'
    '"TYPE","ID","2DP"\r\n'
    '"DATA","BH1","1.00"\r\n'
)


def test_a_padded_heading_reads_under_its_name():
    ags = lat.read(text=PADDED)
    assert ags.table("LOCA").columns == ["LOCA_ID", "LOCA_NATE"]
    assert ags.arrow("LOCA").column_names == ["LOCA_ID", "LOCA_NATE"]


def test_text_still_writes_the_heading_as_the_file_has_it():
    assert lat.read(text=PADDED).text == PADDED


def test_a_padded_name_and_a_plain_one_are_one_name():
    src = PADDED.replace('" LOCA_NATE "', '" LOCA_ID"').replace('"1.00"', '"BH2"')
    with pytest.raises(lat.Ags4Error, match="repeats the heading 'LOCA_ID'"):
        lat.read(text=src).table("LOCA")
    recovered = lat.read(text=src, recover_duplicate_headings=True)
    assert recovered.table("LOCA").columns == ["LOCA_ID", "LOCA_ID__2"]
