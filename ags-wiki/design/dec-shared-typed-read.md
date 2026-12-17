---
type: decision
title: "One typed read in core, cast by the dictionary, that every surface builds its classes from"
status: accepted
tags: [design, decision]
decided: 2026-12-11
supersedes: []
from_gap: []
related: [design/_README, tools/laterite-ags4-core, tools/laterite-ags4-types, tools/laterite-crate, tools/laterite-node, tools/laterite-py, design/dec-register-of-differences, concepts/modality-register]
sources: []
---

# One typed read in core, cast by the dictionary, that every surface builds its classes from

## Context

Python's `read_typed` turns a file into the standard's parent/child graph: the
PROJ row as the root, each group under its parent through the KEY headings the
two share. Until #1443 the whole of it, linkage included, was written in
Python, in `repo:packages/laterite/python/laterite/ags4.py`. Node had the 174
generated classes but nothing to fill them from a file, and the Rust crate had
neither. A port per surface would have been three copies of the linkage, the
part most likely to drift and the hardest to see drift in.

The field types were already four copies. The `#[pyclass]` codegen, the `.pyi`
generator and the Node generator each kept a hand table, and all three typed
`RL` as a number after `canonical_type` in the types leaf had made it text, so
a typed read of any file with a record link raised (#1443, ruling D6).

## Options considered

1. **A port per surface.** Each surface reads the file and links rows itself.
   Three linkages, and xcheck the only thing holding them together.
2. **Classes built in Rust for every host.** One code path, but each host's
   classes are its own idiom (PyO3 classes, TS classes, Rust structs), and a
   Rust door that builds a host's objects is that host's binding code anyway.
3. **A host-neutral tree in core** (chosen): core returns, per group, typed rows
   each carrying its parent's index; each surface turns that into its own
   classes. The linkage exists once.

## Decision

`repo:rust-packages/laterite-ags4-core/src/typed_read.rs` builds the tree. Its
contract is Python's behaviour before the port, unchanged:

- Cells are cast by the heading's **dictionary** type, not the file's TYPE
  row. `read` follows the TYPE row; the docs say so.
- A HEADING row that names a heading twice refuses the whole file; a DATA row
  wider than its headings refuses it unless truncation is asked for.
- Rows identical, as written, in every heading the group types are one row,
  the first.
- A row whose parent cannot be found stays in the tree with no parent and out
  of every surface's class graph.
- A group the dictionary does not know is typed by the file's TYPE row and
  hangs off LOCA.
- No PROJ row is the `no_proj` refusal, exit code 6. Python raises
  `NoProjError`, an `Ags4Error` that is also the `RuntimeError` it raised
  before.

New with the tree is the **drop report**: per group, the file headings the
dictionary does not give it, the cells that became null, the merged rows and
the orphans, each by file line. An orphan is a row whose declared parent
cannot be found, so a group the dictionary gives no parent has none; a second
PROJ row is still one.

Since #1458 `read` lists its nulled cells too, through each surface's
`nulled_cells(code)` (`nulledCells` in Node). The meaning is the same, a cell
that held text and became null. The cast is `read`'s, by the file's TYPE row,
so for one file the two reads can list different cells. `read`'s answer is
`ReadTyping::nulled_cells`, in `repo:rust-packages/laterite-ags4-types/src/lib.rs`.

The graph has **more than one root**. Beside PROJ, every group the dictionary
gives no parent is a root with its children (LBST under LBSG): today LBSG,
PREM and STND, from `root_codes` in
`repo:rust-packages/laterite-ags4-core/src/typed_read.rs`. TRAN, UNIT, TYPE,
ABBR, DICT and FILE have no parent either, but they describe the file, not the
project, and stay out of the graph. The dictionary cannot tell those two kinds
apart, so a short fixed list in core does, the one place every surface reads.

The surfaces: Python's `read_typed` (`with_report=True` gives
`TypedRead(root, report, roots)`), Node's `readTyped` (`{ withReport: true }`
gives `{ root, report, roots }`; a custom group is an `AgsGroup`), and the
Rust crate's `ags4::read_typed` behind the default-off `typed` feature
(`TypedRead`, with `.root()`, `.report()` and `.roots()`; a custom group is a
`CustomRow` under `Loca::custom`). The plain read returns the PROJ root alone
on every surface. Rust's `Roots` names its fields, so a test holds them to
`root_codes`. Classes carry no parent links, and each surface keeps
its own field-name casing.

The field types are one table, `field_type` in
`repo:rust-packages/laterite-ags4-types/src/lib.rs`, beside `canonical_type`.
All four generators read it: the Python binding's and the Rust crate's build
scripts directly, `tools/generate_pyi.py` and the Node generator through each
binding's `field_type`. `repo:packages/laterite/tests/test_field_type_table.py`
holds every generator's output to it, heading by heading.

The `read_typed` xcheck op runs on `rust-leaf`, `python`, `node` and
`rust-facade`. Each leg writes its own classes, not the tree, as one plain JSON
shape (`repo:rust-packages/laterite-ags4-xcheck/src/xcheck_shared.rs`), so a
surface that builds its graph wrongly from a right tree still fails.

## Why

The linkage is the part a reader cannot check by looking at one row, and it is
where a port would go wrong quietly. With one copy, xcheck compares how each
surface turns the tree into classes, which is short and local. Moving it to
Rust also made Python's read faster, measured A/B/A with the old Python
linkage on the same wheel.

Casting by the dictionary keeps a class field one type whatever the file says,
which is what a typed class promises; a file whose TYPE row disagrees is the
validator's business (O-59), and the report says which cells did not read.

## Consequences

- A change to linkage, merging or casting is one edit in core and shows on
  every surface at once; xcheck's `read_typed` cases are where it shows.
- A dictionary edit regenerates the classes on four surfaces from one table;
  a generator that stops asking it fails the field-type test.
- Building an AGS file from the Rust structs stays out of scope: Rust builds
  from `GroupData`.
- A custom group shares no KEY with LOCA, so every row of it hangs off the
  first LOCA, as Python's read always did.
- Orphans and roots follow the owner's rulings on #1443. A dictionary edit
  that adds a parentless group makes it a root on every surface, unless it
  joins the file-metadata list; Rust's `Roots` then needs a field, which its
  test asks for.

## Related

[[laterite-ags4-core]] · [[laterite-ags4-types]] · [[laterite-crate]] ·
[[laterite-node]] · [[laterite-py]] · [[dec-register-of-differences]] ·
[[modality-register]] ·
repo: `repo:rust-packages/laterite-ags4-core/src/typed_read.rs`,
`repo:packages/laterite/python/laterite/ags4.py`,
`repo:rust-packages/laterite-node/ts/typed-read.ts`,
`repo:rust-packages/laterite/src/ags4/typed.rs`,
`repo:rust-packages/laterite/build.rs`,
`repo:rust-packages/laterite-ags4-xcheck/cases/typed.json`
