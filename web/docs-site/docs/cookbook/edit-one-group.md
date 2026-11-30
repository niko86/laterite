# Edit one group and write the file back

**Available in:** Python

**When:** [`.fix()`](./fix-a-dirty-file.md) has made the mechanical repairs and
what is left needs a decision. You change one group with ordinary polars and
want the whole file back, with the other groups as they were.

```python
--8<-- "python/ex24_edit_one_group.py:code"
```

```text
--8<-- "python/ex24_edit_one_group.out"
```

No single call does this. The path is to rebuild every group and hand each
one's own `UNIT` and `TYPE` rows back to `build_ags4`:

1. **Read**, then `.fix()` if the file needs it. Here it pads the short `ISPT`
   row and leaves the rest for you: the `ABBR` code defined twice (Rule 10a)
   and the heading order in `LOCA` (Rule 7).
2. **Carry every group across.** `frames` holds each group's data.
   `ags.headings(g)`, `ags.units(g)` and `ags.types(g)` give the group's
   `HEADING`, `UNIT` and `TYPE` rows in file order, so zipping them gives the
   `{heading: unit}` and `{heading: type}` maps that `units=` and `types=` take.
3. **Change one frame.** Here `ABBR` keeps the first description for each code.
4. **Rebuild** with `units=` and `types=`. `mode="report"` applies no fixes of
   its own and returns the findings on the result.

## What comes back

- **Values.** Every group you did not touch has the same values under the same
  headings.
- **`TYPE`.** Every heading keeps the type the source declared. `LOCA` is
  still `1DP`.
- **`UNIT`.** Every unit the source stated is kept. A blank one may not be: see
  the second trap.
- **Heading order.** Headings are written in dictionary order. `LOCA_GL` was
  second in the source and is last in the rebuilt file, with its values. That
  move is what cleared the Rule 7 finding. A group already in dictionary order
  keeps its order.

The file is written afresh, so compare it with the source by value, not byte
for byte.

## Two traps

### Leaving out `units=` and `types=`

`build_ags4(frames)` fills the `UNIT` and `TYPE` rows from the standard
dictionary. That suits data you authored. For a file you read, it replaces the
file's own declarations.

The last two lines of the output show it. `LOCA` was declared `1DP`. Without
`types=` its `TYPE` row reads `2DP`, and the values are rewritten to match:
`451105.8` becomes `451105.80`. No finding reports this. The file now states a
precision the source never had.

A column the source declared as text (`X`) behaves differently. Its values are
written as they are, the `TYPE` row still changes to the dictionary's, and each
value that does not fit the new type is reported under Rule 8.

### A blank unit does not stay blank

Passing a blank unit does not keep it blank. Where the dictionary gives the
heading a unit, the dictionary's unit is written.

`ISPT_NPEN` had a blank `UNIT` in the source and comes back as `mm`. This
file's `UNIT` group does not list `mm`, so the rebuilt file has a Rule 15
finding the source did not have. That is the `after rebuild` line above.

To clear it, add the unit to the `UNIT` group. That is a second edit:

```python
import polars as pl

millimetres = pl.DataFrame({"UNIT_UNIT": ["mm"], "UNIT_DESC": ["millimetres"]})
frames["UNIT"] = pl.concat([frames["UNIT"], millimetres])

res = laterite.build_ags4(frames, units=units, types=types, mode="report")
assert res.findings == []
```

The rebuilt file now says the values are in the dictionary's unit. Check that
this is true of your data before you send it.

See also: [Fix a dirty file](./fix-a-dirty-file.md) · [Build from frames](./build-from-frames.md)
