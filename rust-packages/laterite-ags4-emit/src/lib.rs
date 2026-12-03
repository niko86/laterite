//! `laterite-ags4-emit` — produce valid AGS4 plaintext from typed/string data.
//!
//! One shared, host-agnostic orchestrator ([`emit_ags4`]) over two thin
//! frontends (the native PyO3 binding and the browser wasm binding). The
//! byte-level [`write_ags4`] writer lives here too (moved out of
//! `laterite-ags4-core` so the wasm host can reach it without the wasm-hostile
//! `laterite-ags4-core` deps).
//!

#[cfg(feature = "arrow")]
mod arrow_in;
// The Rule 15/17 catalog-collection rule, shared with forge's whole-file
// minting (#924). Public: forge (niko86/laterite-forge) reads it from crates.io.
pub mod catalog;
mod emit;
mod error;
mod row_order;
#[cfg(feature = "arrow")]
mod with_group;
mod writer;

#[cfg(feature = "arrow")]
pub use arrow_in::{
    ArrowEmitSession, ArrowGroup, emit_ags4_from_arrow, emit_ags4_from_arrow_unchecked,
};
pub use emit::{
    DictRows, EmitMode, EmitOpts, EmitResult, GroupInput, KeptCells, TranStamp, TranStampError,
    emit_ags4, emit_ags4_keeping, emit_ags4_keeping_in, emit_ags4_owned, emit_ags4_unchecked,
    write_ags4_in_dictionary_order,
};
pub use error::EmitError;
pub use row_order::{RowOrder, is_numeric_key_type, numeric_key_value};
#[cfg(feature = "arrow")]
pub use with_group::{Declarations, GroupEdit, WithGroupError, with_group};
pub use writer::{EmitGroup, MatrixStream, canonical_matrix_blocks, write_ags4, write_ags4_matrix};

// Re-export the edition enum so callers configure emit without taking a
// direct `laterite-ags4-validator` dependency just for the type.
pub use laterite_ags4_validator::DictVersion;
// Same courtesy for the cell: `GroupInput.rows` is `Vec<Vec<Cell>>` (#790),
// so a caller building rows shouldn't need a `laterite-ags4-types` line for it.
pub use laterite_ags4_types::Cell;

// The README's example is a doctest, not a second copy of one. `cfg(doctest)`
// means this module exists only while rustdoc collects doctests: it is absent
// from a normal build and from the rendered docs.rs page, so the crate's own
// `//!` docs are untouched and nothing is duplicated. The README is the single
// source, and `cargo test --workspace` already compiles it.
//
// The example is written out in full — no rustdoc `# ` hidden lines. A README is
// also read as plain Markdown on crates.io, where `# let x = …` renders as an
// <h1>. Visible boilerplate is the price of a page that is checked AND readable.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
mod readme_doctests {}
