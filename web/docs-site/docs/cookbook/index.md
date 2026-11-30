# Cookbook

Task-indexed recipes. Each opens with a runnable block you can lift straight into your code. That
block is the _exact_ file the CI gate executes, so its output is real. Shorter snippets **after** it
continue from where it left off rather than standing alone, so lift the opening block with them. New
here? the [Learn path](../learn/index.md) walks the same ground in order; this page is for
_"how do I…?"_.

## Reading & typing

- [**Get one group as a typed frame**](get-typed-frame.md): `read(...)["LOCA"]`, born-typed.
- [**Read a group at the shell**](read-a-group.md): `lat read` → table, CSV or JSON, no import.
- [**Read XN and U columns as numeric**](read-xn-numeric.md): opt-in `xn="numeric"` for the AGS numeric-or-text type, and `u="numeric"` for `U`.
- [**Explore the registry & KEY chain**](explore-registry.md): `child_groups` / `inherited_key_names`.

## Validating

- [**Validate a delivery**](validate-a-delivery.md): in Python and on the `lat` CLI (+ exit codes).
- [**List the rules / report the edition**](list-rules.md): `list_rules()` and `dict_for()`.

## Querying

- [**Filter & select one group**](filter-select.md): the lazy `.query().filter().select()` builder.
- [**SQL across groups**](sql-across-groups.md): `.sql(...)` joins on the shared keys.
- [**Pull one borehole's record set**](borehole-record-set.md): `.at(...)` fan-out → `.frames()`.
- [**Splice your own step (`.pipe`)**](pipe.md): drop a function into the chain.

## Producing AGS4

- [**Build from frames**](build-from-frames.md): `build_ags4({code: frame})`.
- [**Build from a typed graph**](build-from-typed-graph.md): `build_ags4(PROJ(...))`.

## Repairing & comparing

- [**Fix a dirty file**](fix-a-dirty-file.md): `.fix()` → a new, repaired handle.
- [**Edit one group and write the file back**](edit-one-group.md): one polars edit, then `build_ags4(..., units=, types=)`.
- [**Diff two revisions**](diff-revisions.md): KEY-aware, type-aware.
- [**Merge two deliveries**](merge-deliveries.md): reconcile a phased or revised project into one file.
- [**Certify a clean file**](certify.md): mint an `.ags.idx` and skip re-validation.

## Sharing & migrating

- [**Pack / encrypt for transport**](transport.md): zstd + optional age encryption.
- [**Excel ↔ AGS4**](excel.md): round-trip through a spreadsheet, one sheet per group.
- [**Drop-in for python-ags4**](compat.md): `from laterite import compat as AGS4`.

!!! tip
    Want to see the whole fluent API assembled from these parts? The [Chaining showcase](../chaining/index.md)
    climbs a power ladder from a one-line `read().validate()` to raw SQL, your own functions, and the
    certify fast-path.
