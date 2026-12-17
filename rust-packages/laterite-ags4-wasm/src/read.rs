//! `read()` — typed Arrow IPC (and typed JSON) for the DuckDB-wasm explorer.
//!
//! AGS4 isn't a format DuckDB reads natively. We parse it in Rust, build ONE
//! correctly-typed Arrow RecordBatch per group, and hand JS the IPC bytes;
//! DuckDB-wasm's `insertArrowFromIPCStream` ingests it as the final typed table
//! — no per-cell JS objects, no staging table, no TRY_CAST.
//!
//! Typing uses the SAME `laterite_ags4_types::{canonical_type, parse_value,
//! parse_datetime}` the native DuckDB conversion uses, off the file's own TYPE
//! row (`convert.rs` does the same), so the explorer casts a file IDENTICALLY to
//! the native conversion — parity by construction.
use crate::boundary::{Kind, Refusal, WasmOptions, decode_opts};
use crate::resolve::{parse_refusal, resolve_encoding};
use laterite_ags4_parse::{ParsedFile, ParsedGroup, parse_bytes_lossless, repeated_heading};
use laterite_ags4_types::ReadTyping;
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// A parsed AGS4 file held in wasm memory as the lightweight string
/// `ParsedFile`. Each group's typed rows are built lazily, one group per call,
/// and dropped once returned — so peak residency is one group, not the whole
/// file typed at once.
#[cfg_attr(
    feature = "arrow",
    doc = "\nTwo doors onto those rows: `arrow_ipc(code)` frames one group as an Arrow\n\
           IPC `RecordBatch` for duckdb-wasm, and `rows_json(code)` returns the\n\
           same values as JSON. Without the `arrow` feature only the second\n\
           exists (#330)."
)]
#[wasm_bindgen]
pub struct ParsedDataset {
    parsed: ParsedFile,
    /// Whether `read` was asked to recover a repeated heading. A group that
    /// still repeats one under it is a group the recovery could not rename,
    /// and is refused in words that do not offer the recovery again.
    recovered: bool,
    /// Whether `read` was asked to drop the extra fields of a DATA row wider
    /// than its headings. Without it such a row refuses its group.
    truncated: bool,
    /// The file's own HEADING row of each group the recovery renamed or whose
    /// names were trimmed (#1416), which is what `text` writes: a recovered or
    /// trimmed name is a reading of the file, not a heading of it, as Python's
    /// and Node's `.text` hold.
    own_headings: Vec<(String, Vec<String>)>,
    /// How `read(…, { xn, u })` types the columns the TYPE row declares `XN`
    /// and `U`: the one shared typing Python and Node ask too (#1255). Both
    /// row doors and `meta` answer it, in every build.
    typing: ReadTyping,
}

ts_section! {
    TS_GROUP_META,
    TS_GROUP_META_SECTION,
    r#"
/** Per-group schema: four PARALLEL arrays, one entry per heading, so
 *  `headings[i]` / `units[i]` / `types[i]` / `sql_types[i]` describe the same
 *  column. `meta()` returns `null` for a code the file does not contain. */
export interface GroupMeta {
  headings: string[];
  units: string[];
  /** AGS TYPE codes from the file's TYPE row (`"2DP"`, `"DT"`, `"ID"`, …). */
  types: string[];
  /** The DuckDB column type each heading lands as (`"DOUBLE"`, `"BIGINT"`,
   *  `"TIMESTAMP"`, `"VARCHAR"`, …) — what the table will report. */
  sql_types: string[];
  /** How many of the group's DATA rows lost values to
   *  `truncateExcessFields`: rows with more fields than headings. `0` when
   *  none did, or when `read` was not asked to truncate. */
  excessRowsTruncated: number;
  /** The heading this group's HEADING row names twice, which stops it being a
   *  table: `rows_json()` and `arrow_ipc()` refuse the group for it. Under
   *  `recoverDuplicateHeadings`, the name the recovery would still repeat.
   *  `null` when nothing stops the group. */
  repeatedHeading: string | null;
}
"#
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "GroupMeta | null")]
    pub type GroupMetaJs;
}

/// Per-group schema for the UI: parallel arrays (one entry per heading).
#[derive(Serialize)]
pub(crate) struct GroupMeta {
    pub(crate) headings: Vec<String>,
    pub(crate) units: Vec<String>,
    /// AGS TYPE codes from the file's TYPE row (e.g. "2DP", "DT", "ID").
    pub(crate) types: Vec<String>,
    /// The DuckDB column type each heading lands as ("DOUBLE", "BIGINT",
    /// "TIMESTAMP", "VARCHAR", …) — what the table will report.
    pub(crate) sql_types: Vec<String>,
    /// The DATA rows a truncating read cut down to the headings. The rows
    /// themselves read without their extra values, so this count is the only
    /// trace a caller has that anything was dropped (#1416).
    #[serde(rename = "excessRowsTruncated")]
    pub(crate) excess_rows_truncated: usize,
    /// The heading that stops the group being a table, which both row doors
    /// refuse it for, or `None`: the engine's answer, so the app's Explore
    /// tab can leave the group out without a second copy of the test (#1440).
    #[serde(rename = "repeatedHeading")]
    pub(crate) repeated_heading: Option<String>,
}

ts_section! {
    TS_NULLED_CELL,
    TS_NULLED_CELL_SECTION,
    r#"
/** A cell that held text and that its typed column holds as null, because
 *  the text does not read as the column's TYPE. `nulled_cells()` returns
 *  them. */
export interface NulledCell {
  /** The source line of its DATA row. */
  line: number;
  /** The heading its column is read under. */
  heading: string;
  /** Its text as written. */
  value: string;
}
"#
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "NulledCell[]")]
    pub type NulledCellsJs;
}

/// One nulled cell, as [`ParsedDataset::nulled_cells`] returns it.
#[derive(Serialize)]
pub(crate) struct NulledCell {
    pub(crate) line: u32,
    pub(crate) heading: String,
    pub(crate) value: String,
}

#[wasm_bindgen]
impl ParsedDataset {
    /// Group codes in file order (the order to load tables in).
    pub fn group_codes(&self) -> Vec<String> {
        self.parsed.group_order.clone()
    }

    /// `{headings, units, types, sql_types}` for one group, or `null` if
    /// the code isn't present.
    pub fn meta(&self, code: &str) -> GroupMetaJs {
        let Some(meta) = self.meta_core(code) else {
            return JsValue::NULL.unchecked_into();
        };
        let serializer = serde_wasm_bindgen::Serializer::json_compatible();
        meta.serialize(&serializer)
            .unwrap_or(JsValue::NULL)
            .unchecked_into()
    }

    /// One group's rows as an Arrow IPC **stream** (Uint8Array), columns
    /// already correctly typed. Built lazily here and dropped on return.
    ///
    /// `keys` (default `false`) prepends the two content-addressed key columns
    /// `_id`/`_parent_id` — the SAME UUIDv8s the wheel / Node / DuckDB
    /// extension produce (via the one shared keychain). Pass `true` when feeding
    /// duckdb-wasm so cross-group joins (`s._parent_id = l._id`) resolve; leave
    /// it off (the default) for a plain typed frame. A custom/passthrough group
    /// carries no keys, so `keys` is a no-op for it. (#303)
    ///
    /// `content_hash` (default `false`) appends a trailing `_content_hash`
    /// value fingerprint (SHA-256 over the typed, blank-normalised heading
    /// values) — the SAME hash Node/Python produce via the one shared
    /// keychain. Unlike `keys` this needs no registry entry, so a
    /// custom/passthrough group still gets a usable `_content_hash` even
    /// without an `_id`. (#448)
    ///
    /// A group whose HEADING row names one heading twice cannot be a table, so
    /// this throws naming the group and the heading, unless `read` was given
    /// `recoverDuplicateHeadings`. The risky fix from `compute_fixes` renames
    /// the repeat; the file's other groups read as usual.
    ///
    /// A group with a DATA row that has more fields than headings throws too,
    /// naming the group and the line as `lat read` does, unless `read` was
    /// given `truncateExcessFields`.
    ///
    /// Behind the `arrow` feature (#330). The Arrow machinery exists to feed
    /// duckdb-wasm; a caller without it wants [`Self::rows_json`], which is
    /// always present.
    #[cfg(feature = "arrow")]
    pub fn arrow_ipc(
        &self,
        code: &str,
        keys: Option<bool>,
        content_hash: Option<bool>,
    ) -> Result<Vec<u8>, Refusal> {
        self.arrow_ipc_core(code, keys.unwrap_or(false), content_hash.unwrap_or(false))
    }

    /// One group's rows as a JSON array-of-arrays.
    #[cfg_attr(
        feature = "arrow",
        doc = "\nThe **non-Arrow** door onto the same data `arrow_ipc` frames. \
               Without the `arrow` feature it is the only one (#330)."
    )]
    ///
    /// Values are born typed, through the SAME cast the native surfaces and
    /// the Arrow door use, off the file's own TYPE and UNIT rows: a `2DP`
    /// heading arrives as a JSON number, a `DT` as a `"yyyy-mm-dd hh:mm:ss"`
    /// string, a blank or unparseable cell as `null`. A `DT` cell reads
    /// through its UNIT: under `hh:mm` or `hh:mm:ss` it is the time alone
    /// (`"12:30:00"`), under `yyyy` or `yyyy-mm` the period's start
    /// (`"2026-03-01 00:00:00"` for `2026-03`), and a value that does not fit
    /// its UNIT is `null`. So this is not "the strings, unparsed" — it is the
    /// same casting decision, serialised differently.
    ///
    /// A **string**, not a JS array. Two reasons, and the second is the real
    /// one: `JSON.parse` on a single string beats building one boxed `JsValue`
    /// per cell across the boundary — the cost the columnar build door exists
    /// to avoid on the way back — and `list_rules` already returns its JSON
    /// that way, so this is the crate's established shape rather than a new
    /// third convention.
    //
    // Both named precedents are ungated on purpose, and this note is `//` not
    // `///` for the same reason: doc comments here are COPIED into the
    // published `.d.ts`, so citing `build_ags4_ipc` or `MergeResult`
    // would point a reader at exports their build does not have — and a note
    // explaining that is housekeeping a consumer should never be shown.
    ///
    /// Rows are positional against [`Self::meta`]'s `headings`, and padded to
    /// its length with `null` when a DATA row is short — so the two zip.
    ///
    /// A group whose HEADING row names one heading twice cannot be a table, so
    /// this throws naming the group and the heading, unless `read` was given
    /// `recoverDuplicateHeadings`. The risky fix from `compute_fixes` renames
    /// the repeat; the file's other groups read as usual.
    ///
    /// A group with a DATA row that has more fields than headings throws too,
    /// naming the group and the line as `lat read` does, unless `read` was
    /// given `truncateExcessFields`.
    pub fn rows_json(&self, code: &str) -> Result<String, Refusal> {
        self.rows_json_core(code)
    }

    /// The cells of one group that held text and read as null, because the
    /// text does not read as the column's TYPE: `n/a` under `0DP`, `1,5`
    /// under `2DP`, a date that does not fit its UNIT, a `YN` that is neither
    /// yes nor no. Each is `{ line, heading, value }`: its source line, the
    /// heading it is read under and its text as written, in file order. A
    /// blank cell is not listed.
    ///
    /// The cast is the typed table's, under `read`'s `xn` and `u`, so under
    /// `xn: "numeric"` an `XN` qualifier such as `<5` is listed. Every build
    /// has it, because it needs no Arrow.
    ///
    /// A group the row doors refuse is refused here in the same words.
    pub fn nulled_cells(&self, code: &str) -> Result<NulledCellsJs, Refusal> {
        crate::boundary::to_js(&self.nulled_cells_core(code)?)
    }

    /// One group's content-addressed keys as a JSON string: an object of two
    /// arrays, one entry per DATA row, `{"_id": [...], "_parent_id": [...]}`
    /// — the SAME UUIDv8s Python's `read(keys=True)`, Node's
    /// `table(code, { keys: true })` and the DuckDB extension give, from the
    /// one shared keychain. A root group's `_parent_id` is `null`. A group
    /// with no KEY headings to mint from (not in the dictionary and not
    /// declared in the file's `DICT`) has no keys, and this is `null`.
    ///
    /// The rows are `rows_json`'s, in its order, so the two zip by index. A
    /// group either row door refuses is refused here in the same words.
    pub fn keys_json(&self, code: &str) -> Result<String, Refusal> {
        self.keys_json_core(code)
    }

    /// One group's `_content_hash` per DATA row as a JSON array of strings —
    /// the SAME value fingerprint Python's `read(content_hash=True)` and
    /// Node's `contentHash` give. It is over the typed, blank-normalised
    /// values and their units, so a formatting-only change (`10.0` against
    /// `10.00` under `2DP`) or a new blank column does not change it. Every
    /// group has one, keys or not.
    ///
    /// The rows are `rows_json`'s, in its order. A group either row door
    /// refuses is refused here in the same words.
    pub fn content_hash_json(&self, code: &str) -> Result<String, Refusal> {
        self.content_hash_json_core(code)
    }

    /// The file as AGS4 text: every group in file order, every field quoted,
    /// CRLF, under the file's own headings (a name `recoverDuplicateHeadings`
    /// gave a repeat is not written). The values are the file's as written,
    /// so a clean file comes back byte for byte. Python's and Node's `.text`.
    ///
    /// A DATA row with more fields than its group has headings cannot be
    /// written back whole, so this throws naming the group and the line,
    /// unless `read` was given `truncateExcessFields`, which writes the row
    /// without its extra values.
    pub fn text(&self) -> Result<String, Refusal> {
        self.text_core()
    }

    /// [`Self::text`] encoded UTF-8: the bytes to save or download. AGS4 is
    /// a text format, so this is `text()` as bytes, whatever encoding `read`
    /// was given. Throws as `text()` does.
    pub fn bytes(&self) -> Result<Vec<u8>, Refusal> {
        self.text_core().map(String::into_bytes)
    }
}

