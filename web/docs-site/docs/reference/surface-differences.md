# Known differences between surfaces

The surfaces report the same findings, and the three `lat` launchers share their
verbs, flags, exit codes and machine output. See [Cross-surface
parity](../concepts/cross-surface-parity.md) for how that is checked.

A few things still differ. They are listed here, each with an example and what to
do instead.

## At the shell

The three launchers are the native binary, the Python `lat` and the Node `lat`.
See [CLI: one tool, three launchers](../surfaces/cli.md).

### An unknown flag or a missing operand is worded three ways

Every `lat` refuses the command line and exits `5`. Each prints its own message.

Example: `lat validate delivery.ags --bogus`

| Launcher | Message                                        |
| -------- | ---------------------------------------------- |
| Binary   | `error: unexpected argument '--bogus' found`   |
| Python   | `error: unexpected argument '--bogus'`         |
| Node     | ``error: `validate` does not accept --bogus`` |

A missing operand is the same. `lat pack delivery.ags` exits `5` on all three, in
three sets of words.

**Do this instead:** test the exit code, not the text. `5` always means bad
arguments.

A refused flag *value* is not on this list. A value that is not a number, is out
of range, is not one of the modes a flag takes, or is missing or empty gets the
same message from every launcher. So does a flag given twice, and so do two
flags that cannot be used together, such as `--json` with `--ndjson`.

### Two mistakes in one command line

Each `lat` reports one mistake and stops. With two mistakes, it may not be the
same one. The exit code is `5` either way.

Example: `lat merge a.ags b.ags --out m.ags --dict-version 9.9 --on-type-clash bogus`

The binary reports the `--on-type-clash` value. The Python `lat` and the Node `lat`
report the `--dict-version` value.

**Do this instead:** fix the mistake that is reported and run the command again.

### A certificate that is there but cannot be read

`lat validate --index` takes a certificate. When the path exists but cannot be
read, every `lat` prints a note and runs the full check. The exit code is the
file's own. The reason inside the note is the operating system's text, and each
launcher passes it on in its own form.

Example: `lat validate delivery.ags --index certs/`, where `certs/` is a directory.

| Launcher | Reason in the note                              |
| -------- | ----------------------------------------------- |
| Binary   | `Is a directory (os error 21)`                  |
| Python   | `Is a directory`                                |
| Node     | `EISDIR: illegal operation on a directory, read` |

A file you have no permission to read differs in the same way.

**Do this instead:** match on the start of the line, `note: --index not used`. Do
not match on the reason.

A certificate that does not exist reads `not found` on all three.

## In code

### Catching a refusal

Every surface tells its refusals apart, in a different shape. Python and Node
raise an `Ags4Error` subclass you catch by class, such as `NotAgs4Error`, with
the exit code on it: `exit_code` in Python, `exitCode` in Node. The browser has
no classes. It throws a plain `Error` with two fields set on it: `kind`, the
token the Rust crate's `ErrorKind` gives the same failure, and `exitCode`.

Example: reading an empty file raises `NotAgs4Error` in Python and Node, and
throws an `Error` whose `kind` is `not_ags4` in the browser. All three carry
exit code `4`.

**Do this instead:** in the browser, route on `kind`, never on the message. The
exit code is the same on every surface, so code shared between them can route
on that. See [When a call fails](wasm-api.md#when-a-call-fails).

### Several SQL statements in one `sql()` call

Python and Node both run every statement. Python returns the result of the last
one. Node returns the result of the first.

Example: `ags.sql("SELECT 1 AS a; SELECT 2 AS b")` gives `2` in Python and `1` in
Node.

**Do this instead:** send one statement per call. The result is then the same on
both. See [SQL across groups](../cookbook/sql-across-groups.md).

### A row with more fields than its group has headings

Every surface refuses such a row by default, and reads it without the extra
values when asked. `lat` exits `6`, and the Python, Node, browser and Rust crate
errors carry exit code `6`. They differ in how much they refuse.
`lat read` and the Rust crate refuse the whole file. The Python, Node and
browser libraries open the file and refuse only the group that holds the row:
its rows, and any write that includes it.

Example: `delivery.ags` has an extra field in one `LOCA` row.

| Surface               | Reading `PROJ` | Reading `LOCA` |
| --------------------- | -------------- | -------------- |
| `lat read`, Rust crate | refused        | refused        |
| Python, Node, browser | read           | refused        |

The free `to_excel` (Python, from a path to a path) and `toExcel` (Node) refuse
the row in any group, as `lat` does.

`diff` and `merge` in Python, Node and the browser package refuse the row in any
input file, and take the same option. `lat diff`, `lat merge` and the Rust
crate's `diff` and `merge` do not refuse it: they compare and merge the row
without its extra values.

**Do this instead:** repair the row, or pass the option to read it without the
extra values: `--truncate-excess-fields`, Python `truncate_excess_fields=True`,
and `{ truncateExcessFields: true }` in Node and as the browser `read()`'s,
`diff()`'s and `merge()`'s options.

### Converting a file that is not UTF-8 to Excel

`lat excel --encoding` and the browser's `ags4_to_xlsx()` take the file's
encoding. The free `to_excel` (Python) and `toExcel` (Node) do not, so a
`windows-1252` file is refused there as not UTF-8.

**Do this instead:** read the file in its encoding and convert the file you
read: `laterite.read("delivery.ags", encoding="windows-1252").to_excel("out.xlsx")`
in Python, and `read("delivery.ags", { encoding: "windows-1252" }).toExcel("out.xlsx")`
in Node.

### Importing a workbook whose columns are out of order

`laterite.from_excel`, Node's `fromExcel`, the browser's `xlsx_to_ags4()` and
`lat excel` write each group's headings in the order Rule 7 checks: standard
headings in dictionary order, then the ones the DICT sheet declares, in its order.
`laterite.compat.excel_to_AGS4` writes them in the sheet's order, as python-ags4
does, so a sheet with `LOCA_GL` ahead of `LOCA_ID` writes a file that fails Rule 7
there.

**Do this instead:** import with `laterite.from_excel(xlsx, out)` when the file
has to validate, or put the sheet's columns in order before converting it with
the drop-in.

### Replacing one group of a file you read

Python's `Ags4File.with_group` and Node's `Ags4File.withGroup` replace one group
and copy every other group byte for byte. The browser package has no such call
yet, and `lat` has no verb for it. The `laterite` Rust crate has none by design:
the call takes Arrow data, which that crate does not expose, so Rust callers use
`laterite_ags4_emit::with_group` from the `laterite-ags4-emit` crate with its
`arrow` feature.

Example: `ags.with_group("ABBR", abbr)` in Python returns the whole file with
only `ABBR` rewritten.

**Do this instead:** in the browser, rebuild the file with `build_ags4`,
passing every group's own `UNIT` and `TYPE` rows. Every group is then written
afresh, so compare by value, not byte for byte. See
[Edit one group and write the file back](../cookbook/edit-one-group.md).
