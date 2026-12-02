# Merge two deliveries

**Available in:** Python · Node · CLI · [Browser](../surfaces/browser.md)

**When:** two deliveries of _one_ project need to become one file (a phased
site investigation, or a resubmission that revises some boreholes and adds
others) and you want the engine to reconcile them, not a manual copy-paste.

Merging is **KEY-aware**, not a file concatenation. Rows are matched on each
group's dictionary **KEY headings**, so a re-sorted borehole list still merges
onto its prior self. Files merge in **argument order** (a later file wins a KEY
conflict), and the result is a **union**: a row present in only one file is kept
(silence is not deletion). Every surface reports the same audit: the per-row
_revisions_ a later file made, plus any warnings.

A KEY that every delivery declares as a number (`nDP`, `nSF`, `nSCI` or `U`) is
matched by its value, so a sample at `1.5` and the same sample restated at
`1.50` are one row, written in the later delivery's form. Any other KEY, and a
value in a number column that is not a number, must match exactly.

=== "CLI"

    `lat merge <files…> --out <merged.ags>` reconciles two or more deliveries on
    disk. The five `--tran-*` flags (issue, date, producer, recipient, status) stamp
    the merged file's own transmission record (it genuinely *is* a new
    transmission). They go together: pass all five or none.

    ```bash
    --8<-- "cli/merge_deliveries.sh:cmd"
    ```

    ```text
    --8<-- "cli/merge_deliveries.out"
    ```

    The summary names each **revision** (here the second delivery changed
    `PROJ_NAME`, matched on the `PROJ_ID` KEY `LAT-DEMO`) and flags that a revised
    parent (`PROJ`) has child groups worth re-checking. When two files declare a
    column with *different* AGS types, `merge` errors (exit `6`) rather than guess;
    `--on-type-clash` chooses how to settle it (see
    [When the two files disagree on a type](#when-the-two-files-disagree-on-a-type)).

=== "Python"

    `laterite.merge(*sources, …)` takes two or more of anything `read` accepts
    (paths, text, bytes, `Ags4File` handles) and returns a `MergeResult` carrying
    the merged `bytes` plus the `warnings` and per-row `revisions` audit:

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```python
    import laterite

    res = laterite.merge(
        "phase1.ags", "phase2.ags",
        tran=laterite.TranStamp(
            issue="3", date="2024-01-15", producer="Us",
            recipient="Client", status="Merged",
        ),
    )
    for rev in res.revisions:
        print(rev["group"], rev["key"], "changed", rev["changed"])
    res.save("merged.ags")
    ```

    An AGS-type clash between two files raises `MergeConflictError` by default;
    `on_type_clash` chooses how to settle it (see
    [below](#when-the-two-files-disagree-on-a-type)). `res.text` decodes the merged
    bytes, and `res.save(path)` writes them.

=== "Node"

    `merge(sources, opts)` runs the same leaf and returns the same
    `{ bytes, warnings, revisions, text }`:

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```js
    import { merge } from "laterite";

    const res = merge(["phase1.ags", "phase2.ags"], {
      tran: {
        issue: "3", date: "2024-01-15", producer: "Us",
        recipient: "Client", status: "Merged",
      },
    });
    for (const rev of res.revisions) {
      console.log(rev.group, rev.key, "changed", rev.changed);
    }
    ```

    A bare `string` is a **path** in Node, so pass a `Buffer` / `Uint8Array` when a
    delivery only exists in memory. A type clash throws `MergeConflictError`;
    `onTypeClash` chooses how to settle it (see
    [below](#when-the-two-files-disagree-on-a-type)).

## What merge writes as given, and what it changes

**Merge writes every value as the delivery had it.** A value that does not fit
its column's type is not rounded, reformatted or trimmed on the way out: `8.555`
in a `1DP` column, a date written another way than its `UNIT` says, a code with a
space before it. It is written unchanged, and
[validating](validate-a-delivery.md) the merged file reports it under the same
rule that reports it on the delivery. [`fix`](fix-a-dirty-file.md) on the merged
file repairs it and lists what it changed.

Merge changes a value only where you asked it to, and reports each one:

| what you asked for                                    | what changes                                         | where it is reported                         |
| ----------------------------------------------------- | ---------------------------------------------------- | -------------------------------------------- |
| `on_type_clash` set to `promote` or `coerce`          | zeros are added to the values of a clashing column   | `type_promoted` or `type_coerced` warning    |
| `on_type_clash` set to `round`                        | the finer values of a clashing column are rounded    | `type_rounded` warning, with a count         |
| `recode`, or `on_code_case` set to `standard`         | the named `ABBR` codes, wherever they are used       | `abbr_code_case` warning                     |
| a `tran` stamp                                        | one new `TRAN` row replaces the deliveries' own      | the row itself; `TRAN_REM` lists the sources |
| a later delivery restating a row with the same KEY    | the later delivery's values win                      | `revisions`                                  |

The file around the values is written afresh, which is not a change to any of
them: `PROJ` and `TRAN` first, then the other groups by code, columns in
dictionary order with any user-defined ones after them in the order the `DICT`
group lists them, every field in double quotes, every line ending CRLF. A
column only one delivery has is an empty cell in the other delivery's rows.

A `UNIT` or `TYPE` cell every delivery left blank is written blank, not filled
from the dictionary, so validating the merged file reports that column as
validating the deliveries does. Where one delivery declares it and another
leaves it blank, the declared one is written, and the other delivery's values
in that column are then checked against it.

Earlier releases applied `fix`'s safe repairs to the file merge wrote, so a
value could differ from every delivery with nothing reported. `fix` on the merged
file gives that result, with the list.

## When the two files disagree on a type

One delivery types `LOCA_GL` as `2DP`, the next types it `1DP`. Merge will not
guess: by default it **errors** (exit `6` / `MergeConflictError`). You choose how
to settle it.

AGS types sit on three levels: the fixed-form numbers (`nDP`, `nSF`, `nSCI`),
then `U` (any number), then `X` (anything). The choices form a ladder, each
trying harder than the last to keep the column a number:

| clash                                       | `error` | `promote`          | `coerce`                 | `widen` | `round`        |
| ------------------------------------------- | ------- | ------------------ | ------------------------ | ------- | -------------- |
| `2DP` and `1DP`                             | stops   | `2DP`, zeros added | `2DP`, zeros added       | `U`     | `1DP`, rounded |
| `2DP` and `3SF` or `2SCI`                   | stops   | stops              | stops                    | `U`     | stops          |
| `2DP` and `U`                               | stops   | stops              | stops                    | `U`     | stops          |
| `2DP` and `X`, every value a number         | stops   | stops              | `2DP`, zeros added       | `X`     | stops          |
| `2DP` and `X`, some values text             | stops   | stops              | `2DP`, text kept, warned | `X`     | stops          |
| a number type and any other (`DT`, `ID`, …) | stops   | stops              | stops                    | `X`     | stops          |

- `error` is the default.
- `promote` takes the **greatest** `nDP` precision and adds zeros to the coarser
  values: `10.00` becomes `10.00000` under `5DP`.
- `coerce` does the same, and a column one file declared `X` joins the typed
  column.
- `widen` always finishes. It goes up only as far as it must (`U` when every
  file declares a number type, `X` otherwise) and rewrites no value.
- `round` takes the **coarsest** `nDP` precision and rounds the finer values.

`promote`, `coerce` and `round` have no fallback. When one of them cannot settle
a column, merge stops (exit `6` / `MergeConflictError`), names every column it
could not settle in one message, and writes nothing. A column is never turned to
text unless you asked for `widen`.

=== "CLI"

    <!-- doc-code: skip — illustrative `lat` usage over placeholder paths; the CLI examples that ARE executed live in examples/cli/ (#513) -->
    ```bash
    lat merge phase1.ags phase2.ags --out merged.ags --on-type-clash promote
    ```

=== "Python"

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```python
    res = laterite.merge("phase1.ags", "phase2.ags", on_type_clash="promote")
    ```

=== "Node"

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```js
    const res = merge(["phase1.ags", "phase2.ags"], { onTypeClash: "promote" });
    ```

**`promote` never rounds and never demotes.** It only ever _appends zeros_, so no
digit you wrote is ever changed. That also makes the result independent of
argument order (unlike a KEY conflict, where the later file deliberately wins). A
value it cannot pad losslessly is kept verbatim and warned about, never rounded,
and validating the merged file reports it under Rule 8.

**It is deliberately limited to `nDP`.** Significant figures (`3SF`) and scientific
notation (`2SCI`) are never padded, because decimal places are a formatting
convention but significant figures are a claim about _measured_ precision:
padding `3SF` to `5SF` would assert two digits the instrument never resolved.

**`coerce` pads, and keeps what it cannot pad.** Say one file types a depth `2DP`
and holds `12.50`, and another types it `X` and holds `8.5` and `about 9`. The
merged column is `2DP` with `12.50`, `8.50` and `about 9`. The text value is kept
exactly as written, one warning for the column says how many such values there
are, and validating the merged file reports it under Rule 8. Read as a table, the
column is a number with an empty cell where the text was. A number with more
decimal places than the column is kept the same way: `8.555` stays `8.555` under
`2DP`, counted in the same warning and reported under Rule 8. When the typed files
cannot be joined by `promote` (`2DP` and `3SF` beside an `X`), `coerce` stops.

**`widen` adds the `TYPE` row it needs.** A column widened to `U` may use a type
neither file declared, so merge adds a `U` row to the `TYPE` group when the file
has none, and the merged file has no Rule 17 finding.

**`round` loses digits, and says how many.** It rounds half away from zero, on the
digits as written: `12.55` becomes `12.6` and `-12.55` becomes `-12.6`. A file
already at the coarsest precision is not rounded by this choice: a value in it
that does not fit (text, or a number with more decimal places) is written as
given and reported by Rule 8 on the merged file, like any value outside a clash.
Its warning counts the
values that lost a non-zero digit (`12.50` to `12.5` drops only a zero and is not
counted). `round` refuses a KEY heading, because a rounded KEY identifies a
different row, and it refuses any clash that is not all `nDP`. No other choice
ever rounds.

**Every settled clash is reported.** The result's `warnings` carry one note per
heading, and its `kind` says what became of the column:

| kind                 | when                                                             | the merged column  |
| -------------------- | ---------------------------------------------------------------- | ------------------ |
| `type_promoted`      | every clashing type is `nDP`, under `promote` or `coerce`        | the greatest `nDP` |
| `type_coerced`       | a column declared `X` joined the typed one, under `coerce`       | the typed column's |
| `type_widened_to_u`  | every clashing type is a number type, under `widen`              | `U`                |
| `type_widened`       | two or more different types other than `X`, not all number types | `X`                |
| `type_absorbed_by_x` | one type other than `X`, and another file declares `X`           | `X`                |
| `type_rounded`       | every clashing type is `nDP`, under `round`                      | the coarsest `nDP` |

A value a rewrite could not apply to is counted in a second warning for the
column: `promote_value_kept_verbatim`, `coerce_value_kept_verbatim` or
`round_value_kept_verbatim`. Each such value is written to the merged file exactly
as it was, like every value outside a clash. The warning is there because the
column was settled around it: the other values were padded or rounded and this
one was not.

Rounding is not a row revision. In a rounded column a revision means a later file
changed the rounded value; the rounding itself is reported by `type_rounded`.

!!! tip "Why promote matters downstream"

    `_content_hash` fingerprints a row's *values*, canonicalised through the declared
    type, so `10.00` hashes as a **number** under `2DP` but as a **string** under
    `U` or `X`. A `widen`ed column therefore stops matching its own typed source,
    while a `promote`d or `coerce`d one still dedups against it. A `round`ed value
    that lost a digit is a different number, so it no longer matches either.

!!! warning "A conflicting UNIT always stops the merge"

    `TYPE` has a universal absorber (`X`); `UNIT` has none. There is no supertype of
    metres and millimetres, and merge will never *convert*, so if two files declare
    different UNITs for one heading, merge refuses whichever choice you made.
    Reconcile the `UNIT` row at source.

## Write the rows in KEY order

Merged rows are written in the order they were first seen: every row of the
first delivery, then the rows only the second delivery has, and so on. A
borehole the later delivery adds therefore lands after the earlier delivery's
last row, wherever its ID would sort. `row_order` chooses the order instead.

| mode                | what order the merged rows are written in                                                                                                                                                      |
| ------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `input` _(default)_ | first-seen order across the deliveries                                                                                                                                                         |
| `key`               | each group sorted by its KEY headings: numeric columns by value, the rest in natural order (`BH2` before `BH10`), blanks last. `TRAN`, `TYPE`, `UNIT`, `ABBR` and `DICT` stay as given         |

Sorting happens after the deliveries are reconciled, so it never changes which
row wins, and the revisions and warnings are the same in both modes.

=== "CLI"

    Here the second delivery adds a borehole, `BH03A`, beside `BH03`. In input
    order it would be written after `BH14`; `--row-order key` puts it where its
    ID sorts:

    ```bash
    --8<-- "cli/merge_row_order.sh:cmd"
    ```

    ```text
    --8<-- "cli/merge_row_order.out"
    ```

=== "Python"

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```python
    res = laterite.merge("phase1.ags", "phase2.ags", row_order="key")
    ```

=== "Node"

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```js
    const res = merge(["phase1.ags", "phase2.ags"], { rowOrder: "key" });
    ```

## Prune DICT rows that restate the standard

Some exporters write a `DICT` row for every heading in the file, standard
headings included. Merge unions the deliveries' `DICT` groups like any other
group, so those rows pile up. `dict_rows` decides what to keep.

| mode               | what happens to the merged `DICT`                                                                                                                                                                                                                                                           |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `keep` _(default)_ | the unioned rows are written as reconciled                                                                                                                                                                                                                                                 |
| `prune`            | every row that restates a group or heading the edition's standard dictionary already defines is dropped, and so is every row defining a group or heading the merged file does not contain. `DICT` is written after the other groups, and left out when no row remains |

Pruning never adds a finding.

=== "CLI"

    Here the second delivery carries a `DICT` group whose one row restates
    `LOCA_GL`, a standard heading. With `--dict-rows prune` nothing of it
    survives, so the merged file's group list has no `DICT`:

    ```bash
    --8<-- "cli/merge_dict_rows.sh:cmd"
    ```

    ```text
    --8<-- "cli/merge_dict_rows.out"
    ```

=== "Python"

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```python
    res = laterite.merge("phase1.ags", "phase2.ags", dict_rows="prune")
    ```

=== "Node"

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```js
    const res = merge(["phase1.ags", "phase2.ags"], { dictRows: "prune" });
    ```

## Settle a code's letter case

`ABBR` codes are matched exactly, so `CP` and `cp` under one heading are two
codes to the validator, while many importers key the list ignoring case and
reject the pair as a duplicate. When two deliveries spell one code in different
letter case, merge warns in every mode (`abbr_code_case`), and `on_code_case`
decides whether it also settles the spelling.

| mode               | what the merged file does with the set                                                                                                                                                                                                                      |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `keep` _(default)_ | every spelling is left as written                                                                                                                                                                                                                          |
| `standard`         | the set is rewritten to the edition's standard code when exactly one standard code matches it ignoring case, in the `ABBR` rows and in every `PA` cell under that heading. A set with no standard match, or with several, is left as written |

The rewrite happens before the deliveries are reconciled, so a settled case
difference is not a revision. A rewrite that would give two rows the same KEY is
refused (exit `6` / `MergeConflictError`), a number KEY compared by its value as
above, so `1.5` and `1.50` are the same KEY here too.

=== "CLI"

    Here the second delivery writes `BH01`'s `LOCA_TYPE`, and the `ABBR` row
    defining it, as `cp` where the first delivery and the standard list say
    `CP`. `--on-code-case standard` rewrites both, so the `ABBR` list carries
    one row and `BH01` is not reported as revised:

    ```bash
    --8<-- "cli/merge_on_code_case.sh:cmd"
    ```

    ```text
    --8<-- "cli/merge_on_code_case.out"
    ```

=== "Python"

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```python
    res = laterite.merge("phase1.ags", "phase2.ags", on_code_case="standard")
    ```

=== "Node"

    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```js
    const res = merge(["phase1.ags", "phase2.ags"], { onCodeCase: "standard" });
    ```

## Rename a code

When a delivery uses its own code for something the standard list already
names (`SA` for a cable-percussion borehole the other delivery codes `CP`), the
two are different codes to merge: the later delivery's value wins each row it
appears in, and the `ABBR` list carries both. `recode` names the rewrite
outright, as `{heading: {from_code: to_code}}`. There is no default; without a
mapping nothing is renamed.

A mapping applies to the `ABBR` rows and to every `PA` cell under that heading.
It runs before the deliveries are reconciled, so a renamed code is not a
revision, and before `on_code_case`, so it wins for the codes it names. A
heading no delivery types `PA`, or a code no delivery uses under it, is refused
(exit `5` / `BadDictError`). So is a rewrite that would give two rows the same
KEY (exit `6` / `MergeConflictError`): renaming a `SAMP_TYPE` code, which is
part of `SAMP`'s KEY, can make one delivery's sample match the other's, and
merge refuses rather than lose a row.

=== "CLI"

    `--recode` takes a JSON file. Here the second delivery codes its
    cable-percussion boreholes `SA`; the mapping sends `SA` to `CP`, and the
    `ABBR` list before and after shows the rename:

    ```bash
    --8<-- "cli/merge_recode.sh:cmd"
    ```

    ```text
    --8<-- "cli/merge_recode.out"
    ```

=== "Python"

    <!-- doc-snippet: skip — both inputs are seeded from one fixture that never uses `SA`, so the mapping is refused -->
    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```python
    res = laterite.merge(
        "phase1.ags", "phase2.ags", recode={"LOCA_TYPE": {"SA": "CP"}},
    )
    ```

=== "Node"

    <!-- doc-snippet: skip — both inputs are seeded from one fixture that never uses `SA`, so the mapping is refused -->
    <!-- doc-code: skip — needs two separate deliveries, which the docs describe rather than ship; merging the fixture with itself would assert nothing -->
    ```js
    const res = merge(["phase1.ags", "phase2.ags"], {
      recode: { LOCA_TYPE: { SA: "CP" } },
    });
    ```

The accepted values of every mode above are the ones `lat merge --help` prints
(see the [CLI reference](../reference/cli.md)); an unknown value is refused
before any work, with a message listing them.

**One caveat everywhere:** identity is KEY-based, so _correcting_ a KEY value
(a `LOCA_ID` typo `BH1` → `BH01`) reads as a different row, not an edit; both
persist. Fix KEY typos in the source before merging.

See also: [Diff two revisions](./diff-revisions.md) ·
[Born typed](../concepts/born-typed.md)