/// The host-testable half of [`ParsedDataset`]. Same methods, plain Rust types —
/// the `#[wasm_bindgen]` block above is now only defaults and error marshalling.
impl ParsedDataset {
    /// The heading that stops a group being a table, or `None` where nothing
    /// does: the parse leaf's one repeated-heading test, asked of the names
    /// the row doors read under. Such a group cannot be a table (AGS4 Rule 7):
    /// two columns would share one name. Under the recovery it is the name the
    /// recovery would still repeat, since `read_core` left the group's names
    /// as written. `meta()` reports it, so a caller holding only the schema
    /// never asks the question again (#1440).
    fn stopping_heading(&self, group: &ParsedGroup) -> Option<String> {
        let heading = repeated_heading(&group.headings)?;
        if !self.recovered {
            return Some(heading.to_string());
        }
        let renamed = laterite_ags4_parse::suffix_repeated_headings(&group.headings);
        Some(repeated_heading(&renamed).unwrap_or(heading).to_string())
    }

    /// Why a group cannot be a table, or `None` where it can. Asked by both
    /// row doors, so they refuse a group alike.
    fn refusal(&self, code: &str, group: &ParsedGroup) -> Option<String> {
        let Some(heading) = self.stopping_heading(group) else {
            return self.excess_refusal(code, group);
        };
        if self.recovered {
            Some(suffix_taken_refusal(code, &heading))
        } else {
            Some(repeated_heading_refusal(code, &heading))
        }
    }

    /// Why a group cannot be read faithfully, or `None` where it can: a DATA
    /// row with more fields than headings, whose extra values belong to no
    /// heading. In the sentence `lat read` refuses it in, naming this
    /// surface's option, unless `read` was given it.
    fn excess_refusal(&self, code: &str, group: &ParsedGroup) -> Option<String> {
        if self.truncated {
            return None;
        }
        let row = group.excess_row(group.headings.len())?;
        Some(laterite_ags4_parse::excess_fields_refusal(
            code,
            row.line,
            row.n_values(),
            group.headings.len(),
            "{ truncateExcessFields: true }",
        ))
    }

    /// The group `code` names, if the row doors may read it: its absence and
    /// its refusal are each door's error, in the same words.
    ///
    /// A code the file does not hold is the caller's argument, as the facade
    /// calls an unknown group code. A group that cannot be read faithfully is
    /// the facade's `Other`, which `lat read` exits 6 for.
    fn readable_group(&self, code: &str) -> Result<&ParsedGroup, Refusal> {
        let group =
            self.parsed.groups.get(code).ok_or_else(|| {
                Kind::InvalidArgument.with(format!("group {code:?} not in dataset"))
            })?;
        match self.refusal(code, group) {
            Some(refusal) => Err(Kind::Other.with(refusal)),
            None => Ok(group),
        }
    }

    /// The `_id`/`_parent_id` of each row of `group`, or `None` where it has
    /// no KEY headings to mint from. One place for `keys_json` and
    /// `arrow_ipc`, so the two cannot give a row different keys.
    fn row_ids(&self, code: &str, group: &ParsedGroup) -> Option<Vec<(String, Option<String>)>> {
        use laterite_ags4_reference::keychain::{group_row_ids, group_row_ids_effective};
        let reg = laterite_ags4_reference::union::registry();
        let cell = |col, row| group.cell(col, row);
        if reg.get(code).is_some() {
            return Some(group_row_ids(
                reg,
                code,
                &group.headings,
                group.rows.len(),
                cell,
            ));
        }
        // Rule 18 (#815): a file-declared group mints from its declared KEY
        // tuple + parent; declared keyless (or undeclared) stays unkeyed. The
        // DICT walk is paid only on this rare branch.
        let fd = laterite_ags4_reference::effective_dict::FileDict::from_parsed(&self.parsed);
        let v = group_row_ids_effective(reg, &fd, code, &group.headings, group.rows.len(), cell);
        (!v.is_empty()).then_some(v)
    }

    /// The `_content_hash` of each row of `group`: needs no registry entry, so
    /// every group has one.
    fn content_hashes(code: &str, group: &ParsedGroup) -> Vec<String> {
        laterite_ags4_reference::keychain::group_content_hashes(
            code,
            &group.headings,
            &group.units,
            &group.types,
            group.rows.len(),
            |col, row| group.cell(col, row),
        )
    }

    /// The core of [`ParsedDataset::keys_json`].
    fn keys_json_core(&self, code: &str) -> Result<String, Refusal> {
        let group = self.readable_group(code)?;
        let keys = self.row_ids(code, group).map(|ids| {
            let (id, parent): (Vec<_>, Vec<_>) = ids.into_iter().unzip();
            serde_json::json!({ "_id": id, "_parent_id": parent })
        });
        serde_json::to_string(&keys)
            .map_err(|e| Kind::Other.with(format!("keys json for {code}: {e}")))
    }

    /// The core of [`ParsedDataset::content_hash_json`].
    fn content_hash_json_core(&self, code: &str) -> Result<String, Refusal> {
        let group = self.readable_group(code)?;
        serde_json::to_string(&Self::content_hashes(code, group))
            .map_err(|e| Kind::Other.with(format!("content hash json for {code}: {e}")))
    }

    /// The core of [`ParsedDataset::text`]: the writer Python's `.text` uses
    /// (`canonical_matrix_blocks` + `write_ags4_matrix`), over the file's own
    /// headings, refusing a row with fields its headings cannot hold as
    /// Python and Node do. A repeated heading is not refused: written under
    /// the file's own headings it is the file as it was.
    fn text_core(&self) -> Result<String, Refusal> {
        for code in &self.parsed.group_order {
            if let Some(group) = self.parsed.groups.get(code)
                && let Some(refusal) = self.excess_refusal(code, group)
            {
                return Err(Kind::Other.with(refusal));
            }
        }
        let mut blocks = laterite_ags4_emit::canonical_matrix_blocks(&self.parsed);
        for (code, matrix) in &mut blocks {
            if let Some((_, own)) = self.own_headings.iter().find(|(c, _)| c == code)
                && let Some(heading) = matrix.first_mut()
            {
                heading.truncate(1);
                heading.extend(own.iter().cloned());
            }
        }
        let mut out = Vec::new();
        laterite_ags4_emit::write_ags4_matrix(&mut out, &blocks, false)
            .map_err(|e| Kind::Emit.with(e.to_string()))?;
        String::from_utf8(out).map_err(|e| Kind::Emit.with(format!("AGS4 text is not UTF-8: {e}")))
    }

