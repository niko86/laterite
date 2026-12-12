"""What merge does when two files declare the same heading with different types.

uv run --with laterite type_clash.py

Builds its one-borehole files in memory, so it needs no data.
"""

import laterite
import polars as pl


def one_hole(hole: str, depth: str, declared: str) -> str:
    """A minimal AGS4 file: one LOCA row, its final depth declared as given."""
    loca = pl.DataFrame({"LOCA_ID": [hole], "LOCA_FDEP": [depth]})
    types = {"LOCA": {"LOCA_FDEP": declared}}
    return laterite.build_ags4({"LOCA": loca}, types=types, mode="report").text


phase_1 = one_hole("BH01", "12.50", "2DP")  # depths to two decimal places
phase_2 = one_hole("BH02", "8.5", "1DP")  # the next contractor used one


def depth_column(result: laterite.MergeResult) -> str:
    merged = laterite.read(result.bytes)
    declared = dict(zip(merged.headings("LOCA"), merged.types("LOCA"), strict=True))
    values = merged["LOCA"]["LOCA_FDEP"].to_list()
    return f"declared {declared['LOCA_FDEP']}, read as {values}"


# By default merge will not choose for you.
try:
    laterite.merge(phase_1, phase_2)
except laterite.MergeConflictError as stopped:
    print("stopped:", str(stopped).split(". ")[0])

# promote: keep the column a number, at the finer of the two precisions.
print(
    "promote:", depth_column(laterite.merge(phase_1, phase_2, on_type_clash="promote"))
)

# widen: a number with no fixed precision (U), every value exactly as written.
print("widen:  ", depth_column(laterite.merge(phase_1, phase_2, on_type_clash="widen")))

# A number against text has no number to keep, so promote stops here too.
phase_3 = one_hole("BH03", "about 9", "X")  # and one typed its depths as text
try:
    laterite.merge(phase_1, phase_3, on_type_clash="promote")
except laterite.MergeConflictError as stopped:
    print("promote, number against text, stopped:", str(stopped).split(" (")[0])

# widen finishes, as text, and the warnings say so.
as_text = laterite.merge(phase_1, phase_3, on_type_clash="widen")
print("widen, number against text:", depth_column(as_text))
print("warnings:", [warning["kind"] for warning in as_text.warnings])
