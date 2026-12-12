# Read & explore

```python
--8<-- "python/ex01_read_typed.py:code"
```

```text
--8<-- "python/ex01_read_typed.out"
```

`laterite.read` hands back a group as a **born-typed** polars frame. Index it
by 4-letter code (`ags["LOCA"]`) and you get a real DataFrame, already typed.
The dtype row _is_ the AGS TYPE row: `2DP` lands as `Float64`, `ID` as
`String`. No `.cast(...)`, no `pd.to_numeric`, no per-column cleanup. The
arithmetic just works because the column was numeric the moment it was read.

## Three doors in

`read` takes whichever form your data already has; there's no separate
loader to pick:

<!-- doc-code: skip — names placeholders to show the API shape; binding them would obscure the lesson -->
```python
laterite.read("examples/sample_site.ags")   # a path
laterite.read(text="GROUP,...\n...")          # an in-memory AGS4 string
laterite.read(data=raw_bytes)                  # raw bytes (an upload, a download)
```

All three return the same object, so the rest of your code doesn't care where
the file came from.

!!! tip
    Typing happens at read time straight from the dictionary, so a group that
    isn't in your file simply isn't a key. Iterate `ags` to see what's present.

Curious _how_ the dtype gets fixed from the AGS TYPE row? See
[how this works → born-typed](../concepts/born-typed.md).

## As a typed graph

`read_typed` reads the whole file as one object graph instead: the PROJ row is
the root, and each group hangs off its parent under a list named for it
(`proj.locas`, a LOCA's `samps`).

```python
--8<-- "python/ex10_read_typed.py:code"
```

```text
--8<-- "python/ex10_read_typed.out"
```

The two reads type cells differently. `read` follows the file's TYPE row. The
typed read follows the **dictionary**: a `LOCA_GL` is a `float` whatever the
TYPE row declares, and a cell whose text does not read as that type is `None`.
A group the dictionary does not know has no dictionary type, so its TYPE row
decides, and it hangs off LOCA.

Pass `with_report=True` for three things: the root, a report of what the
graph leaves out, and the other roots. The report lists, per group, headings
the dictionary does not give it, cells that became `None`, rows merged into
an identical earlier one, and rows whose parent could not be found. A group
the dictionary gives no parent has none to find, so its rows are never in the
report.

The other roots are those parentless groups: LBSG, PREM and STND, each with
its children (an LBSG's `lbsts`). `roots` maps each code to its rows, or to an
empty list. TRAN, UNIT, TYPE, ABBR, DICT and FILE have no parent either, but
they describe the file rather than the project, so they are not in the graph.
A file with no PROJ row raises `NoProjError`.

Node has the same read as `readTyped`, and the Rust crate has it behind its
`typed` feature as `ags4::read_typed`. All three build from one shared tree,
so they agree on every row and every cell.

Next → [Validate in Python](./validate.md)
