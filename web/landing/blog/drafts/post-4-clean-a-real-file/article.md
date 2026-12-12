# What is wrong with the AGS file you were sent?

_Post 4 of 5. Scripts: `check.py` and `clean_recipe.py`, beside this draft._

![Errors left after each cleaning step](steps.png)

The file is a BGS export of twelve Crossrail boreholes at Farringdon: the
same one as post 1. It reads fine, and post 1 drew a log from it. It is also
a long way from valid AGS4.

## Check

```python
import laterite
import polars as pl

ags = laterite.read("your_file.ags")
report = ags.validate().report
print(f"{report.errors} errors, {report.warnings} warnings")
# 1488 errors, 13 warnings
```

A file of 1,394 lines with 1,488 errors. Before anyone panics, count them by
rule. The findings are a polars frame:

```python
by_rule = (
    report.findings.group_by("rule")
    .agg(pl.len().alias("n"), pl.col("desc").first().alias("for_example"))
    .sort("n", descending=True)
)
```

| Rule | Findings | For example                                                        |
| ---- | -------- | ------------------------------------------------------------------ |
| 2a   | 1,394    | Line is not terminated by CR LF                                    |
| 8    | 24       | Value "1992-12-04" in LOCA_STAR does not match its unit dd/mm/yyyy |
| 10a  | 23       | Duplicate KEY field combination: LOCA_TYPE\|CP                     |
| 10b  | 19       | Empty REQUIRED field: UNIT_DESC                                    |
| 19b  | 9        | Heading "BGS_PROJ_ID" is not group prefix + up to 4 characters     |
| 9    | 5        | Heading "BGS_PROJ_ID" is not in the dictionary or the file's DICT  |
| 16   | 5        | Abbreviation "HEADING" is not defined in ABBR                      |
| 19a  | 5        | Heading "BGS_PROJ_ID" is more than 9 characters long               |
| 7    | 4        | Heading order cannot be checked                                    |

![Errors in the file as sent, by rule](by_rule.png)

Now it is a different file. Ninety-four per cent of the findings are one
fault: Unix line endings where the format wants Windows ones. The other 94
are eight kinds of thing, and several of those are the same fault seen by
more than one rule.

## Fix what is mechanical

```python
fixed = ags.fix()
for change in fixed.fix_report.applied:
    print("fixed:", change["label"])
# fixed: Normalise all line endings to CRLF (Rule 2a)
# fixed: Rewrite the 12 dates in LOCA.LOCA_STAR from yyyy-mm-dd to dd/mm/yyyy (Rule 8)
# fixed: Rewrite the 12 dates in LOCA.LOCA_ENDD from yyyy-mm-dd to dd/mm/yyyy (Rule 8)
# fixed: Remove DATA row identical to line 743 (Rule 10a)
# fixed: Remove DATA row identical to line 743 (Rule 10a)
# fixed: Remove DATA row identical to line 743 (Rule 10a)

print(fixed.validate().report.errors)
# 66
```

`.fix()` returns a new handle and leaves the original alone. By default it
applies only safe repairs: ones that cannot change the meaning of the data.
On this file that is the line endings, three water-strike rows that repeat an
earlier row in every field, and the dates. The 66 that remain are not
mechanical. Each needs someone to decide something.

## Which side of the date is wrong?

The dates are written `2009-02-18` and the UNIT row says `dd/mm/yyyy`. There
are two ways to make them agree, and the safe fix took the first: rewrite all
24 dates to match the declaration. Every value is written year first, which
can only be read one way, so I think it is the declaration that is wrong.
`.fix()` will correct that instead, if you ask:

```python
fixed = ags.fix(risky=True, on_date_mismatch="unit")
```

That changes two cells in LOCA's UNIT row, and no date is touched. It waits for
`risky=True` because it is a judgement about the file, not a repair anyone
could make blind. On this file `risky=True` makes one more: values like
`CP+RC` plainly join two codes that ABBR defines, so it declares `+` as the
concatenator in TRAN. Whether the dates are _right_ is a separate question,
and the answer further down is: not all of them.

## Clean the rest by hand

`clean_recipe.py` does it in five more steps. The pattern is the same each
time: take one group as a polars frame, edit it, put it back with
`with_group`, validate, watch the count fall.

| Step                                           | Errors left |
| ---------------------------------------------- | ----------- |
| As sent                                        | 1,488       |
| 1. `.fix(risky=True, on_date_mismatch="unit")` | 65          |
| 2. Drop the repeated codes in ABBR             | 47          |
| 3. Drop unit rows that are unused and blank    | 28          |
| 4. Define the codes that are used              | 24          |
| 5. Rename and declare the columns BGS added    | 1           |
| 6. Remove one stale DICT row                   | 0           |

Two of those are worth reading closely, because the judgement is the point.

**Step 2: which duplicate do you keep?** ABBR defines some codes twice, the
second time with an extra remark. Neither copy is wrong, so keeping one is a
choice, and the script makes it where you can see it:

```python
abbr = ags["ABBR"].unique(
    subset=["ABBR_HDNG", "ABBR_CODE"], keep="first", maintain_order=True
)
ags = ags.with_group("ABBR", abbr)
```

`with_group` replaces one group and gives you the whole file back. Every
other group is copied as it was, and the edited one keeps the file's own UNIT
and TYPE rows.

**Step 4: do not invent what the source does not say.** `GEOL_LEG` uses code
`407` and ABBR never defines it. The validator wants a description. I do not
know what whoever produced the data meant by 407, so the script writes "Undefined in the source"
and says so in a comment. A file that validates because someone made up a
description is worse than one that fails.

## What changed, and what did not

Almost every finding was in the file's bookkeeping: UNIT, ABBR, DICT, TRAN,
a unit declaration, five column names. The one change to data is three
water-strike rows in WSTG that were exact copies of an earlier row. The
boreholes, strata, samples and SPTs come out with exactly the values they
went in with. That is the test of a clean: the validator is satisfied and the
ground has not moved.

## What a valid file is not

Valid means the file obeys the format. It does not mean the data is right.
Borehole F1 in this file started on 4 December 1992 and finished on 15 April 1992. Somewhere upstream a day and a month were probably swapped. No AGS rule
objects to a hole that finishes before it starts, and neither does this
recipe.

The recipe is also for this file only. It leaves a finding or three on the
neighbouring Crossrail files and fails outright on other projects, whose
groups differ. Cleaning is specific. What carries over is the method: count
by rule, fix what is mechanical, then decide the rest one kind at a time.

## No file to hand?

[laterite-quarry](https://github.com/niko86/laterite-quarry) fetches this
file:

```
uvx --from laterite-quarry quarry bgs pull farringdon --bbox -0.108,51.518,-0.102,51.522
```

The pull arrives in three pieces. The file used here is the first,
`bgs/farringdon/cell000/202002061142130.ags`.

_Contains British Geological Survey materials ©NERC 2026. Run on laterite 0.19.0._
