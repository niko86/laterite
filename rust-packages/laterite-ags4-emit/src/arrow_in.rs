//! The Arrow door: record batches → formatted AGS4 cells, streaming — no
//! row-major intermediate (behind the `arrow` feature).
//!
//! - **native** (`laterite-py`): a DuckDB relation's Arrow C-stream capsule
//!   → `PyTable` → `(batches, schema)` → [`ArrowGroup`] → here;
//! - **wasm** (`laterite-ags4-wasm`) / **node** (`laterite-node`): an Arrow
//!   IPC stream → `StreamReader` → `(batches, schema)` → [`ArrowGroup`] → here.
//!
//! Living in `laterite-ags4-emit` keeps the type→cell mapping in one place, so
//! the hosts can't drift. Symmetric with the read path's shared *builder*
//! (`laterite-ags4-types::arrow_cols`, `Value`→Arrow).
//!
//! This door used to materialise a full `Vec<Vec<Cell>>` transpose of the
//! input and hand it to the cell-rows door — pure overhead for a caller whose
//! batches are already resident, and (as a `serde_json::Value`) the single
//! largest slice of `build_ags4`'s peak. Now each cell formats straight off
//! its array into the final string, and the two doors meet at the formatted
//! [`OwnedGroup`] instead of at the input — the JOIN a differential test
//! holds (#790; `ags-wiki/design/dec-emit-cell-representation.md`).

use arrow::array::{
    Array, BooleanArray, Float32Array, Float64Array, Int8Array, Int16Array, Int32Array, Int64Array,
    LargeStringArray, StringArray, UInt8Array, UInt16Array, UInt32Array, UInt64Array,
};
use std::collections::HashMap;

use arrow::datatypes::{DataType, SchemaRef};
use arrow::record_batch::RecordBatch;
use arrow::util::display::{ArrayFormatter, FormatOptions};
use laterite_ags4_types::{Cell, ags4_str, dt_to_unit_precision};
use laterite_ags4_validator::effective_dict::EffectiveDict;
use laterite_ags4_validator::{DictVersion, Dictionary, iso_dt_in_unit_layout};

use crate::emit::{EmitStream, OwnedGroup, resolved_meta_parts};
use crate::{EmitError, EmitOpts, EmitResult};

/// One cell of an Arrow column → the [`Cell`] the orchestrator formats.
/// Typed numerics/bools become `Int`/`Float`/`Bool` (so `ags4_str` renders
/// them canonically); strings stay `Text` (emitted verbatim, the validity
/// mode owns canonicalisation); temporal/decimal/other types fall back to
/// Arrow's own canonical display string (e.g. `2023-02-22T10:24:00`).
///
/// A temporal cell lands in that last arm as a **string**, which the
/// orchestrator then emits verbatim — `ags4_str`'s DT handling is unreachable
/// from here, whatever its own doc comment implies. That is why a DT column
/// needs its declared precision applied at THIS layer, where the value is
/// still known to have come from a typed column rather than from the caller's
/// keyboard: see [`owned_group_from_arrow`] (#695).
///
/// `pub(crate)` since #790: the public transpose entry points are retired
/// (see the reliquary), but the type→cell MAPPING stays this one function —
/// [`owned_group_from_arrow`] streams through it cell by cell, so the doors
/// still share one conversion without sharing a materialised transpose.
pub(crate) fn cell_value(array: &dyn Array, row: usize) -> Cell {
    if array.is_null(row) {
        return Cell::Null;
    }
    macro_rules! num {
        ($ty:ty) => {
            Cell::Int(i64::from(
                array.as_any().downcast_ref::<$ty>().unwrap().value(row),
            ))
        };
    }
    match array.data_type() {
        DataType::Utf8 => Cell::Text(
            array
                .as_any()
                .downcast_ref::<StringArray>()
                .unwrap()
                .value(row)
                .to_string(),
        ),
        DataType::LargeUtf8 => Cell::Text(
            array
                .as_any()
                .downcast_ref::<LargeStringArray>()
                .unwrap()
                .value(row)
                .to_string(),
        ),
        DataType::Boolean => Cell::Bool(
            array
                .as_any()
                .downcast_ref::<BooleanArray>()
                .unwrap()
                .value(row),
        ),
        DataType::Int8 => num!(Int8Array),
        DataType::Int16 => num!(Int16Array),
        DataType::Int32 => num!(Int32Array),
        DataType::Int64 => num!(Int64Array),
        DataType::UInt8 => num!(UInt8Array),
        DataType::UInt16 => num!(UInt16Array),
        DataType::UInt32 => num!(UInt32Array),
        // Above i64: fall to f64, as `Cell`'s deserialiser does for the same
        // shape — no AGS heading holds a 19-digit count.
        DataType::UInt64 => {
            let v = array
                .as_any()
                .downcast_ref::<UInt64Array>()
                .unwrap()
                .value(row);
            #[allow(clippy::cast_precision_loss)]
            i64::try_from(v).map_or(Cell::from(v as f64), Cell::Int)
        }
        // Both float arms go through `Cell::from`, which nulls a non-finite —
        // the behaviour `Value::from(f64)` gave these cells before #790 (a
        // NaN measurement emits as blank, not as the text `NaN`).
        DataType::Float32 => Cell::from(f64::from(
            array
                .as_any()
                .downcast_ref::<Float32Array>()
                .unwrap()
                .value(row),
        )),
        DataType::Float64 => Cell::from(
            array
                .as_any()
                .downcast_ref::<Float64Array>()
                .unwrap()
                .value(row),
        ),
        // Temporal / decimal / anything else: Arrow's display formatter gives
        // the canonical string (then `ags4_str`'s DT/passthrough handling +
        // the validity mode finish the job).
        _ => match ArrayFormatter::try_new(array, &FormatOptions::default()) {
            Ok(fmt) => Cell::Text(fmt.value(row).to_string()),
            Err(_) => Cell::Null,
        },
    }
}

/// Is this column a typed temporal one — a value the caller handed us as an
/// instant, whose string form is OUR choice rather than theirs?
///
/// That distinction is the whole basis for rendering it to the heading's
/// declared precision: reformatting a caller's own string would take
/// canonicalisation away from the validity mode, but a temporal column has no
/// caller-authored string to preserve.
fn is_temporal(dt: &DataType) -> bool {
    matches!(
        dt,
        DataType::Date32
            | DataType::Date64
            | DataType::Timestamp(_, _)
            | DataType::Time32(_)
            | DataType::Time64(_)
    )
}

