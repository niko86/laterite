# /// script
# requires-python = ">=3.12"
# dependencies = ["laterite==0.17.1"]
# ///
"""Docs example — run it with `uv run ex24_edit_one_group.py`, from anywhere.

Everything above the `[start:code]` marker is machinery the page does not
show: the PEP 723 header that makes the file self-installing.
"""

# --8<-- [start:code]
# what this shows: change one group with polars and get the whole file back, every other group exactly as it was.
import laterite

# A small file with two defects. The last ISPT row is short (Rule 4): .fix()
# repairs that. ABBR defines LOCA_TYPE "CP" twice (Rule 10a): .fix() leaves it,
# because which description to keep is your call.
# The file also declares things its own way. LOCA is to one decimal place, with
# LOCA_GL second. ISPT_NPEN has a blank UNIT.
source = (
    '"GROUP","PROJ"\r\n'
    '"HEADING","PROJ_ID","PROJ_NAME"\r\n'
    '"UNIT","",""\r\n'
    '"TYPE","ID","X"\r\n'
    '"DATA","DEMO-01","Demo site"\r\n'
    "\r\n"
    '"GROUP","TRAN"\r\n'
    '"HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON"\r\n'
    '"UNIT","","yyyy-mm-dd","","","","","",""\r\n'
    '"TYPE","X","DT","X","X","X","X","X","X"\r\n'
    '"DATA","1","2026-06-24","Demo Producer","Draft","4.1.1","Demo Recipient","|","+"\r\n'
    "\r\n"
    '"GROUP","UNIT"\r\n'
    '"HEADING","UNIT_UNIT","UNIT_DESC"\r\n'
    '"UNIT","",""\r\n'
    '"TYPE","X","X"\r\n'
    '"DATA","m","metres"\r\n'
    '"DATA","yyyy-mm-dd","date"\r\n'
    "\r\n"
    '"GROUP","TYPE"\r\n'
    '"HEADING","TYPE_TYPE","TYPE_DESC"\r\n'
    '"UNIT","",""\r\n'
    '"TYPE","X","X"\r\n'
    '"DATA","ID","Unique id"\r\n'
    '"DATA","X","Text"\r\n'
    '"DATA","PA","Abbreviation"\r\n'
    '"DATA","0DP","0 dp"\r\n'
    '"DATA","1DP","1 dp"\r\n'
    '"DATA","2DP","2 dp"\r\n'
    '"DATA","DT","Date"\r\n'
    "\r\n"
    '"GROUP","ABBR"\r\n'
    '"HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC"\r\n'
    '"UNIT","","",""\r\n'
    '"TYPE","X","X","X"\r\n'
    '"DATA","LOCA_TYPE","CP","Cable percussion boring"\r\n'
    '"DATA","LOCA_TYPE","CP","Cable percussion"\r\n'
    '"DATA","LOCA_TYPE","RC","Rotary cored borehole"\r\n'
    "\r\n"
    '"GROUP","LOCA"\r\n'
    '"HEADING","LOCA_ID","LOCA_GL","LOCA_TYPE","LOCA_NATE","LOCA_NATN"\r\n'
    '"UNIT","","m","","m","m"\r\n'
    '"TYPE","ID","1DP","PA","1DP","1DP"\r\n'
    '"DATA","BH01","23.7","CP","451105.8","161993.3"\r\n'
    '"DATA","BH02","32.5","RC","451235.2","161989.7"\r\n'
    "\r\n"
    '"GROUP","ISPT"\r\n'
    '"HEADING","LOCA_ID","ISPT_TOP","ISPT_NPEN","ISPT_NVAL"\r\n'
    '"UNIT","","m","",""\r\n'
    '"TYPE","ID","2DP","0DP","0DP"\r\n'
    '"DATA","BH01","1.50","300","12"\r\n'
    '"DATA","BH01","3.00","300"\r\n'  # <- only 4 fields, HEADING declares 5
)

ags = laterite.read(text=source).fix()  # the mechanical repairs first
print("fixed:", [a["kind"] for a in ags.fix_report.applied])
print("still to do:", sorted({f["rule"] for f in ags.fix_report.findings}))

# The one edit: keep the first description given for each code.
abbr = ags["ABBR"].unique(
    subset=["ABBR_HDNG", "ABBR_CODE"], keep="first", maintain_order=True
)
edited = ags.with_group("ABBR", abbr)
print("ABBR rows:", ags["ABBR"].height, "->", edited["ABBR"].height)
print("after the edit:", sorted(edited.validate().report.by_rule()))


def section(text: str, group: str) -> str:
    """One group's lines of the written file, up to the next group."""
    start = text.index(f'"GROUP","{group}"')
    end = text.find('"GROUP"', start + 1)
    return text[start : None if end < 0 else end]


# Every group you did not pass is the source's own text, byte for byte. LOCA
# still has LOCA_GL second, which is the Rule 7 finding that is left.
for g in ags.groups:
    if g != "ABBR":
        assert section(edited.text, g) == section(ags.text, g)
assert edited["ABBR"]["ABBR_DESC"].to_list() == [
    "Cable percussion boring",
    "Rotary cored borehole",
]
assert sorted(edited.report.by_rule()) == ["AGS Format Rule 7"]

# Pass LOCA back as it is and it is written in dictionary order, keeping the
# file's own UNIT and TYPE rows: LOCA_GL moves to the end and stays 1DP.
edited = edited.with_group("LOCA", edited["LOCA"])
print("LOCA headings:", edited.headings("LOCA"))
print("LOCA types:", edited.types("LOCA"))
print("findings now:", edited.validate().report.count)

assert edited.headings("LOCA")[-1] == "LOCA_GL"
assert edited.types("LOCA") == ["ID", "PA", "1DP", "1DP", "1DP"]
assert '"DATA","BH01","CP","451105.8","161993.3","23.7"' in edited.text
assert edited.report.is_valid and edited.report.count == 0

# A blank UNIT stays blank: ISPT_NPEN had none in the source, and has none now.
# units="dictionary" fills each blank from the dictionary; a mapping sets them
# by hand.
print("ISPT units:", edited.units("ISPT"))
filled = edited.with_group("ISPT", edited["ISPT"], units="dictionary")
print("with units='dictionary':", filled.units("ISPT"))
print("then:", sorted(filled.validate().report.by_rule()))

assert edited.units("ISPT") == ["", "m", "", ""]
assert filled.units("ISPT") == ["", "m", "mm", ""]
assert sorted(filled.report.by_rule()) == ["AGS Format Rule 15"]  # no "mm" in UNIT
by_hand = edited.with_group("ISPT", edited["ISPT"], units={"ISPT_NPEN": ""})
assert by_hand.text == edited.text  # the same blank, set by hand
# --8<-- [end:code]