    /// The core of [`ParsedDataset::meta`]: `None` for a code the file does not
    /// contain, which the caller renders as JS `null`.
    ///
    /// The parallel-array contract lives here — `headings[i]` / `units[i]` /
    /// `types[i]` / `sql_types[i]` describe the same column, and a file whose
    /// UNIT or TYPE row is SHORTER than its HEADING row (common, and legal
    /// enough to reach the explorer) must still produce four arrays of equal
    /// length. That padding — `""` for a missing unit, `"X"` for a missing type
    /// — is the reason this is not a one-liner, and it was unreachable from a
    /// test while it sat behind a `GroupMetaJs` return.
    fn meta_core(&self, code: &str) -> Option<GroupMeta> {
        let group = self.parsed.groups.get(code)?;
        let n = group.headings.len();
        let types: Vec<String> = (0..n)
            .map(|i| {
                group
                    .types
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| "X".to_string())
            })
            .collect();
        let units: Vec<String> = (0..n)
            .map(|i| group.units.get(i).cloned().unwrap_or_default())
            .collect();
        // Unit-aware, like the IPC this meta describes: a `DT` column declared
        // `hh:mm` is TIME, and labelling it TIMESTAMP would render its times
        // of day as 1970-01-01 instants in the grid (#999).
        // And typing-aware: a column read numeric under `xn` / `u` is DOUBLE.
        let sql_types = types
            .iter()
            .zip(&units)
            .map(|(t, u)| self.typing.sql_type_for_unit(t, u).to_string())
            .collect();
        // Without truncation such a row refuses the group instead, so there is
        // nothing dropped to count.
        let excess_rows_truncated = if self.truncated {
            group.rows.iter().filter(|r| r.n_values() > n).count()
        } else {
            0
        };
        Some(GroupMeta {
            headings: group.headings.clone(),
            units,
            sql_types,
            types,
            excess_rows_truncated,
            repeated_heading: self.stopping_heading(group),
        })
    }

    /// The core of [`ParsedDataset::rows_json`].
    ///
    /// The padding is the part worth testing, and it is the same decision
    /// [`Self::meta_core`] makes one row up: a missing TYPE reads as `"X"`
    /// (free text — the safe assumption, since nothing in the file said the
    /// column was numeric), and a short DATA row pads with `null` rather than
    /// coming back narrow. Both keep this positional against `meta`'s parallel
    /// arrays, which is the contract a consumer zips the two by.
    fn rows_json_core(&self, code: &str) -> Result<String, Refusal> {
        let group = self.readable_group(code)?;
        let cols = group.headings.len();
        let rows: Vec<serde_json::Value> = (0..group.rows.len())
            .map(|row| {
                serde_json::Value::Array(
                    (0..cols)
                        .map(|col| {
                            let ags_type = group.types.get(col).map_or("X", String::as_str);
                            let unit = group.units.get(col).map_or("", String::as_str);
                            // `cell` yields None past the end of a short row,
                            // and the cast maps None -> Null: the padding
                            // falls out of the shared cast rather than being a
                            // second rule written here. Under the same typing
                            // and UNIT the Arrow door builds with, so the two
                            // agree, a `DT` cell included (#1461).
                            self.typing
                                .parse_value_for_unit(group.cell(col, row), ags_type, unit)
                        })
                        .collect(),
                )
            })
            .collect();
        serde_json::to_string(&rows)
            .map_err(|e| Kind::Other.with(format!("rows json for {code}: {e}")))
    }

    /// The core of [`ParsedDataset::nulled_cells`]: the one shared answer
    /// (`ReadTyping::nulled_cells`) under this dataset's typing, each cell
    /// named by its line, its heading and its text (#1458).
    fn nulled_cells_core(&self, code: &str) -> Result<Vec<NulledCell>, Refusal> {
        let group = self.readable_group(code)?;
        let cell = |col, row| group.cell(col, row);
        Ok(self
            .typing
            .nulled_cells(
                group.headings.len(),
                &group.types,
                &group.units,
                group.rows.len(),
                cell,
            )
            .into_iter()
            .map(|(row, col)| NulledCell {
                line: group.rows[row].line,
                heading: group.headings[col].clone(),
                value: cell(col, row).unwrap_or_default().to_string(),
            })
            .collect())
    }

    /// The core of [`ParsedDataset::arrow_ipc`], with the two flags already
    /// defaulted.
    #[cfg(feature = "arrow")]
    fn arrow_ipc_core(
        &self,
        code: &str,
        keys: bool,
        content_hash: bool,
    ) -> Result<Vec<u8>, Refusal> {
        let group = self.readable_group(code)?;

        // Typed columns + IPC framing both come from laterite-ags4-types now
        // (`ipc::build_group_ipc_synth` = the shared `arrow_cols` cast + StreamWriter,
        // `_id`/`_parent_id` col 0/1, `_content_hash` trailing) — the SAME
        // composition the napi host frames, so the browser, Node and Python type
        // a file byte-identically by construction. Framed here only for
        // duckdb-wasm.
        let ids = if keys {
            self.row_ids(code, group)
        } else {
            None
        };
        let hashes = content_hash.then(|| Self::content_hashes(code, group));
        // The UNIT row travels too: a `DT` column declared `hh:mm` or
        // `yyyy-mm` can only be typed against it (#999).
        let buf = laterite_ags4_types::ipc::build_group_ipc_with(
            &laterite_ags4_types::arrow_cols::SynthColumns {
                ids: ids.as_deref(),
                hashes: hashes.as_deref(),
            },
            &group.headings,
            &group.types,
            &group.units,
            self.typing,
            group.rows.len(),
            |col, row| group.cell(col, row),
        )
        .map_err(|e| Kind::Other.with(format!("arrow ipc for {code}: {e}")))?;
        Ok(buf)
    }
}

/// The refusal for a group that repeats `heading`: Python's and Node's words,
/// but for the fix, which this surface spells as a pair of calls.
pub(crate) fn repeated_heading_refusal(code: &str, heading: &str) -> String {
    format!(
        "{}; the other groups in this file read as usual.",
        repeated_heading_cause(code, heading)
    )
}

/// The same refusal from `ags4_to_xlsx`, which refuses the whole file rather
/// than the one group, so it cannot say the other groups read (#1420).
#[cfg(feature = "excel")]
pub(crate) fn repeated_heading_export_refusal(code: &str, heading: &str) -> String {
    format!("{}.", repeated_heading_cause(code, heading))
}

/// What both refusals say, up to what becomes of the rest of the file.
fn repeated_heading_cause(code: &str, heading: &str) -> String {
    format!(
        "group '{code}' repeats the heading '{heading}' (AGS4 Rule 7), so it \
         cannot be read as a table: two columns would share one name. Applying \
         the risky fix from compute_fixes() renames the repeat"
    )
}

/// The refusal for a group `read` was asked to recover and could not: the name
/// the recovery gives a repeat, `heading`, is a heading of the group already.
/// The sentence above would offer the recovery again, so this one offers only
/// the fix, as `lat read` does under its flag.
fn suffix_taken_refusal(code: &str, heading: &str) -> String {
    format!(
        "group '{code}' cannot be read as a table even with \
         recoverDuplicateHeadings: the name it gives a repeated heading, \
         '{heading}', is already a heading of the group (AGS4 Rule 7). Applying \
         the risky fix from compute_fixes() renames the repeat; the other groups \
         in this file read as usual."
    )
}

/// Parse AGS4 bytes into a typed dataset for the explorer. Validation is
/// a separate concern (`validate`); this is permissive — it builds typed
/// columns for whatever parsed, so the explorer works even on a file with
/// findings. Only an unparseable-as-AGS4 input returns `Err`.
///
/// `opts` is a `ReadOptions` object; every field is optional, so `read(data)`
/// is a complete call, and an unrecognised key is refused by name.
/// `recoverDuplicateHeadings` reads a group whose HEADING row names one heading
/// twice with the 2nd..nth occurrence renamed `NAME__2`, `NAME__3`, …, as `lat
/// read --recover-duplicate-headings` does, in `meta` and in both row doors.
/// `truncateExcessFields` reads a DATA row with more fields than its group has
/// headings without the extra values, as `lat read --truncate-excess-fields`
/// does. Without them both row doors refuse such a group; `meta` still
/// describes it. `xn` / `u` (`"string"` default, or `"numeric"`) read the
/// columns the TYPE row declares `XN` / `U` as numbers, in both row doors.
#[wasm_bindgen]
pub fn read(
    data: &[u8],
    encoding_label: Option<String>,
    opts: Option<ReadOptionsJs>,
) -> Result<ParsedDataset, Refusal> {
    console_error_panic_hook::set_once();
    let o: ReadOptions = decode_opts(opts.map(JsValue::from))?;
    // Refused before the parse, so a mistyped mode costs no read.
    let typing = o.typing()?;
    let mut ds = read_core_with(
        data,
        encoding_label.as_deref(),
        o.recover_duplicate_headings,
        o.truncate_excess_fields,
    )?;
    ds.typing = typing;
    Ok(ds)
}

/// `read`'s named options: the two read recoveries `lat read` has, both off,
/// and the two read modes, both `"string"`.
#[cfg_attr(test, derive(serde::Serialize))]
#[derive(serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ReadOptions {
    recover_duplicate_headings: bool,
    truncate_excess_fields: bool,
    xn: Option<String>,
    u: Option<String>,
}

impl ReadOptions {
    /// The shared typing `xn` / `u` name, refused in the shared words.
    fn typing(&self) -> Result<ReadTyping, Refusal> {
        ReadTyping::from_names(self.xn.as_deref(), self.u.as_deref())
            .map_err(|e| Kind::InvalidArgument.with(format!("{}: {e}", Self::WHAT)))
    }
}

impl WasmOptions for ReadOptions {
    const KEYS: &'static [&'static str] = &[
        "recoverDuplicateHeadings",
        "truncateExcessFields",
        "xn",
        "u",
    ];
    const WHAT: &'static str = "read options";
}

#[wasm_bindgen(typescript_custom_section)]
const TS_READ_OPTIONS: &'static str = r#"
/** Named options for `read`, every one optional. The two recoveries are off by
 *  default, and each is for reading the data out of a broken file, as `lat
 *  read`'s flag of the same name does. */
export interface ReadOptions {
  /** Read a group whose HEADING row names one heading twice, with the second
   *  and later uses renamed `NAME__2`, `NAME__3`, … (not AGS4 headings).
   *  Without it both row doors refuse that group. */
  recoverDuplicateHeadings?: boolean;
  /** Read a DATA row with more fields than its group has headings without the
   *  extra values. Without it both row doors refuse that group, naming the
   *  line. */
  truncateExcessFields?: boolean;
  /** How columns the file's TYPE row declares `XN` read, in both row doors:
   *  `"string"` (default) keeps the text, `"numeric"` reads them as numbers
   *  (`DOUBLE`), a value that is not a finite number (`NP`, `<5`, `nan`,
   *  `inf`) becoming null. A blank TYPE cell reads as text. `text` still
   *  writes each cell as the source had it. */
  xn?: "string" | "numeric";
  /** `xn` for columns the TYPE row declares `U`. A `U` value's written form
   *  states its accuracy (`12.50` is not `12.5`), so the default keeps it. */
  u?: "string" | "numeric";
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "ReadOptions")]
    pub type ReadOptionsJs;
}

/// The host-testable core of [`read`] as called without the recovery. The
/// `ParseError` → `ValidatorError` bridge is the point: an unparseable file
/// must report the SAME text here as it does from `validate`, and only this
/// conversion makes that true.
#[cfg(test)]
fn read_core(data: &[u8], encoding_label: Option<&str>) -> Result<ParsedDataset, Refusal> {
    read_core_with(data, encoding_label, false, false)
}

/// `data` parsed as `read` parses it, refused in `read`'s words: lossless, so
/// a byte the encoding does not decode is not AGS4 rather than U+FFFD (#1377).
/// One copy for every door that refuses what `read` refuses (#1382), so none
/// can word it differently, and the slim build carries the path once.
pub(crate) fn parse_as_read(
    data: &[u8],
    encoding: &'static encoding_rs::Encoding,
) -> Result<ParsedFile, Refusal> {
    parse_bytes_lossless(data, encoding).map_err(parse_refusal)
}

/// The first DATA row, across `files`, with more fields than its group has
/// headings, refused in `read`'s words unless `truncateExcessFields`: `diff`
/// and `merge` bind cells by heading as `read` does, so they would otherwise
/// compare or merge the row without its extra values and say nothing (#1416).
#[cfg(any(feature = "diff", feature = "merge"))]
pub(crate) fn refuse_excess_fields(files: &[&ParsedFile], truncate: bool) -> Result<(), Refusal> {
    if truncate {
        return Ok(());
    }
    match files.iter().find_map(|pf| {
        laterite_ags4_parse::first_excess_fields_refusal(pf, "{ truncateExcessFields: true }")
    }) {
        Some(refusal) => Err(Kind::Other.with(refusal)),
        None => Ok(()),
    }
}

