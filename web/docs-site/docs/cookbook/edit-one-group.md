# Edit one group and write the file back

**Available in:** Python · Node

**When:** [`.fix()`](./fix-a-dirty-file.md) has made the mechanical repairs and
what is left needs a decision. You change one group with ordinary polars (or
row objects in Node) and want the whole file back, with the other groups as
they were.

=== "Python"

    ```python
    --8<-- "python/ex24_edit_one_group.py:code"
    ```

    ```text
    --8<-- "python/ex24_edit_one_group.out"
    ```

=== "Node"

    ```js
    --8<-- "node/ex24_edit_one_group.mjs"
    ```

    ```text
    --8<-- "node/ex24_edit_one_group.out"
    ```

`with_group` (`withGroup` in Node) takes the code of a group the file has and
the group's new rows, and returns a new handle for the whole file:

1. **Read**, then `.fix()` if the file needs it. Here it pads the short `ISPT`
   row and leaves the rest for you: the `ABBR` code defined twice (Rule 10a)
   and the heading order in `LOCA` (Rule 7).
2. **Change one frame.** Here `ABBR` keeps the first description for each code.
3. **Pass it back** with `ags.with_group("ABBR", frame)`. Nothing is
   validated on the way: call `.validate()` on the result, as on any handle.

## What comes back

- **Every other group** is the source's own text, byte for byte: its
  headings in their order, its `UNIT` and `TYPE` rows and its values exactly as
  the file had them. That is why `LOCA` still has its Rule 7 finding after the
  `ABBR` edit.
- **The edited group** is written as `build_ags4` writes a group. Its
  standard headings go in dictionary order, then any headings the file's
  `DICT` declares for it, in `DICT` order. Each value is formatted to its
  `TYPE`. Passing `LOCA` back unchanged is how its Rule 7 finding cleared:
  `LOCA_GL` moved to the end, still `1DP`, with its values as written.
- **`UNIT` and `TYPE`** of the edited group are the file's own, cell for cell.
  A blank `UNIT` stays blank: `ISPT_NPEN` had none in the source and has none
  after the edit.
- **Encoding and read options** carry over. A file read as `cp1252` comes
  back `cp1252`.

The frame may drop columns or add them. A column the source group did not
have gets its `UNIT` and `TYPE` from the dictionary, since the file declares
nothing for it to keep.

## Filling a blank `UNIT` or `TYPE`

`units=` and `types=` choose where the edited group's rows come from:

| You pass | What is written |
|---|---|
| nothing | the file's own row, a blank kept blank |
| `"dictionary"` | the file's own row, each blank filled as `build_ags4` fills it |
| `{"ISPT_NPEN": "blows"}` | the named headings set by hand, the rest the file's own |

A blank value in the mapping stays blank. Filling a unit can add a finding:
here `ISPT_NPEN` becomes `mm`, which this file's `UNIT` group does not define,
so Rule 15 reports it. Add `mm` to the `UNIT` group with a second
`with_group` to clear it, and check that the values really are millimetres.

## Two things to know

- **A group the file does not have is refused.** `with_group` replaces a
  group; it does not add one. To add a group, rebuild the file with
  [`build_ags4`](./build-from-frames.md).
- **The edited group is written from the frame's values.** A value the read
  could not hold, such as a word in a numeric column, reads as null and is
  written blank. Look for nulls in the frame before you pass it back.

See also: [Fix a dirty file](./fix-a-dirty-file.md) · [Build from frames](./build-from-frames.md)
