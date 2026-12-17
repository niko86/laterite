# Read XN and U columns as numeric

**Available in:** Python · Node · [Browser](../surfaces/browser.md)

AGS `XN` headings are _numeric-or-text_ on disk; laterite reads them as
`String` by default. Pass `xn="numeric"` to coerce them to `Float64` at the door.

=== "Python"

    ```python
    --8<-- "python/ex13_registry_xn.py:code"
    ```

    ```text
    --8<-- "python/ex13_registry_xn.out"
    ```

=== "Node"

    ```js
    --8<-- "node/ex25_read_xn_u_numeric.mjs"
    ```

    ```text
    --8<-- "node/ex25_read_xn_u_numeric.out"
    ```

In Node the options are `read(source, { xn: "numeric", u: "numeric" })`. In the
browser package they are `read(data, null, { xn: "numeric", u: "numeric" })`,
and both `rows_json()` and `arrow_ipc()` honour them (see the
[browser API](../reference/wasm-api.md)). Every surface uses the same
conversion, so a cell reads as the same number, or the same null, on each.

`XN` is the AGS type for a column that _usually_ holds a number but is allowed to
carry a non-numeric token (e.g. a free-text remark or a `<` censored value), so
the safe default is to keep it as text: nothing is lost or silently dropped. The
`xn="numeric"` opt-in says "I want these as real numbers": here `LLPL_PL` (plastic
limit) comes back as `Float64` instead of `String`, so it sorts and averages
without a per-column `.cast()`.

Coercion is whole-column, and it is lossy. If an `XN` column in your file carries
a genuine non-numeric token (`NP`, `<5`), `xn="numeric"` turns that cell into a
null, with no error or warning, so the qualifier is gone from the column.
`ags.nulled_cells(code)` lists each such cell with its line and its text, and
the default `String` read keeps the tokens in the column.

`nan` and `inf` count as text here too, and read as a null.

The file's own `TYPE` row decides which columns convert. A column converts when
its `TYPE` cell is `XN`; the dictionary is not consulted, so a heading the
dictionary types `XN` but the file declares `X` stays text, and a blank `TYPE`
cell reads as text.

## U columns: `u="numeric"`

`U` is the AGS type for a value with a variable format: always a number, but
written to whatever accuracy the measurement had. laterite reads it as `String`
by default too, for a related reason. The written form is part of the data.
`12.50` and `12.5` say different things about how well the depth is known, and a
float holds one value for both.

Pass `u="numeric"` when you want the number:

```python
--8<-- "python/ex25_read_u_numeric.py:code"
```

```text
--8<-- "python/ex25_read_u_numeric.out"
```

The option casts every column the file's own `TYPE` row declares `U`, so it
reaches a heading the dictionary types differently and a group the dictionary
does not list. `xn` reaches columns the same way. In Python it applies across
the whole handle: `ags[code]`, `.sql()`, `.query()`, `.at()`, `.to_duckdb()`
and the handle `.fix()` returns. `.arrow()` is the exception: it is the table
`build_ags4` writes from, so it keeps the text.

A valid `U` cell is always a number, so unlike `XN` this loses no qualifier. A
cell that does not parse becomes a null, with no error or warning.
`ags.nulled_cells(code)` lists it with its line and its text, and
[validation](validate-a-delivery.md) reports it under Rule 8.

That includes `nan`, `inf`, `infinity` and a number too large to hold, such as
`1e999`. A valid `U` value is a finite number, so each of those reads as a null
too.

`u` and `xn` are separate options. Set either, both or neither.

Neither changes what is written. `save()`, `.text` and `.bytes` give each cell as
the file had it, so a file read with `u="numeric"` writes `12.50` back as
`12.50`.

The same example also queries the **registry**: `child_groups("LOCA")` and
`inherited_key_names("SAMP")` walk the in-memory AGS group graph. That surface is
covered in its own recipe.

See also: [Explore the registry](./explore-registry.md) · [Born-typed reads](../concepts/born-typed.md)