/// The host-testable core of [`read`].
fn read_core_with(
    data: &[u8],
    encoding_label: Option<&str>,
    recover_duplicate_headings: bool,
    truncate_excess_fields: bool,
) -> Result<ParsedDataset, Refusal> {
    let encoding = resolve_encoding(encoding_label)?;
    // Lossless: a byte the encoding does not decode is refused as not AGS4, not
    // replaced, as every other surface's `read` refuses it (#1377). `validate`
    // keeps its lossy decode, which is how it reports the byte under Rule 1.
    let mut parsed = parse_as_read(data, encoding)?;
    let mut own_headings = Vec::new();
    for (code, group) in &mut parsed.groups {
        // Each name trimmed, as `lat read` reads it (#1416), before any test
        // for a repeat, so a padded name and a plain one are one name.
        let trimmed = laterite_ags4_parse::trimmed_headings(&group.headings);
        let base = trimmed.as_deref().unwrap_or(&group.headings);
        // A recovery that would still repeat a name renames nothing; the row
        // doors refuse the group.
        let renamed = (recover_duplicate_headings && repeated_heading(base).is_some())
            .then(|| laterite_ags4_parse::suffix_repeated_headings(base))
            .filter(|renamed| repeated_heading(renamed).is_none());
        if let Some(names) = renamed.or(trimmed) {
            own_headings.push((code.clone(), std::mem::replace(&mut group.headings, names)));
        }
    }
    Ok(ParsedDataset {
        parsed,
        recovered: recover_duplicate_headings,
        truncated: truncate_excess_fields,
        own_headings,
        typing: ReadTyping::default(),
    })
}

#[cfg(test)]
mod tests {
    //! Parity-by-construction guard for `read()`'s typed-Arrow path.
    //!
    //! The shared column builder is the whole casting surface (the
    //! `#[wasm_bindgen]` wrappers only marshal it), and it casts through the
    //! SAME `laterite_ags4_types` entry points the native DuckDB conversion
    //! uses — so these assert the browser's types, and the native surface's, in
    //! one place.
    use super::*;
    use crate::build::{BuildOptions, build_ags4_core};
    use crate::testdata::{CLEAN, LOCA_A, err};
    use laterite_ags4_parse::parse_bytes;
    use laterite_ags4_types::sql_type;
    use laterite_ags4_validator::ValidatorError;

    // `Array` provides `is_null`/`len`; ArrayRef/DataType/TimeUnit assert the
    // shape of what the shared laterite-ags4-types builder hands back.
    //
    // The gates go on the individual items rather than the `mod`: the JSON row
    // door and `read_core` itself are ungated, so gating the whole block would
    // take them out of a slim test run along with Arrow.
    #[cfg(feature = "arrow")]
    use arrow::array::{
        Array, ArrayRef, BooleanArray, Float64Array, Int64Array, StringArray,
        TimestampMicrosecondArray,
    };
    #[cfg(feature = "arrow")]
    use arrow::datatypes::{DataType, TimeUnit};
    #[cfg(feature = "arrow")]
    use chrono::NaiveDate;

    // Exercises every canonical category: ID/X -> Utf8, 2DP -> Float64,
    // DT -> Timestamp (full datetime, date-only -> midnight, empty ->
    // null), 0DP -> Int64, YN -> Bool. BH03's blank coords/dates check
    // the null path; SAMP is a child group with a YN column.
    #[cfg(feature = "arrow")]
    const FIXTURE: &[u8] = b"\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\",\"LOCA_STAR\",\"LOCA_ENDD\",\"LOCA_REM\"\r\n\
\"UNIT\",\"\",\"m\",\"yyyy-mm-dd\",\"yyyy-mm-dd\",\"\"\r\n\
\"TYPE\",\"ID\",\"2DP\",\"DT\",\"DT\",\"X\"\r\n\
\"DATA\",\"BH01\",\"523145.67\",\"2020-08-18 09:30:00\",\"2020-08-19\",\"first\"\r\n\
\"DATA\",\"BH02\",\"523200.00\",\"2020-08-20\",\"\",\"second\"\r\n\
\"DATA\",\"BH03\",\"\",\"\",\"\",\"third\"\r\n\
\r\n\
\"GROUP\",\"GEOL\"\r\n\
\"HEADING\",\"LOCA_ID\",\"GEOL_STAT\"\r\n\
\"UNIT\",\"\",\"\"\r\n\
\"TYPE\",\"ID\",\"0DP\"\r\n\
\"DATA\",\"BH01\",\"1\"\r\n\
\"DATA\",\"BH01\",\"2\"\r\n\
\r\n\
\"GROUP\",\"SAMP\"\r\n\
\"HEADING\",\"LOCA_ID\",\"SAMP_DEPTH_OK\"\r\n\
\"UNIT\",\"\",\"\"\r\n\
\"TYPE\",\"ID\",\"YN\"\r\n\
\"DATA\",\"BH01\",\"Y\"\r\n\
\"DATA\",\"BH01\",\"N\"\r\n";

    #[cfg(feature = "arrow")]
    fn parsed() -> ParsedFile {
        parse_bytes(FIXTURE, encoding_rs::UTF_8).expect("fixture parses")
    }

    /// Build the typed column for `group`'s heading `name`, returning the
    /// array + its `DataType`. Routes through the shared laterite-ags4-types builder
    /// (the production path), feeding it this column's cells.
    #[cfg(feature = "arrow")]
    fn column(file: &ParsedFile, group: &str, name: &str) -> (ArrayRef, DataType) {
        let g = &file.groups[group];
        let col = g.headings.iter().position(|h| h == name).expect("heading");
        let ags_type = &g.types[col];
        laterite_ags4_types::arrow_cols::build_column(g.rows.len(), ags_type, |row| {
            g.cell(col, row)
        })
    }