/// One group's Arrow data, ready for [`emit_ags4_from_arrow`]: the code, the
/// schema (field names are the AGS headings — passed even when `batches` is
/// empty, so a 0-batch group still emits its section), the batches, and
/// optional per-heading UNIT/TYPE overrides as `{heading → value}` maps
/// (#294 F#9; a heading absent from the map is filled from the dictionary;
/// order-independent — keyed by name, not column position).
pub struct ArrowGroup {
    pub code: String,
    pub schema: SchemaRef,
    pub batches: Vec<RecordBatch>,
    pub units: Option<HashMap<String, String>>,
    pub types: Option<HashMap<String, String>>,
}

/// Build valid AGS4 bytes straight from Arrow record batches per `opts` —
/// the columnar door beside [`crate::emit_ags4`]'s cell-rows door.
///
/// Streaming on purpose: each cell formats directly off its array into the
/// final string, so the only per-group allocation is the formatted output
/// itself — there is no row-major input copy to peak alongside it, which for
/// the profiled build workload was the single largest slice of live-at-peak
/// bytes (#790; the records live on the issue). Groups convert one at a
/// time, so one group's batches drop before the next converts.
///
/// # DT precision (#695)
///
/// A typed temporal column is rendered at the precision its heading's
/// declared UNIT asks for — `opts.edition` names the dictionary consulted. A
/// typed instant carries no precision of its own: a date-only cell read back
/// from disk is a midnight timestamp, and Arrow renders that
/// `2021-08-09T00:00:00`, which fails the `yyyy-mm-dd` unit its own heading
/// declares. The orchestrator cannot fix that downstream — it emits strings
/// verbatim so the validity *mode* owns canonicalisation — so the precision
/// applies here, where the value is still known to be a typed instant rather
/// than a string the caller wrote. The rendering is refused whenever it
/// would lose information (a real time under a date-only unit), so a genuine
/// mismatch still reaches the caller as a Rule 8 finding rather than being
/// silently trimmed. The UNIT is the heading's resolved one — the caller's,
/// the standard dictionary's, or the file's own DICT row (#1205); a heading
/// none of them gives a UNIT keeps Arrow's rendering rather than being
/// guessed at.
pub fn emit_ags4_from_arrow(
    groups: Vec<ArrowGroup>,
    opts: &EmitOpts,
) -> Result<EmitResult, EmitError> {
    let dict = Dictionary::bundled(opts.edition);
    let mut stream = EmitStream::new(opts, &dict);
    look_ahead_arrow(&mut stream, &groups, &dict);
    for g in groups {
        // Consumed per iteration: a group's batches (our refs to them) drop
        // here, not at return — and the formatted `OwnedGroup` drops inside
        // `push` once its section is written, so no whole-file slab of
        // formatted cells ever exists (dec-emit-streamed-verdict).
        stream.push(owned_group_from_arrow(g, &dict, stream.declared()))?;
    }
    stream.finish()
}

/// A DICT-defined group fills its UNIT/TYPE (#1205) and, under
/// `RowOrder::Key`, sorts by its keys from the DICT, wherever the DICT sits
/// in `groups`. Converting a shallow copy (the batches are refcounted) leaves
/// the group itself to stream in its place; a build without a DICT does no
/// work here.
fn look_ahead_arrow(stream: &mut EmitStream, groups: &[ArrowGroup], dict: &Dictionary) {
    for g in groups.iter().filter(|g| g.code == "DICT") {
        let copy = ArrowGroup {
            code: g.code.clone(),
            schema: g.schema.clone(),
            batches: g.batches.clone(),
            units: g.units.clone(),
            types: g.types.clone(),
        };
        // DICT is a standard group: its own fill never reads a DICT.
        stream.look_ahead(&owned_group_from_arrow(copy, dict, None));
    }
}

/// A per-group push session over the streamed Arrow door — for a caller
/// whose groups arrive one at a time across a boundary, so no whole-file
/// `Vec<ArrowGroup>` ever accumulates (#905, queue M9: that decode slab was
/// the wasm write door's whole prize at its gate rung). A group's batches
/// and its formatted cells drop inside `push`, exactly as the one-call
/// door's loop drops them; [`emit_ags4_from_arrow`] IS this session driven
/// over a `Vec`, and a test pins the two byte-identical — with one exception
/// by construction: the one-call door reads the DICT ahead, while a session
/// orders a group's user-defined headings, fills a DICT-defined heading's
/// UNIT/TYPE, and under [`crate::RowOrder::Key`] keys a DICT-defined group,
/// only from a DICT pushed before it — unless the caller hands it the DICT
/// first through [`Self::look_ahead_dict`].
///
/// The caller owns `opts` and the bundled dictionary for `opts.edition`
/// (the same pairing the one-call door constructs internally) and lends
/// both for the session's lifetime — borrowing keeps this allocation-free
/// where a self-owning session would leak or self-reference.
pub struct ArrowEmitSession<'a> {
    stream: EmitStream<'a>,
    dict: &'a Dictionary<'a>,
}

impl<'a> ArrowEmitSession<'a> {
    #[must_use]
    pub fn new(opts: &'a EmitOpts, dict: &'a Dictionary<'a>) -> Self {
        ArrowEmitSession {
            stream: EmitStream::new(opts, dict),
            dict,
        }
    }

    /// Read a DICT group before anything is pushed, so a group it defines or
    /// extends is written as the one-call door writes it wherever the DICT
    /// sits: its user-defined headings in DICT order (#1391), their UNIT/TYPE
    /// from the DICT (#1205), and under [`crate::RowOrder::Key`] its rows
    /// keyed by the DICT. Pass every DICT group the session will push, or
    /// none; the DICT is still pushed in its place to be written. Any other
    /// group is ignored.
    pub fn look_ahead_dict(&mut self, g: ArrowGroup) {
        if g.code == "DICT" {
            // DICT is a standard group: its own fill never reads a DICT.
            self.stream
                .look_ahead(&owned_group_from_arrow(g, self.dict, None));
        }
    }

    /// Decode-and-write one group; its batches and formatted cells free on
    /// return.
    pub fn push(&mut self, g: ArrowGroup) -> Result<(), EmitError> {
        self.stream
            .push(owned_group_from_arrow(g, self.dict, self.stream.declared()))
    }

    pub fn finish(self) -> Result<EmitResult, EmitError> {
        self.stream.finish()
    }
}

