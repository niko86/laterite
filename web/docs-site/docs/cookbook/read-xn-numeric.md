# Read XN and U columns as numeric

**Available in:** Python (the `xn=` and `u=` knobs are frame-materialisation
options; on other surfaces `XN` and `U` columns read as text and cast in SQL)

AGS `XN` headings are _numeric-or-text_ on disk; laterite reads them as
`String` by default. Pass `xn="numeric"` to coerce them to `Float64` at the door.

```python
--8<-- "python/ex13_registry_xn.py:code"
```

```text
--8<-- "python/ex13_registry_xn.out"
```

`XN` is the AGS type for a column that _usually_ holds a number but is allowed to
carry a non-numeric token (e.g. a free-text remark or a `<` censored value), so
the safe default is to keep it as text: nothing is lost or silently dropped. The
`xn="numeric"` opt-in says "I want these as real numbers": here `LLPL_PL` (plastic
limit) comes back as `Float64` instead of `String`, so it sorts and averages
without a per-column `.cast()`.

Coercion is whole-column, and it is lossy. If an `XN` column in your file carries
a genuine non-numeric token (`NP`, `<5`), `xn="numeric"` turns that cell into a
null, with no error or warning, so the qualifier is gone. Keep the default
`String` read for files where those tokens matter.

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
does not list. It applies across the whole handle: `ags[code]`, `.sql()`,
`.query()`, `.at()`, `.to_duckdb()` and the handle `.fix()` returns.

A valid `U` cell is always a number, so unlike `XN` this loses no qualifier. A
cell that does not parse becomes a null, with no error or warning, and
[validation](validate-a-delivery.md) already reports that cell under Rule 8.

Validation also reports `nan`, `inf` and `infinity` in a `U` column, because a
valid value is a finite number. Those cells do parse, so the cast gives a float
NaN or infinity for them and not a null. Validate the file first if that
matters to what you compute.

`u` and `xn` are separate options. Set either, both or neither.

Neither changes what is written. `save()`, `.text` and `.bytes` give each cell as
the file had it, so a file read with `u="numeric"` writes `12.50` back as
`12.50`.

The same example also queries the **registry**: `child_groups("LOCA")` and
`inherited_key_names("SAMP")` walk the in-memory AGS group graph. That surface is
covered in its own recipe.

See also: [Explore the registry](./explore-registry.md) · [Born-typed reads](../concepts/born-typed.md)
