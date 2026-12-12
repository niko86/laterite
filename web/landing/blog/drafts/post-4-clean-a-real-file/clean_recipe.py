"""Clean one real AGS4 file: `.fix()` for what it can repair, then by hand.

A worked example, not a general cleaner: the steps are specific to one BGS
export of Crossrail boreholes at Farringdon (project file 202002061142130.ags).

uv run --with laterite clean_recipe.py as_sent.ags cleaned.ags

Fetch the file with laterite-quarry:
uvx --from laterite-quarry quarry bgs pull farringdon --bbox -0.108,51.518,-0.102,51.522
"""

import sys

import laterite
import polars as pl


def report(ags: laterite.Ags4File, label: str) -> laterite.Report:
    """Print the error count and the findings per rule, and hand the report back."""
    found = ags.validate().report
    per_rule = {
        rule.replace("AGS Format Rule ", "R"): len(rows)
        for rule, rows in sorted(found.by_rule().items())
        if "Warning" not in rule
    }
    print(f"{label:<38} {found.errors:>5}  {per_rule}")
    return found


def add_rows(frame: pl.DataFrame, rows: list[dict[str, str]]) -> pl.DataFrame:
    """Append rows to a group's frame, leaving every heading not named blank."""
    blank = dict.fromkeys(frame.columns)
    extra = pl.DataFrame([{**blank, **row} for row in rows], schema=frame.schema)
    return pl.concat([frame, extra], how="vertical")


def main(source: str, target: str) -> None:
    raw = laterite.read(source)
    report(raw, "as sent")

    # 1. What fix() can repair. The safe fixes take the line endings and the
    #    repeated water-strike rows. Two more need a judgement, so they wait
    #    for risky=True. The dates are written 2009-02-18 under a dd/mm/yyyy
    #    unit; every one reads one way only, so it is the unit that is wrong,
    #    and on_date_mismatch="unit" corrects that instead of the dates. And
    #    TRAN gets the "+" that values like "CP+RC" plainly use to join codes.
    ags = raw.fix(risky=True, on_date_mismatch="unit")
    report(ags, "1. fix(risky=True)")

    # 2. ABBR defines some codes twice, the second copy differing only in a
    #    remark. Which to keep is a choice: the first.
    abbr = ags["ABBR"].unique(
        subset=["ABBR_HDNG", "ABBR_CODE"], keep="first", maintain_order=True
    )
    ags = ags.with_group("ABBR", abbr)
    report(ags, "2. repeated codes removed")

    # 3. UNIT rows with no description. None of them is used in this file, so
    #    they are dropped; a unit that was used would need describing instead.
    used = {unit for group in ags.groups for unit in ags.units(group) if unit}
    undescribed = pl.col("UNIT_DESC").is_null() | (pl.col("UNIT_DESC") == "")
    unused = undescribed & ~pl.col("UNIT_UNIT").is_in(sorted(used))
    ags = ags.with_group("UNIT", ags["UNIT"].filter(~unused))
    report(ags, "3. unused, undescribed units dropped")

    # 4. Codes that are used but never defined. The GEOL_LEG description is a
    #    placeholder: the source does not say what 407 is.
    abbr = add_rows(
        ags["ABBR"],
        [
            {
                "ABBR_HDNG": "DICT_TYPE",
                "ABBR_CODE": "HEADING",
                "ABBR_DESC": "Flag: heading",
            },
            {"ABBR_HDNG": "DICT_STAT", "ABBR_CODE": "KEY", "ABBR_DESC": "Key"},
            {"ABBR_HDNG": "DICT_STAT", "ABBR_CODE": "OTHER", "ABBR_DESC": "Other"},
            {
                "ABBR_HDNG": "GEOL_LEG",
                "ABBR_CODE": "407",
                "ABBR_DESC": "Undefined in the source",
            },
        ],
    )
    ags = ags.with_group("ABBR", abbr)
    report(ags, "4. codes defined")

    # 5. The columns BGS added have names the format does not allow. Give each
    #    a conforming name and a DICT row saying what it is, the DICT rows
    #    first, so that each group is written with its new heading declared.
    renames = {
        "PROJ": {"BGS_PROJ_ID": ("PROJ_BGS", "BGS project identifier")},
        "LOCA": {"BGS_LOCA_ID": ("LOCA_BGS", "BGS location identifier")},
        "BKFL": {
            "BKFL_TOP_TEXT": ("BKFL_TOPT", "Top of backfill, as text"),
            "BKFL_BASE_TEXT": ("BKFL_BAST", "Base of backfill, as text"),
        },
        "CDIA": {"CDIA_DIAM_TEXT": ("CDIA_DIAT", "Casing diameter, as text")},
    }
    declared = [
        {
            "DICT_TYPE": "HEADING",
            "DICT_GRP": group,
            "DICT_HDNG": new,
            "DICT_STAT": "OTHER",
            "DICT_DTYP": "X",
            "DICT_DESC": meaning,
        }
        for group, columns in renames.items()
        for new, meaning in columns.values()
    ]
    ags = ags.with_group("DICT", add_rows(ags["DICT"], declared))
    for group, columns in renames.items():
        names = {old: new for old, (new, _) in columns.items()}
        ags = ags.with_group(group, ags[group].rename(names))
    report(ags, "5. BGS columns renamed and declared")

    # 6. A stale dictionary row: BKFL's key was HOLE_ID in AGS3, and the file
    #    now keys it on LOCA_ID.
    stale = (pl.col("DICT_GRP") == "BKFL") & (pl.col("DICT_HDNG") == "HOLE_ID")
    ags = ags.with_group("DICT", ags["DICT"].filter(~stale))
    left = report(ags, "6. stale DICT key row removed")

    for finding in left.findings.filter(
        ~pl.col("rule").str.contains("Warning")
    ).iter_rows(named=True):
        print("   left:", finding["rule"], finding["group"], finding["desc"])
    print(f"   {left.warnings} warning(s) remain")
    ags.save(target)
    print(f"   saved {target}")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