/// [`emit_ags4_from_arrow`] with NO validity verdict — the Arrow half of the
/// unchecked pair beside [`crate::emit_ags4_unchecked`] (#858).
///
/// The caller is choosing to ship unchecked bytes: nothing here confirms the
/// output satisfies any AGS4 rule, and nothing downstream will. Everything
/// up to the verdict is the judged door's — the same streaming conversion,
/// the same #695 DT-precision rendering (it lives in the door, not the
/// judge), the same fills and section order; a test pins the bytes equal to
/// the judged `Report` build's.
pub fn emit_ags4_from_arrow_unchecked(
    groups: Vec<ArrowGroup>,
    edition: DictVersion,
) -> Result<Vec<u8>, EmitError> {
    let opts = crate::emit::unchecked_opts(edition);
    let dict = Dictionary::bundled(edition);
    let mut stream = EmitStream::new(&opts, &dict);
    look_ahead_arrow(&mut stream, &groups, &dict);
    for g in groups {
        stream.push(owned_group_from_arrow(g, &dict, stream.declared()))?;
    }
    stream.finish_unchecked()
}

/// One [`ArrowGroup`] → the formatted [`OwnedGroup`] — the Arrow door's half
/// of the two-door join (#790).
///
/// Cell semantics are `cell_value` + [`crate::emit::format_cell`]'s, fused:
/// a string-producing arm (Utf8, and the display-formatter fallback) goes out
/// verbatim — with the #695 DT-precision rendering applied to a temporal
/// column's fallback string — and a typed scalar formats through `ags4_str`
/// against the heading's resolved TYPE. The transient [`Cell`] for a typed
/// scalar lives on the stack; the only heap allocation per cell is the final
/// string itself.
pub(crate) fn owned_group_from_arrow(
    g: ArrowGroup,
    dict: &Dictionary,
    declared: Option<&EffectiveDict>,
) -> OwnedGroup {
    let headings: Vec<String> = g.schema.fields().iter().map(|f| f.name().clone()).collect();

    // Align a {heading → value} override map to the heading order; a heading
    // not in the map gets "" ("fill from the dictionary").
    let align = |m: Option<&HashMap<String, String>>| -> Option<Vec<String>> {
        m.map(|map| {
            headings
                .iter()
                .map(|h| map.get(h).cloned().unwrap_or_default())
                .collect()
        })
    };
    let unit_overrides = align(g.units.as_ref());
    let type_overrides = align(g.types.as_ref());
    let (units, types) = resolved_meta_parts(
        &g.code,
        &headings,
        unit_overrides.as_ref(),
        type_overrides.as_ref(),
        dict,
        declared,
        false,
    );
    resolved_group_from_arrow(g.code, headings, units, types, &g.schema, &g.batches)
}

