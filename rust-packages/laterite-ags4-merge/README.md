# laterite-ags4-merge

Reconcile **N deliveries** of one project into a single AGS4 file.

```rust
use laterite_ags4_merge::{merge_parsed, MergeOpts};
use laterite_ags4_parse::parse_str;

const AGS4: &str = concat!(
    "\"GROUP\",\"PROJ\"\r\n",
    "\"HEADING\",\"PROJ_ID\"\r\n",
    "\"UNIT\",\"\"\r\n",
    "\"TYPE\",\"ID\"\r\n",
    "\"DATA\",\"P1\"\r\n",
);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a = parse_str(AGS4).expect("valid AGS4");
    let b = parse_str(AGS4).expect("valid AGS4");

    let merged = merge_parsed(&[a, b], &MergeOpts::default())?;
    println!("{} revision(s)", merged.revisions.len());
    Ok(())
}
```

<!-- BEGIN GENERATED: availability — DO NOT EDIT BY HAND. Regenerate: uv run --no-project python tools/gen_crate_graph.py -->
> **Engine crate, not a door.** `laterite-ags4-merge` is machinery inside the laterite
> toolchain, reshaped whenever the toolchain needs it. The Rust door is
> [`laterite`](https://crates.io/crates/laterite); depend on this one directly
> only if that suits you, and expect it to move.

## Install it

```bash
cargo add laterite-ags4-merge
```

This crate versions independently of the engine.
<!-- END GENERATED: availability -->

## Why this is a crate

Real geotechnical delivery is incremental: each file carries only what was
captured that round, and someone eventually has to fold a season of them into one
document. Doing that correctly turns on three decisions that are easy to get
quietly wrong, which is why they are made once here rather than in every caller.

**Union, never intersection.** A row or group missing from a later file is
*silence*, not a deletion — the producer expressed no opinion this round. Merge
only ever adds. There is deliberately no delete-or-supersede primitive, so a
corrected KEY value arrives as a new row; that is a documented limit of KEY-based
identity rather than a case handled silently and wrongly.

**Argument order is authority.** When two files carry the same KEY with different
content, the later argument wins. `TRAN_DATE` only cross-checks: if it
contradicts that ordering the result carries a warning, never an error, because
it is file-level and blind to a per-row regression — orderable enough to notice a
contradiction, not enough to settle one.

**Type disagreement is settled by a ladder, with no hidden fallback.** A heading
two files typed differently is settled by `TypeClashMode`. `Error` refuses, and
is the default. `Promote` keeps an all-`nDP` clash numeric at the greatest
precision present, appending zeros to a decimal — string-only, never through
`f64`, never rounding. `Coerce` does the same and lets a column one file declared
`X` join the typed one. `Widen` always finishes and rewrites no value: `U` when
every type is a number type, `X` otherwise. `Round` takes the coarsest `nDP`
precision and rounds half away from zero, on the decimal text. `Promote`,
`Coerce` and `Round` stop with one error naming every column they will not
settle; none of them turns a column to text.

**Every other value is written as its input had it.** Merge changes a value only
where the caller asked (the pad or round above, a code rewrite) and says so in a
warning. A value that does not fit its column's TYPE is written unchanged, and
the rule that covers it reports it on the merged file as it would on the input;
the validator's `fix` on the merged file is the repair. `MergeOpts::emit_mode`
is `Report` by default for that reason. Setting it to `AutoFix` applies the
validator's safe repairs in the same call.

Which headings identify a row comes from the same keychain definition
`laterite-ags4-diff` consumes, so it is defined once for the whole toolchain.
A KEY that every input declares a number type (`nDP`, `nSF`, `nSCI`, `U`) is
matched by its exact value, so `1.5` and `1.50` are one row and the later
file's form is written; any other KEY is matched as text.

Part of the [laterite](https://github.com/niko86/laterite) AGS4 toolchain.

## Licence

MIT.
