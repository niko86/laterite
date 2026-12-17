# Born-typed reads

Every AGS group ships a `TYPE` row (`2DP`, `ID`, `DT`, …) declaring what each
column _is_. laterite reads that row and hands each column the matching polars
dtype, so the frame is typed at the door. No `.cast()`, no `pd.to_numeric`, no
guessing.

```python
--8<-- "python/ex01_read_typed.py:code"
```

```text
--8<-- "python/ex01_read_typed.out"
```

The `2DP` columns (`LOCA_NATE`, `LOCA_GL`) come back as `Float64`; the `ID`
column (`LOCA_ID`) stays `String`. The mapping follows the `TYPE` row: a `DT`
heading like `TRAN_DATE` reads as `Datetime(time_unit='us')` (this file's `LOCA`
carries no `DT` column, so it doesn't appear here).

Two types that hold numbers stay `String`, because a float would lose something
the file says. An `XN` column may carry a token that is not a number (`NP`,
`<5`). A `U` column is always a number, but its written form states its accuracy:
`12.50` and `12.5` are different readings. Each has an opt-in on `read()` for
when you want the number, `xn="numeric"` and `u="numeric"` (`{ xn: "numeric",
u: "numeric" }` in Node and the browser package), and neither changes what is
written back. The file's `TYPE` row decides which columns they reach, and every
surface converts a cell the same way. See [Read XN and U columns as numeric](../cookbook/read-xn-numeric.md).

Reading is not checking. `read()` gives each cell the best typed value it can
and says nothing about a cell that breaks its declaration. A date written
`18/02/2009` under a `yyyy-mm-dd` unit is still read as a date. One whose day
and month could go either way (`03/02/2009`) is read day-first, and a value that
is no date at all reads as null. [`validate()`](../cookbook/validate-a-delivery.md) is what
reports them, under Rule 8.

A cell that held text and reads as null is not lost without trace, though.
`ags.nulled_cells("LOCA")` lists each one in a group with its line, its heading
and its text as written, so you can tell such a cell from one the file left
blank. Node spells it `nulledCells(code)`, and the browser package
`nulled_cells(code)`.

!!! note "Why it matters"
    A born-typed frame means arithmetic, sorting, and joins just work: add a
    depth to a ground level, sort boreholes by easting, join `SAMP` to `LOCA` on
    `LOCA_ID`, with no silent string-vs-number bugs from AGS data arriving as
    text.

← Back to [Read](../learn/read.md)