/// The cell half of [`owned_group_from_arrow`], over UNIT and TYPE rows the
/// caller has already resolved — so a door that decides those rows its own
/// way (`with_group` keeps a file's own) formats cells exactly as a build
/// does.
pub(crate) fn resolved_group_from_arrow(
    code: String,
    headings: Vec<String>,
    units: Vec<String>,
    types: Vec<String>,
    schema: &SchemaRef,
    batches: &[RecordBatch],
) -> OwnedGroup {
    // Per column: the declared UNIT to render a temporal cell against, or
    // None to leave Arrow's rendering. Resolved once, not per row. The
    // RESOLVED unit — the one this group's UNIT row will say — so a caller's
    // `units=` override is honoured; reading the dictionary's here wrote a
    // `yyyy-mm` UNIT row over a full-date value (#999).
    let dt_units: Vec<Option<String>> = schema
        .fields()
        .iter()
        .zip(&units)
        .map(|(f, unit)| {
            (is_temporal(f.data_type()) && !unit.trim().is_empty()).then(|| unit.clone())
        })
        .collect();

    let nrows: usize = batches.iter().map(RecordBatch::num_rows).sum();
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(nrows);
    for batch in batches {
        let ncols = batch.num_columns();
        for r in 0..batch.num_rows() {
            let mut row = Vec::with_capacity(ncols);
            for c in 0..ncols {
                let ags_type = types.get(c).map_or("X", String::as_str);
                let cell = cell_value(batch.column(c).as_ref(), r);
                row.push(match (cell, dt_units.get(c).and_then(Option::as_deref)) {
                    // A temporal fallback string, rendered at its declared
                    // precision when that is lossless (#695), else in its
                    // declared layout when that is lossless (#1448); then
                    // verbatim, like every string.
                    (Cell::Text(s), Some(unit)) => dt_to_unit_precision(&s, unit)
                        .or_else(|| iso_dt_in_unit_layout(&s, unit))
                        .unwrap_or(s),
                    (Cell::Text(s), None) => s,
                    // Typed scalars: the canonical wire form. The Cell here
                    // is stack-only (no Text), so nothing was allocated to
                    // be thrown away.
                    (cell, _) => ags4_str(&cell, ags_type),
                });
            }
            rows.push(row);
        }
    }
    OwnedGroup {
        code,
        headings,
        units,
        types,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::array::{
        ArrayRef, Date32Array, Decimal128Array, TimestampMillisecondArray, UnionArray,
    };
    use arrow::datatypes::{Field, Schema, UnionFields};
    use laterite_ags4_validator::DictVersion;
    use std::sync::Arc;

    /// One [`ArrowGroup`] from loose parts — the shape every host builds.
    fn arrow_group(code: &str, schema: Schema, batches: Vec<RecordBatch>) -> ArrowGroup {
        ArrowGroup {
            code: code.to_string(),
            schema: Arc::new(schema),
            batches,
            units: None,
            types: None,
        }
    }

    /// Build a one-row group from a single named column, run it through the
    /// door's group conversion, and read the FORMATTED cell back. The old
    /// transpose returned a `Cell` here; the door returns wire strings, which
    /// is the honest layer to pin — it is what the file will carry.
    #[allow(clippy::needless_pass_by_value)] // test helper: owned reads clearer at call sites
    fn cell_for(code: &str, heading: &str, col: ArrayRef, edition: DictVersion) -> String {
        let schema = Schema::new(vec![Field::new(heading, col.data_type().clone(), true)]);
        let batch =
            RecordBatch::try_new(Arc::new(schema.clone()), vec![col.clone()]).expect("valid batch");
        let g = owned_group_from_arrow(
            arrow_group(code, schema, vec![batch]),
            &Dictionary::bundled(edition),
            None,
        );
        g.rows[0][0].clone()
    }

    /// 2021-08-09T00:00:00 UTC — a date-only cell as `read()` hands it back.
    const MIDNIGHT_MS: i64 = 1_628_467_200_000;
    /// 2021-08-09T14:30:00 UTC — a genuine time of day.
    const AFTERNOON_MS: i64 = 1_628_519_400_000;
    /// 2021-08-01T00:00:00 UTC — the first of a month.
    const FIRST_OF_AUGUST_MS: i64 = 1_627_776_000_000;

    /// #695. A typed temporal column is rendered at the precision its heading's
    /// declared UNIT asks for — because Arrow's canonical form fails the very
    /// Rule 8 the heading declares, and the orchestrator downstream emits
    /// strings verbatim, so this is the last layer that can act.
    #[test]
    fn a_temporal_column_is_rendered_at_its_headings_declared_precision() {
        // TRAN_DATE declares `yyyy-mm-dd` — one of 40 DT headings that do.
        assert_eq!(
            cell_for(
                "TRAN",
                "TRAN_DATE",
                Arc::new(TimestampMillisecondArray::from(vec![MIDNIGHT_MS])),
                DictVersion::V4_2,
            ),
            "2021-08-09",
            "midnight under a date-only unit should render date-only"
        );
        // MOND_DTIM declares `yyyy-mm-ddThh:mm:ss`. The SAME instant must keep
        // its time here: truncating would break a file that is clean today.
        assert_eq!(
            cell_for(
                "MOND",
                "MOND_DTIM",
                Arc::new(TimestampMillisecondArray::from(vec![MIDNIGHT_MS])),
                DictVersion::V4_2,
            ),
            "2021-08-09T00:00:00",
            "the declared precision, not the value's zeros, decides"
        );
        // A real time under a date-only unit is a genuine mismatch between the
        // data and its heading: left alone, so Rule 8 reports it rather than
        // this layer silently discarding the afternoon.
        assert_eq!(
            cell_for(
                "TRAN",
                "TRAN_DATE",
                Arc::new(TimestampMillisecondArray::from(vec![AFTERNOON_MS])),
                DictVersion::V4_2,
            ),
            "2021-08-09T14:30:00",
            "a lossy render must be refused, not applied"
        );
    }

    /// #999: a caller's `units=` override is the UNIT the row will declare, so
    /// it is the precision a temporal cell renders at — a read-back `yyyy-mm`
    /// or `hh:mm` DT column round-trips to its own short form. Reading the
    /// dictionary's UNIT here instead wrote a `yyyy-mm` UNIT row over a
    /// full-date value.
    #[test]
    fn a_temporal_cell_renders_at_the_callers_unit_override() {
        use arrow::array::Time64MicrosecondArray;
        let rendered = |col: ArrayRef, unit: &str| {
            let schema = Schema::new(vec![Field::new("SAMP_DTIM", col.data_type().clone(), true)]);
            let batch = RecordBatch::try_new(Arc::new(schema.clone()), vec![col]).unwrap();
            let mut g = arrow_group("SAMP", schema, vec![batch]);
            g.units = Some(HashMap::from([("SAMP_DTIM".to_string(), unit.to_string())]));
            let og = owned_group_from_arrow(g, &Dictionary::bundled(DictVersion::V4_2), None);
            (og.units[0].clone(), og.rows[0][0].clone())
        };
        let month = Arc::new(TimestampMillisecondArray::from(vec![FIRST_OF_AUGUST_MS]));
        assert_eq!(
            rendered(month.clone(), "yyyy-mm"),
            ("yyyy-mm".into(), "2021-08".into())
        );
        // A real day under a month UNIT is refused, left for Rule 8.
        let (_, day) = rendered(
            Arc::new(TimestampMillisecondArray::from(vec![MIDNIGHT_MS])),
            "yyyy-mm",
        );
        assert_eq!(day, "2021-08-09T00:00:00");
        let quarter_past_nine = (9 * 3600 + 15 * 60) * 1_000_000;
        let time = Arc::new(Time64MicrosecondArray::from(vec![quarter_past_nine]));
        assert_eq!(rendered(time, "hh:mm"), ("hh:mm".into(), "09:15".into()));
    }

    /// A heading the standard dictionary does not carry — a DICT-defined one —
    /// declares no UNIT visible at this layer, so its temporal columns keep
    /// Arrow's own rendering rather than being guessed at. (The old transpose
    /// also took `edition: None` for the pre-#695 rendering; the door retired
    /// that option — every host was already passing its edition.)
    #[test]
    fn a_heading_outside_the_dictionary_keeps_arrows_own_rendering() {
        assert_eq!(
            cell_for(
                "ZZZZ",
                "ZZZZ_WHEN",
                Arc::new(TimestampMillisecondArray::from(vec![MIDNIGHT_MS])),
                DictVersion::V4_2,
            ),
            "2021-08-09T00:00:00",
            "a heading outside the standard dictionary declares no precision here"
        );
    }

    /// A STRING column is the caller's own text, even under a DT heading, so it
    /// is passed through untouched — the "strings verbatim, the validity mode
    /// owns canonicalisation" contract this fix was designed not to spend.
    #[test]
    fn a_string_column_under_a_dt_heading_is_never_reformatted() {
        assert_eq!(
            cell_for(
                "TRAN",
                "TRAN_DATE",
                Arc::new(StringArray::from(vec!["2021-08-09T00:00:00"])),
                DictVersion::V4_2,
            ),
            "2021-08-09T00:00:00",
            "a caller-written string stays the caller's"
        );
    }

    /// #1448. A typed date under a UNIT that is not ISO-shaped is written in
    /// that UNIT's layout, as it is for the ISO precisions (#695): Arrow's
    /// ISO text under `dd/mm/yyyy` is a Rule 8 failure the file did not have
    /// before it was read.
    #[test]
    fn a_temporal_column_is_written_in_its_units_layout() {
        let rendered = |col: ArrayRef, unit: &str| {
            let schema = Schema::new(vec![Field::new("LOCA_STAR", col.data_type().clone(), true)]);
            let batch = RecordBatch::try_new(Arc::new(schema.clone()), vec![col]).unwrap();
            let mut g = arrow_group("LOCA", schema, vec![batch]);
            g.units = Some(HashMap::from([("LOCA_STAR".to_string(), unit.to_string())]));
            owned_group_from_arrow(g, &Dictionary::bundled(DictVersion::V4_2), None).rows[0][0]
                .clone()
        };
        // 2021-08-09, as a date and as a midnight datetime.
        let date = || -> ArrayRef { Arc::new(Date32Array::from(vec![18848])) };
        let midnight =
            || -> ArrayRef { Arc::new(TimestampMillisecondArray::from(vec![MIDNIGHT_MS])) };
        let afternoon =
            || -> ArrayRef { Arc::new(TimestampMillisecondArray::from(vec![AFTERNOON_MS])) };

        assert_eq!(rendered(date(), "dd/mm/yyyy"), "09/08/2021");
        assert_eq!(rendered(midnight(), "dd/mm/yyyy"), "09/08/2021");
        assert_eq!(rendered(date(), "mm/dd/yyyy"), "08/09/2021");
        assert_eq!(rendered(midnight(), "mm/dd/yyyy"), "08/09/2021");
        assert_eq!(
            rendered(afternoon(), "dd/mm/yyyy hh:mm"),
            "09/08/2021 14:30"
        );
        assert_eq!(rendered(date(), "dd/mm/yyyy hh:mm"), "09/08/2021 00:00");
        // A real time under a date-only layout would be lost: refused, so the
        // value is left for Rule 8 to report.
        assert_eq!(
            rendered(afternoon(), "dd/mm/yyyy"),
            "2021-08-09T14:30:00",
            "a lossy render must be refused, not applied"
        );
    }

    fn one(a: &dyn Array) -> Cell {
        cell_value(a, 0)
    }

    /// Every arm the `match` names, pinned to the [`Cell`] variant the emit
    /// orchestrator expects. `ags4_str` renders numbers and bools differently
    /// from strings, so an arm returning the wrong *variant* changes the output
    /// bytes even when the text looks right.
    #[test]
    fn typed_arms_map_to_their_cell_variant() {
        assert_eq!(one(&StringArray::from(vec!["BH01"])), Cell::from("BH01"));
        assert_eq!(
            one(&LargeStringArray::from(vec!["BH01"])),
            Cell::from("BH01")
        );
        assert_eq!(one(&BooleanArray::from(vec![true])), Cell::Bool(true));
        assert_eq!(one(&Int8Array::from(vec![-8i8])), Cell::from(-8));
        assert_eq!(one(&Int16Array::from(vec![-16i16])), Cell::from(-16));
        assert_eq!(one(&Int32Array::from(vec![-32i32])), Cell::from(-32));
        assert_eq!(one(&Int64Array::from(vec![-64i64])), Cell::from(-64));
        assert_eq!(one(&UInt8Array::from(vec![8u8])), Cell::from(8));
        assert_eq!(one(&UInt16Array::from(vec![16u16])), Cell::from(16));
        assert_eq!(one(&UInt32Array::from(vec![32u32])), Cell::from(32));
        assert_eq!(one(&UInt64Array::from(vec![64u64])), Cell::from(64));
        assert_eq!(one(&Float64Array::from(vec![1.5f64])), Cell::from(1.5));
        // f32 widens to f64 — pinned because a naive `Cell::from(f32)` would
        // serialise 1.5f32 as 1.5000000596046448.
        assert_eq!(one(&Float32Array::from(vec![1.5f32])), Cell::from(1.5));
    }

    /// A null cell is `Cell::Null` for EVERY type, checked before the match —
    /// so the `unwrap()`s on the downcasts are only ever reached for a valid row.
    #[test]
    fn nulls_short_circuit_before_the_downcast() {
        assert_eq!(one(&StringArray::from(vec![None::<&str>])), Cell::Null);
        assert_eq!(one(&Int64Array::from(vec![None::<i64>])), Cell::Null);
        assert_eq!(one(&BooleanArray::from(vec![None::<bool>])), Cell::Null);
        assert_eq!(one(&Date32Array::from(vec![None::<i32>])), Cell::Null);
    }

    /// The fallback arm. **Every `DT` column on the emit path lands here**, so
    /// these exact strings are load-bearing: they are what `ags4_str` receives
    /// and what ends up in the file.
    #[test]
    fn temporal_and_decimal_fall_back_to_arrows_canonical_string() {
        assert_eq!(
            one(&Date32Array::from(vec![19738])),
            Cell::from("2024-01-16")
        );
        assert_eq!(
            one(&TimestampMillisecondArray::from(vec![1_677_064_000_000i64])),
            Cell::from("2023-02-22T11:06:40")
        );
        let dec = Decimal128Array::from(vec![123_456i128])
            .with_precision_and_scale(10, 2)
            .expect("valid precision/scale");
        assert_eq!(one(&dec), Cell::from("1234.56"));
    }

    /// The `Err(_) => Cell::Null` arm is **defensive, not live**. Probed across
    /// arrow 59's exotic types — union, run-end, dictionary, struct, map,
    /// interval, duration, binary, fixed-size-binary, time64 — `try_new` does
    /// not fail for any of them. This test pins the one most likely to regress
    /// if arrow narrows its formatter, so the arm cannot start silently nulling
    /// real cells without a test going red first.
    #[test]
    fn the_formatter_fallback_is_not_silently_swallowing_a_live_type() {
        let fields: UnionFields = [(0i8, Arc::new(Field::new("a", DataType::Int32, false)))]
            .into_iter()
            .collect();
        let u = UnionArray::try_new(
            fields,
            vec![0i8].into(),
            None,
            vec![Arc::new(Int32Array::from(vec![7])) as ArrayRef],
        )
        .expect("valid union");
        assert_ne!(
            cell_value(&u, 0),
            Cell::Null,
            "a formattable type reached the Err arm — the fallback is now eating real data"
        );
    }

    fn schema2() -> Schema {
        Schema::new(vec![
            Field::new("LOCA_ID", DataType::Utf8, true),
            Field::new("LOCA_GL", DataType::Float64, true),
        ])
    }

    fn batch(ids: Vec<&str>, gls: Vec<f64>) -> RecordBatch {
        RecordBatch::try_new(
            Arc::new(schema2()),
            vec![
                Arc::new(StringArray::from(ids)) as ArrayRef,
                Arc::new(Float64Array::from(gls)) as ArrayRef,
            ],
        )
        .expect("batch")
    }

    /// The FALLBACK edition, spelled once for these tests: the door always
    /// resolves against a dictionary now, so the old "units/types left None"
    /// assertions become assertions about WHAT the dictionary filled.
    fn dict() -> Dictionary<'static> {
        Dictionary::bundled(DictVersion::V4_1_1)
    }

    #[test]
    fn headings_come_from_the_schema_and_rows_format_straight_to_wire_strings() {
        let g = owned_group_from_arrow(
            arrow_group(
                "LOCA",
                schema2(),
                vec![batch(vec!["A", "B"], vec![1.0, 2.0])],
            ),
            &dict(),
            None,
        );
        assert_eq!(g.code, "LOCA");
        assert_eq!(g.headings, ["LOCA_ID", "LOCA_GL"]);
        // Column-major in, row-major out — already formatted: LOCA_GL's
        // dictionary TYPE is 2DP, so the float is at wire precision here,
        // where the transpose used to carry `Cell::Float(1.0)` for the
        // orchestrator to format later. Same bytes, one fewer copy.
        assert_eq!(
            g.rows,
            vec![
                vec!["A".to_string(), "1.00".to_string()],
                vec!["B".to_string(), "2.00".to_string()]
            ]
        );
        assert_eq!(g.types, ["ID", "2DP"], "filled from the dictionary");
        assert_eq!(g.units, ["", "m"], "filled from the dictionary");
    }

    /// Batches concatenate in order — a multi-batch stream is one group, not one
    /// group per batch.
    #[test]
    fn multiple_batches_concatenate() {
        let g = owned_group_from_arrow(
            arrow_group(
                "LOCA",
                schema2(),
                vec![batch(vec!["A"], vec![1.0]), batch(vec!["B"], vec![2.0])],
            ),
            &dict(),
            None,
        );
        assert_eq!(g.rows.len(), 2);
        assert_eq!(g.rows[1][0], "B");
    }

    /// The reason `schema` rides in [`ArrowGroup`] beside the batches: a group
    /// whose stream carried no batches still has to emit its section with the
    /// right headings.
    #[test]
    fn zero_batches_still_yields_the_headings() {
        let g = owned_group_from_arrow(arrow_group("LOCA", schema2(), vec![]), &dict(), None);
        assert_eq!(g.headings, ["LOCA_ID", "LOCA_GL"]);
        assert!(g.rows.is_empty());
    }

    /// Overrides align by heading NAME, not column position; a heading the map
    /// does not mention gets the dictionary's value — the same hybrid
    /// resolution as the cell-rows door, via the same `resolved_meta_parts`.
    #[test]
    fn meta_overrides_align_by_name_and_the_dictionary_fills_the_rest() {
        let units: HashMap<String, String> = [("LOCA_GL".to_string(), "ft".to_string())]
            .into_iter()
            .collect();
        let mut g = arrow_group("LOCA", schema2(), vec![]);
        g.units = Some(units);
        let g = owned_group_from_arrow(g, &dict(), None);
        assert_eq!(
            g.units,
            ["", "ft"],
            "the named heading takes the override; LOCA_ID has no dict UNIT"
        );
        assert_eq!(
            g.types,
            ["ID", "2DP"],
            "None leaves the tier to the dictionary"
        );
    }

    /// THE JOIN TEST (#790): the same logical data through the cell-rows door
    /// ([`crate::emit_ags4`]) and the Arrow door must produce byte-identical
    /// output. `OwnedGroup` is where the two doors meet, and everything after
    /// it is one code path — so this equality is exactly the drift surface,
    /// and the whole reason the streaming rewrite was allowed to split the
    /// input handling in two.
    ///
    /// Report mode on purpose: it emits unmodified, so the bytes compared are
    /// the doors' own output, not the fixer's.
    #[test]
    fn the_two_doors_emit_identical_bytes_for_the_same_data() {
        let opts = EmitOpts {
            mode: crate::EmitMode::Report,
            ..EmitOpts::default()
        };

        let via_cells = crate::emit_ags4(
            &[crate::GroupInput {
                code: "LOCA".into(),
                headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
                units: None,
                types: None,
                rows: vec![
                    vec![Cell::from("BH01"), Cell::from(12.5)],
                    vec![Cell::from("BH02"), Cell::Null],
                ],
            }],
            &opts,
        )
        .expect("cell-rows door emits");

        let via_arrow = emit_ags4_from_arrow(
            vec![arrow_group(
                "LOCA",
                schema2(),
                vec![
                    RecordBatch::try_new(
                        Arc::new(schema2()),
                        vec![
                            Arc::new(StringArray::from(vec!["BH01", "BH02"])) as ArrayRef,
                            Arc::new(Float64Array::from(vec![Some(12.5), None])) as ArrayRef,
                        ],
                    )
                    .expect("batch"),
                ],
            )],
            &opts,
        )
        .expect("arrow door emits");

        assert_eq!(
            String::from_utf8_lossy(&via_cells.bytes),
            String::from_utf8_lossy(&via_arrow.bytes),
            "the doors drifted — they may only differ before the OwnedGroup join"
        );
    }

    /// #858: the Arrow door's unchecked variant returns exactly the judged
    /// `Report` build's bytes — including the #695 DT-precision rendering,
    /// which lives in the door conversion, upstream of the judge. The judged
    /// build must OBJECT to the fixture (a data-only TRAN, no PROJ or
    /// catalogs), or the identity proves nothing.
    #[test]
    fn unchecked_arrow_bytes_equal_the_judged_report_bytes() {
        let mk = || {
            let schema = Schema::new(vec![Field::new(
                "TRAN_DATE",
                arrow::datatypes::DataType::Timestamp(
                    arrow::datatypes::TimeUnit::Millisecond,
                    None,
                ),
                true,
            )]);
            let batch = RecordBatch::try_new(
                Arc::new(schema.clone()),
                vec![Arc::new(TimestampMillisecondArray::from(vec![MIDNIGHT_MS])) as ArrayRef],
            )
            .expect("batch");
            vec![arrow_group("TRAN", schema, vec![batch])]
        };
        let opts = EmitOpts {
            mode: crate::EmitMode::Report,
            edition: DictVersion::V4_2,
            ..EmitOpts::default()
        };

        let judged = emit_ags4_from_arrow(mk(), &opts).expect("judged door emits");
        assert!(
            judged.findings.values().flatten().count() > 0,
            "the fixture must draw findings, or the identity proves nothing"
        );
        let bytes =
            emit_ags4_from_arrow_unchecked(mk(), DictVersion::V4_2).expect("unchecked door emits");
        assert_eq!(
            bytes, judged.bytes,
            "unchecked bytes must be the judged Report bytes, DT rendering included"
        );
    }

    /// #858: the Arrow door's zero-group refusal matches its judged twin,
    /// worded identically — same guarantee `emit.rs` pins for the cell-rows
    /// pair; both finishers share `assemble`, where the refusal lives.
    #[test]
    fn unchecked_arrow_zero_group_build_fails_like_the_judged_door() {
        let opts = EmitOpts {
            mode: crate::EmitMode::Report,
            ..EmitOpts::default()
        };
        let Err(judged) = emit_ags4_from_arrow(vec![], &opts) else {
            panic!("a zero-group judged build must refuse");
        };
        let Err(unchecked) = emit_ags4_from_arrow_unchecked(vec![], opts.edition) else {
            panic!("a zero-group unchecked build must refuse");
        };
        assert_eq!(unchecked.to_string(), judged.to_string());
    }

    /// The one INTENDED divergence, pinned so the join test above can never be
    /// "fixed" into hiding it: a typed temporal column renders at its
    /// heading's declared UNIT precision (#695), while the same instant
    /// arriving as a caller string emits verbatim — a string is the caller's
    /// own text, and reformatting it would take canonicalisation away from
    /// the validity mode. Weakening either side of this pair is the failure
    /// mode the ADR warns about; both behaviours are load-bearing.
    #[test]
    fn the_doors_deliberately_diverge_on_typed_temporals() {
        let opts = EmitOpts {
            mode: crate::EmitMode::Report,
            edition: DictVersion::V4_2,
            ..EmitOpts::default()
        };

        // TRAN_DATE declares `yyyy-mm-dd`; MIDNIGHT_MS is that date at 00:00.
        let schema = Schema::new(vec![Field::new(
            "TRAN_DATE",
            arrow::datatypes::DataType::Timestamp(arrow::datatypes::TimeUnit::Millisecond, None),
            true,
        )]);
        let batch = RecordBatch::try_new(
            Arc::new(schema.clone()),
            vec![Arc::new(TimestampMillisecondArray::from(vec![MIDNIGHT_MS])) as ArrayRef],
        )
        .expect("batch");
        let via_arrow = emit_ags4_from_arrow(vec![arrow_group("TRAN", schema, vec![batch])], &opts)
            .expect("arrow door emits");

        let via_cells = crate::emit_ags4(
            &[crate::GroupInput {
                code: "TRAN".into(),
                headings: vec!["TRAN_DATE".into()],
                units: None,
                types: None,
                rows: vec![vec![Cell::from("2021-08-09T00:00:00")]],
            }],
            &opts,
        )
        .expect("cell-rows door emits");

        let arrow_text = String::from_utf8_lossy(&via_arrow.bytes).into_owned();
        let cells_text = String::from_utf8_lossy(&via_cells.bytes).into_owned();
        assert!(
            arrow_text.contains("\"2021-08-09\""),
            "typed instant renders at the declared date-only precision: {arrow_text}"
        );
        assert!(
            cells_text.contains("\"2021-08-09T00:00:00\""),
            "a caller's string emits verbatim: {cells_text}"
        );
    }

    /// [`ArrowEmitSession`] IS [`emit_ags4_from_arrow`] driven per group —
    /// byte-identical output and the same verdict, pinned so the wasm door's
    /// jit-decode loop (#905) cannot drift from the reference it replaced.
    #[test]
    fn the_push_session_matches_the_one_call_door_byte_for_byte() {
        use arrow::array::{Float64Array, StringArray};

        fn groups() -> Vec<ArrowGroup> {
            let proj_schema = Schema::new(vec![Field::new("PROJ_ID", DataType::Utf8, true)]);
            let proj_batch = RecordBatch::try_new(
                Arc::new(proj_schema.clone()),
                vec![Arc::new(StringArray::from(vec!["P1"]))],
            )
            .expect("valid batch");
            let loca_schema = Schema::new(vec![
                Field::new("LOCA_ID", DataType::Utf8, true),
                Field::new("LOCA_NATE", DataType::Float64, true),
            ]);
            let loca_batch = RecordBatch::try_new(
                Arc::new(loca_schema.clone()),
                vec![
                    Arc::new(StringArray::from(vec!["BH01", "BH02"])),
                    Arc::new(Float64Array::from(vec![100.5, 200.75])),
                ],
            )
            .expect("valid batch");
            vec![
                arrow_group("PROJ", proj_schema, vec![proj_batch]),
                arrow_group("LOCA", loca_schema, vec![loca_batch]),
            ]
        }

        let opts = EmitOpts {
            mode: crate::EmitMode::Report,
            edition: DictVersion::V4_2,
            tran: None,
            synthesise_metadata: false,
            dict_rows: crate::DictRows::Keep,
            row_order: crate::RowOrder::Input,
        };
        let one_call = emit_ags4_from_arrow(groups(), &opts).expect("the one-call door emits");

        let dict = Dictionary::bundled(opts.edition);
        let mut session = ArrowEmitSession::new(&opts, &dict);
        for g in groups() {
            session.push(g).expect("push emits");
        }
        let sessioned = session.finish().expect("finish emits");

        assert_eq!(
            one_call.bytes, sessioned.bytes,
            "the session and the one-call door must write identical bytes"
        );
        assert_eq!(one_call.fixes_applied, sessioned.fixes_applied);
        assert_eq!(
            one_call.findings.len(),
            sessioned.findings.len(),
            "the verdicts must match finding for finding"
        );
    }

    /// `RowOrder::Key` through the Arrow door (#1008), including a DICT-defined
    /// group whose DICT arrives after it: the one-call door reads the DICT
    /// ahead, a session cannot.
    #[test]
    fn key_order_sorts_on_the_arrow_door_and_reads_the_dict_ahead() {
        use arrow::array::StringArray;
        let text_group = |code: &str, cols: &[(&str, &[&str])]| {
            let schema = Schema::new(
                cols.iter()
                    .map(|(h, _)| Field::new(*h, DataType::Utf8, true))
                    .collect::<Vec<_>>(),
            );
            let arrays: Vec<ArrayRef> = cols
                .iter()
                .map(|(_, v)| Arc::new(StringArray::from(v.to_vec())) as ArrayRef)
                .collect();
            let batch = RecordBatch::try_new(Arc::new(schema.clone()), arrays).unwrap();
            arrow_group(code, schema, vec![batch])
        };
        let groups = || {
            vec![
                text_group("PROJ", &[("PROJ_ID", &["P1"])]),
                text_group("LOCA", &[("LOCA_ID", &["BH10", "BH2", "BH1"])]),
                text_group(
                    "XMON",
                    &[("LOCA_ID", &["BH2", "BH1"]), ("XMON_ID", &["A", "A"])],
                ),
                text_group(
                    "DICT",
                    &[
                        ("DICT_TYPE", &["HEADING", "HEADING"]),
                        ("DICT_GRP", &["XMON", "XMON"]),
                        ("DICT_HDNG", &["LOCA_ID", "XMON_ID"]),
                        ("DICT_STAT", &["KEY", "KEY"]),
                    ],
                ),
            ]
        };
        let opts = EmitOpts {
            mode: crate::EmitMode::Report,
            row_order: crate::RowOrder::Key,
            ..EmitOpts::default()
        };
        let column = |bytes: &[u8], code: &str| -> Vec<String> {
            let p = laterite_ags4_validator::parse::parse_bytes(bytes, encoding_rs::UTF_8).unwrap();
            let g = &p.groups[code];
            g.rows
                .iter()
                .map(|r| g.value_at(r, 0).unwrap().to_string())
                .collect()
        };
        let one_call = emit_ags4_from_arrow(groups(), &opts).unwrap().bytes;
        assert_eq!(column(&one_call, "LOCA"), ["BH1", "BH2", "BH10"]);
        assert_eq!(column(&one_call, "XMON"), ["BH1", "BH2"]);

        let dict = Dictionary::bundled(opts.edition);
        let mut session = ArrowEmitSession::new(&opts, &dict);
        for g in groups() {
            session.push(g).unwrap();
        }
        let sessioned = session.finish().unwrap().bytes;
        assert_eq!(column(&sessioned, "LOCA"), ["BH1", "BH2", "BH10"]);
        assert_eq!(column(&sessioned, "XMON"), ["BH2", "BH1"]);
    }

    /// #1205 on the door `build_ags4` takes: a DICT-defined group's TYPE and
    /// UNIT come from the DICT even when it arrives after the group, and a
    /// session fills from a DICT pushed before the group.
    #[test]
    fn a_dict_defined_heading_fills_from_the_dict_on_the_arrow_door() {
        use arrow::array::StringArray;

        fn utf8(code: &str, headings: &[&str], rows: &[&[&str]]) -> ArrowGroup {
            let schema = Schema::new(
                headings
                    .iter()
                    .map(|h| Field::new(*h, DataType::Utf8, true))
                    .collect::<Vec<_>>(),
            );
            let cols: Vec<ArrayRef> = (0..headings.len())
                .map(|i| {
                    Arc::new(StringArray::from(
                        rows.iter().map(|r| r[i]).collect::<Vec<_>>(),
                    )) as ArrayRef
                })
                .collect();
            let batch = RecordBatch::try_new(Arc::new(schema.clone()), cols).expect("valid batch");
            arrow_group(code, schema, vec![batch])
        }
        let proj = || utf8("PROJ", &["PROJ_ID"], &[&["P1"]]);
        let xlab = || utf8("XLAB", &["LOCA_ID", "XLAB_VAL"], &[&["BH1", "1.5"]]);
        let dict = || {
            utf8(
                "DICT",
                &[
                    "DICT_TYPE",
                    "DICT_GRP",
                    "DICT_HDNG",
                    "DICT_STAT",
                    "DICT_DTYP",
                    "DICT_UNIT",
                    "DICT_PGRP",
                ],
                &[
                    &["GROUP", "XLAB", "", "", "", "", "LOCA"],
                    &["HEADING", "XLAB", "XLAB_VAL", "OTHER", "1DP", "kPa", ""],
                ],
            )
        };
        let opts = EmitOpts {
            mode: crate::EmitMode::Report,
            ..EmitOpts::default()
        };
        let meta = |bytes: &[u8]| {
            let p = laterite_ags4_validator::parse::parse_bytes(bytes, encoding_rs::UTF_8).unwrap();
            let g = &p.groups["XLAB"];
            (g.types.clone(), g.units.clone())
        };
        // LOCA_ID: undeclared in XLAB, so the parent LOCA's KEY definition.
        let want = (
            vec!["ID".to_string(), "1DP".to_string()],
            vec![String::new(), "kPa".to_string()],
        );
        let late = emit_ags4_from_arrow(vec![proj(), xlab(), dict()], &opts).unwrap();
        assert_eq!(meta(&late.bytes), want);

        let d = Dictionary::bundled(opts.edition);
        let mut session = ArrowEmitSession::new(&opts, &d);
        for g in [proj(), dict(), xlab()] {
            session.push(g).unwrap();
        }
        assert_eq!(meta(&session.finish().unwrap().bytes), want);
    }

    /// #1391 on the Arrow door: a frame's user-defined headings are written
    /// in the order its DICT lists them, after the standard ones, with the
    /// DICT arriving last — on the one-call door, and on a session handed the
    /// DICT ahead through `look_ahead_dict`.
    #[test]
    fn user_defined_headings_follow_the_dict_on_the_arrow_door() {
        use arrow::array::StringArray;

        fn utf8(code: &str, cols: &[(&str, &str)]) -> ArrowGroup {
            let schema = Schema::new(
                cols.iter()
                    .map(|(h, _)| Field::new(*h, DataType::Utf8, true))
                    .collect::<Vec<_>>(),
            );
            let arrays: Vec<ArrayRef> = cols
                .iter()
                .map(|(_, v)| Arc::new(StringArray::from(vec![*v])) as ArrayRef)
                .collect();
            let batch =
                RecordBatch::try_new(Arc::new(schema.clone()), arrays).expect("valid batch");
            arrow_group(code, schema, vec![batch])
        }
        // Reversed from the order Rules 9 and 18a want.
        let loca = || {
            utf8(
                "LOCA",
                &[
                    ("LOCA_XTRC", "c"),
                    ("LOCA_XTRB", "b"),
                    ("LOCA_ID", "BH1"),
                    ("LOCA_XTRA", "a"),
                ],
            )
        };
        let dict = || {
            let rows = ["LOCA_XTRA", "LOCA_XTRB", "LOCA_XTRC"];
            let schema = Schema::new(
                ["DICT_TYPE", "DICT_GRP", "DICT_HDNG", "DICT_STAT"]
                    .iter()
                    .map(|h| Field::new(*h, DataType::Utf8, true))
                    .collect::<Vec<_>>(),
            );
            let col = |v: &str| Arc::new(StringArray::from(vec![v; rows.len()])) as ArrayRef;
            let batch = RecordBatch::try_new(
                Arc::new(schema.clone()),
                vec![
                    col("HEADING"),
                    col("LOCA"),
                    Arc::new(StringArray::from(rows.to_vec())),
                    col("OTHER"),
                ],
            )
            .expect("valid batch");
            arrow_group("DICT", schema, vec![batch])
        };
        let groups = || vec![utf8("PROJ", &[("PROJ_ID", "P1")]), loca(), dict()];
        let opts = EmitOpts {
            mode: crate::EmitMode::Report,
            ..EmitOpts::default()
        };
        let headings = |bytes: &[u8]| {
            let p = laterite_ags4_validator::parse::parse_bytes(bytes, encoding_rs::UTF_8).unwrap();
            p.groups["LOCA"].headings.clone()
        };
        let want = ["LOCA_ID", "LOCA_XTRA", "LOCA_XTRB", "LOCA_XTRC"];

        let one_call = emit_ags4_from_arrow(groups(), &opts).unwrap();
        assert_eq!(headings(&one_call.bytes), want);
        assert!(
            !one_call.findings.contains_key("AGS Format Rule 7"),
            "{:?}",
            one_call.findings
        );
        let unchecked = emit_ags4_from_arrow_unchecked(groups(), opts.edition).unwrap();
        assert_eq!(unchecked, one_call.bytes);

        let d = Dictionary::bundled(opts.edition);
        let mut session = ArrowEmitSession::new(&opts, &d);
        session.look_ahead_dict(dict());
        for g in groups() {
            session.push(g).unwrap();
        }
        assert_eq!(session.finish().unwrap().bytes, one_call.bytes);

        // Without the look-ahead a session cannot know a DICT still to come.
        let mut blind = ArrowEmitSession::new(&opts, &d);
        for g in groups() {
            blind.push(g).unwrap();
        }
        assert_eq!(
            headings(&blind.finish().unwrap().bytes),
            ["LOCA_ID", "LOCA_XTRC", "LOCA_XTRB", "LOCA_XTRA"]
        );
    }
}
