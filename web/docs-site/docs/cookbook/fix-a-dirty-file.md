# Fix a dirty file

**Available in:** Python · Node · CLI · [Browser](../surfaces/browser.md)

Mechanically repair a non-conforming AGS4 file, non-destructively, into a
fresh handle.

=== "Python"

    ```python
    --8<-- "python/ex15_fix.py:code"
    ```

    ```text
    --8<-- "python/ex15_fix.out"
    ```

    `.fix()` runs the safe-repair pass over a file you've already
    [`read`](../learn/read.md) and returns a **new** `Ags4File`; the original
    handle is left untouched (`fixed is not dirty`). What it changed rides on
    `fixed.fix_report.applied`, a list of `{"kind": …}` records: here the lone
    `DATA` row had only 3 fields where the `HEADING` declared 4, so the fixer
    padded it to width and recorded `kind == "pad_short_row"`.

    Read the kinds off the report to see every repair that was applied:

    ```python
    kinds = [a["kind"] for a in fixed.fix_report.applied]
    ```

    Because it returns the file, you chain straight on: re-`.validate()` the
    fixed handle, or emit it.

=== "Node"

    ```js
    --8<-- "node/ex15_fix.mjs"
    ```

    ```text
    --8<-- "node/ex15_fix.out"
    ```

    Same behaviour, camelCase: `.fix()` returns a **new**
    [`Ags4File`](../node/index.md) and the record of what changed rides on
    `.fixReport.applied` (`{kind, label, rule, line?, risk}` per fix), with
    what *couldn't* be mechanically repaired left in `.fixReport.findings`.
    Write the repaired bytes out with `fixed.save(path)`, or keep chaining.
    The free-function form `fix(path)` returns the `FixResult` directly when
    you don't need the handle. Pass `{ risky: true }` to add the
    intent-guessing repairs on top of the safe pass.

=== "CLI"

    ```bash
    --8<-- "cli/fix_dirty.sh:cmd"
    ```

    ```text
    --8<-- "cli/fix_dirty.out"
    ```

    `fix` applies the same safe-repair pass and writes the repaired file
    where `--fix-out` points (omit it for a sibling `<file>.fixed.ags`, or use
    `--in-place` to overwrite the source). The summary names each applied kind
    and counts what remains for a human. Here the padded row was fixed, while
    the missing `TRAN`/`UNIT`/`TYPE` groups can't be invented, so the exit code
    stays `1`. Add `--risky` for the intent-guessing tier.

These are _safe_ repairs: width/whitespace/structural defects that have one
unambiguous correction. Anything judgemental (a wrong value, a missing KEY) is
left for you; fix will not invent data.
[Edit one group and write the file back](./edit-one-group.md) shows how to make
that kind of change yourself.

## Dates

A date that does not follow its column's UNIT is a Rule 8 error on that value.
Whether it can be repaired mechanically depends on the rest of the column, so
`fix` judges a date column as a whole. The UNIT the column declares is the
reference, whatever format it names, and blank cells are ignored.

| The column | Plain `fix` | With the risky fixes |
| --- | --- | --- |
| Every value shares one other form, and each reads one way only | One fix rewrites all the values into the declared format | Same |
| Every value shares one other form, but day and month cannot be told apart | Nothing | Rewrites the values, reading each day-first |
| Every value is month-first, such as `02/18/2009`, and each second number is above 12 | Nothing | Rewrites the values, reading each month-first |
| The values look month-first, but one could be day-first, such as `03/05/2009` | Nothing | Nothing |
| Only some values are off | Nothing | Converts each readable odd value on its own |
| A value that is no real date, such as `2009-18-02` | Nothing | Nothing |

A value reads one way only when its day is above 12, its day equals its month,
it is written year first, or its month is spelled out. One value is never used
to settle another. A month-first column is the one exception: when every second
number is above 12, no value can be read day-first, so the column as a whole
reads month-first. A rewrite that would lose something, such as a time under a
date-only UNIT, is not offered.

```python
--8<-- "python/ex26_fix_dates.py:code"
```

```text
--8<-- "python/ex26_fix_dates.out"
```

The last call turns the repair round: it keeps the values and changes the UNIT
to match them, adding the new unit to the `UNIT` group when it is not listed
there. It is a risky fix, it applies only when every value in the column shares
one form, and it removes nothing. Ask for it with `on_date_mismatch="unit"` in
Python, `onDateMismatch: "unit"` in Node and the browser, or
`--on-date-mismatch unit` on the command line, alongside the risky fixes.

To see which case a column is in before fixing anything, validate with FYIs
on. Each date column that does not follow its UNIT gets one note saying what
the column looks like and what a fix would do.

## Concatenated abbreviations

A `PA` value such as `CP+RC` is only split into its codes when `TRAN_RCON`
declares the concatenator. When the `TRAN` group has no `TRAN_RCON` column, or
leaves it empty, the whole value is looked up in `ABBR` and fails Rule 16, even
if `CP` and `RC` are both defined there. Validate with FYIs on and each such
value gets a note naming the codes it would split into on the default `+`.

The risky fixes repair it. When `TRAN` lacks `TRAN_DLIM` or `TRAN_RCON`, they
add the missing columns, and fill an empty one, with the defaults `|` and `+`.
Plain `fix` adds no columns, because the file never said how its values were
meant to be read. A file with no `TRAN` group gets nothing: Rule 14 reports
that, and only you can state the transmission. Declaring a delimiter also lets
Rule 11c check any record links, so validate the result.

See also: [CLI reference](../reference/cli.md) · [Validate a delivery](./validate-a-delivery.md)
