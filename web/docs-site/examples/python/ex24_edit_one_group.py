# /// script
# requires-python = ">=3.12"
# dependencies = ["laterite==0.17.1"]
# ///
"""Docs example — run it with `uv run ex24_edit_one_group.py`, from anywhere.

Everything above the `[start:code]` marker is machinery the page does not
show: the PEP 723 header that makes the file self-installing.
"""

# --8<-- [start:code]
# what this shows: change one group with polars and write the whole file back, keeping the file's own UNIT and TYPE rows.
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

# Carry every group across: its frame, and its own UNIT and TYPE rows.
frames = {g: ags[g] for g in ags.groups}
units = {g: dict(zip(ags.headings(g), ags.units(g), strict=True)) for g in ags.groups}
types = {g: dict(zip(ags.headings(g), ags.types(g), strict=True)) for g in ags.groups}

# The one edit: keep the first description given for each code.
frames["ABBR"] = frames["ABBR"].unique(
    subset=["ABBR_HDNG", "ABBR_CODE"], keep="first", maintain_order=True
)

res = laterite.build_ags4(frames, units=units, types=types, mode="report")
clean = laterite.read(data=res.bytes)

print("ABBR rows:", ags["ABBR"].height, "->", clean["ABBR"].height)
print("LOCA headings:", clean.headings("LOCA"))
print("LOCA types:", clean.types("LOCA"))
print("ISPT units:", clean.units("ISPT"))
for finding in res.findings:
    print("after rebuild:", finding["rule"], "|", finding["desc"])

# Every other group came back with the same values under the same headings,
# with the TYPE each heading had in the source, and with every UNIT the source
# stated.
for g in ags.groups:
    if g != "ABBR":
        assert clean[g].select(ags.headings(g)).equals(ags[g])
        assert dict(zip(clean.headings(g), clean.types(g), strict=True)) == types[g]
        unit_now = dict(zip(clean.headings(g), clean.units(g), strict=True))
        assert all(unit_now[h] == unit for h, unit in units[g].items() if unit)
assert clean["ABBR"]["ABBR_DESC"].to_list() == [
    "Cable percussion boring",
    "Rotary cored borehole",
]

# Headings are written in dictionary order, so LOCA_GL moved to the end. That
# is also what cleared the Rule 7 finding. ISPT was in order already.
assert ags.headings("LOCA")[1] == "LOCA_GL"
assert clean.headings("LOCA")[-1] == "LOCA_GL"
assert clean.headings("ISPT") == ags.headings("ISPT")
assert "AGS Format Rule 7" in {f["rule"] for f in ags.fix_report.findings}

# Trap 2: a blank UNIT is filled from the dictionary even when you pass it.
# ISPT_NPEN went in blank and came back as "mm", which this file's UNIT group
# does not define, so the rebuilt file has a Rule 15 finding the source did not.
assert units["ISPT"]["ISPT_NPEN"] == ""
assert clean.units("ISPT") == ["", "m", "mm", ""]
assert [f["rule"] for f in res.findings] == ["AGS Format Rule 15"]

# Trap 1: leave out units= and types= and both rows come from the dictionary.
# LOCA is now declared 2DP, and its values are rewritten to match.
plain = laterite.build_ags4(frames, mode="report")
bh01 = '"DATA","BH01","CP"'  # the first LOCA row, as written to the file
print("with types=:", next(ln for ln in res.text.splitlines() if ln.startswith(bh01)))
print("without:", next(ln for ln in plain.text.splitlines() if ln.startswith(bh01)))

assert laterite.read(data=plain.bytes).types("LOCA") == [
    "ID",
    "PA",
    "2DP",
    "2DP",
    "2DP",
]
assert '"DATA","BH01","CP","451105.8","161993.3","23.7"' in res.text
assert '"DATA","BH01","CP","451105.80","161993.30","23.70"' in plain.text
# --8<-- [end:code]
