# Query across groups

A single AGS file is a graph: a `LOCA` borehole owns its `SAMP` samples, which
own their test results. `laterite` gives you four ways to walk that graph,
from a one-line fan-out to raw SQL. Python and Node share one query builder:
the same calls, matching the same rows and warning in the same words, each
spelt in its own language.

## Fan out to a borehole's group set

```python
--8<-- "python/ex03_at_fanout_groups.py:code"
```

```text
--8<-- "python/ex03_at_fanout_groups.out"
```

`ags.at("LOCA", ["BH01", "BH02"])` follows the dictionary's parent/child links
and returns a query scoped to just those boreholes. `.groups` tells you which
group codes came along for the ride: here, the locations plus the samples and
plasticity tests that hang off them.

## Materialise the record set as frames

=== "Python"

    ```python
    --8<-- "python/ex04_at_frames.py:code"
    ```

    ```text
    --8<-- "python/ex04_at_frames.out"
    ```

=== "Node"

    ```js
    --8<-- "node/ex04_at_frames.mjs"
    ```

    ```text
    --8<-- "node/ex04_at_frames.out"
    ```

`.frames()` turns that scoped query into a plain `dict` of born-typed polars
frames, keyed by group code. Pull one out with `frames["SAMP"]` (the dict, not
the query, is what you subscript) and you have BH01's four samples ready to work
with. Already typed, no casting.

## Build a query lazily

=== "Python"

    ```python
    --8<-- "python/ex05_query_builder.py:code"
    ```

    ```text
    --8<-- "python/ex05_query_builder.out"
    ```

=== "Node"

    ```js
    --8<-- "node/ex05_query.mjs"
    ```

    ```text
    --8<-- "node/ex05_query.out"
    ```

`.query(sql)` returns a lazy `AgsQuery`. Chain `.filter(...)` and `.select(...)`
to refine it. Each call hands back a new `AgsQuery`, and **nothing runs** until
a terminal is called. Python has four: `.frame()` (the handle's default
backend), `.to_polars()`, `.to_pandas()`, and `.relation()` (the raw
`DuckDBPyRelation`, still lazy). Node has one, `frame()`, which gives row
objects, or an Arrow `Table` with `frame({ arrow: true })`. Because the type IS
the AGS type, `LOCA_GL > 28` compares numbers, not strings. On both, `pipe(fn,
...)` slots your own step into a chain, and `register(name, data)` loads your
own data into the engine to join against the groups.

## Drop to SQL for a cross-group join

```python
--8<-- "python/ex06_sql_join.py:code"
```

```text
--8<-- "python/ex06_sql_join.out"
```

When you need a real join, `.sql(...)` exposes every group as a DuckDB table by
its code, so `SAMP s JOIN LOCA l USING (LOCA_ID)` just works. It returns a
`DuckDBPyRelation` (a terminal); call `.pl()`, `.df()`, or `.arrow()` to land it
as polars, pandas, or Arrow. Those three are DuckDB's, and they bring DuckDB's
dependencies: `.pl()` and `.arrow()` need `laterite[pyarrow]`, `.df()` needs
`laterite[compat]` (see [Dependency shape](../concepts/dependency-shape.md)).

!!! tip
    `.query()` is the guard-railed builder for single-group work; `.sql()` is
    the escape hatch for anything DuckDB can express. Both share the same engine.

Next → [Produce AGS4](./produce.md)
