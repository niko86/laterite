# /// script
# requires-python = ">=3.12"
# dependencies = ["laterite==0.18.0"]
# ///
"""Docs example — run it with `uv run ex25_read_u_numeric.py`, from anywhere.

Everything above the `[start:code]` marker is machinery the page does not
show: the PEP 723 header that makes the file self-installing.

No fixture arm: this one carries its own AGS4 as a string, because the point is
a file that declares a depth as `U`, which the shared sample file does not.
"""

# --8<-- [start:code]
# what this shows: reading U-typed columns as real numbers, and writing the file back unchanged.
import laterite

# LOCA_FDEP is declared U here: a number whose written accuracy varies by row.
ags4_text = """"GROUP","LOCA"
"HEADING","LOCA_ID","LOCA_FDEP","LOCA_GL"
"UNIT","","m","m"
"TYPE","ID","U","2DP"
"DATA","BH1","12.5","20.00"
"DATA","BH2","9.25","18.50"
"DATA","BH3","12.50","19.75"
"""

# By default a U column is text, so it sorts as text: "12.5" before "9.25".
text = laterite.read(text=ags4_text)
print("default:", text["LOCA"]["LOCA_FDEP"].dtype)
print("sorted: ", text["LOCA"]["LOCA_FDEP"].sort().to_list())

# u="numeric" casts every U column on read, across the whole handle.
ags = laterite.read(text=ags4_text, u="numeric")
print("numeric:", ags["LOCA"]["LOCA_FDEP"].dtype)
print("sorted: ", ags["LOCA"]["LOCA_FDEP"].sort().to_list())

# So a depth comparison in SQL works without a cast.
deep = ags.sql("SELECT LOCA_ID FROM LOCA WHERE LOCA_FDEP > 10 ORDER BY LOCA_ID")
print("deeper than 10 m:", [row[0] for row in deep.fetchall()])

# The numbers are a view. Writing the file back gives each cell as it came,
# so BH1 is still 12.5 and BH3 is still 12.50.
rows = [line for line in ags.text.splitlines() if line.startswith('"DATA"')]
print(rows[0])
print(rows[2])

assert str(text["LOCA"]["LOCA_FDEP"].dtype) == "String"
assert str(ags["LOCA"]["LOCA_FDEP"].dtype) == "Float64"
assert ags.text == text.text
# --8<-- [end:code]
