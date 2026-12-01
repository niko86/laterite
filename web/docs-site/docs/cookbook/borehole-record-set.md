# Pull one borehole record set

**Available in:** Python · Node · DuckDB · [Browser](../surfaces/browser.md)

Fan out from a `LOCA` location to everything that hangs off it (samples, tests,
the lot) as typed frames keyed by group code. Reach for this when you want a
single borehole's whole story, not one group at a time.

=== "Python"

    First, see *which* groups fan out for the boreholes you picked.
    `.at(code, ids)` returns a query whose `.groups` lists the related group set:

    ```python
    --8<-- "python/ex03_at_fanout_groups.py:code"
    ```

    ```text
    --8<-- "python/ex03_at_fanout_groups.out"
    ```

    `.at("LOCA", ["BH01", "BH02"])` filters on the `LOCA_ID` key column, and
    `q.groups` lists every group in the file that carries it: `LOCA` itself,
    `SAMP` (samples), `LLPL` (Atterberg limits). That way you know what's coming
    before you materialise anything.

    If no group in the file carries the key column, `.at()` raises `ValueError`
    instead of handing back every row. `GEOL` has no `GEOL_ID`, so
    `.at("GEOL", ...)` raises. Where the ID heading is optional or blank (as
    `SAMP_ID` often is), filter on row identity instead.
    `ags.at("SAMP", ids, by="_id")` keeps the `SAMP` rows whose `_id` is in
    `ids`, plus the rows of its direct children (`LLPL`, …) whose `_parent_id`
    is. Read the ids off `ags.table("SAMP", keys=True)`. See
    [content-addressed keys](../concepts/content-addressed-keys.md). Once a
    query filters by `_id`, asking it for a group no filter reaches (`LOCA`,
    or a grandchild) raises rather than returning every row. Passing `None` to
    `.at("SAMP", ...)` warns, because a blank `SAMP_ID` matches no row.

    An ID that is not in the file selects nothing, so `.at()` warns
    (`UserWarning`) and names the values it did not find: the first few, then a
    count of the rest. `ags.at("LOCA", ["BH01", "BH99"])` on a file without
    `BH99` warns about `BH99` and still returns the `BH01` rows. A value counts
    as found when any group carrying the key column has a row with it, so a
    hole missing from `LOCA` but present in `SAMP` does not warn. Found means
    what the filter matches. A value is compared as the key
    column's own type and matches a cell only when the two are equal; nothing
    is rounded. Text matches a text key as written. A number matches a text
    cell written as that number in plain decimal: `12.5` finds `12.50`, `13`
    does not. Text written as a plain decimal number matches a numeric key.
    Text matches a date or time key (`DT`) when it reads as the same date or
    time as the cell, read the way the cell is: `"2024-01-02T00:00"` finds a
    cell written `2024-01-02`, and `"10:30:15"` does not find `10:30`. A
    value that cannot be compared (`"abc"` against a numeric key) matches no
    row and is named with the values not found. Each call in
    a chain is checked against the file, not against what the earlier calls
    kept, and `by="_id"` is checked the same way. Pass `strict=True` to raise
    `ValueError` instead, for a script that must not carry on past a missing
    hole. To make the check, `.at()` reads the key column of the group you
    named, and of the other groups carrying it only while a value is still
    missing.

    Then call `.frames()` to materialise the record set as `{group_code: frame}`:

    ```python
    --8<-- "python/ex04_at_frames.py:code"
    ```

    ```text
    --8<-- "python/ex04_at_frames.out"
    ```

    `frames` is a plain dict of **born-typed** polars frames. Pull one out by its
    4-letter code (`frames["SAMP"]`, not `q["SAMP"]`). Each frame is already typed
    straight from the AGS TYPE row, and each is row-filtered to just the boreholes
    you asked for, so `frames["SAMP"]` here is the four samples taken on `BH01`.

=== "Node"

    ```js
    --8<-- "node/ex04_at_frames.mjs"
    ```

    ```text
    --8<-- "node/ex04_at_frames.out"
    ```

    Same fan-out, same manifest: `at("LOCA", ids)` returns a subset whose
    `.groups` lists the related codes, and `frames()` materialises them as
    `{ group: rows }`: plain JS row objects (or arrow-js `Table`s with
    `{ arrow: true }`), each filtered to the boreholes you asked for. It's `async`
    and rides the same **optional peer** as `sql()` (`npm i @duckdb/node-api`);
    `close()` releases the connection when you're done.

    The key rules match Python. `at()` throws when no group in the file carries
    the key column, and a `null` value warns. `at("SAMP", ids, { by: "_id" })`
    keeps the `SAMP` rows whose `_id` is in `ids`, plus the rows of its direct
    children whose `_parent_id` is. Then `table(code)` rejects for a group no
    filter reaches.

    An ID that is not in the file warns here too, through
    `process.emitWarning`, with the same message naming the values not found.
    `at("LOCA", ids, { strict: true })` throws `Ags4Error` instead. Found
    means what the filter matches, by the same rule as Python. A value is compared as the key
    column's own type and matches a cell only when the two are equal; nothing
    is rounded. Text matches a text key as written. A number matches a text
    cell written as that number in plain decimal: `12.5` finds `12.50`, `13`
    does not. Text written as a plain decimal number matches a numeric key.
    Text matches a date or time key (`DT`) when it reads as the same date or
    time as the cell, read the way the cell is: `"2024-01-02T00:00"` finds a
    cell written `2024-01-02`, and `"10:30:15"` does not find `10:30`. A
    value that cannot be compared (`"abc"` against a numeric key) matches no
    row and is named with the values not found.

=== "DuckDB"

    ```sql
    --8<-- "duckdb/ex04_borehole.sql"
    ```

    DuckDB has no fan-out helper, so you name the related groups and join them
    on the shared KEY yourself. Each group is a `read_ags()` table function and the
    columns are born-typed, so `samp_top` sorts numerically. To pull every
    related group at once, add a `read_ags(...)` and `JOIN` per code, or reach
    for `load_ags(path)` to emit the DDL that materialises them all as
    `ags_<code>` tables first.

When to use it: building a per-location report, exporting one hole's data, or
feeding a downstream model that wants the whole record set at once. Gotcha:
`.at(...)`/`frames()` is a **fan-out, not a join**. Each group stays a separate
frame keyed on its own KEY heading. If you want the groups _joined_ into one wide
result, run SQL across them instead (the DuckDB tab shows the join form).

See also: [SQL across groups](./sql-across-groups.md) ·
[Born-typed](../concepts/born-typed.md)
