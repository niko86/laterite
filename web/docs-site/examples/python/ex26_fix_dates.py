# /// script
# requires-python = ">=3.12"
# dependencies = ["laterite==0.17.1"]
# ///
"""Docs example — run it with `uv run ex26_fix_dates.py`, from anywhere.

Everything above the `[start:code]` marker is machinery the page does not
show: the PEP 723 header that makes the file self-installing.

No fixture arm: this one carries its own AGS4 as a string, because the point is
a date column that does not follow its UNIT, which the shared sample file does
not have.
"""

# --8<-- [start:code]
# what this shows: fix() repairs a date column as a whole, towards the format its UNIT declares.
import laterite


def loca(unit: str, *dates: str) -> str:
    """A LOCA group whose LOCA_STAR column declares `unit` and holds `dates`."""
    rows = "".join(f'"DATA","BH{i}","{d}"\r\n' for i, d in enumerate(dates, start=1))
    return (
        '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_STAR"\r\n'
        f'"UNIT","","{unit}"\r\n"TYPE","ID","DT"\r\n{rows}\r\n'
        '"GROUP","UNIT"\r\n"HEADING","UNIT_UNIT","UNIT_DESC"\r\n'
        f'"UNIT","",""\r\n"TYPE","X","X"\r\n"DATA","{unit}","Date"\r\n'
    )


def dates(text: str) -> list[str]:
    """The LOCA_STAR cells exactly as written, so the format shows."""
    rows = [line for line in text.splitlines() if line.startswith('"DATA","BH')]
    return [row.split('","')[2].rstrip('"') for row in rows]


# Every value is day-first and each day is above 12, so each reads one way only.
# One safe fix rewrites the column into the format the UNIT declares.
whole = laterite.fix(text=loca("yyyy-mm-dd", "18/02/2009", "25/12/2010"))
print("whole column:", dates(whole.text))
print("  ", whole.applied[0]["risk"], "-", whole.applied[0]["label"])

# The UNIT is the reference, whatever it declares: ISO values become day-first here.
other_way = laterite.fix(text=loca("dd/mm/yyyy", "2009-02-18", "2010-12-25"))
print("declared dd/mm/yyyy:", dates(other_way.text))

# One odd value among good ones is something to look at, so a plain fix leaves it.
lone = loca("yyyy-mm-dd", "2009-02-17", "18/02/2009", "2009-02-19")
plain = laterite.fix(text=lone)
print("lone odd value:", dates(plain.text), "risky available:", plain.risky_available)
print("  with risky:  ", dates(laterite.fix(text=lone, risky=True).text))

# 05/06/2009 could be 5 June or 6 May. Reading it day-first is a guess, so risky only.
unsure = loca("yyyy-mm-dd", "05/06/2009", "01/02/2010")
print("day or month?", dates(laterite.fix(text=unsure).text))
print("  with risky: ", dates(laterite.fix(text=unsure, risky=True).text))

# Or keep the values and change the UNIT to match them. Also a risky fix.
flipped = laterite.fix(text=unsure, risky=True, on_date_mismatch="unit")
print("unit instead:", dates(flipped.text))
print("  ", flipped.applied[0]["label"])

assert dates(whole.text) == ["2009-02-18", "2010-12-25"]
assert dates(plain.text) == ["2009-02-17", "18/02/2009", "2009-02-19"]
assert dates(flipped.text) == ["05/06/2009", "01/02/2010"]
assert '"DATA","dd/mm/yyyy","Day month year"' in flipped.text
# --8<-- [end:code]