    #[cfg(feature = "arrow")]
    fn micros(y: i32, m: u32, d: u32, hh: u32, mm: u32, ss: u32) -> i64 {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(hh, mm, ss)
            .unwrap()
            .and_utc()
            .timestamp_micros()
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn id_and_x_are_utf8() {
        let file = parsed();
        for name in ["LOCA_ID", "LOCA_REM"] {
            let (arr, dt) = column(&file, "LOCA", name);
            assert_eq!(dt, DataType::Utf8, "{name}");
            assert!(arr.as_any().is::<StringArray>());
        }
        let (rem, _) = column(&file, "LOCA", "LOCA_REM");
        let rem = rem.as_any().downcast_ref::<StringArray>().unwrap();
        assert_eq!(rem.value(0), "first");
        assert_eq!(rem.value(2), "third");
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn two_dp_is_float64_with_nulls() {
        let file = parsed();
        let (arr, dt) = column(&file, "LOCA", "LOCA_NATE");
        assert_eq!(dt, DataType::Float64);
        let a = arr.as_any().downcast_ref::<Float64Array>().unwrap();
        assert_eq!(a.value(0), 523145.67);
        assert_eq!(a.value(1), 523200.00);
        assert!(a.is_null(2), "blank 2DP cell -> null");
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn dt_is_timestamp_full_dateonly_and_null() {
        let file = parsed();
        let (star, dt) = column(&file, "LOCA", "LOCA_STAR");
        assert_eq!(dt, DataType::Timestamp(TimeUnit::Microsecond, None));
        let star = star
            .as_any()
            .downcast_ref::<TimestampMicrosecondArray>()
            .unwrap();
        // full datetime kept; date-only promoted to midnight; blank null.
        assert_eq!(star.value(0), micros(2020, 8, 18, 9, 30, 0));
        assert_eq!(star.value(1), micros(2020, 8, 20, 0, 0, 0));
        assert!(star.is_null(2));

        let (end, _) = column(&file, "LOCA", "LOCA_ENDD");
        let end = end
            .as_any()
            .downcast_ref::<TimestampMicrosecondArray>()
            .unwrap();
        assert_eq!(end.value(0), micros(2020, 8, 19, 0, 0, 0));
        assert!(end.is_null(1), "blank DT cell -> null");
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn zero_dp_is_int64() {
        let file = parsed();
        let (arr, dt) = column(&file, "GEOL", "GEOL_STAT");
        assert_eq!(dt, DataType::Int64);
        let a = arr.as_any().downcast_ref::<Int64Array>().unwrap();
        assert_eq!(a.value(0), 1);
        assert_eq!(a.value(1), 2);
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn yn_is_bool() {
        let file = parsed();
        let (arr, dt) = column(&file, "SAMP", "SAMP_DEPTH_OK");
        assert_eq!(dt, DataType::Boolean);
        let a = arr.as_any().downcast_ref::<BooleanArray>().unwrap();
        assert!(a.value(0));
        assert!(!a.value(1));
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn ragged_short_row_yields_nulls_not_panic() {
        // A data row shorter than the heading count must null the missing
        // tail columns, never panic or misalign — the explorer has to
        // survive malformed real-world files.
        let bytes = b"\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\"\r\n\
\"UNIT\",\"\",\"m\"\r\n\
\"TYPE\",\"ID\",\"2DP\"\r\n\
\"DATA\",\"BH01\"\r\n";
        let file = parse_bytes(bytes, encoding_rs::UTF_8).unwrap();
        let (arr, _) = column(&file, "LOCA", "LOCA_NATE");
        let a = arr.as_any().downcast_ref::<Float64Array>().unwrap();
        assert_eq!(a.len(), 1);
        assert!(a.is_null(0));
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn a_time_of_day_dt_column_is_time64_in_the_ipc_and_time_in_the_meta() {
        // #999: the browser gets the same typing as the native read, and the
        // meta the grid formats by must agree with the IPC it describes.
        use arrow::array::Time64MicrosecondArray;
        const SRC: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_TIME\"\r\n\
\"UNIT\",\"\",\"hh:mm\"\r\n\"TYPE\",\"ID\",\"DT\"\r\n\"DATA\",\"P1\",\"09:15\"\r\n";
        let ds = ParsedDataset {
            parsed: parse_bytes(SRC, encoding_rs::UTF_8).expect("parses"),
            recovered: false,
            truncated: false,
            own_headings: Vec::new(),
            typing: ReadTyping::default(),
        };
        assert_eq!(ds.meta_core("PROJ").unwrap().sql_types, ["VARCHAR", "TIME"]);
        let ipc = ds.arrow_ipc_core("PROJ", false, false).unwrap();
        let mut r =
            arrow::ipc::reader::StreamReader::try_new(std::io::Cursor::new(ipc), None).unwrap();
        let batch = r.next().unwrap().unwrap();
        let col = batch.column(batch.schema().index_of("PROJ_TIME").unwrap());
        assert_eq!(col.data_type(), &DataType::Time64(TimeUnit::Microsecond));
        let t = col
            .as_any()
            .downcast_ref::<Time64MicrosecondArray>()
            .unwrap();
        assert_eq!(t.value(0), (9 * 3600 + 15 * 60) * 1_000_000);
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn arrow_ipc_keys_match_the_shared_golden_and_default_strips() {
        // SAME fixture + golden UUIDv8s as the Python (test_content_keys.py) and
        // Node (p3-content-keys.test.ts) tests — the ids come from the ONE shared
        // keychain, so matching here proves the wasm produces byte-identical keys
        // (a cross-surface parity check, ahead of Phase 6's full proof). (#303)
        const SRC: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\
\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"PROJ_ID\"\r\n\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"ID\"\r\n\"DATA\",\"BH1\",\"P1\"\r\n";
        let ds = ParsedDataset {
            parsed: parse_bytes(SRC, encoding_rs::UTF_8).expect("parses"),
            recovered: false,
            truncated: false,
            own_headings: Vec::new(),
            typing: ReadTyping::default(),
        };

        // First-row string cell of `col` in an IPC stream, or None (missing col / null).
        let first = |ipc: &[u8], col: &str| -> Option<String> {
            let mut r =
                arrow::ipc::reader::StreamReader::try_new(std::io::Cursor::new(ipc.to_vec()), None)
                    .unwrap();
            let batch = r.next().unwrap().unwrap();
            let i = batch.schema().index_of(col).ok()?;
            let a = batch
                .column(i)
                .as_any()
                .downcast_ref::<StringArray>()
                .unwrap();
            if a.is_null(0) {
                None
            } else {
                Some(a.value(0).to_string())
            }
        };

        // keys=true → the golden UUIDv8s; child._parent_id links to parent._id;
        // a root group's _parent_id is NULL.
        // `unwrap_or_else(|_| panic!(…))`, NOT `.expect(…)`: the error is a
        // `JsError`, which does not implement `Debug`, so `.expect()` will not
        // compile. This read `.ok().expect(…)` for that reason and clippy's
        // `ok_expect` fires on it — but taking clippy's suggestion literally
        // breaks the build, so the escape is to drop the error explicitly.
        let proj = ds
            .arrow_ipc("PROJ", Some(true), None)
            .unwrap_or_else(|_| panic!("PROJ keyed"));
        let loca = ds
            .arrow_ipc("LOCA", Some(true), None)
            .unwrap_or_else(|_| panic!("LOCA keyed"));
        assert_eq!(
            first(&proj, "_id").as_deref(),
            Some("ac30a95d-e0ca-85f9-83c8-37a64af2762b"),
        );
        assert_eq!(
            first(&loca, "_id").as_deref(),
            Some("a7025a6f-d9b8-83b6-8fad-81c0c744edbc"),
        );
        assert_eq!(
            first(&loca, "_parent_id").as_deref(),
            Some("ac30a95d-e0ca-85f9-83c8-37a64af2762b"),
        );
        assert_eq!(first(&proj, "_parent_id"), None);

        // The default (no keys) strips: a plain frame carries no `_id` column.
        let plain = ds
            .arrow_ipc("PROJ", None, None)
            .unwrap_or_else(|_| panic!("PROJ plain"));
        assert!(
            first(&plain, "_id").is_none(),
            "default arrow_ipc must not carry _id",
        );
    }

    // ---------------------------------------------------------------
    // read_core + ParsedDataset
    // ---------------------------------------------------------------

    #[test]
    fn reading_with_an_unknown_encoding_is_refused() {
        let msg = err(read_core(CLEAN, Some("klingon-1")));
        assert!(!msg.is_empty(), "an unknown encoding must be reported");
    }

    /// Each way `read` and its row doors refuse, in the facade's kind and the
    /// exit code `lat read` gives the same file (#1298): the cases xcheck
    /// holds every surface to, plus the two argument mistakes.
    #[test]
    fn each_read_refusal_carries_the_facades_kind() {
        use crate::testdata::refused;
        macro_rules! input {
            ($f:literal) => {
                include_bytes!(concat!("../../laterite-ags4-xcheck/cases/inputs/", $f))
            };
        }
        assert_eq!(
            refused(read_core(input!("refuse_empty.ags"), None)),
            ("not_ags4", 4)
        );
        assert_eq!(
            refused(read_core(input!("refuse_ags3.ags"), None)),
            ("unsupported_edition", 4)
        );
        assert_eq!(
            refused(read_core(input!("refuse_not_utf8.ags"), None)),
            ("not_ags4", 4)
        );
        assert_eq!(
            refused(read_core(CLEAN, Some("klingon-1"))),
            ("invalid_argument", 5)
        );
        let ds = read_core(CLEAN, None).expect("reads");
        assert_eq!(refused(ds.rows_json_core("NOPE")), ("invalid_argument", 5));
        // A group that reads but not as a table: no shared token names it, so
        // it is the facade's `Other`, which `lat read` exits 6 for.
        for (fixture, at) in [
            (&input!("excess_fields.ags")[..], "excess"),
            (&input!("repeated_heading.ags")[..], "repeated"),
        ] {
            let ds = read_core(fixture, None).expect("the file opens");
            assert_eq!(refused(ds.rows_json_core("LOCA")), ("error", 6), "{at}");
            assert_eq!(refused(ds.keys_json_core("LOCA")), ("error", 6), "{at}");
        }
        let ds = read_core(input!("excess_fields.ags"), None).expect("the file opens");
        assert_eq!(refused(ds.text_core()), ("error", 6));
    }

    #[test]
    fn an_unreadable_file_reports_the_validator_error_text() {
        // The ParseError -> ValidatorError bridge. It exists so an unparseable
        // file says the same thing here as it does from `validate`; without the
        // conversion the browser would show two different messages for one
        // problem depending on which door the user came through.
        let msg = err(read_core(b"nothing resembling ags4", None));
        let via_validate = ValidatorError::from(
            parse_bytes(b"nothing resembling ags4", encoding_rs::UTF_8)
                .expect_err("must not parse"),
        )
        .to_string();
        assert_eq!(
            msg, via_validate,
            "read and validate must agree on the text"
        );
    }

    #[test]
    fn group_codes_come_back_in_file_order() {
        // The explorer loads tables in this order, and PROJ must land before its
        // children — an alphabetical sort would put LOCA first and break the
        // foreign keys on insert.
        let ds = read_core(LOCA_A, None).expect("reads");
        assert_eq!(
            ds.group_codes(),
            vec!["PROJ".to_string(), "LOCA".to_string()]
        );
    }

    #[test]
    fn meta_is_none_for_a_group_the_file_lacks() {
        let ds = read_core(LOCA_A, None).expect("reads");
        assert!(ds.meta_core("SAMP").is_none());
    }

    #[test]
    fn meta_returns_four_arrays_of_equal_length() {
        let ds = read_core(LOCA_A, None).expect("reads");
        let m = ds.meta_core("LOCA").expect("LOCA is present");
        let n = m.headings.len();
        assert_eq!(n, 2);
        assert_eq!(m.units.len(), n);
        assert_eq!(m.types.len(), n);
        assert_eq!(m.sql_types.len(), n);
    }

    #[test]
    fn a_short_unit_or_type_row_is_padded_not_truncated() {
        // The parallel-array contract is what the UI indexes by, so a file whose
        // UNIT/TYPE rows are shorter than its HEADING row must still yield four
        // equal-length arrays. Truncating instead would silently mislabel every
        // column after the short one.
        let ragged: &[u8] = b"\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\",\"LOCA_REM\"\r\n\
\"UNIT\",\"\"\r\n\
\"TYPE\",\"ID\"\r\n\
\"DATA\",\"BH01\",\"1.00\",\"note\"\r\n";
        let ds = read_core(ragged, None).expect("reads");
        let m = ds.meta_core("LOCA").expect("LOCA is present");
        assert_eq!(m.headings.len(), 3);
        assert_eq!(m.units.len(), 3, "units must pad to the heading count");
        assert_eq!(m.types.len(), 3, "types must pad to the heading count");
        // A missing TYPE becomes "X" (free text), which is the safe assumption —
        // it casts to VARCHAR rather than guessing a numeric column.
        assert_eq!(m.types[2], "X");
        assert_eq!(m.units[2], "");
        assert_eq!(m.sql_types[2], sql_type("X"));
    }

    #[test]
    fn sql_types_are_derived_from_the_files_own_type_row() {
        // Parity by construction: the explorer must report the column types the
        // native DuckDB conversion would produce, and both read them off the
        // file's TYPE row through the same `sql_type`.
        let ds = read_core(LOCA_A, None).expect("reads");
        let m = ds.meta_core("LOCA").expect("LOCA is present");
        assert_eq!(m.types, vec!["ID".to_string(), "2DP".to_string()]);
        assert_eq!(
            m.sql_types,
            vec![sql_type("ID").to_string(), sql_type("2DP").to_string()]
        );
    }

    // --- rows_json: the non-Arrow read door (#330) ------------------------
    //
    // These are the tests that matter for the slim build: without `arrow` this
    // is the ONLY way data leaves `read`, so "born typed" has to be true here
    // and not merely inherited from the Arrow path's reputation.

    #[test]
    fn rows_json_names_the_group_it_could_not_find() {
        // Same contract as arrow_ipc_core's: name the code, don't return empty.
        let ds = read_core(LOCA_A, None).expect("reads");
        let msg = err(ds.rows_json_core("ZZZZ"));
        assert!(
            msg.contains("ZZZZ"),
            "the missing code must appear in the error, got: {msg}"
        );
    }

    #[test]
    fn rows_json_types_cells_off_the_files_own_type_row() {
        // The claim the slim package's docs make: a `2DP` heading arrives as a
        // JSON *number*, not the source string. If this ever regressed to
        // strings the demo would still render and every number would be text.
        let ds = read_core(LOCA_A, None).expect("reads");
        let rows: serde_json::Value =
            serde_json::from_str(&ds.rows_json_core("LOCA").expect("LOCA is present"))
                .expect("valid JSON");
        assert_eq!(
            rows,
            serde_json::json!([["BH01", 100.0], ["BH02", 200.0]]),
            "ID stays a string, 2DP becomes a number"
        );
    }

    #[test]
    fn rows_json_and_parse_value_cannot_disagree() {
        // Parity by construction, asserted rather than asserted-in-a-comment:
        // every cell must be exactly what the shared cast returns for that
        // cell's declared type and UNIT (#1461).
        let ds = read_core(LOCA_A, None).expect("reads");
        let rows: Vec<Vec<serde_json::Value>> =
            serde_json::from_str(&ds.rows_json_core("LOCA").expect("LOCA is present"))
                .expect("valid JSON");
        let group = ds.parsed.groups.get("LOCA").expect("LOCA is present");
        for (r, row) in rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                assert_eq!(
                    *cell,
                    ReadTyping::default().parse_value_for_unit(
                        group.cell(c, r),
                        &group.types[c],
                        &group.units[c]
                    ),
                    "cell ({r},{c}) drifted from the shared cast"
                );
            }
        }
    }

    #[test]
    fn rows_json_pads_a_short_type_row_with_x_like_meta_does() {
        // `meta` pads a missing TYPE to "X"; this must agree, or the UI's
        // column header and the value under it would describe different types.
        // A ragged UNIT/TYPE row is common enough to reach the explorer.
        let ragged: &[u8] = b"\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\",\"LOCA_REM\"\r\n\
\"UNIT\",\"\"\r\n\
\"TYPE\",\"ID\"\r\n\
\"DATA\",\"BH01\",\"1.00\",\"note\"\r\n";
        let ds = read_core(ragged, None).expect("reads");
        let rows: serde_json::Value =
            serde_json::from_str(&ds.rows_json_core("LOCA").expect("LOCA is present"))
                .expect("valid JSON");
        // Under "X" (free text) the untyped columns stay strings — "1.00" must
        // NOT become 1.0, because nothing in the file said it was numeric.
        assert_eq!(rows, serde_json::json!([["BH01", "1.00", "note"]]));
    }

    #[test]
    fn rows_json_rows_are_as_wide_as_the_heading_row() {
        // The row arrays are positional against `meta().headings`, so a DATA
        // row shorter than the HEADING row must be padded (with nulls), never
        // returned short — a consumer zipping the two would otherwise shift
        // every value after the gap into the wrong column.
        let short: &[u8] = b"\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\",\"LOCA_REM\"\r\n\
\"UNIT\",\"\",\"m\",\"\"\r\n\
\"TYPE\",\"ID\",\"2DP\",\"X\"\r\n\
\"DATA\",\"BH01\"\r\n";
        let ds = read_core(short, None).expect("reads");
        let rows: serde_json::Value =
            serde_json::from_str(&ds.rows_json_core("LOCA").expect("LOCA is present"))
                .expect("valid JSON");
        assert_eq!(rows, serde_json::json!([["BH01", null, null]]));
    }

    #[test]
    fn rows_json_feeds_build_ags4_straight_back() {
        // The round trip the slim surface exists for (#334): read a file, edit
        // the tables, write it back. `meta()` gives headings/units/types and
        // this gives rows — together exactly `build_ags4`'s input shape. If
        // these two doors ever stopped composing, the demo would need a
        // hand-written adapter, which is the thing this asserts against.
        let ds = read_core(LOCA_A, None).expect("reads");
        let groups: Vec<serde_json::Value> = ds
            .group_codes()
            .iter()
            .map(|code| {
                let m = ds.meta_core(code).expect("a code the file listed");
                let rows: serde_json::Value =
                    serde_json::from_str(&ds.rows_json_core(code).expect("present"))
                        .expect("valid JSON");
                serde_json::json!({
                    "code": code, "headings": m.headings,
                    "units": m.units, "types": m.types, "rows": rows,
                })
            })
            .collect();
        let built = build_ags4_core(
            &serde_json::to_string(&groups).expect("plain data"),
            BuildOptions::default(),
        )
        .expect("builds");
        // Round-tripped through JSON and back out as AGS4, the values survive.
        assert!(built.text.contains("\"BH01\""), "got: {}", built.text);
        assert!(built.text.contains("\"100.00\""), "got: {}", built.text);
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn arrow_ipc_names_the_group_it_could_not_find() {
        let ds = read_core(LOCA_A, None).expect("reads");
        let msg = err(ds.arrow_ipc_core("ZZZZ", false, false));
        assert!(
            msg.contains("ZZZZ"),
            "the missing code must appear in the error, got: {msg}"
        );
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn keys_and_content_hash_are_off_by_default_and_add_columns_when_asked() {
        let ds = read_core(LOCA_A, None).expect("reads");
        let plain = ds.arrow_ipc_core("LOCA", false, false).expect("plain");
        let keyed = ds.arrow_ipc_core("LOCA", true, false).expect("keyed");
        let hashed = ds.arrow_ipc_core("LOCA", false, true).expect("hashed");

        // Asserted through the IPC bytes rather than a length comparison: the
        // column NAMES are the contract duckdb-wasm joins on.
        let names = |ipc: &[u8]| -> Vec<String> {
            let r = arrow::ipc::reader::StreamReader::try_new(std::io::Cursor::new(ipc), None)
                .expect("ipc reads");
            r.schema()
                .fields()
                .iter()
                .map(|f| f.name().clone())
                .collect()
        };
        let plain_names = names(&plain);
        assert!(
            !plain_names.iter().any(|n| n.starts_with('_')),
            "the default frame must carry no synthetic columns, got {plain_names:?}"
        );
        assert!(names(&keyed).contains(&"_id".to_string()));
        assert!(names(&hashed).contains(&"_content_hash".to_string()));
    }

    // A sound group either side of one whose HEADING row names LOCA_ID twice.
    const TWICE: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\
\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
\"UNIT\",\"\",\"\"\r\n\
\"TYPE\",\"ID\",\"X\"\r\n\
\"DATA\",\"P1\",\"Demo\"\r\n\
\r\n\
\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_ID\",\"LOCA_ID\",\"LOCA_FDEP\"\r\n\
\"UNIT\",\"\",\"\",\"m\"\r\n\
\"TYPE\",\"ID\",\"ID\",\"2DP\"\r\n\
\"DATA\",\"BH01\",\"BH02\",\"1.00\"\r\n\
\r\n\
\"GROUP\",\"TRAN\"\r\n\
\"HEADING\",\"TRAN_ISNO\",\"PROJ_ID\"\r\n\
\"UNIT\",\"\",\"\"\r\n\
\"TYPE\",\"X\",\"ID\"\r\n\
\"DATA\",\"1\",\"P1\"\r\n";

    // Python's and Node's words, but for the spelling of the fix.
    const REFUSAL: &str = "group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it \
         cannot be read as a table: two columns would share one name. Applying \
         the risky fix from compute_fixes() renames the repeat; the other groups \
         in this file read as usual.";

    #[test]
    fn rows_json_refuses_a_group_that_repeats_a_heading() {
        let ds = read_core(TWICE, None).expect("the file still opens");
        assert_eq!(err(ds.rows_json_core("LOCA")), REFUSAL);
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn arrow_ipc_refuses_a_group_that_repeats_a_heading_in_the_same_words() {
        let ds = read_core(TWICE, None).expect("the file still opens");
        for (keys, content_hash) in [(false, false), (true, false), (false, true)] {
            assert_eq!(err(ds.arrow_ipc_core("LOCA", keys, content_hash)), REFUSAL);
        }
    }

    #[test]
    fn a_file_with_a_repeated_heading_still_lists_and_reads_its_other_groups() {
        let ds = read_core(TWICE, None).expect("the file still opens");
        assert_eq!(ds.group_codes(), ["PROJ", "LOCA", "TRAN"]);
        // The schema is what the file wrote, repeat included: it is how a
        // caller sees what the refusal is about.
        let meta = ds.meta_core("LOCA").expect("LOCA is present");
        assert_eq!(meta.headings, ["LOCA_ID", "LOCA_ID", "LOCA_FDEP"]);
        for code in ["PROJ", "TRAN"] {
            ds.rows_json_core(code).expect("a sound group reads");
            #[cfg(feature = "arrow")]
            ds.arrow_ipc_core(code, true, true)
                .expect("a sound group reads");
        }
        // A refusal leaves the handle as it was.
        assert_eq!(err(ds.rows_json_core("LOCA")), REFUSAL);
        ds.rows_json_core("PROJ").expect("still reads");
    }

    // --- recover_duplicate_headings (#1308) -------------------------------

    /// A group naming one heading three times, beside a sound one, and what
    /// `lat read <it> LOCA --recover-duplicate-headings --json` prints for it:
    /// the Rust binary's own output, held to it by `laterite-cli`'s
    /// `the_recovered_read_is_the_one_the_libraries_are_held_to`.
    const THRICE: &[u8] =
        include_bytes!("../../laterite-ags4-xcheck/cases/inputs/repeated_heading_thrice.ags");
    const THRICE_RECOVERED: &str = include_str!(
        "../../laterite-ags4-xcheck/cases/inputs/repeated_heading_thrice.LOCA.recovered.json"
    );

    #[test]
    fn a_recovered_read_names_and_fills_the_columns_as_lat_read_does() {
        let ds = read_core_with(THRICE, None, true, false).expect("reads");
        let headings = ds.meta_core("LOCA").expect("LOCA is present").headings;
        // The order of the keys in the binary's first object, as printed: a
        // parsed JSON object would not keep it.
        let first_object = THRICE_RECOVERED.split('}').next().unwrap();
        let printed: Vec<&str> = first_object
            .lines()
            .filter_map(|line| line.trim().strip_prefix('"')?.split_once("\":"))
            .map(|(key, _)| key)
            .collect();
        assert_eq!(headings, printed);
        // Every cell, under its heading. The fixture's columns are all text,
        // so `rows_json`'s typed values are the binary's strings.
        let rows: Vec<Vec<serde_json::Value>> =
            serde_json::from_str(&ds.rows_json_core("LOCA").expect("LOCA reads")).unwrap();
        let objects: Vec<serde_json::Value> = rows
            .into_iter()
            .map(|row| serde_json::Value::Object(headings.iter().cloned().zip(row).collect()))
            .collect();
        let held: Vec<serde_json::Value> = serde_json::from_str(THRICE_RECOVERED).unwrap();
        assert_eq!(objects, held);
        #[cfg(feature = "arrow")]
        ds.arrow_ipc_core("LOCA", true, true)
            .expect("the Arrow door reads it too");
    }

    #[test]
    fn without_the_recovery_the_group_is_still_refused() {
        let ds = read_core_with(THRICE, None, false, false).expect("the file still opens");
        assert_eq!(
            ds.meta_core("LOCA").unwrap().headings,
            ["LOCA_ID", "LOCA_REM", "LOCA_REM", "LOCA_STAT", "LOCA_REM"]
        );
        assert!(
            err(ds.rows_json_core("LOCA"))
                .starts_with("group 'LOCA' repeats the heading 'LOCA_REM'")
        );
    }

    #[test]
    fn a_recovery_that_would_repeat_a_name_refuses_without_offering_itself() {
        let taken = String::from_utf8(TWICE.to_vec())
            .unwrap()
            .replace("LOCA_FDEP", "LOCA_ID__2");
        let ds = read_core_with(taken.as_bytes(), None, true, false).expect("the file still opens");
        // Nothing was renamed: the names are the file's.
        assert_eq!(
            ds.meta_core("LOCA").unwrap().headings,
            ["LOCA_ID", "LOCA_ID", "LOCA_ID__2"]
        );
        let refusal = "group 'LOCA' cannot be read as a table even with \
             recoverDuplicateHeadings: the name it gives a repeated heading, \
             'LOCA_ID__2', is already a heading of the group (AGS4 Rule 7). Applying \
             the risky fix from compute_fixes() renames the repeat; the other groups \
             in this file read as usual.";
        assert_eq!(err(ds.rows_json_core("LOCA")), refusal);
        #[cfg(feature = "arrow")]
        assert_eq!(err(ds.arrow_ipc_core("LOCA", false, false)), refusal);
        ds.rows_json_core("PROJ").expect("a sound group reads");
        // Without the recovery, the usual sentence.
        let ds = read_core_with(taken.as_bytes(), None, false, false).unwrap();
        assert_eq!(err(ds.rows_json_core("LOCA")), REFUSAL);
    }

    // --- truncate_excess_fields (#1308) -----------------------------------

    /// A group with a DATA row one field wider than its headings, beside a
    /// sound one, and what `lat read <it> LOCA --truncate-excess-fields
    /// --json` prints for it: held to the binary by `laterite-cli`'s
    /// `the_truncated_read_is_the_one_the_libraries_are_held_to`.
    const EXCESS: &[u8] =
        include_bytes!("../../laterite-ags4-xcheck/cases/inputs/excess_fields.ags");
    const EXCESS_TRUNCATED: &str =
        include_str!("../../laterite-ags4-xcheck/cases/inputs/excess_fields.LOCA.truncated.json");

    #[test]
    fn a_row_wider_than_its_headings_refuses_its_group_and_names_the_option() {
        let ds = read_core(EXCESS, None).expect("the file still opens");
        // `lat read`'s sentence, naming this surface's spelling of the option.
        let refusal = "row at line 11 in group \"LOCA\" has 3 field(s) but \"LOCA\" \
             declares 2 heading(s) (AGS4 Rules 4/5) — the extra value(s) belong to no \
             heading, so this row cannot be read faithfully; the usual cause is a value \
             containing a comma that lost its quotes. Re-read with { truncateExcessFields: true } \
             to discard them deliberately.";
        assert_eq!(err(ds.rows_json_core("LOCA")), refusal);
        #[cfg(feature = "arrow")]
        assert_eq!(err(ds.arrow_ipc_core("LOCA", true, true)), refusal);
        // The schema still describes it, and the other group reads.
        assert_eq!(
            ds.meta_core("LOCA").unwrap().headings,
            ["LOCA_ID", "LOCA_REM"]
        );
        ds.rows_json_core("PROJ").expect("a sound group reads");
    }

    #[test]
    fn meta_counts_the_rows_a_truncating_read_cut_down() {
        // One LOCA row is a field wider than its headings; PROJ is sound.
        let cut = read_core_with(EXCESS, None, false, true).expect("reads");
        assert_eq!(cut.meta_core("LOCA").unwrap().excess_rows_truncated, 1);
        assert_eq!(cut.meta_core("PROJ").unwrap().excess_rows_truncated, 0);
        // Not truncating, the row refuses its group, so nothing was dropped.
        let whole = read_core(EXCESS, None).expect("the file opens");
        assert_eq!(whole.meta_core("LOCA").unwrap().excess_rows_truncated, 0);
        // The browser sees the count under the name its TS type gives it.
        let json = serde_json::to_value(cut.meta_core("LOCA").unwrap()).unwrap();
        assert_eq!(json["excessRowsTruncated"], 1);
    }

    #[test]
    fn a_truncated_read_is_the_one_lat_read_gives() {
        let ds = read_core_with(EXCESS, None, false, true).expect("reads");
        let headings = ds.meta_core("LOCA").expect("LOCA is present").headings;
        let rows: Vec<Vec<serde_json::Value>> =
            serde_json::from_str(&ds.rows_json_core("LOCA").expect("LOCA reads")).unwrap();
        let objects: Vec<serde_json::Value> = rows
            .into_iter()
            .map(|row| serde_json::Value::Object(headings.iter().cloned().zip(row).collect()))
            .collect();
        let held: Vec<serde_json::Value> = serde_json::from_str(EXCESS_TRUNCATED).unwrap();
        assert_eq!(objects, held);
        #[cfg(feature = "arrow")]
        ds.arrow_ipc_core("LOCA", true, true)
            .expect("the Arrow door reads it too");
    }

    // --- text / bytes: writing a read file back (#1311) --------------------

    #[test]
    fn a_clean_file_is_written_back_byte_for_byte() {
        for (name, src) in [("CLEAN", CLEAN), ("LOCA_A", LOCA_A), ("THRICE", THRICE)] {
            let ds = read_core(src, None).expect("reads");
            assert_eq!(
                ds.text_core().expect("writes").as_bytes(),
                src,
                "{name} did not come back as it went in"
            );
        }
    }

    #[test]
    fn a_recovered_read_writes_the_files_own_headings() {
        // The renamed names are a reading of the file; `text` writes the file,
        // as Python's and Node's `.text` do (#1326).
        let ds = read_core_with(THRICE, None, true, false).expect("reads");
        assert_eq!(ds.meta_core("LOCA").unwrap().headings[2], "LOCA_REM__2");
        assert_eq!(ds.text_core().expect("writes").as_bytes(), THRICE);
    }

    /// A heading written with spaces around it reads under its name, as
    /// `lat read` reads it, and `text` still writes the file as it was
    /// (#1416). A padded name and a plain one are one name, so the group
    /// repeats it.
    #[test]
    fn headings_read_trimmed_and_text_writes_them_as_written() {
        let src = b"\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\" LOCA_NATE \"\r\n\
\"UNIT\",\"\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\"\r\n\"DATA\",\"BH1\",\"1.00\"\r\n";
        let ds = read_core(src, None).expect("reads");
        assert_eq!(
            ds.meta_core("LOCA").unwrap().headings,
            ["LOCA_ID", "LOCA_NATE"]
        );
        assert_eq!(ds.text_core().expect("writes").as_bytes(), src);

        let repeats = b"\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\" LOCA_ID\"\r\n\
\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"ID\"\r\n\"DATA\",\"BH1\",\"BH2\"\r\n";
        let ds = read_core(repeats, None).expect("the file still opens");
        assert!(err(ds.rows_json_core("LOCA")).contains("LOCA_ID"));
    }

    #[test]
    fn a_row_wider_than_its_headings_refuses_the_write_unless_truncated() {
        let ds = read_core(EXCESS, None).expect("the file still opens");
        let refusal = err(ds.rows_json_core("LOCA"));
        assert_eq!(err(ds.text_core()), refusal, "the row doors' sentence");
        let ds = read_core_with(EXCESS, None, false, true).expect("reads");
        let want = String::from_utf8(EXCESS.to_vec())
            .unwrap()
            .replace(",\"Bloggs and Co\"", "");
        assert_eq!(ds.text_core().expect("writes"), want);
    }

    #[test]
    fn bytes_are_the_text_as_utf8_whatever_the_read_encoding() {
        // windows-1252 0xB0 is the degree sign: read as such, written as UTF-8.
        let src = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\"DATA\",\"P1\",\"90\xB0\"\r\n";
        let ds = read_core(src, Some("windows-1252")).expect("reads");
        let text = ds.text_core().expect("writes");
        assert!(text.contains("\"90\u{b0}\""), "{text}");
        assert_eq!(
            ds.bytes().unwrap_or_else(|_| panic!("bytes")),
            text.into_bytes()
        );
    }

    #[test]
    fn a_byte_the_encoding_does_not_decode_is_refused_not_replaced() {
        // 0xB0 alone is not UTF-8: refused whether or not utf-8 is named, read
        // as the degree sign once the caller names windows-1252 (#1377).
        let src = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\"DATA\",\"P1\",\"90\xB0\"\r\n";
        for label in [None, Some("utf-8")] {
            let why = err(read_core(src, label));
            assert!(why.contains("not valid UTF-8"), "{label:?}: {why}");
        }
        assert!(read_core(src, Some("windows-1252")).is_ok());
    }

    // --- keys_json / content_hash_json (#1311) -----------------------------

    /// The Python `test_content_hash.py` / Node `p-content-hash.test.ts`
    /// deliveries, whose `_id` and `_content_hash` values those tests pin.
    const D1: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\"DATA\",\"P100\",\"Demo\"\r\n\
\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\",\"LOCA_GL\"\r\n\
\"UNIT\",\"\",\"m\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\",\"2DP\"\r\n\
\"DATA\",\"BH01\",\"523400.00\",\"10.00\"\r\n\"DATA\",\"BH02\",\"523500.00\",\"12.00\"\r\n";
    const D2: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\"DATA\",\"P100\",\"Demo\"\r\n\
\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\",\"LOCA_GL\",\"LOCA_REM\"\r\n\
\"UNIT\",\"\",\"m\",\"m\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"2DP\",\"X\"\r\n\
\"DATA\",\"BH01\",\"523400.00\",\"10.0\",\"\"\r\n\"DATA\",\"BH02\",\"523500.00\",\"12.75\",\"\"\r\n\
\"DATA\",\"BH03\",\"523600.00\",\"9.25\",\"\"\r\n";

    fn json(s: Result<String, Refusal>) -> serde_json::Value {
        serde_json::from_str(&s.expect("reads")).expect("valid JSON")
    }

    #[test]
    fn keys_and_content_hashes_are_the_ones_python_and_node_pin() {
        let d1 = read_core(D1, None).expect("reads");
        let d2 = read_core(D2, None).expect("reads");
        let keys = json(d1.keys_json_core("LOCA"));
        assert_eq!(
            keys["_id"],
            serde_json::json!([
                "6cd3aa0e-5673-8c1b-a2a0-9da0bab584d6",
                "261f9272-23f4-83c0-bffb-e6afda5008e1"
            ])
        );
        assert_eq!(keys["_parent_id"].as_array().map(Vec::len), Some(2));
        assert_eq!(
            json(d1.keys_json_core("PROJ"))["_parent_id"],
            serde_json::json!([null]),
            "a root group has no parent"
        );
        assert_eq!(
            json(d1.content_hash_json_core("LOCA")),
            serde_json::json!([
                "1bd2eb52-b18a-8427-b176-86d9881b1119",
                "462fff84-6fb9-8631-a5d1-e728db23568d"
            ])
        );
        // BH01 reformatted with a new blank column hashes as before; BH02's
        // revised level does not.
        assert_eq!(
            json(d2.content_hash_json_core("LOCA")),
            serde_json::json!([
                "1bd2eb52-b18a-8427-b176-86d9881b1119",
                "28b39176-eb14-8a42-86b9-c9e7b6b74e39",
                "accb778f-a86b-88c7-b28d-344a6e61c631"
            ])
        );
        assert_eq!(
            json(d2.keys_json_core("LOCA"))["_id"][2],
            "d9d229d2-554e-8f54-9b6c-803d8a0e1a01"
        );
    }

    #[test]
    fn a_child_rows_parent_id_is_its_parent_rows_id() {
        // The fixture and golden UUIDv8s `arrow_ipc_keys_match_the_shared_golden_and_default_strips`
        // holds the Arrow door to, the Python `test_content_keys.py` and Node
        // `p3-content-keys.test.ts` ones, here on every build.
        const SRC: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\
\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"PROJ_ID\"\r\n\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"ID\"\r\n\"DATA\",\"BH1\",\"P1\"\r\n";
        let ds = read_core(SRC, None).expect("reads");
        assert_eq!(
            json(ds.keys_json_core("PROJ")),
            serde_json::json!({"_id": ["ac30a95d-e0ca-85f9-83c8-37a64af2762b"], "_parent_id": [null]})
        );
        assert_eq!(
            json(ds.keys_json_core("LOCA")),
            serde_json::json!({
                "_id": ["a7025a6f-d9b8-83b6-8fad-81c0c744edbc"],
                "_parent_id": ["ac30a95d-e0ca-85f9-83c8-37a64af2762b"],
            })
        );
    }

    #[test]
    fn a_group_with_nothing_to_key_on_has_no_keys_but_a_content_hash() {
        let custom = b"\"GROUP\",\"XTRA\"\r\n\"HEADING\",\"XTRA_ID\"\r\n\
\"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"a\"\r\n";
        let ds = read_core(custom, None).expect("reads");
        assert_eq!(json(ds.keys_json_core("XTRA")), serde_json::Value::Null);
        assert_eq!(
            json(ds.content_hash_json_core("XTRA"))
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn keys_and_content_hashes_refuse_what_the_row_doors_refuse() {
        let ds = read_core(TWICE, None).expect("the file still opens");
        assert_eq!(err(ds.keys_json_core("LOCA")), REFUSAL);
        assert_eq!(err(ds.content_hash_json_core("LOCA")), REFUSAL);
        let ds = read_core(EXCESS, None).expect("the file still opens");
        let refusal = err(ds.rows_json_core("LOCA"));
        assert_eq!(err(ds.keys_json_core("LOCA")), refusal);
        assert_eq!(err(ds.content_hash_json_core("LOCA")), refusal);
        assert!(err(ds.keys_json_core("ZZZZ")).contains("ZZZZ"));
    }

    /// `read(…, { xn, u })` (#1255): XN and U columns read as numbers, through
    /// the shared typing. Ungated: the JSON door is the only door in a slim
    /// build, so the option has to hold there and not only on Arrow.
    const XN_U: &[u8] = b"\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\",\"LOCA_XN\",\"LOCA_REM\"\r\n\
\"UNIT\",\"\",\"m\",\"\",\"\"\r\n\
\"TYPE\",\"ID\",\"U\",\"XN\",\"\"\r\n\
\"DATA\",\"BH01\",\"12.50\",\"NP\",\"7\"\r\n\
\"DATA\",\"BH02\",\"inf\",\" +5 \",\"8\"\r\n";

    fn numeric(xn: &str, u: &str) -> ParsedDataset {
        let mut ds = read_core(XN_U, None).expect("reads");
        ds.typing = ReadTyping::from_names(Some(xn), Some(u)).expect("modes");
        ds
    }

    #[test]
    fn xn_and_u_read_as_numbers_in_the_json_rows_and_the_meta() {
        let rows = |ds: &ParsedDataset| -> serde_json::Value {
            serde_json::from_str(&ds.rows_json_core("LOCA").unwrap()).unwrap()
        };
        let plain = read_core(XN_U, None).unwrap();
        assert_eq!(
            rows(&plain),
            serde_json::json!([["BH01", "12.50", "NP", "7"], ["BH02", "inf", "+5", "8"]])
        );
        let both = numeric("numeric", "numeric");
        // `inf` is not a finite number, and a blank TYPE cell stays text.
        assert_eq!(
            rows(&both),
            serde_json::json!([["BH01", 12.5, null, "7"], ["BH02", null, 5.0, "8"]])
        );
        assert_eq!(
            both.meta_core("LOCA").unwrap().sql_types,
            ["VARCHAR", "DOUBLE", "DOUBLE", "VARCHAR"]
        );
        let only_u = numeric("string", "numeric");
        assert_eq!(
            only_u.meta_core("LOCA").unwrap().sql_types,
            ["VARCHAR", "DOUBLE", "VARCHAR", "VARCHAR"]
        );
        // Written back, every cell is the source's text.
        assert_eq!(both.text_core().unwrap(), plain.text_core().unwrap());
    }

    /// The agreement case: the fixture and held answer Python and Node are
    /// held to as well (#1255).
    const XN_U_AWKWARD: &[u8] =
        include_bytes!("../../laterite-ags4-xcheck/cases/inputs/xn_u_awkward.ags");
    const XN_U_HELD: &str =
        include_str!("../../laterite-ags4-xcheck/cases/inputs/xn_u_awkward.LOCA.numeric.json");

    #[test]
    fn the_awkward_xn_and_u_cells_read_as_every_surface_is_held_to() {
        let mut ds = read_core(XN_U_AWKWARD, None).expect("reads");
        ds.typing = ReadTyping::from_names(Some("numeric"), Some("numeric")).unwrap();
        let headings = ds.meta_core("LOCA").unwrap().headings;
        let rows: Vec<Vec<serde_json::Value>> =
            serde_json::from_str(&ds.rows_json_core("LOCA").unwrap()).unwrap();
        let objects: Vec<serde_json::Map<String, serde_json::Value>> = rows
            .into_iter()
            .map(|row| headings.iter().cloned().zip(row).collect())
            .collect();
        let held: Vec<serde_json::Map<String, serde_json::Value>> =
            serde_json::from_str(XN_U_HELD).unwrap();
        assert_eq!(objects, held);
        // serde_json's number equality is `==`, blind to the sign of zero.
        let sign = |rows: &[serde_json::Map<String, serde_json::Value>]| -> Vec<bool> {
            rows.iter()
                .filter_map(|r| r["LOCA_XNV"].as_f64())
                .map(f64::is_sign_negative)
                .collect()
        };
        assert_eq!(sign(&objects), sign(&held));
        // `text` writes the source back byte for byte.
        assert_eq!(ds.text_core().unwrap().as_bytes(), XN_U_AWKWARD);
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn the_arrow_door_holds_the_same_awkward_answer() {
        let mut ds = read_core(XN_U_AWKWARD, None).expect("reads");
        ds.typing = ReadTyping::from_names(Some("numeric"), Some("numeric")).unwrap();
        let ipc = ds.arrow_ipc_core("LOCA", false, false).unwrap();
        let mut r =
            arrow::ipc::reader::StreamReader::try_new(std::io::Cursor::new(ipc), None).unwrap();
        let batch = r.next().unwrap().unwrap();
        let held: Vec<serde_json::Map<String, serde_json::Value>> =
            serde_json::from_str(XN_U_HELD).unwrap();
        for name in ["LOCA_XNV", "LOCA_UV"] {
            let col = batch.column(batch.schema().index_of(name).unwrap()).clone();
            let col = col.as_any().downcast_ref::<Float64Array>().unwrap();
            let got: Vec<Option<u64>> = (0..col.len())
                .map(|i| col.is_valid(i).then(|| col.value(i).to_bits()))
                .collect();
            let want: Vec<Option<u64>> = held
                .iter()
                .map(|r| r[name].as_f64().map(f64::to_bits))
                .collect();
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn read_options_refuse_a_mode_they_do_not_know() {
        let o = ReadOptions {
            xn: Some("float".into()),
            ..ReadOptions::default()
        };
        let msg = err(o.typing());
        assert!(msg.contains("xn must be"), "{msg}");
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn xn_and_u_read_as_float64_in_the_arrow_door() {
        let ds = numeric("numeric", "numeric");
        let ipc = ds.arrow_ipc_core("LOCA", false, false).unwrap();
        let mut r =
            arrow::ipc::reader::StreamReader::try_new(std::io::Cursor::new(ipc), None).unwrap();
        let batch = r.next().unwrap().unwrap();
        let col = |name: &str| batch.column(batch.schema().index_of(name).unwrap()).clone();
        let xn = col("LOCA_XN");
        let xn = xn.as_any().downcast_ref::<Float64Array>().unwrap();
        assert!(xn.is_null(0));
        assert!((xn.value(1) - 5.0).abs() < f64::EPSILON);
        assert_eq!(col("LOCA_FDEP").data_type(), &DataType::Float64);
        assert_eq!(col("LOCA_REM").data_type(), &DataType::Utf8);
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn keys_json_and_content_hash_json_are_the_arrow_columns() {
        let ds = read_core(D2, None).expect("reads");
        let ipc = ds.arrow_ipc_core("LOCA", true, true).expect("keyed");
        let mut r = arrow::ipc::reader::StreamReader::try_new(std::io::Cursor::new(ipc), None)
            .expect("ipc reads");
        let batch = r.next().unwrap().unwrap();
        let col = |name: &str| -> serde_json::Value {
            let a = batch
                .column(batch.schema().index_of(name).unwrap())
                .as_any()
                .downcast_ref::<StringArray>()
                .unwrap()
                .clone();
            (0..a.len())
                .map(|i| (!a.is_null(i)).then(|| a.value(i).to_string()))
                .collect::<Vec<_>>()
                .into()
        };
        let keys = json(ds.keys_json_core("LOCA"));
        assert_eq!(keys["_id"], col("_id"));
        assert_eq!(keys["_parent_id"], col("_parent_id"));
        assert_eq!(
            json(ds.content_hash_json_core("LOCA")),
            col("_content_hash")
        );
    }

    // --- nulled_cells (#1458) ---------------------------------------------

    #[test]
    fn nulled_cells_lists_the_unparseable_numbers_by_line_and_not_the_blanks() {
        // Written out literally, so the expected line is counted off the
        // text. Python's `nulled_cells` covers each cast; this holds the
        // browser to the same answer on the issue's case.
        let src = [
            r#""GROUP","PROJ""#,                            // 1
            r#""HEADING","PROJ_ID""#,                       // 2
            r#""UNIT","""#,                                 // 3
            r#""TYPE","ID""#,                               // 4
            r#""DATA","P""#,                                // 5
            "",                                             // 6
            r#""GROUP","LNMC""#,                            // 7
            r#""HEADING","LOCA_ID","LNMC_TEMP","LNMC_MC""#, // 8
            r#""UNIT","","DegC","%""#,                      // 9
            r#""TYPE","ID","0DP","2DP""#,                   // 10
            r#""DATA","BH1","20","1.5""#,                   // 11
            r#""DATA","BH1","n/a","1,5""#,                  // 12
            r#""DATA","BH1","","""#,                        // 13
        ]
        .join("\r\n");
        let ds = read_core(src.as_bytes(), None).expect("reads");
        let listed = |code| {
            ds.nulled_cells_core(code)
                .expect("the group is present")
                .into_iter()
                .map(|c| (c.line, c.heading, c.value))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            listed("LNMC"),
            [
                (12, "LNMC_TEMP".to_string(), "n/a".to_string()),
                (12, "LNMC_MC".to_string(), "1,5".to_string()),
            ]
        );
        assert!(listed("PROJ").is_empty());
        let msg = err(ds.nulled_cells_core("SAMP"));
        assert!(
            msg.contains("SAMP"),
            "the missing code must appear, got: {msg}"
        );
    }

    // --- a DT cell read through its UNIT (#1461) ---------------------------

    /// A month, a time of day and a full date, each under its own UNIT in the
    /// first row, and a full date under all three in the second.
    const DT_UNITS: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\
\"HEADING\",\"PROJ_ID\",\"PROJ_MON\",\"PROJ_TIME\",\"PROJ_DAY\"\r\n\
\"UNIT\",\"\",\"yyyy-mm\",\"hh:mm\",\"yyyy-mm-dd\"\r\n\
\"TYPE\",\"ID\",\"DT\",\"DT\",\"DT\"\r\n\
\"DATA\",\"P1\",\"2026-03\",\"12:30\",\"2026-03-04\"\r\n\
\"DATA\",\"P2\",\"2026-03-04\",\"2026-03-04\",\"2026-03-04\"\r\n";

    #[test]
    fn rows_json_reads_a_dt_cell_through_its_unit() {
        let ds = read_core(DT_UNITS, None).expect("reads");
        assert_eq!(
            json(ds.rows_json_core("PROJ")),
            serde_json::json!([
                [
                    "P1",
                    "2026-03-01 00:00:00",
                    "12:30:00",
                    "2026-03-04 00:00:00"
                ],
                ["P2", null, null, "2026-03-04 00:00:00"],
            ])
        );
    }

    #[cfg(feature = "arrow")]
    #[test]
    fn rows_json_and_arrow_ipc_agree_on_a_dt_cell_read_through_its_unit() {
        use arrow::array::Time64MicrosecondArray;
        let ds = read_core(DT_UNITS, None).expect("reads");
        let rows = json(ds.rows_json_core("PROJ"));
        let ipc = ds.arrow_ipc_core("PROJ", false, false).unwrap();
        let mut r =
            arrow::ipc::reader::StreamReader::try_new(std::io::Cursor::new(ipc), None).unwrap();
        let batch = r.next().unwrap().unwrap();
        let col = |name: &str| batch.column(batch.schema().index_of(name).unwrap()).clone();

        let month = col("PROJ_MON");
        let month = month
            .as_any()
            .downcast_ref::<TimestampMicrosecondArray>()
            .unwrap();
        assert_eq!(month.value(0), micros(2026, 3, 1, 0, 0, 0));
        assert_eq!(rows[0][1], "2026-03-01 00:00:00");
        assert!(month.is_null(1));
        assert_eq!(rows[1][1], serde_json::Value::Null);

        let time = col("PROJ_TIME");
        let time = time
            .as_any()
            .downcast_ref::<Time64MicrosecondArray>()
            .unwrap();
        assert_eq!(time.value(0), (12 * 3600 + 30 * 60) * 1_000_000);
        assert_eq!(rows[0][2], "12:30:00");
        assert!(time.is_null(1));
        assert_eq!(rows[1][2], serde_json::Value::Null);
    }
}
