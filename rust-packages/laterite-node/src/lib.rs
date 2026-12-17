//! Node-API (napi-rs) bindings for the laterite AGS4 engine — the Node
//! analog of `laterite-py`. Re-expresses the engine surface through `#[napi]`:
//! parse → typed **Arrow IPC `Buffer`** per group (the Node analog of
//! laterite-py's pyo3-arrow capsule, exactly what `laterite-ags4-wasm` frames for the
//! browser), validate, emit. The TS `laterite` package layers the high-level
//! API on top. napi auto-camelCases names (`table_ipc` → `tableIpc`).

use std::io::Cursor;
use std::path::{Path, PathBuf};

// The read/validate hot-path is allocation-bound in the parse leaf (~5M small
// allocations for a 25 MB file — dhat, perf-campaign T4-followup), so the
// allocator's per-alloc cost dominates. mimalloc's per-thread heaps buy the same
// ~22% end-to-end read win the wheel measured; the addon frames each group as
// Arrow IPC bytes that JS decodes host-side, so Rust frees what Rust allocated.
// Set here because only the final cdylib can choose the allocator.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use arrow::ipc::reader::StreamReader;
use laterite_ags4_validator::dict::Dictionary;
use laterite_ags4_validator::findings::{Findings, Severity};
use laterite_ags4_validator::fixes::Fix;
use laterite_ags4_validator::verdict::Verdict;
// #168 Phase 3: text/bytes parse through the leaf directly; the FS entry
// (`parse_file_lossless`) stays in the validator (it owns NotFound/Io).
use laterite_ags4_parse::{ParsedFile, parse_bytes_lossless, parse_str};
use laterite_ags4_types::ReadTyping;
use laterite_ags4_validator::parse::parse_file_lossless;
use laterite_ags4_validator::{
    CheckOptions, CodeRewrite, DateMismatchMode, DictVersion, FixError, ValidatorError, WorldScope,
    fix_document_directed, overlay, rule_metadata_json, tran_ags_of,
};
use napi::bindgen_prelude::*;
use napi_derive::napi;
use serde_json::{Map, Value};

mod ags_types_fns;
mod query_fns;
mod transport_fns;

// --- error protocol -----------------------------------------------------
//
// The Node analog of laterite-py's `{ok:false, error_kind, exit_code}` failure
// dict + `_errors.py::raise_for`. Hard failures (missing / not-AGS4 / bad
// edition) carry a `kind` + `exit_code` so the TS layer maps them to the right
// `Ags4Error` subclass WITHOUT brittle message-matching — byte-faithful to the
// `lat` exit codes (3 not-found/io, 4 not-utf8/not-ags4/unsupported-
// edition, 5 bad-dict/bad-args). `runCheck` returns the failure as data (an
// object, mirroring Python's dict); `parseArrow` returns a `Reading` *handle*,
// so it can't carry an `{ok}` field and instead THROWS this — a `\u{1f}`
// (unit-separator) delimited `kind␟code␟message` the TS `fromNativeError`
// recovers.

const SEP: char = '\u{1f}';

/// `(exit_code, error_kind)` for a `ValidatorError` — a thin alias over the
/// single producers `ValidatorError::exit_code()` / `::kind()` so the codes and
/// tokens can't drift from the validator crate. The message is the `Display`.
fn classify(e: &ValidatorError) -> (i32, &'static str) {
    (e.exit_code(), e.kind())
}

/// A `ValidatorError` as a thrown napi error (for the handle-returning
/// `parseArrow`): `kind␟code␟message`, recovered by the TS `fromNativeError`.
// Internal helper (not a napi boundary) — `classify`/`Display` only ever need
// `&e`, so each call site borrows the propagated error instead of moving it.
fn thrown(e: &ValidatorError) -> Error {
    let (code, kind) = classify(e);
    Error::from_reason(format!("{kind}{SEP}{code}{SEP}{e}"))
}

/// The read codec's [`ReadRefusal`](laterite_ags4_core::ags4_codec::ReadRefusal)
/// in the same `kind␟code␟message` shape, so `fromNativeError` raises the
/// class `read` raises for the same bytes.
fn refusal_thrown(r: &laterite_ags4_core::ags4_codec::ReadRefusal) -> Error {
    Error::from_reason(format!("{}{SEP}{}{SEP}{r}", r.kind(), r.exit_code()))
}

/// The version of THIS package — the npm `laterite` you installed.
///
/// Not the engine's. Since the tiers split (#202) those are two numbers, and this
/// crate is stamped with the product one precisely so this export keeps answering
/// the question a caller is actually asking. For the engine, see
/// [`engine_version`] and [`engine_fingerprint`].
#[napi]
#[must_use]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// The version of the validation engine underneath — a hand-bumped semver.
///
/// Useful for humans, and useless as an identity: edit a rule without bumping the
/// crate and this is unchanged. [`engine_fingerprint`] is the value that cannot
/// lie about what produced a verdict.
#[napi]
#[must_use]
pub fn engine_version() -> String {
    laterite_ags4_validator::VERSION.to_string()
}

/// The identity of the engine that produces verdicts — a build-time digest over
/// every rule source, the dictionary, and the rules catalogue.
///
/// This is what makes "the same engine everywhere" a checkable claim rather than
/// an assumption. Two surfaces reporting the same value ARE running the same
/// rules; two reporting the same `version()` merely shipped together. It is also
/// what an `.ags.idx` certificate stamps, so a verdict can be traced to the
/// engine that produced it.
#[napi]
#[must_use]
pub fn engine_fingerprint() -> String {
    laterite_ags4_validator::ENGINE_FINGERPRINT.to_string()
}

// --- parse → typed Arrow ------------------------------------------------

/// Per-group schema — parallel arrays, one entry per heading.
#[napi(object)]
pub struct GroupMeta {
    pub headings: Vec<String>,
    pub units: Vec<String>,
    /// AGS TYPE codes from the file's TYPE row (e.g. "2DP", "DT", "ID").
    pub types: Vec<String>,
    /// The SQL/DuckDB column type each heading lands as ("DOUBLE", "BIGINT",
    /// "TIMESTAMP", "TIME", "VARCHAR", …).
    pub sql_types: Vec<String>,
    /// 1-indexed source line of each DATA row (parallel to the group's rows).
    pub line_numbers: Vec<u32>,
}

/// A cell that held text and that its typed column holds as null.
#[napi(object)]
pub struct NulledCell {
    /// The 1-indexed source line of its DATA row.
    pub line: u32,
    /// The heading its column is read under.
    pub heading: String,
    /// Its text as written.
    pub value: String,
}

/// A parsed AGS4 file held native-side — the Node analog of laterite-py's
/// `Reading` handle (and `laterite-ags4-wasm`'s `ParsedDataset`). Each group's typed
/// `RecordBatch` is built lazily on `tableIpc(code)` and dropped after the
/// bytes are returned, so peak residency is one batch.
#[napi]
pub struct Reading {
    parsed: ParsedFile,
    /// The names a group is read under where they are not its HEADING row as
    /// written, by group: trimmed, as `lat read` reads them (#1416), and the
    /// repeats renamed under `read(…, { recoverDuplicateHeadings })`. Beside
    /// the parse, not in it: `validate` and `certify` judge the source, and
    /// `emit` writes the file's own headings.
    recovered: std::collections::HashMap<String, Vec<String>>,
    /// The groups `read(…, { groups })` kept, in file order, or `None` for
    /// all. Only what this handle shows and writes.
    only: Option<Vec<String>>,
    /// How `read(…, { xn, u })` types the columns the TYPE row declares `XN`
    /// and `U`: the one shared typing Python and the browser build ask too
    /// (#1255). Every table and every `sqlTypes` of this handle answers it.
    typing: ReadTyping,
}

impl Reading {
    /// A parse as `read` was asked to show it: the names trimmed, the repeats
    /// renamed where the recovery can name them apart, and only `only`'s
    /// groups listed.
    fn new(
        parsed: ParsedFile,
        recover_duplicate_headings: bool,
        only: Option<Vec<String>>,
        typing: ReadTyping,
    ) -> Self {
        use laterite_ags4_core::ags4_codec::repeated_heading;
        // Each name trimmed, as `lat read` reads it (#1416), and with the
        // recovery `lat read --recover-duplicate-headings`'s names, through the
        // same parse-leaf function. A group the recovery cannot name apart
        // keeps its trimmed names, and is refused.
        let recovered = parsed
            .groups
            .iter()
            .filter_map(|(code, g)| {
                let trimmed = laterite_ags4_parse::trimmed_headings(&g.headings);
                let names = trimmed.as_deref().unwrap_or(&g.headings);
                if recover_duplicate_headings && repeated_heading(names).is_some() {
                    let renamed = laterite_ags4_parse::suffix_repeated_headings(names);
                    if repeated_heading(&renamed).is_none() {
                        return Some((code.clone(), renamed));
                    }
                }
                trimmed.map(|t| (code.clone(), t))
            })
            .collect();
        let only = only.map(|codes| {
            parsed
                .group_order
                .iter()
                .filter(|code| codes.contains(code))
                .cloned()
                .collect()
        });
        Reading {
            parsed,
            recovered,
            only,
            typing,
        }
    }

    /// A group this handle shows, or `None` for one it does not.
    fn group(&self, code: &str) -> Option<&laterite_ags4_parse::ParsedGroup> {
        if self
            .only
            .as_ref()
            .is_some_and(|only| !only.iter().any(|c| c == code))
        {
            return None;
        }
        self.parsed.groups.get(code)
    }

    /// The headings a group is read under: the trimmed or recovered names, or
    /// the file's.
    fn headings_of<'a>(
        &'a self,
        code: &str,
        g: &'a laterite_ags4_parse::ParsedGroup,
    ) -> &'a [String] {
        self.recovered.get(code).map_or(&g.headings, Vec::as_slice)
    }
}

#[napi]
impl Reading {
    /// Group codes in file order (the order to load tables in).
    #[napi]
    #[must_use]
    pub fn group_codes(&self) -> Vec<String> {
        self.only
            .clone()
            .unwrap_or_else(|| self.parsed.group_order.clone())
    }

    /// The heading that stops `code` being a table, or `null` where nothing
    /// does: the first the file names twice, or, with `recover`, the first the
    /// recovery would still name twice (a name the group already has). From
    /// the file's own headings, whatever `read` was asked, so `toExcel` given
    /// the recovery and a handle read without it agree. `null` for a group not
    /// in the file.
    #[napi]
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn repeated_heading(&self, code: String, recover: bool) -> Option<String> {
        use laterite_ags4_core::ags4_codec::repeated_heading;
        let g = self.parsed.groups.get(&code)?;
        // Trimmed first, as the names the group is read under are (#1416).
        let trimmed = laterite_ags4_parse::trimmed_headings(&g.headings);
        let names = trimmed.as_deref().unwrap_or(&g.headings);
        let heading = repeated_heading(names)?;
        if !recover {
            return Some(heading.to_string());
        }
        let renamed = laterite_ags4_parse::suffix_repeated_headings(names);
        repeated_heading(&renamed).map(str::to_string)
    }

    /// Why `code` cannot be read faithfully, or `null` where it can: the
    /// refusal of its first DATA row with more fields than headings, in the
    /// sentence `lat read` refuses it in, naming this surface's option.
    /// `null` for a group not in the file. = laterite-py's
    /// `Reading::excess_fields`.
    #[napi]
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn excess_fields(&self, code: String) -> Option<String> {
        let g = self.parsed.groups.get(&code)?;
        let row = g.excess_row(g.headings.len())?;
        Some(laterite_ags4_parse::excess_fields_refusal(
            &code,
            row.line,
            row.n_values(),
            g.headings.len(),
            "{ truncateExcessFields: true }",
        ))
    }

    /// The `xn` mode this handle reads with (`"string"` or `"numeric"`), so a
    /// handle made from this one (`withGroup`, `fix`) reads the same way.
    #[napi(getter)]
    #[must_use]
    pub fn xn(&self) -> &'static str {
        self.typing.xn.name()
    }

    /// The `u` mode this handle reads with; see [`Reading::xn`].
    #[napi(getter)]
    #[must_use]
    pub fn u(&self) -> &'static str {
        self.typing.u.name()
    }

    /// The file's `TRAN_AGS` edition string, if present.
    #[napi(getter)]
    #[must_use]
    pub fn tran_ags(&self) -> Option<String> {
        tran_ags_of(&self.parsed)
    }

    /// `{headings, units, types, sqlTypes}` for one group, or `null` if the
    /// code isn't present. No Arrow built — cheap metadata only.
    #[napi]
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn meta(&self, code: String) -> Option<GroupMeta> {
        let group = self.group(&code)?;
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
        // Unit-aware, as the table's column is: a `DT` declared `hh:mm` is
        // Time64 in the batch, and creating its DuckDB column TIMESTAMP turned
        // each time of day into an instant near the epoch (#1327).
        // And typing-aware: a column read numeric under `xn` / `u` is DOUBLE.
        let sql_types = types
            .iter()
            .zip(&units)
            .map(|(t, u)| self.typing.sql_type_for_unit(t, u).to_string())
            .collect();
        Some(GroupMeta {
            headings: self.headings_of(&code, group).to_vec(),
            units,
            sql_types,
            types,
            line_numbers: group.rows.iter().map(|r| r.line).collect(),
        })
    }

    /// The nulled cells of `code` in file order, or `null` if the code isn't
    /// present: the cells that held text and that `tableIpc` holds as null
    /// under this handle's `xn` / `u`. = laterite-py's `Reading::nulled_cells`.
    #[napi]
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn nulled_cells(&self, code: String) -> Option<Vec<NulledCell>> {
        let group = self.group(&code)?;
        let headings = self.headings_of(&code, group);
        let cell = |col, row| group.cell(col, row);
        Some(
            self.typing
                .nulled_cells(
                    headings.len(),
                    &group.types,
                    &group.units,
                    group.rows.len(),
                    cell,
                )
                .into_iter()
                .map(|(row, col)| NulledCell {
                    line: group.rows[row].line,
                    heading: headings[col].clone(),
                    value: cell(col, row).unwrap_or_default().to_string(),
                })
                .collect(),
        )
    }

    /// `{group: parent}` for every group in the file that names a parent —
    /// the group its `_parent_id` hashes into, resolved exactly as `table_ipc`
    /// keys it: the registry for a standard group, the file's own `DICT_PGRP`
    /// for a file-declared one (`-`/blank = none). `at(…, { by: "_id" })`
    /// reads it to tell direct children apart. = laterite-py's
    /// `Reading::parents`.
    #[napi]
    #[must_use]
    pub fn parents(&self) -> std::collections::HashMap<String, String> {
        let reg = laterite_ags4_core::registry::registry();
        // The DICT walk only when a group the registry lacks needs it.
        let mut fd = None;
        self.parsed
            .groups
            .keys()
            .filter_map(|code| {
                let parent = match reg.get(code) {
                    Some(desc) => desc.parent.clone(),
                    None => fd
                        .get_or_insert_with(|| {
                            laterite_ags4_core::effective_dict::FileDict::from_parsed(&self.parsed)
                        })
                        .parent(code)
                        .map(str::to_string),
                };
                parent
                    .filter(|p| !p.is_empty() && p != "-")
                    .map(|p| (code.clone(), p))
            })
            .collect()
    }

    /// One group's rows as an Arrow **IPC stream** (`Buffer`), columns already
    /// correctly typed. The Node analog of the pyo3-arrow capsule: the typed
    /// columns come from the one shared emitter (`laterite_ags4_types::arrow_cols`), the
    /// SAME casting Python/wasm use — so a file types byte-identically across
    /// hosts. Returns `null` if the code isn't in the file.
    #[napi]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn table_ipc(
        &self,
        code: String,
        content_hash: Option<bool>,
        with_keys: Option<bool>,
    ) -> Result<Option<Buffer>> {
        let Some(group) = self.group(&code) else {
            return Ok(None);
        };
        // The recovered names, when `read` renamed this group's repeats: the
        // columns, the KEY lookup and the hash all go by the names it shows.
        let headings = self.headings_of(&code, group);
        // Relational layer is always-keyed: a KNOWN group's IPC carries the two
        // content-addressed key columns (`_id` col 0, `_parent_id` col 1) so a
        // cross-group join in `sql()`/`at()` works with no opt-in — the TS
        // `table()` accessor strips them by default. Ids come from the one shared
        // keychain (byte-identical to the DuckDB extension). A custom/passthrough
        // group is absent from the registry → unkeyed IPC (#303).
        //
        // `with_keys` defaults ON (that relational contract). A keys-less read
        // that never joins — the DEFAULT `table(code)`, which strips the columns
        // anyway — passes `false` to skip the keychain compute wholesale rather
        // than build-then-discard it (candidate #6/T6). The two-cache split in
        // `Ags4File` keeps a later `sql()`/`at()` on the same group correct.
        //
        // The hash needs NO registry — it hashes every heading rather than the
        // spec key-chain, so a custom/passthrough group (which gets no `_id` at
        // all) still gets a usable value fingerprint. Keying and hashing are
        // independent knobs, both folded in by the ONE shared
        // `build_group_ipc_synth` (`_id`/`_parent_id` col 0/1, `_content_hash`
        // trailing) so every host gets identical column order by construction —
        // mirrors laterite-py's `Reading::table_for`.
        let reg = laterite_ags4_core::registry::registry();
        let ids = if with_keys.unwrap_or(true) {
            if reg.get(&code).is_some() {
                Some(laterite_ags4_core::keychain::group_row_ids(
                    reg,
                    &code,
                    headings,
                    group.rows.len(),
                    |col, row| group.cell(col, row),
                ))
            } else {
                // Rule 18 (#815): a file-declared group mints from its declared
                // KEY tuple + parent; declared keyless (or undeclared) stays
                // unkeyed. The DICT walk is paid only on this rare branch.
                let fd = laterite_ags4_core::effective_dict::FileDict::from_parsed(&self.parsed);
                let v = laterite_ags4_core::keychain::group_row_ids_effective(
                    reg,
                    &fd,
                    &code,
                    headings,
                    group.rows.len(),
                    |col, row| group.cell(col, row),
                );
                (!v.is_empty()).then_some(v)
            }
        } else {
            None
        };
        let hashes = if content_hash.unwrap_or(false) {
            Some(laterite_ags4_core::keychain::group_content_hashes(
                &code,
                headings,
                &group.units,
                &group.types,
                group.rows.len(),
                |col, row| group.cell(col, row),
            ))
        } else {
            None
        };
        // The UNIT row travels too: a `DT` column declared `hh:mm` or
        // `yyyy-mm` can only be typed against it (#999).
        let buf = laterite_ags4_types::ipc::build_group_ipc_with(
            &laterite_ags4_types::arrow_cols::SynthColumns {
                ids: ids.as_deref(),
                hashes: hashes.as_deref(),
            },
            headings,
            &group.types,
            &group.units,
            self.typing,
            group.rows.len(),
            |col, row| group.cell(col, row),
        )
        .map_err(|e| Error::from_reason(format!("arrow ipc for {code}: {e}")))?;
        Ok(Some(buf.into()))
    }

    /// Re-emit byte-faithful AGS4 text from the retained parse (the raw DATA
    /// values, unchanged). = laterite-py's `Reading::emit`.
    #[napi]
    pub fn emit(&self) -> Result<String> {
        // Python's writer, not `write_ags4`: that one fills a blank TYPE cell
        // with `X`, declaring a type the file never stated, so the two `.text`s
        // differed on exactly the cell Rule 2b's check reports (#1423).
        let mut blocks = laterite_ags4_emit::canonical_matrix_blocks(&self.parsed);
        // Only the groups `read(…, { groups })` kept, under the file's own
        // headings: a recovered name is a reading of the file, not a heading
        // to write.
        if let Some(only) = &self.only {
            blocks.retain(|(code, _)| only.contains(code));
        }
        let mut buf = Vec::new();
        laterite_ags4_emit::write_ags4_matrix(&mut buf, &blocks, false)
            .map_err(|e| Error::from_reason(e.to_string()))?;
        String::from_utf8(buf).map_err(|e| Error::from_reason(format!("emit utf8: {e}")))
    }
}

/// Parse an AGS4 file (`path`), in-memory `text`, or raw `data` bytes into a
/// `Reading` handle. `encoding`: `"utf-8"` (default) / `"windows-1252"` / a label
/// — applies to `path` / `data` (text is already decoded). Throws the classified
/// `kind␟code␟message` (see the error-protocol note) on bad input.
///
/// `recoverDuplicateHeadings` reads a group that repeats a heading under the
/// names `lat read --recover-duplicate-headings` gives it; `groups` keeps only
/// the groups named. Both shape what the handle shows, never the parse it holds.
/// `xn` / `u` (`"string"` default, or `"numeric"`) read the columns the TYPE
/// row declares `XN` / `U` as numbers; any other name is refused.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
#[allow(clippy::too_many_arguments)] // napi boundary: one positional per JS option
pub fn parse_arrow(
    path: Option<String>,
    text: Option<String>,
    data: Option<Uint8Array>,
    encoding: Option<String>,
    recover_duplicate_headings: Option<bool>,
    groups: Option<Vec<String>>,
    xn: Option<String>,
    u: Option<String>,
) -> Result<Reading> {
    // Refused before the parse, so a mistyped option costs no read.
    let typing = ReadTyping::from_names(xn.as_deref(), u.as_deref())
        .map_err(|e| Error::from_reason(format!("bad_args{SEP}5{SEP}{e}")))?;
    // `text` wins, then `data` (raw bytes — V8's ~512 MB string cap doesn't apply,
    // so a web backend can hand a large upload straight in without `.toString()`),
    // then a `path` the engine reads itself. Text is already decoded UTF-8 →
    // `parse_str`; bytes / path decode with the requested encoding, losslessly:
    // a byte it does not decode is refused as not AGS4, not replaced, as `lat
    // read` refuses it (#1377). `validate` keeps its lossy decode.
    let parsed = if let Some(t) = text {
        parse_str(&t)
            .map_err(ValidatorError::from)
            .map_err(|e| thrown(&e))?
    } else if let Some(d) = data {
        let enc = resolve_encoding(encoding.as_deref()).map_err(|e| bad_encoding(&e))?;
        parse_bytes_lossless(d.as_ref(), enc)
            .map_err(ValidatorError::from)
            .map_err(|e| thrown(&e))?
    } else if let Some(p) = path {
        let enc = resolve_encoding(encoding.as_deref()).map_err(|e| bad_encoding(&e))?;
        parse_file_lossless(Path::new(&p), enc).map_err(|e| thrown(&e))?
    } else {
        return Err(Error::from_reason(format!(
            "bad_args{SEP}5{SEP}provide `path`, `text`, or `data`"
        )));
    };
    Ok(Reading::new(
        parsed,
        recover_duplicate_headings.unwrap_or(false),
        groups,
        typing,
    ))
}

/// The typed tree of an AGS4 source, as JSON, for `readTyped`, which builds
/// the generated classes from it (#1443). The source is read as
/// [`parse_arrow`] reads it; the tree, its linkage and the drop report are
/// core's `typed_read`, which Python's `read_typed` and the Rust crate build
/// from too.
///
/// `{"groups": [...], "rootGroup": i, "roots": {code: i or null}, "report":
/// {...}}`, the groups parents
/// first, each `{"code", "custom", "parentGroup", "headings": [[name, type,
/// tsType]], "rows": [[cell, ...]], "parents": [index or null]}`. A `DT` cell
/// is its ISO text; `tsType` says which cells the TS side makes a `Date`.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn read_typed(
    path: Option<String>,
    text: Option<String>,
    data: Option<Uint8Array>,
    encoding: Option<String>,
    truncate_excess_fields: Option<bool>,
) -> Result<String> {
    use laterite_ags4_core::typed_read::{TypedCell, TypedReadError, read_typed};

    let parsed = if let Some(t) = text {
        parse_str(&t)
            .map_err(ValidatorError::from)
            .map_err(|e| thrown(&e))?
    } else if let Some(d) = data {
        let enc = resolve_encoding(encoding.as_deref()).map_err(|e| bad_encoding(&e))?;
        parse_bytes_lossless(d.as_ref(), enc)
            .map_err(ValidatorError::from)
            .map_err(|e| thrown(&e))?
    } else if let Some(p) = path {
        let enc = resolve_encoding(encoding.as_deref()).map_err(|e| bad_encoding(&e))?;
        parse_file_lossless(Path::new(&p), enc).map_err(|e| thrown(&e))?
    } else {
        return Err(Error::from_reason(format!(
            "bad_args{SEP}5{SEP}provide `path`, `text`, or `data`"
        )));
    };
    let tree = read_typed(&parsed, truncate_excess_fields.unwrap_or(false)).map_err(|e| {
        let code = e.exit_code();
        match &e {
            // The words `read` refuses the group in, without its claim that
            // the other groups still read: here none do.
            TypedReadError::RepeatedHeading { group, heading } => Error::from_reason(format!(
                "repeated_heading{SEP}{code}{SEP}group '{group}' repeats the heading '{heading}' \
                 (AGS4 Rule 7), so it cannot be read as a table: two columns would \
                 share one name. fix({{ risky: true }}) renames the repeat."
            )),
            TypedReadError::ExcessFields {
                group,
                line,
                found,
                declared,
            } => Error::from_reason(format!(
                "excess_fields{SEP}{code}{SEP}{}",
                laterite_ags4_parse::excess_fields_refusal(
                    group,
                    *line,
                    *found,
                    *declared,
                    "{ truncateExcessFields: true }",
                )
            )),
            TypedReadError::NoProj => {
                Error::from_reason(format!("{}{SEP}{code}{SEP}{e}", e.kind()))
            }
        }
    })?;

    let groups: Vec<Value> = tree
        .groups
        .iter()
        .map(|g| {
            let headings: Vec<Value> = g
                .headings
                .iter()
                .map(|h| {
                    let ts = laterite_ags4_types::field_type(&h.ags_type).typescript;
                    serde_json::json!([h.name, h.ags_type, ts])
                })
                .collect();
            let rows: Vec<Value> = g
                .rows
                .iter()
                .map(|r| {
                    Value::Array(
                        r.cells
                            .iter()
                            .map(|c| match c {
                                TypedCell::Null => Value::Null,
                                TypedCell::Text(s) | TypedCell::Datetime(s) => {
                                    Value::from(s.as_str())
                                }
                                TypedCell::Integer(i) => Value::from(*i),
                                TypedCell::Decimal(f) => Value::from(*f),
                                TypedCell::Bool(b) => Value::from(*b),
                            })
                            .collect(),
                    )
                })
                .collect();
            serde_json::json!({
                "code": g.code,
                "custom": g.custom,
                "parentGroup": g.parent_group,
                "headings": headings,
                "rows": rows,
                "parents": g.rows.iter().map(|r| r.parent).collect::<Vec<_>>(),
            })
        })
        .collect();
    let report: Map<String, Value> = tree
        .report
        .groups
        .iter()
        .map(|d| {
            let drops = serde_json::json!({
                "headingsNotInDictionary": d.headings_not_in_dictionary,
                "nulledCells": d.nulled_cells.iter().map(|c| serde_json::json!({
                    "line": c.line, "heading": c.heading, "value": c.value,
                })).collect::<Vec<_>>(),
                "mergedRows": d.merged_rows.iter().map(|m| serde_json::json!({
                    "line": m.line, "into": m.into,
                })).collect::<Vec<_>>(),
                "orphans": d.orphans,
            });
            (d.code.clone(), drops)
        })
        .collect();
    // Every root beside PROJ, by code, with its group's index, or null when
    // the file holds no such group: the caller's `roots` has every code.
    let roots: serde_json::Map<String, serde_json::Value> =
        laterite_ags4_core::typed_read::root_codes()
            .into_iter()
            .map(|code| {
                let at = tree.roots.iter().find(|(c, _)| c == code).map(|&(_, i)| i);
                (code.to_string(), serde_json::json!(at))
            })
            .collect();
    Ok(serde_json::json!({
        "groups": groups,
        "rootGroup": tree.root_group,
        "roots": roots,
        "report": report,
    })
    .to_string())
}

// --- validate -----------------------------------------------------------

/// One rule violation (omitting `severity` ⇒ error, matching the engine).
#[napi(object)]
pub struct Finding {
    pub rule: String,
    pub line: Option<u32>,
    pub group: String,
    pub desc: String,
    pub severity: Option<String>,
}

/// A rule `maxFindingsPerRule` cut (#1089): it kept `shown` of its `total` findings.
/// A list in rule order here; the TS `Report.truncated` keys it by `rule`.
#[napi(object)]
pub struct TruncatedRule {
    pub rule: String,
    pub shown: u32,
    pub total: u32,
}

/// The validation report — the Node mirror of laterite-py's `run_check` dict.
/// `ok` is **false only for un-validatable input** (the TS `raiseFor` raises
/// then); rule *violations* come back in `findings` with `ok:true`. `Report`'s
/// `isValid` is the separate `count == 0`. `json`/`ndjson` are byte-identical
/// to `lat validate --json` / `--ndjson`.
#[napi(object)]
pub struct ValidationReport {
    pub ok: bool,
    /// Set (with `error`) only when `ok` is false — the failure kind the TS
    /// `raiseFor` maps to an exception (`not_ags4`, `unsupported_edition`, …).
    pub error_kind: Option<String>,
    pub error: Option<String>,
    /// Mirrors the `lat` binary: 0 valid / 1 findings on success;
    /// 3 not-found/io, 4 not-utf8/not-ags4/bad-edition, 5 bad-dict on failure.
    pub exit_code: i32,
    pub file: String,
    pub dict_version: String,
    pub resolution: String,
    /// Every finding the run made, whatever its tier — what it SHOWS. A total:
    /// under `maxFindingsPerRule` it also counts the findings `findings` did not keep.
    pub count: u32,
    /// The verdict — what it CONCLUDES (#321). Not `count == 0`: a warning is
    /// shown by default and does not fail, so a file can be `valid` with a
    /// non-zero `count`. Always agrees with `exitCode == 0`.
    pub valid: bool,
    /// Per-tier counts, so a caller can act on the split without re-walking
    /// `findings`. They sum to `count`.
    pub errors: u32,
    pub warnings: u32,
    pub fyi: u32,
    /// Did an `index` certificate stand in for the rule engine? Never "the file was not
    /// checked": a world check (Rule 20's on-disk half) runs even on a certified read.
    pub certified: bool,
    /// If a certificate was offered and NOT used, the stable token for why (the core
    /// `RevalidateReason::as_str`, e.g. `"dictionary_changed"`). `None` when no cert was
    /// offered, or it was vouched.
    pub revalidate_reason: Option<String>,
    pub findings: Vec<Finding>,
    /// The rules `maxFindingsPerRule` cut, in rule order; empty when nothing was.
    pub truncated: Vec<TruncatedRule>,
    pub json: String,
    pub ndjson: String,
}

impl ValidationReport {
    /// The `{ok:false}` failure report (success fields defaulted) — the data
    /// analog of laterite-py's `err_dict`.
    fn failure(kind: &str, exit_code: i32, message: String) -> Self {
        ValidationReport {
            ok: false,
            error_kind: Some(kind.to_string()),
            error: Some(message),
            exit_code,
            file: String::new(),
            dict_version: String::new(),
            resolution: String::new(),
            count: 0,
            // A failure is not a verdict: nothing was validated, so there is no
            // tier to count and nothing to call valid. `exitCode` above already
            // carries the real answer (3/4/5), and `ok:false` tells TS to raise
            // before any of this is read.
            valid: false,
            errors: 0,
            warnings: 0,
            fyi: 0,
            certified: false,
            revalidate_reason: None,
            findings: Vec::new(),
            truncated: Vec::new(),
            json: String::new(),
            ndjson: String::new(),
        }
    }
}

// `findings_json` / `findings_ndjson` are the ENGINE's renderers
// (`laterite_ags4_validator::findings`), re-exported here at the old private
// path so the call sites below are unchanged. This module used to carry a copy
// "ported verbatim from laterite-py's findings_ndjson" — the third of three
// hand-copies of one format (laterite-dev#530). `lat validate --json`, laterite-py's report
// JSON and this binding now all come out of the same function.
use laterite_ags4_validator::findings::{Truncated, findings_json, findings_ndjson};

/// Parse the `--dict` custom-dictionary override for a node call, mirroring the CLI's
/// `apply_dict_args` and laterite-py's helper (laterite-dev#568). The dict arrives as a filesystem
/// path OR raw bytes; the base edition is detected structurally from the dict itself
/// unless `over` forces it (`dictVersion`) or `dict_replace` drops it. `enc` is the
/// caller's already-resolved source encoding — the same one it hands `CheckOptions`.
///
/// Returns `Ok(None)` when no dict was named; errors use the `(exit_code, kind, message)`
/// shape the surface's failure reports take.
fn build_custom_dict(
    dict_path: Option<&str>,
    dict_bytes: Option<&[u8]>,
    dict_replace: bool,
    over: Option<DictVersion>,
    enc: &'static encoding_rs::Encoding,
) -> std::result::Result<Option<overlay::CustomDict>, (i32, &'static str, String)> {
    // The ladder is `hostopts` (#923) — one copy per workspace. What stays
    // here is this surface's spelling of the knobs, so an error names what a
    // JS caller actually typed. The source is spelled as the flag, as the
    // Python binding spells it: the Node `lat` passes this text on, and the
    // three launchers name `--dict` alike (#1296).
    laterite_ags4_hostopts::custom_dict(
        dict_path.map(Path::new),
        dict_bytes,
        dict_replace,
        over,
        enc,
        laterite_ags4_hostopts::DictFlags {
            source: "--dict",
            replace: "dictReplace",
            version: "dictVersion",
        },
    )
    .map_err(|e| (e.code, e.kind, e.message))
}

/// The overlay a `dictionary` (path or bytes) stands for, for the doors that hand
/// an engine a `Dictionary` themselves (`diff`, `merge`) rather than
/// `CheckOptions` (#1305). `over` becomes its base, as on validate. Throws in the
/// `kind␟code␟message` shape the TS `fromNativeError` maps to `BadDictError`.
fn custom_overlay(
    dict_path: Option<&str>,
    dict_bytes: Option<&[u8]>,
    dict_replace: bool,
    over: Option<DictVersion>,
    enc: &'static encoding_rs::Encoding,
) -> Result<Option<overlay::OwnedDelta>> {
    let custom = build_custom_dict(dict_path, dict_bytes, dict_replace, over, enc)
        .map_err(|(code, kind, msg)| Error::from_reason(format!("{kind}{SEP}{code}{SEP}{msg}")))?;
    custom
        .map(|c| {
            c.build_delta().map_err(|e| {
                thrown(&ValidatorError::BadDict {
                    path: c.name.clone().into(),
                    reason: e.to_string(),
                })
            })
        })
        .transpose()
}

/// Run the validator from a `path`, in-memory `text`, or raw `data` — mirrors
/// laterite-py's `validate` helper. Every modality reaches the same door: a path
/// via `check_file_with_dict` (which can also answer `--check-files`), text/bytes
/// via `check_parsed_with_dict` (which cannot, and says so). The edition is
/// resolved INSIDE the door, so all three modalities agree on which dictionary
/// judged the file. Returns `(file, dict_version, resolution, findings)` or the
/// `(exit_code, error_kind, message)` of a hard failure.
#[allow(clippy::type_complexity)]
fn validate_inner(
    path: Option<&str>,
    text: Option<&str>,
    data: Option<&[u8]>,
    opts: &CheckOptions,
    cert: Option<&laterite_ags4_core::index::Sidecar>,
    // Did the CALLER name this certificate at THIS call? A cert reached through
    // `read(file, {index})` and carried on the handle is a hint — the trust model
    // declines it and says why. A cert named on `validate(file, {index})` is an
    // ASSERTION that it belongs to these bytes, so a mismatch is an error. Mirrors
    // laterite-py exactly; the distinction lives here rather than in TypeScript so
    // the check can use bytes already in hand instead of reading the file twice.
    strict_cert: bool,
) -> std::result::Result<
    (
        String,
        String,
        String,
        Findings,
        Truncated,
        bool,
        Option<String>,
    ),
    (i32, &'static str, String),
> {
    let map = |e: ValidatorError| {
        let (code, kind) = classify(&e);
        (code, kind, e.to_string())
    };
    let io_err = |p: &str, e: &std::io::Error| {
        let kind = if e.kind() == std::io::ErrorKind::NotFound {
            "not_found"
        } else {
            "io"
        };
        (3, kind, format!("{p}: {e}"))
    };
    let stale = |label: &str| {
        (
            4,
            "stale_cert",
            format!(
                "the certificate does not match {label} (size / SHA-256 differ) \
                 — the file changed under it; rebuild it with \
                 read(...).validate().certify()"
            ),
        )
    };

    // A path with a cert goes through the door that reads the file itself (#1131), as
    // laterite-py's does: a cert of another size is settled before a byte is read, and
    // one that vouches is checked against a hash taken as the file streams, so the
    // file is never held. Strictness travels with it, so a stale named cert still
    // throws before the engine runs.
    if let (Some(p), Some(c)) = (path, cert) {
        let file = std::fs::File::open(Path::new(p)).map_err(|e| io_err(p, &e))?;
        let out = laterite_ags4_trust::check_reader(laterite_ags4_trust::ReaderRequest {
            file,
            opts,
            cert: Some(c),
            world: WorldScope::OnDisk(PathBuf::from(p)),
            compat: None,
            named: strict_cert,
        })
        .map_err(|e| match e {
            laterite_ags4_trust::ReaderError::Io(e) => io_err(p, &e),
            laterite_ags4_trust::ReaderError::StaleCert => stale(p),
            laterite_ags4_trust::ReaderError::Validate(e) => map(e),
        })?;
        return Ok((
            p.to_string(),
            out.dict_version.as_str().to_string(),
            out.resolution.as_str().to_string(),
            out.findings,
            out.truncated,
            out.certified,
            out.revalidate_reason.map(|r| r.as_str().to_string()),
        ));
    }

    // Bytes, whatever door they came through — a certificate is a statement about bytes.
    // A path can answer `checkFiles` (there is a directory to look beside); text and
    // bytes cannot, and the door REFUSES them rather than reporting Rule 20 clean.
    let (label, bytes, world) = if let Some(p) = path {
        let b = std::fs::read(Path::new(p)).map_err(|e| io_err(p, &e))?;
        (p.to_string(), b, WorldScope::OnDisk(PathBuf::from(p)))
    } else if let Some(t) = text {
        (
            "<text>".to_string(),
            t.as_bytes().to_vec(),
            WorldScope::None,
        )
    } else if let Some(d) = data {
        ("<bytes>".to_string(), d.to_vec(), WorldScope::None)
    } else {
        return Err((
            5,
            "bad_args",
            "provide `path`, `text` or `data`".to_string(),
        ));
    };

    // Fail before the engine, not after: the whole point of a named cert is to
    // NOT do this work, so finding the mismatch afterwards costs exactly what the
    // caller was trying to save. Only staleness is fatal — a cert genuinely for
    // these bytes that cannot answer THIS question (a different engine
    // fingerprint, an unmeasured tier, `checkFiles`) is not a caller error and
    // falls through to the trust model's `revalidateReason`.
    if strict_cert
        && let Some(c) = cert
        && !c.is_fresh_for(&bytes)
    {
        return Err(stale(&label));
    }

    let out = laterite_ags4_trust::check(laterite_ags4_trust::Request {
        bytes: &bytes,
        opts,
        cert,
        world,
        compat: None,
    })
    .map_err(map)?;

    Ok((
        label,
        out.dict_version.as_str().to_string(),
        out.resolution.as_str().to_string(),
        out.findings,
        out.truncated,
        out.certified,
        out.revalidate_reason.map(|r| r.as_str().to_string()),
    ))
}

/// Validate an AGS4 file (`path`) or `text` against the AGS4 rules. `dict_version`
/// `None`/`"auto"` auto-detects from `TRAN_AGS`, else forces an edition. Returns
/// the `{ok:false}` failure report (not a throw) for un-validatable input.
///
/// Severity tiers track importance (like a compiler): errors **and WARNINGs** are
/// returned by default (`includeWarnings` defaults to `true`); pass `false` for
/// errors-only. `includeFyi` (default `false`) adds the low-signal FYI tier.
///
/// Those two decide what the report SHOWS. What it CONCLUDES is decided by
/// errors alone — `warningsAsErrors` (default `false`) is the separate dial that
/// makes warnings fatal too, the compiler's `-Werror`. FYIs never fail.
#[napi]
#[allow(clippy::too_many_arguments)] // the napi surface mirrors lat's flags
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn run_check(
    path: Option<String>,
    text: Option<String>,
    data: Option<Uint8Array>,
    dict_version: Option<String>,
    include_warnings: Option<bool>,
    include_fyi: Option<bool>,
    // The VERDICT dial (#321), separate from the two display dials above: a
    // warning is shown by default and does not fail; this opts into failure.
    warnings_as_errors: Option<bool>,
    check_files: Option<bool>,
    encoding: Option<String>,
    // The custom `--dict` overlay (laterite-dev#568): a path OR raw bytes, plus `dictReplace` to drop
    // the base. Same currency every surface shares.
    dict_path: Option<String>,
    dict_bytes: Option<Uint8Array>,
    dict_replace: Option<bool>,
    // The certificate, if the caller named one. Whether to TRUST it is not decided here,
    // nor in TypeScript — it is decided once, in `laterite_ags4_trust`, for every surface.
    cert: Option<&Sidecar>,
    // Private to the napi ABI — neither `validate()` nor `Ags4File.validate()`
    // exposes it. It records WHICH door the cert came through; see `validate_inner`.
    strict_cert: Option<bool>,
    // Keep at most this many findings per rule (#1089); the counts and the verdict
    // still cover every finding. The TS layer has refused a negative or fractional one.
    max_findings_per_rule: Option<u32>,
) -> Result<ValidationReport> {
    let forced = match resolve_edition(dict_version.as_deref()) {
        Ok(v) => v,
        Err(msg) => return Ok(ValidationReport::failure("bad_dict", 5, msg)),
    };
    // A bad ENCODING is reported the same way a bad EDITION is — as a failure the
    // caller sees, not a silent fallback to UTF-8 (which used to hand back findings
    // that were artefacts of the wrong decoder, blaming the file for a typo).
    let enc = match resolve_encoding(encoding.as_deref()) {
        Ok(e) => e,
        Err(msg) => return Ok(ValidationReport::failure("bad_args", 5, msg)),
    };
    let custom_dict = match build_custom_dict(
        dict_path.as_deref(),
        dict_bytes.as_deref(),
        dict_replace.unwrap_or(false),
        forced,
        enc,
    ) {
        Ok(cd) => cd,
        Err((code, kind, msg)) => return Ok(ValidationReport::failure(kind, code, msg)),
    };
    let mut opts = CheckOptions::default();
    opts.dict_version = forced;
    opts.include_warnings = include_warnings.unwrap_or(true);
    opts.include_fyi = include_fyi.unwrap_or(false);
    opts.check_files = check_files.unwrap_or(false);
    opts.encoding = enc;
    opts.custom_dict = custom_dict;
    opts.max_findings_per_rule = max_findings_per_rule.map(|n| n as usize);
    let (file, dv, res, found, cut, certified, revalidate_reason) = match validate_inner(
        path.as_deref(),
        text.as_deref(),
        data.as_deref(),
        &opts,
        cert.map(|c| &c.inner),
        strict_cert.unwrap_or(false),
    ) {
        Ok(t) => t,
        Err((code, kind, msg)) => return Ok(ValidationReport::failure(kind, code, msg)),
    };
    let findings: Vec<Finding> = found
        .iter()
        .flat_map(|(rule, items)| {
            items.iter().map(move |f| Finding {
                rule: rule.clone(),
                line: f.line,
                group: f.group.clone(),
                desc: f.desc.clone(),
                severity: match f.severity {
                    Severity::Error => None,
                    s => Some(s.as_str().to_string()),
                },
            })
        })
        .collect();
    // `count` is what the report SHOWS; the verdict is what it CONCLUDES
    // (#321). Both travel to TS so `isValid` never has to re-derive one from
    // the other — which is exactly how the surfaces would drift. Both count every
    // finding, including any `maxFindingsPerRule` did not keep.
    let verdict = Verdict::of(&found, &cut, warnings_as_errors.unwrap_or(false));
    // Bounded by the number of validator findings in a file, which can't
    // exceed the file's cell count — far below u32::MAX for any real file.
    #[allow(clippy::cast_possible_truncation)]
    let count = verdict.total() as u32;
    #[allow(clippy::cast_possible_truncation)]
    let truncated = cut
        .iter()
        .map(|(rule, t)| TruncatedRule {
            rule: rule.clone(),
            shown: t.shown as u32,
            total: t.total as u32,
        })
        .collect();
    #[allow(clippy::cast_possible_truncation)]
    Ok(ValidationReport {
        ok: true,
        certified,
        revalidate_reason,
        error_kind: None,
        error: None,
        valid: verdict.is_valid(),
        errors: verdict.errors as u32,
        warnings: verdict.warnings as u32,
        fyi: verdict.fyi as u32,
        exit_code: verdict.exit_code(),
        json: findings_json(&file, &found, &cut),
        ndjson: findings_ndjson(&found, &cut),
        file,
        dict_version: dv,
        resolution: res,
        count,
        findings,
        truncated,
    })
}

// --- fix (mechanical repair) + rule catalogue ---------------------------

/// The AGS4 rule catalogue as the gated `rules_meta.json` — byte-identical to
/// laterite-py's `list_rules()` and `lat rules --json`. The TS
/// layer parses it into typed `RuleMeta[]`. No input file.
#[napi]
#[must_use]
pub fn list_rules() -> String {
    rule_metadata_json().to_string()
}

/// `[edition, resolution]` — the bundled edition the engine resolves for a file
/// declaring `tran_ags` (`None` for no `TRAN_AGS`), and how it chose it. The
/// ladder is `resolve_dict_version`, the one laterite-py's `resolve_dict` and
/// `dict_for` ask. An AGS3 declaration throws `unsupported_edition`.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn resolve_dict(tran_ags: Option<String>) -> Result<Vec<String>> {
    let (dv, res) = laterite_ags4_validator::resolve_dict_version(None, tran_ags.as_deref())
        .map_err(|e| thrown(&e))?;
    Ok(vec![dv.as_str().to_string(), res.as_str().to_string()])
}

/// The bundled standard dictionary for `edition` as JSON — the
/// `{ags_edition, groups:[{code, contents, parent, headings:[…]}]}` shape the
/// browser and `laterite.registry.dictionary()` also render, from the ONE shared
/// `dict::dictionary_dto` builder (#294 F#6). `None`/`"auto"` → the fallback
/// edition; else 4.0.3|4.0.4|4.1|4.1.1|4.2. The TS `registry.dictionary()` parses
/// it. (The generated `GROUPS` stays the default union registry.)
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn registry_dictionary_json(edition: Option<String>) -> Result<String> {
    let version = resolve_edition(edition.as_deref())
        .map_err(Error::from_reason)?
        .unwrap_or(laterite_ags4_validator::dict::FALLBACK);
    let dto = laterite_ags4_validator::dict::dictionary_dto(version);
    serde_json::to_string(&dto).map_err(|e| Error::from_reason(e.to_string()))
}

/// The bundled standard abbreviation list for `edition` as JSON, in the
/// requested `shape` (`"flat"` default → `[{heading, code, description}]`,
/// `"nested"` → `{heading: [{code, description}]}`), from the ONE shared
/// `dict::abbreviations_dto` builder `laterite.registry.abbreviations()` also
/// renders. `edition` resolves as `registry_dictionary_json`'s does; an
/// unknown edition or shape throws. The TS `registry.abbreviations()` parses it.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn registry_abbreviations_json(
    edition: Option<String>,
    shape: Option<String>,
) -> Result<String> {
    use laterite_ags4_validator::dict::{AbbreviationShape, abbreviations_dto};
    let version = resolve_edition(edition.as_deref())
        .map_err(Error::from_reason)?
        .unwrap_or(laterite_ags4_validator::dict::FALLBACK);
    let shape = AbbreviationShape::from_label(shape.as_deref()).map_err(Error::from_reason)?;
    let dto = abbreviations_dto(version, shape);
    serde_json::to_string(&dto).map_err(|e| Error::from_reason(e.to_string()))
}

/// Compare two AGS4 documents (raw `a` baseline / `b` revision bytes) — the
/// revision diff, mirroring laterite-py's `diff()` and the wasm `diff()`.
/// `dict_version` `None`/`"auto"` resolves the KEY-heading edition from the
/// revision (`b`)'s `TRAN_AGS`, else forces it; `encoding` decodes both sides
/// (default UTF-8). Returns the serialised `RevisionDelta` JSON — the shared
/// `laterite-ags4-diff` leaf's `{groups, groups_added, groups_removed,
/// total_added, total_removed, total_changed}` shape — that the TS `diff()`
/// parses. Parse failure throws the mapped error (`NotAgs4Error`, …). A custom
/// dictionary (`dict_path` or `dict_bytes`, `dict_replace`) supplies the KEY
/// headings instead, and `TRAN_AGS` is not consulted (#1305).
/// `max_rows_per_group` caps each group's per-row detail; the counts stay the
/// true totals.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
#[allow(clippy::too_many_arguments)]
pub fn diff(
    a: Uint8Array,
    b: Uint8Array,
    dict_version: Option<String>,
    encoding: Option<String>,
    dict_path: Option<String>,
    dict_bytes: Option<Uint8Array>,
    dict_replace: Option<bool>,
    max_rows_per_group: Option<u32>,
    truncate_excess_fields: Option<bool>,
) -> Result<String> {
    // A bad edition throws in the `kind␟code␟message` shape the TS `fromNativeError`
    // maps to BadDictError (parse errors below reuse `thrown` for the same reason).
    let forced = resolve_edition(dict_version.as_deref())
        .map_err(|m| Error::from_reason(format!("bad_dict{SEP}5{SEP}{m}")))?;
    let enc = resolve_encoding(encoding.as_deref()).map_err(|e| bad_encoding(&e))?;
    // Lossless, as `read` is: a byte the encoding does not decode is refused as
    // not AGS4 rather than compared as U+FFFD (#1382).
    let pa = parse_bytes_lossless(a.as_ref(), enc)
        .map_err(ValidatorError::from)
        .map_err(|e| thrown(&e))?;
    let pb = parse_bytes_lossless(b.as_ref(), enc)
        .map_err(ValidatorError::from)
        .map_err(|e| thrown(&e))?;
    refuse_excess_fields(&[&pa, &pb], truncate_excess_fields)?;
    // KEY headings come from the dictionary: the custom one when given, else the
    // edition from the revision (b)'s TRAN_AGS (unless dict_version forces it),
    // falling back to the standard.
    let overlay = custom_overlay(
        dict_path.as_deref(),
        dict_bytes.as_deref(),
        dict_replace.unwrap_or(false),
        forced,
        enc,
    )?;
    let dict = if let Some(d) = &overlay {
        Dictionary::layered(d)
    } else {
        let tran = laterite_ags4_validator::tran_ags_of(&pb);
        Dictionary::bundled(
            laterite_ags4_validator::resolve_dict_version(forced, tran.as_deref())
                .map_or(laterite_ags4_validator::dict::FALLBACK, |(dv, _)| dv),
        )
    };
    let cap = max_rows_per_group.map(|c| c as usize);
    let delta = laterite_ags4_diff::diff_parsed(&pa, &pb, &dict, cap);
    // The shared pretty render: the TS `diff()` parses it (layout-indifferent)
    // AND keeps the raw string as `toJson()`, which the npx launcher prints
    // verbatim — one `--json` byte shape across the three launchers (#542).
    Ok(laterite_ags4_diff::delta_json(&delta))
}

/// Refuse the first DATA row, across `files`, with more fields than its group
/// has headings, as `read` refuses it, unless `truncateExcessFields`: diff and
/// merge bind cells by heading, so they would otherwise compare or merge the
/// row without its extra values and say nothing (#1416). The class `read`
/// gives the row: the file is unusable as read.
fn refuse_excess_fields(files: &[&ParsedFile], truncate_excess_fields: Option<bool>) -> Result<()> {
    if truncate_excess_fields.unwrap_or(false) {
        return Ok(());
    }
    match files.iter().find_map(|pf| {
        laterite_ags4_parse::first_excess_fields_refusal(pf, "{ truncateExcessFields: true }")
    }) {
        Some(refusal) => Err(Error::from_reason(format!(
            "excess_fields{SEP}6{SEP}{refusal}"
        ))),
        None => Ok(()),
    }
}

/// The merge result. `bytes` is the reconciled AGS4 document; `warningsJson` and
/// `revisionsJson` are the advisory-notes and per-row-revision audits (arrays of
/// `{kind,group,heading,message}` / `{group,key,changed,winner_file}` — the
/// engine structs' canonical wire shape, byte-identical to PyO3's fragments)
/// that the TS `merge()` parses, renaming `winner_file` → `winnerFile` for its
/// own API (#542).
/// The transmission a file represents, as ONE napi object.
///
/// Five REQUIRED headings crossed this boundary as five consecutive same-typed
/// `Option<String>` parameters, hand-flattened by `ts/index.ts` — a transposition
/// no compiler on either side could catch. Named fields end that.
#[napi(object)]
pub struct TranInput {
    pub issue: Option<String>,
    pub date: Option<String>,
    pub producer: Option<String>,
    pub recipient: Option<String>,
    pub status: Option<String>,
    pub description: Option<String>,
    pub remarks: Option<String>,
}

impl TranInput {
    /// Fold to the shared type. Policy lives in `TranStamp::from_parts` — all
    /// five or none, with `description`/`remarks` outside that rule — so Node
    /// cannot answer "is this enough" differently from the CLI, Python or the
    /// browser. The two optionals used to be applied HERE, after the fold, which
    /// worked and meant the seam was not the single owner it claims to be: the
    /// surfaces that did not repeat the trick silently dropped them (#730).
    fn fold(self) -> Result<Option<laterite_ags4_emit::TranStamp>> {
        let stamp = laterite_ags4_emit::TranStamp::from_parts(
            self.issue,
            self.date,
            self.producer,
            self.recipient,
            self.status,
            self.description,
            self.remarks,
        )
        .map_err(|e| Error::from_reason(e.to_string()))?;
        Ok(stamp)
    }
}

#[napi(object)]
pub struct MergeOutput {
    pub bytes: Buffer,
    pub warnings_json: String,
    pub revisions_json: String,
}

/// Reconcile N AGS4 deliveries of one project into one file (raw `files` bytes,
/// ≥2) — the Node port of laterite-py's `merge()`, over the SAME shared
/// `laterite-ags4-merge` leaf the CLI uses. Files merge in argument order (a
/// later file wins a KEY conflict); rows are identified by their dictionary KEY
/// headings. A heading two files typed differently throws `MergeConflictError`
/// unless `onTypeClash` settles it — `"promote"` keeps the greatest nDP precision
/// (zero-padding the coarser values), `"coerce"` also joins an `X` column to the
/// typed one, `"widen"` goes to `U` for number types and `X` otherwise (no value
/// rewritten), `"round"` takes the coarsest nDP precision. `"promote"`, `"coerce"`
/// and `"round"` throw the same error, naming every column they will not settle.
/// A complete `tran` stamps a synthesised merge-TRAN; omit it and TRAN is
/// reconciled like any other group — or, with `onMissingTran: "error"`, the
/// merge is refused before any bytes are produced. The edition is the newest file's `TRAN_AGS`
/// unless `dictVersion` forces it, or a custom dictionary (`dict_path` /
/// `dict_bytes`, `dict_replace`) is the dictionary for the whole merge (#1305).
/// Parse failure throws the mapped error.
#[napi]
#[allow(clippy::too_many_arguments)]
#[allow(clippy::needless_pass_by_value)]
// napi boundary: owns the deserialized input
// napi deserialises `recode` into the default-hasher HashMap; no caller can
// supply another, as at `emit_ags4_from_ipc`.
#[allow(clippy::implicit_hasher)]
pub fn merge(
    files: Vec<Uint8Array>,
    on_type_clash: Option<String>,
    on_missing_tran: Option<String>,
    dict_version: Option<String>,
    encoding: Option<String>,
    tran: Option<TranInput>,
    // `"keep"` (default) | `"prune"` — the unioned DICT rows' fate (#1011).
    dict_rows: Option<String>,
    // `"input"` (default) | `"key"` — the merged rows' order (#1008).
    row_order: Option<String>,
    // `"keep"` (default) | `"standard"` — ABBR codes differing only by case (#1010).
    on_code_case: Option<String>,
    // `{heading: {fromCode: toCode}}` — caller-named code rewrites (#1010).
    recode: Option<std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
    // A custom dictionary, as a path or its bytes (#1305).
    dict_path: Option<String>,
    dict_bytes: Option<Uint8Array>,
    dict_replace: Option<bool>,
    // `"report"` (default) | `"autofix"` | `"strict"` — the write that ends
    // the merge, as `buildAgs4`'s `mode` (#1309).
    mode: Option<String>,
    // Merge a row's excess fields away rather than refuse it, as `read`'s
    // option of the same name (#1416).
    truncate_excess_fields: Option<bool>,
) -> Result<MergeOutput> {
    use laterite_ags4_merge::{
        CodeCaseMode, DictRows, MergeError, MergeOpts, MissingTranMode, Recode, RowOrder,
        TypeClashMode, merge_parsed_in,
    };

    if files.len() < 2 {
        return Err(Error::from_reason(format!(
            "bad_args{SEP}5{SEP}merge needs at least two files"
        )));
    }
    let forced = resolve_edition(dict_version.as_deref())
        .map_err(|m| Error::from_reason(format!("bad_dict{SEP}5{SEP}{m}")))?;
    let enc = resolve_encoding(encoding.as_deref()).map_err(|e| bad_encoding(&e))?;
    // Lossless, as `read` is: a byte the encoding does not decode is refused as
    // not AGS4, never merged into the output as U+FFFD (#1382).
    let parsed: Vec<_> = files
        .iter()
        .map(|b| {
            parse_bytes_lossless(b.as_ref(), enc)
                .map_err(ValidatorError::from)
                .map_err(|e| thrown(&e))
        })
        .collect::<Result<_>>()?;
    refuse_excess_fields(&parsed.iter().collect::<Vec<_>>(), truncate_excess_fields)?;

    // Edition from the newest (last) file's TRAN_AGS, forced by dictVersion —
    // unless a custom dictionary is given, which fixes its own base.
    let overlay = custom_overlay(
        dict_path.as_deref(),
        dict_bytes.as_deref(),
        dict_replace.unwrap_or(false),
        forced,
        enc,
    )?;
    let dict = match &overlay {
        Some(d) => Dictionary::layered(d),
        None => Dictionary::bundled(
            laterite_ags4_validator::resolve_dict_version(
                forced,
                parsed
                    .last()
                    .and_then(laterite_ags4_validator::tran_ags_of)
                    .as_deref(),
            )
            .map_or(laterite_ags4_validator::dict::FALLBACK, |(dv, _)| dv),
        ),
    };

    // All five or none — the shared rule, in the shared place. This was a
    // hand-rolled issue+date match letting producer/recipient/status default to
    // empty: three REQUIRED headings, silently blank. `ags` is merge's to fill
    // from the edition it resolved, so the caller no longer states it.
    let tran = tran.map(TranInput::fold).transpose()?.flatten();

    // One vocabulary for every surface: the accepted tokens and the rejection
    // message come from the merge crate's FromStr, so Node cannot drift from the CLI.
    let clash: TypeClashMode = on_type_clash
        .as_deref()
        .unwrap_or("error")
        .parse()
        .map_err(|m: String| napi::Error::new(napi::Status::InvalidArg, m))?;

    // Same vocabulary discipline as the clash mode above: the tokens and the
    // rejection message come from the merge crate's FromStr, never retyped here.
    let missing_tran: MissingTranMode =
        on_missing_tran
            .as_deref()
            .unwrap_or("reconcile")
            .parse()
            .map_err(|m: String| napi::Error::new(napi::Status::InvalidArg, m))?;
    let dict_rows: DictRows = dict_rows
        .as_deref()
        .unwrap_or("keep")
        .parse()
        .map_err(|m: String| napi::Error::new(napi::Status::InvalidArg, m))?;
    let row_order: RowOrder = row_order
        .as_deref()
        .unwrap_or("input")
        .parse()
        .map_err(|m: String| napi::Error::new(napi::Status::InvalidArg, m))?;
    let on_code_case: CodeCaseMode = on_code_case
        .as_deref()
        .unwrap_or("keep")
        .parse()
        .map_err(|m: String| napi::Error::new(napi::Status::InvalidArg, m))?;
    // `buildAgs4`'s parser, with merge's own default: the engine writes a
    // merge as given (#1302), so an omitted mode must not mean `autofix`.
    let emit_mode = library_write_mode(Some(mode.as_deref().unwrap_or("report")))
        .map_err(|m| napi::Error::new(napi::Status::InvalidArg, m))?;
    // Ordered, so the engine's plan (and any message naming an entry) does not
    // depend on JS object iteration order.
    let recode: Recode = recode
        .unwrap_or_default()
        .into_iter()
        .map(|(h, m)| (h, m.into_iter().collect()))
        .collect();

    let opts = MergeOpts {
        on_type_clash: clash,
        on_missing_tran: missing_tran,
        edition: dict.version(),
        emit_mode,
        tran,
        dict_rows,
        row_order,
        on_code_case,
        recode,
    };

    match merge_parsed_in(&parsed, &opts, &dict) {
        Ok(res) => {
            // Straight off the engine structs — their Serialize derive owns the
            // wire shape, identical to the other two launchers' fragments. That
            // makes this `winner_file` where it used to be `winnerFile`: the TS
            // `merge()` renames at its API boundary, the wire stays canonical
            // (#542).
            Ok(MergeOutput {
                bytes: res.bytes.into(),
                warnings_json: serde_json::to_string(&res.warnings).unwrap_or_else(|_| "[]".into()),
                revisions_json: serde_json::to_string(&res.revisions)
                    .unwrap_or_else(|_| "[]".into()),
            })
        }
        // Every merge refusal is a schema-level rejection (exit 6), thrown in the
        // SEP form the TS `fromNativeError` maps to ONE MergeConflictError. The
        // token names which refusal it was, so that class can carry it as `kind`
        // (#1309): the four need different fixes. The tokens are laterite-py's,
        // and `TypeUnsettled` shares `type_conflict` there as here. Each is
        // spelled out whole so `test/errors.test.ts` can read it as a producer.
        Err(e @ (MergeError::TypeConflict { .. } | MergeError::TypeUnsettled { .. })) => {
            Err(Error::from_reason(format!("type_conflict{SEP}6{SEP}{e}")))
        }
        Err(e @ MergeError::UnitConflict { .. }) => {
            Err(Error::from_reason(format!("unit_conflict{SEP}6{SEP}{e}")))
        }
        Err(e @ MergeError::MissingTran) => {
            Err(Error::from_reason(format!("missing_tran{SEP}6{SEP}{e}")))
        }
        Err(e @ MergeError::KeyCollision { .. }) => {
            Err(Error::from_reason(format!("key_collision{SEP}6{SEP}{e}")))
        }
        Err(e @ MergeError::Emit(_)) => {
            Err(Error::from_reason(format!("emit_error{SEP}6{SEP}{e}")))
        }
        // A recode naming what the inputs do not have is the caller's argument —
        // `bad_args`, as on the Python binding.
        Err(e @ MergeError::Recode(_)) => {
            Err(Error::from_reason(format!("bad_args{SEP}5{SEP}{e}")))
        }
    }
}

/// Raw group cells for the Node CLI `lat read` — a JSON string
/// `{"order":[...],"groups":{code:{"headings":[...],"rows":[[cell,...]]}}}`,
/// straight from core's read codec (no typing), so `lat read --json` / `--csv`
/// match the Rust binary and Python byte-for-byte (#430).
///
/// A group whose HEADING row repeats a name is listed in `order`, left out of
/// `groups` and named in `refused` (`{code: heading}`), as the binary's own
/// `read` sets it aside: the caller refuses that group, not the file.
///
/// `encoding` decodes the file from that label first (the read codec takes
/// UTF-8), as the binary's `lat read --encoding` does.
///
/// `data`, when given, is read in place of the file at `path`: the bytes
/// `lat read -` took from stdin (#1310), decoded as a file's would be.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn read_groups_raw(
    path: Option<String>,
    recover_duplicate_headings: Option<bool>,
    truncate_excess_fields: Option<bool>,
    encoding: Option<String>,
    data: Option<Buffer>,
) -> Result<String> {
    // The words `read_ags4_partial` refuses a file it cannot open with: the
    // bytes are read here so they can be decoded first.
    let raw = match data {
        Some(d) => d.to_vec(),
        None => std::fs::read(path.unwrap_or_default())
            .map_err(|e| {
                laterite_ags4_core::error::CliError::Schema(format!("open AGS4 file: {e}"))
            })
            .map_err(|e| Error::from_reason(e.to_string()))?,
    };
    let bytes = decoded(raw, encoding.as_deref())?;
    let read = laterite_ags4_core::ags4_codec::read_ags4_bytes_partial(
        &bytes,
        read_opts_from(recover_duplicate_headings, truncate_excess_fields),
    );
    // The codec numbers an AGS3 file and bytes that are not UTF-8 as schema
    // errors, and reads a file with no GROUP row as no groups. The binary's
    // `lat read` refuses all three as not AGS4, exit 4, and so does the
    // caller, from this classified throw (#1374, #1376).
    let nothing_read = match &read {
        Ok(p) => p.order().is_empty(),
        Err(_) => true,
    };
    if nothing_read && let Some(refusal) = laterite_ags4_core::ags4_codec::read_refusal(&bytes) {
        return Err(refusal_thrown(&refusal));
    }
    let read = read.map_err(|e| match e {
        // A structure the codec cannot walk, or a file too large to address:
        // not AGS4 to read, exit 4, as the binary's `lat read` exits (#1417).
        laterite_ags4_core::error::CliError::Schema(_) => {
            Error::from_reason(format!("not_ags4{SEP}4{SEP}{e}"))
        }
        // The flag `lat read` takes, not the codec's Rust option (#1418).
        laterite_ags4_core::error::CliError::ExcessFields {
            group,
            line,
            found,
            declared,
        } => Error::from_reason(laterite_ags4_parse::excess_fields_refusal(
            &group,
            line,
            found,
            declared,
            "--truncate-excess-fields",
        )),
        _ => Error::from_reason(e.to_string()),
    })?;
    let parsed = read.sound();
    let refused: Map<String, Value> = read
        .refused()
        .map(|(group, heading)| (group.to_string(), Value::from(heading)))
        .collect();
    let mut groups = Map::new();
    for code in parsed.order() {
        if let Some(g) = parsed.get(code) {
            // Positional projection straight off the span-backed accessors
            // (#900) — one row's worth of owned cells at a time.
            let rows: Vec<Value> = (0..g.n_rows())
                .map(|i| Value::Array(g.row_cells(i).map(Value::from).collect()))
                .collect();
            let mut gd = Map::new();
            gd.insert("headings".to_string(), Value::from(g.headings().to_vec()));
            gd.insert("rows".to_string(), Value::Array(rows));
            groups.insert(code.clone(), Value::Object(gd));
        }
    }
    let out = serde_json::json!({
        "order": read.order(),
        "groups": Value::Object(groups),
        "refused": Value::Object(refused),
    });
    serde_json::to_string(&out).map_err(|e| Error::from_reason(e.to_string()))
}

/// `lat read --json` for one group: the rendered string, from core's ONE JSON
/// writer. `ts/cli.ts` used to build this with `JSON.stringify(x, null, 2)`
/// while the binary used `serde_json` and Python used `json.dumps` — three
/// different JSON libraries kept byte-identical by hand-discipline, with no gate
/// on `read` output (laterite-dev#530).
#[napi]
#[must_use]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn render_read_json(headings: Vec<String>, rows: Vec<Vec<String>>) -> String {
    laterite_ags4_core::read_render::render_rows_json(&headings, &rows)
}

/// `lat read --csv` for one group: the rendered string, from core's ONE CSV
/// writer (RFC-4180-ish quoting). Replaces `ts/cli.ts`'s hand-ported `csvRow`.
#[napi]
#[must_use]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn render_read_csv(headings: Vec<String>, rows: Vec<Vec<String>>) -> String {
    laterite_ags4_core::read_render::render_rows_csv(&headings, &rows)
}

// --- the .ags.idx certificate (#294 Batch E / #14) ----------------------

/// A `TierCoverage` as JS sees it: the count, or `null` if the tier was never run.
fn tier_count(c: laterite_ags4_core::index::TierCoverage) -> Option<u32> {
    match c {
        laterite_ags4_core::index::TierCoverage::NotMeasured => None,
        laterite_ags4_core::index::TierCoverage::Measured { count } => Some(count),
    }
}

/// The `.ags.idx` validity certificate — the Node mirror of laterite-py's
/// `Sidecar` pyclass, wrapping the ONE core `laterite_ags4_core::index::Sidecar`
/// so a Node-minted cert is byte-identical + checker-compatible with Python and
/// `lat certify`. `Ags4File.certify()` mints one; `read(file, {index})` consumes
/// it; a fresh + engine-matching cert lets a later `.validate()` skip the rule
/// engine.
///
/// The DuckDB extension also reads these, but "checker-compatible" is the wrong
/// word for it: it never runs the checker. It consumes only the byte-offset index
/// for a sliced read, gating on size — so it shares the FORMAT with the doors
/// above, not the trust decision.
#[napi]
pub struct Sidecar {
    inner: laterite_ags4_core::index::Sidecar,
}

#[napi]
impl Sidecar {
    /// **Mint** a certificate for `data` — validating it here, first.
    ///
    /// This replaces `assemble`, whose signature was
    /// `(data, edition, checkedAt, warnings?, fyi?, …)`: the caller told it what the
    /// verdict had been, and the OPTIONAL counts defaulted to zero. Nothing on the TS
    /// side ever passed them. So every certificate this addon produced recorded "0
    /// warnings, 0 FYI" without anything having looked, and a later warnings request read
    /// that zero and skipped the engine.
    ///
    /// There is no parameter here through which a caller could assert a verdict. `mint`
    /// runs the rules itself, with both tiers on, and records what they returned. It
    /// refuses a file with ERRORS; warnings and FYI are recorded, not fatal.
    #[napi(factory)]
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn mint(
        data: Uint8Array,
        checked_at: String,
        dict_version: Option<String>,
        encoding: Option<String>,
        compat: Option<String>,
        dict_path: Option<String>,
        dict_bytes: Option<Uint8Array>,
        dict_replace: Option<bool>,
    ) -> Result<Sidecar> {
        let forced = resolve_edition(dict_version.as_deref()).map_err(Error::from_reason)?;
        let enc = laterite_ags4_parse::resolve_encoding(encoding.as_deref()).ok_or_else(|| {
            Error::from_reason(format!(
                "unknown encoding {:?}",
                encoding.unwrap_or_default()
            ))
        })?;
        // The cert records WHICH custom dictionary judged the file (laterite-dev#568, O-48): a mint
        // against a `--dict` overlay stamps its {name, hash}, and a later read naming a
        // different dict revalidates rather than inheriting a stale verdict.
        let custom_dict = build_custom_dict(
            dict_path.as_deref(),
            dict_bytes.as_deref(),
            dict_replace.unwrap_or(false),
            forced,
            enc,
        )
        .map_err(|(code, kind, msg)| Error::from_reason(format!("{kind}{SEP}{code}{SEP}{msg}")))?;
        let mut opts = CheckOptions::default();
        opts.dict_version = forced;
        opts.encoding = enc;
        opts.custom_dict = custom_dict;
        let inner =
            laterite_ags4_trust::mint(data.as_ref(), &opts, checked_at, compat).map_err(|e| {
                match &e {
                    // The same `kind␟code␟message` shape every other dictionary refusal throws,
                    // so the TS layer raises `BadDictError` (exit 5) rather than a bare error.
                    laterite_ags4_trust::MintError::Validate(v) if v.kind() == "bad_dict" => {
                        Error::from_reason(format!("bad_dict{SEP}5{SEP}{e}"))
                    }
                    // An AGS3 `TRAN_AGS` likewise, so it is `UnsupportedEditionError` (exit 4),
                    // as `read` and `validate` raise it (#1394).
                    laterite_ags4_trust::MintError::Validate(v)
                        if v.kind() == "unsupported_edition" =>
                    {
                        Error::from_reason(format!("unsupported_edition{SEP}4{SEP}{e}"))
                    }
                    _ => Error::from_reason(e.to_string()),
                }
            })?;
        Ok(Sidecar { inner })
    }

    /// Parse a certificate from its on-disk `.ags.idx` JSON bytes, rejecting an
    /// unknown format version. Throws on malformed / unsupported JSON.
    #[napi(factory)]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn from_json(data: Uint8Array) -> Result<Sidecar> {
        let inner = laterite_ags4_core::index::Sidecar::from_json(data.as_ref())
            .map_err(|e| Error::from_reason(e.to_string()))?;
        Ok(Sidecar { inner })
    }

    /// Serialise to the on-disk `.ags.idx` JSON (pretty).
    #[napi]
    pub fn to_json(&self) -> Result<Buffer> {
        self.inner
            .to_json()
            .map(Buffer::from)
            .map_err(|e| Error::from_reason(e.to_string()))
    }

    /// Is this certificate still current for `data`? Strong check: format version +
    /// byte length + SHA-256. A mismatch means the source changed under the cert.
    #[napi]
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
    pub fn is_fresh_for(&self, data: Uint8Array) -> bool {
        self.inner.is_fresh_for(data.as_ref())
    }

    #[napi(getter)]
    #[must_use]
    pub fn version(&self) -> u32 {
        self.inner.version
    }
    /// The certified source's byte length (a JS number; AGS files are well within
    /// the 2^53 safe-integer range).
    #[napi(getter)]
    #[must_use]
    pub fn size(&self) -> f64 {
        self.inner.file.size as f64
    }
    #[napi(getter)]
    #[must_use]
    pub fn sha256(&self) -> String {
        self.inner.file.sha256.clone()
    }
    /// The AGS edition the rules were run against.
    #[napi(getter)]
    #[must_use]
    pub fn edition(&self) -> String {
        self.inner.validation.edition.edition().to_string()
    }
    /// Was that edition FORCED (`dictVersion`), or auto-resolved from `TRAN_AGS`? One
    /// fact with the edition string, not two — a forced run and an auto run can name the
    /// same edition having applied different dictionaries.
    #[napi(getter)]
    #[must_use]
    pub fn edition_forced(&self) -> bool {
        self.inner.validation.edition.is_forced()
    }
    #[napi(getter)]
    #[must_use]
    pub fn validator(&self) -> String {
        self.inner.validation.validator.clone()
    }
    /// The fingerprint of the rule engine that produced this verdict — a hash of the rule
    /// sources and the bundled dictionary, NOT the addon's version. A rule can change
    /// without a version bump; this cannot.
    #[napi(getter)]
    #[must_use]
    pub fn engine(&self) -> String {
        self.inner.validation.engine.clone()
    }
    #[napi(getter)]
    #[must_use]
    pub fn compat(&self) -> Option<String> {
        self.inner.validation.compat.clone()
    }
    #[napi(getter)]
    #[must_use]
    pub fn checked_at(&self) -> String {
        self.inner.validation.checked_at.clone()
    }
    /// The decoder the certified bytes were READ through (`"UTF-8"`, `"windows-1252"`, …).
    /// The rules judge the TEXT the bytes decode to, and two decoders can reach two
    /// verdicts on one unchanged file — so a cert minted under one does not answer a
    /// request made under another.
    #[napi(getter)]
    #[must_use]
    pub fn encoding(&self) -> String {
        self.inner.validation.encoding.clone()
    }

    /// Findings of each tier that the validation **measured** — or `null` if it never ran
    /// that tier's rules. `null` is the point: the old format stored a plain number that
    /// defaulted to 0, so "found none" and "never looked" were the same value.
    #[napi(getter)]
    #[must_use]
    pub fn errors(&self) -> Option<u32> {
        tier_count(self.inner.validation.errors)
    }
    #[napi(getter)]
    #[must_use]
    pub fn warnings(&self) -> Option<u32> {
        tier_count(self.inner.validation.warnings)
    }
    #[napi(getter)]
    #[must_use]
    pub fn fyi(&self) -> Option<u32> {
        tier_count(self.inner.validation.fyi)
    }

    /// The groups the file's own DICT declares (#768), sorted — or `null` for a
    /// cert minted before the field existed (nothing measured; an empty array
    /// means measured, the file declares nothing). Names only — the
    /// definitions stay in `DICT`, which the byte index locates.
    #[napi(getter)]
    #[must_use]
    pub fn defines(&self) -> Option<Vec<String>> {
        self.inner.defines.clone()
    }
}

/// One applied fix — the Node mirror of laterite-py's `applied[]` entries.
/// `kind`/`risk` are the serde `snake_case` strings (`strip_bom`, `safe`, …) so
/// the shape is identical across Python / CLI / Node.
#[napi(object)]
pub struct AppliedFix {
    pub kind: String,
    pub label: String,
    pub rule: String,
    pub line: Option<u32>,
    pub risk: String,
}

/// Map the engine's `Fix` records to the napi `AppliedFix` shape — shared by
/// `fix()`'s `FixReport.applied` and `buildAgs4`'s `EmitResult.applied` so both
/// present an identical ledger (#294 F#7). `kind`/`risk` come from the engine's
/// own `as_str` (#937), the same spelling every surface gets.
fn to_applied_fixes(fixes: &[Fix]) -> Vec<AppliedFix> {
    fixes
        .iter()
        .map(|f| AppliedFix {
            kind: f.kind.as_str().to_string(),
            label: f.label.clone(),
            rule: f.rule.clone(),
            line: f.line,
            risk: f.risk.as_str().to_string(),
        })
        .collect()
}

// #938 deliberately does NOT route the TS `stagedWrite` through a napi door
// here: `p2.test.ts` pins node's `out=` failure contract to real fs error
// shapes (`/ENOENT/`), and an `OptError` squashed through `from_reason`
// cannot reproduce them without a hand-mapped errno table — worse fidelity
// than the fs-native TS implementation it would replace. The py door adopts
// (`hostopts::staged_write_io` + PyO3's io::Error mapping keeps the exact
// OSError subclasses); node's host-side dance stays the host's.

/// The repair report — the Node mirror of laterite-py's `fix_file` dict. `ok` is
/// false only for un-fixable input (the TS layer raises then). `fixed` is the
/// repaired bytes (the original verbatim when nothing applied); `residual` is
/// what could *not* be mechanically fixed.
#[napi(object)]
pub struct FixReport {
    pub ok: bool,
    pub error_kind: Option<String>,
    pub error: Option<String>,
    pub exit_code: i32,
    pub fixed: Buffer,
    pub dict_version: String,
    pub resolution: String,
    pub fixes_applied: u32,
    pub applied: Vec<AppliedFix>,
    pub residual: Vec<Finding>,
    /// The requested ABBR code rewrites left undone because they would have
    /// given two rows one KEY (#1024); empty when none were requested.
    pub skipped: Vec<SkippedRewrite>,
}

/// One requested ABBR code rewrite `fix` left undone — the Node mirror of the
/// engine's `SkippedRewrite`: the spellings under `heading` left as written,
/// the `target` they would have become, and the `group` / `key` they would
/// have collided on.
#[napi(object)]
pub struct SkippedRewrite {
    pub heading: String,
    pub codes: Vec<String>,
    pub target: String,
    pub group: String,
    pub key: Vec<String>,
}

impl FixReport {
    fn failure(kind: &str, exit_code: i32, message: String) -> Self {
        FixReport {
            ok: false,
            error_kind: Some(kind.to_string()),
            error: Some(message),
            exit_code,
            fixed: Buffer::from(Vec::<u8>::new()),
            dict_version: String::new(),
            resolution: String::new(),
            fixes_applied: 0,
            applied: Vec::new(),
            residual: Vec::new(),
            skipped: Vec::new(),
        }
    }
}

/// Mechanically repair an AGS4 file (`path`) / `text` / `data`: apply the SAFE
/// fixes (plus the risky set when `includeRisky`, narrowed by `only` / widened-
/// back by `exclude`), re-validate, and return the fixed bytes + residual
/// findings. Mirrors laterite-py's `fix()` / `lat fix`; the single
/// `fix_document_selective` orchestration is shared. The TS layer wraps this into
/// a `FixResult` (`.bytes` / `.text` / `.save(path)`) and adds `inPlace` / `out`
/// write-back on top.
#[napi]
#[allow(clippy::too_many_arguments)]
#[allow(clippy::needless_pass_by_value)]
// napi boundary: owns the deserialized input
// napi deserialises `recode` into the default-hasher HashMap; no caller can
// supply another, as at `merge`.
#[allow(clippy::implicit_hasher)]
pub fn fix_file(
    path: Option<String>,
    text: Option<String>,
    data: Option<Uint8Array>,
    dict_version: Option<String>,
    encoding: Option<String>,
    include_risky: Option<bool>,
    // Per-rule selection (#394): `only` (when set) keeps just those fixable-rule
    // labels, then `exclude` drops any of them — the same short labels
    // (`"8"`, `"2a"`) laterite-py's `fix(only=, exclude=)` takes. The shared
    // `fix_document_selective` applies the risk gate first, so a rule whose only
    // fix is risky still needs `include_risky` even when named in `only`.
    only: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
    dict_path: Option<String>,
    dict_bytes: Option<Uint8Array>,
    dict_replace: Option<bool>,
    // `"keep"` (default) | `"standard"` and `{heading: {fromCode: toCode}}` —
    // the ABBR code rewrite, as on `merge` (#1024).
    on_code_case: Option<String>,
    recode: Option<std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
    // `"values"` (default) | `"unit"` — which side of a date column that
    // disagrees with its UNIT moves (#1241).
    on_date_mismatch: Option<String>,
) -> Result<FixReport> {
    let on_date_mismatch: DateMismatchMode =
        match on_date_mismatch.as_deref().unwrap_or("values").parse() {
            Ok(m) => m,
            Err(msg) => return Ok(FixReport::failure("bad_args", 5, msg)),
        };
    if let Some(why) = on_date_mismatch.refusal(include_risky.unwrap_or(false)) {
        return Ok(FixReport::failure("bad_args", 5, why.to_string()));
    }
    let rewrite = CodeRewrite {
        on_code_case: match on_code_case.as_deref().unwrap_or("keep").parse() {
            Ok(m) => m,
            Err(msg) => return Ok(FixReport::failure("bad_args", 5, msg)),
        },
        // Ordered, so the plan (and any message naming an entry) does not
        // depend on JS object iteration order.
        recode: recode
            .unwrap_or_default()
            .into_iter()
            .map(|(h, m)| (h, m.into_iter().collect()))
            .collect(),
    };
    let raw: Vec<u8> = if let Some(t) = text {
        t.into_bytes()
    } else if let Some(d) = data {
        d.to_vec()
    } else if let Some(p) = path {
        match std::fs::read(&p) {
            Ok(b) => b,
            Err(e) => return Ok(FixReport::failure("io", 3, format!("{p}: {e}"))),
        }
    } else {
        return Ok(FixReport::failure(
            "bad_args",
            5,
            "provide `path`, `text`, or `data`".to_string(),
        ));
    };
    let forced = match resolve_edition(dict_version.as_deref()) {
        Ok(v) => v,
        Err(msg) => return Ok(FixReport::failure("bad_dict", 5, msg)),
    };
    let enc = match resolve_encoding(encoding.as_deref()) {
        Ok(e) => e,
        Err(msg) => return Ok(FixReport::failure("bad_args", 5, msg)),
    };
    let custom_dict = match build_custom_dict(
        dict_path.as_deref(),
        dict_bytes.as_deref(),
        dict_replace.unwrap_or(false),
        forced,
        enc,
    ) {
        Ok(cd) => cd,
        Err((code, kind, msg)) => return Ok(FixReport::failure(kind, code, msg)),
    };
    let mut opts = CheckOptions::default();
    opts.dict_version = forced;
    opts.encoding = enc;
    opts.custom_dict = custom_dict;
    // The residual re-validation tier matches this surface's `validate()`
    // default (errors + warnings) — not `CheckOptions::default()`'s
    // errors-only, which under-reported what the fix left behind (#294 C).
    opts.include_warnings = true;
    opts.include_fyi = false;
    let exclude = exclude.unwrap_or_default();
    let outcome = match fix_document_directed(
        &raw,
        &opts,
        include_risky.unwrap_or(false),
        only.as_deref(),
        &exclude,
        &rewrite,
        on_date_mismatch,
    ) {
        Ok(o) => o,
        Err(FixError::Validator(e)) => {
            let (code, kind) = classify(&e);
            return Ok(FixReport::failure(kind, code, e.to_string()));
        }
        // A recode naming what the file does not have is the caller's
        // argument — `bad_args`, as merge's is.
        Err(FixError::Recode(e)) => return Ok(FixReport::failure("bad_args", 5, e.to_string())),
    };
    let applied = to_applied_fixes(&outcome.applied);
    let residual: Vec<Finding> = outcome
        .residual
        .iter()
        .flat_map(|(rule, items)| {
            items.iter().map(move |f| Finding {
                rule: rule.clone(),
                line: f.line,
                group: f.group.clone(),
                desc: f.desc.clone(),
                severity: match f.severity {
                    Severity::Error => None,
                    s => Some(s.as_str().to_string()),
                },
            })
        })
        .collect();
    // Bounded by the number of fixes applied, which can't exceed the
    // file's finding count — far below u32::MAX for any real file.
    #[allow(clippy::cast_possible_truncation)]
    let fixes_applied = applied.len() as u32;
    Ok(FixReport {
        ok: true,
        error_kind: None,
        error: None,
        exit_code: i32::from(!residual.is_empty()),
        fixed: Buffer::from(outcome.fixed),
        dict_version: outcome.dict_version.as_str().to_string(),
        resolution: outcome.resolution.as_str().to_string(),
        fixes_applied,
        applied,
        residual,
        skipped: outcome
            .skipped
            .into_iter()
            .map(|s| SkippedRewrite {
                heading: s.heading,
                codes: s.codes,
                target: s.target,
                group: s.group,
                key: s.key,
            })
            .collect(),
    })
}

// --- emit (data → AGS4) -------------------------------------------------

/// One group of columnar input — its code + an Arrow IPC stream (`Buffer`)
/// whose column names are the AGS headings.
#[napi(object)]
pub struct GroupIpc {
    pub code: String,
    pub ipc: Buffer,
}

/// The emit result. `bytes` is the AGS4 document; `findingsJson` is the
/// validator's `{rule:[…]}` map on the output; `applied` is the safe-fix ledger
/// `AutoFix` made (same shape as `fix()`'s `FixReport.applied`); `fixesApplied`
/// is its length.
#[napi(object)]
pub struct EmitResult {
    pub bytes: Buffer,
    pub findings_json: String,
    pub applied: Vec<AppliedFix>,
    pub fixes_applied: u32,
}

/// Build valid AGS4 from per-group **Arrow IPC** streams (the columnar
/// producer; the read boundary reversed). = `laterite-ags4-wasm`'s `to_ags4_ipc`.
// napi boundary: owns the deserialized input (needless_pass_by_value); and napi
// always deserializes a JS object into HashMap<_, _, RandomState> — no caller
// can supply a different hasher, so genericizing over `S: BuildHasher` here
// would be unreachable generality (implicit_hasher).
#[napi]
#[allow(clippy::needless_pass_by_value)]
#[allow(clippy::implicit_hasher)]
#[allow(clippy::too_many_arguments)]
pub fn emit_ags4_from_ipc(
    groups: Vec<GroupIpc>,
    edition: Option<String>,
    mode: Option<String>,
    // Per-heading UNIT/TYPE overrides, keyed `{code → {heading → value}}` (#294
    // F#9). A group/heading absent from the map keeps the dictionary default.
    units: Option<std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
    types: Option<std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
    // Off unless asked: no surface mints GROUPs the caller never wrote without
    // being told to (2026-07-24). See EmitOpts::synthesise_metadata.
    synthesise_metadata: Option<bool>,
    // The transmission this file represents. Absent ⇒ no TRAN is minted and
    // Rule 14 reports the gap, rather than a placeholder that SATISFIES Rule 14
    // while asserting a transmission that never happened. Folded by the ONE
    // shared rule (`TranStamp::from_parts`): all five or none, since all five
    // are REQUIRED headings and a partial stamp fails Rule 10b.
    tran: Option<TranInput>,
    // `"keep"` (default) | `"prune"` — the DICT rows' fate (#1011); the
    // engine's `DictRows` owns the tokens and the refusal.
    dict_rows: Option<String>,
    // `"input"` (default) | `"key"` — the rows' order (#1008), parsed by the
    // engine's `RowOrder` likewise.
    row_order: Option<String>,
) -> Result<EmitResult> {
    let opts = laterite_ags4_emit::EmitOpts {
        tran: tran.map(TranInput::fold).transpose()?.flatten(),
        mode: resolve_mode(mode.as_deref())?,
        // The emit door has no per-file TRAN_AGS to defer to, so `auto`
        // collapses to the dictionary's generated fallback — never a version
        // literal (this line is one of the two the 2026-07-14 sweep missed).
        edition: laterite_ags4_hostopts::edition_or_fallback(edition.as_deref())
            .map_err(|e| Error::from_reason(e.message))?,
        synthesise_metadata: synthesise_metadata.unwrap_or(false),
        dict_rows: dict_rows
            .as_deref()
            .unwrap_or("keep")
            .parse()
            .map_err(|m: String| napi::Error::new(napi::Status::InvalidArg, m))?,
        row_order: row_order
            .as_deref()
            .unwrap_or("input")
            .parse()
            .map_err(|m: String| napi::Error::new(napi::Status::InvalidArg, m))?,
    };
    // The streaming Arrow door (#790): each cell formats straight off its
    // array — no row-major input copy, and this surface stops holding every
    // group borrowed across the write + validating re-parse as a bonus.
    let inputs = inputs_from_ipc(groups, units.as_ref(), types.as_ref())?;
    let res = laterite_ags4_emit::emit_ags4_from_arrow(inputs, &opts)
        .map_err(|e| Error::from_reason(e.to_string()))?;
    let findings_json = serde_json::to_string(&res.findings).unwrap_or_else(|_| "{}".into());
    // Bounded the same way as `fixes_applied` in `fix_ags4` above.
    #[allow(clippy::cast_possible_truncation)]
    let fixes_applied = res.fixes_applied as u32;
    Ok(EmitResult {
        bytes: res.bytes.into(),
        findings_json,
        applied: to_applied_fixes(&res.applied),
        fixes_applied,
    })
}

/// The unchecked door (#881): [`emit_ags4_from_ipc`]'s marshalling handed to
/// the engine's judge-free entry — bytes out, nothing validated, pinned
/// byte-identical to the `report` build (the #858 contract). No mode /
/// synthesis / TRAN parameters on purpose: there is no verdict for a mode to
/// act on, and synthesis fills gaps only a report would surface.
#[napi]
#[allow(clippy::needless_pass_by_value)]
#[allow(clippy::implicit_hasher)]
pub fn emit_ags4_from_ipc_unchecked(
    groups: Vec<GroupIpc>,
    edition: Option<String>,
    units: Option<std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
    types: Option<std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
) -> Result<Buffer> {
    let edition = laterite_ags4_hostopts::edition_or_fallback(edition.as_deref())
        .map_err(|e| Error::from_reason(e.message))?;
    let inputs = inputs_from_ipc(groups, units.as_ref(), types.as_ref())?;
    let bytes = laterite_ags4_emit::emit_ags4_from_arrow_unchecked(inputs, edition)
        .map_err(|e| Error::from_reason(e.to_string()))?;
    Ok(bytes.into())
}

/// `source` (in `encoding`) with group `code` replaced by `ipc`'s rows — the
/// engine's `with_group` (#1244), behind `Ags4File.withGroup`. `units_mode` /
/// `types_mode` take only `"dictionary"`; a `*_map` sets headings by hand;
/// neither keeps the file's own row. A caller's mistake is `InvalidArg`.
#[napi]
#[allow(clippy::needless_pass_by_value)]
#[allow(clippy::implicit_hasher)]
#[allow(clippy::too_many_arguments)]
pub fn with_group_ipc(
    source: Uint8Array,
    code: String,
    ipc: Buffer,
    encoding: Option<String>,
    units_mode: Option<String>,
    units_map: Option<std::collections::HashMap<String, String>>,
    types_mode: Option<String>,
    types_map: Option<std::collections::HashMap<String, String>>,
) -> Result<Buffer> {
    let invalid = |m: String| napi::Error::new(napi::Status::InvalidArg, m);
    let enc = resolve_encoding(encoding.as_deref()).map_err(invalid)?;
    let declarations = |mode: Option<String>,
                        map: Option<std::collections::HashMap<String, String>>,
                        name: &str|
     -> Result<laterite_ags4_emit::Declarations> {
        match (mode.as_deref(), map) {
            (None, None) => Ok(laterite_ags4_emit::Declarations::Source),
            (None, Some(map)) => Ok(laterite_ags4_emit::Declarations::Set(map)),
            (Some("dictionary"), None) => Ok(laterite_ags4_emit::Declarations::Dictionary),
            (Some(m), _) => Err(invalid(format!(
                "withGroup {name}: expected \"dictionary\" or an object of heading to value, got {m:?}"
            ))),
        }
    };
    let g = group_from_ipc(code, &ipc, None, None)?;
    let edit = laterite_ags4_emit::GroupEdit {
        code: g.code,
        schema: g.schema,
        batches: g.batches,
        units: declarations(units_mode, units_map, "units")?,
        types: declarations(types_mode, types_map, "types")?,
    };
    let bytes = laterite_ags4_emit::with_group(&source, enc, edit)
        .map_err(|e| invalid(e.to_string().replacen("with_group", "withGroup", 1)))?;
    Ok(bytes.into())
}

/// The two IPC doors' shared input marshalling (#881): per-group units/types
/// alignment + IPC decode in ONE place, so the judged and unchecked doors
/// cannot drift at the input — the same split the TS layer's `marshalGroups`
/// and the wasm door's `groups_from_json` make.
#[allow(clippy::type_complexity)]
fn inputs_from_ipc(
    groups: Vec<GroupIpc>,
    units: Option<&std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
    types: Option<&std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
) -> Result<Vec<laterite_ags4_emit::ArrowGroup>> {
    let mut inputs = Vec::with_capacity(groups.len());
    for g in groups {
        let u = units.and_then(|m| m.get(&g.code)).cloned();
        let t = types.and_then(|m| m.get(&g.code)).cloned();
        inputs.push(group_from_ipc(g.code, &g.ipc, u, t)?);
    }
    Ok(inputs)
}

fn group_from_ipc(
    code: String,
    bytes: &[u8],
    units: Option<std::collections::HashMap<String, String>>,
    types: Option<std::collections::HashMap<String, String>>,
) -> Result<laterite_ags4_emit::ArrowGroup> {
    let reader = StreamReader::try_new(Cursor::new(bytes), None)
        .map_err(|e| Error::from_reason(format!("arrow ipc: {e}")))?;
    let schema = reader.schema();
    let mut batches = Vec::new();
    for b in reader {
        batches.push(b.map_err(|e| Error::from_reason(format!("arrow ipc batch: {e}")))?);
    }
    // The door renders a typed temporal column at the precision its heading's
    // declared UNIT asks for, from `opts.edition` (#695) — this surface must
    // answer like the others.
    Ok(laterite_ags4_emit::ArrowGroup {
        code,
        schema,
        batches,
        units,
        types,
    })
}

// --- helpers ------------------------------------------------------------

/// Resolve an encoding label, or say why not.
///
/// This used to be infallible — `…resolve_encoding(label).unwrap_or(UTF_8)`. An
/// unknown label silently became UTF-8, which is a corruption vector, not a
/// convenience: `C3 A9` is `é` in UTF-8 and `Ã©` in cp1252, both decode cleanly, so
/// a caller who typed `cp1252x` got the wrong text with no error at all — while the
/// same typo raised on Python. Now it raises here too (`bad_args`, exit 5 — the same
/// kind and code Python uses), so one label means one thing on every surface.
fn resolve_encoding(
    label: Option<&str>,
) -> std::result::Result<&'static encoding_rs::Encoding, String> {
    laterite_ags4_parse::resolve_encoding(label)
        .ok_or_else(|| format!("unknown encoding {:?}", label.unwrap_or("")))
}

/// `raw` decoded from the `encoding` label into the UTF-8 the read codec
/// takes; left alone without one, as the facade's `Read::encoding` leaves it.
///
/// A byte the label does not decode throws the read codec's not-UTF-8
/// refusal rather than hand on `U+FFFD` for a byte the file holds (#1377):
/// naming an encoding chooses the decoding, it never permits a lossy one.
fn decoded(raw: Vec<u8>, encoding: Option<&str>) -> Result<Vec<u8>> {
    let Some(label) = encoding else {
        return Ok(raw);
    };
    let enc = resolve_encoding(Some(label)).map_err(|m| bad_encoding(&m))?;
    let (text, _, had_errors) = enc.decode(&raw);
    if had_errors {
        return Err(refusal_thrown(
            &laterite_ags4_core::ags4_codec::ReadRefusal::NotUtf8,
        ));
    }
    Ok(text.into_owned().into_bytes())
}

/// The `kind␟code␟message` shape TS's `fromNativeError` maps to a typed error.
// Internal helper (not a napi boundary) — the message is only ever formatted,
// never owned, so each call site borrows the `String` `resolve_encoding` returns.
fn bad_encoding(msg: &str) -> Error {
    Error::from_reason(format!("bad_args{SEP}5{SEP}{msg}"))
}

/// Plain-`String` error (not napi) so `run_check` can surface a bad edition as
/// a `{ok:false}` failure report while `emit_ags4_from_ipc` throws it.
/// The parse is `hostopts` (#923) — one copy per workspace, not per surface.
fn resolve_edition(s: Option<&str>) -> std::result::Result<Option<DictVersion>, String> {
    laterite_ags4_hostopts::edition(s).map_err(|e| e.message)
}

fn resolve_mode(s: Option<&str>) -> Result<laterite_ags4_emit::EmitMode> {
    library_write_mode(s).map_err(Error::from_reason)
}

/// The write mode a caller named, through `hostopts`, except that an empty
/// one is refused as any other unknown mode is, as the launchers refuse an
/// empty `--mode=` (#1417). `hostopts` reads it as the default, which the
/// browser package still does. `None` is the caller naming none.
fn library_write_mode(
    s: Option<&str>,
) -> std::result::Result<laterite_ags4_emit::EmitMode, String> {
    match s {
        Some(m) if m.trim().is_empty() => Err(format!(
            "unknown mode {m:?}; expected autofix|report|strict"
        )),
        _ => laterite_ags4_hostopts::write_mode(s).map_err(|e| e.message),
    }
}

// --- Excel ↔ AGS4 (laterite-ags4-excel) --------------------------------------
// Binds the same AGS4↔XLSX converter Python exposes as to_excel/from_excel
// (laterite-dev#358 — closes the node-Excel capability gap). Path-based, like the Python
// binding: Node has a filesystem, so no in-memory round-trip is needed.

/// The outcome of an Excel conversion (mirrors `laterite_ags4_excel::ExcelStats`).
#[napi(object)]
pub struct ExcelStats {
    /// Worksheets written (AGS4→XLSX) or read (XLSX→AGS4).
    pub sheets_written: u32,
    /// DATA rows written across all sheets.
    pub rows_written: u32,
    /// Non-fatal conversion warnings.
    pub warnings: Vec<String>,
}

impl From<laterite_ags4_excel::ExcelStats> for ExcelStats {
    // `sheets_written` is bounded by the AGS4 dictionary's group count (174
    // max); `rows_written` needs billions of in-memory rows to overflow —
    // physically unreachable (RAM exhausts long before this cast could
    // truncate).
    #[allow(clippy::cast_possible_truncation)]
    fn from(s: laterite_ags4_excel::ExcelStats) -> Self {
        ExcelStats {
            sheets_written: s.sheets_written as u32,
            rows_written: s.rows_written as u32,
            warnings: s.warnings,
        }
    }
}

/// Write an AGS4 file's groups to an `.xlsx` — one worksheet per group.
/// `orderedKeys` forces the worksheet order; otherwise AGS4 source order.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn ags4_to_excel(
    ags_path: String,
    xlsx_path: String,
    ordered_keys: Option<Vec<String>>,
) -> Result<ExcelStats> {
    laterite_ags4_excel::ags4_to_excel(Path::new(&ags_path), Path::new(&xlsx_path), ordered_keys)
        .map(ExcelStats::from)
        .map_err(|e| Error::from_reason(e.to_string()))
}

/// Read an `.xlsx` back into an AGS4 file. `formatNumericColumns` (default
/// true) re-applies AGS4 numeric formatting to numeric-looking columns.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn excel_to_ags4(
    xlsx_path: String,
    ags_path: String,
    format_numeric_columns: Option<bool>,
) -> Result<ExcelStats> {
    laterite_ags4_excel::excel_to_ags4(
        Path::new(&xlsx_path),
        Path::new(&ags_path),
        format_numeric_columns.unwrap_or(true),
    )
    .map(ExcelStats::from)
    .map_err(|e| Error::from_reason(e.to_string()))
}

/// An in-memory Excel conversion result: the produced `bytes` (an `.xlsx`
/// workbook or an `.ags` document) plus the same conversion stats. The bytes
/// twin of the path functions, so an uploaded workbook / a fixed handle needn't
/// hit disk — the same FS-free cores the browser surface uses.
#[napi(object)]
pub struct ExcelBytesResult {
    pub bytes: Buffer,
    pub sheets_written: u32,
    pub rows_written: u32,
    pub warnings: Vec<String>,
}

/// AGS4 bytes → `.xlsx` workbook bytes (one worksheet per group). `orderedKeys`
/// forces the worksheet order; otherwise AGS4 source order. The bytes twin of
/// `ags4ToExcel`. `encoding` decodes `data` from that label first, as `lat
/// excel --encoding` does on the binary; the converter takes UTF-8.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn ags4_bytes_to_xlsx(
    data: Uint8Array,
    ordered_keys: Option<Vec<String>>,
    recover_duplicate_headings: Option<bool>,
    truncate_excess_fields: Option<bool>,
    encoding: Option<String>,
) -> Result<ExcelBytesResult> {
    let opts = read_opts_from(recover_duplicate_headings, truncate_excess_fields);
    let data = decoded(data.to_vec(), encoding.as_deref())?;
    let (xlsx, stats) = laterite_ags4_excel::ags4_bytes_to_xlsx_with(&data, ordered_keys, opts)
        .map_err(|e| Error::from_reason(e.to_string()))?;
    // Bounded the same way as `ExcelStats::from` above (group count /
    // physical RAM limits).
    #[allow(clippy::cast_possible_truncation)]
    let (sheets_written, rows_written) = (stats.sheets_written as u32, stats.rows_written as u32);
    Ok(ExcelBytesResult {
        bytes: Buffer::from(xlsx),
        sheets_written,
        rows_written,
        warnings: stats.warnings,
    })
}

/// `.xlsx` workbook bytes → AGS4 bytes. `formatNumericColumns` (default true)
/// re-applies AGS4 numeric formatting to numeric-looking columns. The bytes twin
/// of `excelToAgs4`.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn xlsx_bytes_to_ags4(
    data: Uint8Array,
    format_numeric_columns: Option<bool>,
) -> Result<ExcelBytesResult> {
    let (ags, stats) =
        laterite_ags4_excel::xlsx_bytes_to_ags4(&data, format_numeric_columns.unwrap_or(true))
            .map_err(|e| Error::from_reason(e.to_string()))?;
    // Bounded the same way as `ExcelStats::from` above (group count /
    // physical RAM limits).
    #[allow(clippy::cast_possible_truncation)]
    let (sheets_written, rows_written) = (stats.sheets_written as u32, stats.rows_written as u32);
    Ok(ExcelBytesResult {
        bytes: Buffer::from(ags),
        sheets_written,
        rows_written,
        warnings: stats.warnings,
    })
}

/// What THIS SURFACE resolves an encoding label to — the canonical `encoding_rs`
/// name (`"UTF-8"`, `"windows-1252"`, `"ISO-8859-15"`), or `null` if it refuses.
///
/// Deliberately routed through this crate's OWN `resolve_encoding` wrapper, not the
/// parse leaf directly. That distinction is the whole point: the leaf was always
/// correct, and the bug lived in the wrapper *above* it (`…resolve_encoding(label)
/// .unwrap_or(UTF_8)`), which turned every unknown label into a silent UTF-8 decode.
/// A census that asked the leaf would have agreed with itself and seen nothing. This
/// reports what a Node caller actually gets, so a reintroduced fallback shows up as
/// `"cp1252x" -> "UTF-8"` and the surface census fails.
#[napi]
#[must_use]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn resolve_encoding_label(label: Option<String>) -> Option<String> {
    resolve_encoding(label.as_deref())
        .ok()
        .map(|e| e.name().to_string())
}

/// What the Node `lat` says to an `--encoding` label, or `null` for one it
/// takes: the sentence the Rust binary prints, from the one place it is
/// written (`hostopts`), asked of the same resolver as the function above.
#[napi]
#[must_use]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn cli_encoding_refusal(label: String) -> Option<String> {
    match resolve_encoding(Some(&label)) {
        Ok(_) => None,
        Err(_) => Some(laterite_ags4_hostopts::unknown_encoding("--encoding", &label).message),
    }
}

/// A refusal the Node `lat` prints, by its id (`stdin_not_read`) and the parts
/// of it that change, in the Rust binary's words: the one copy is `hostopts`'
/// `Refusal` (#1442), so the launcher types none of them out. Throws for an id
/// no refusal has, or the wrong number of parts.
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn cli_refusal(id: String, args: Vec<String>) -> napi::Result<String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    laterite_ags4_hostopts::Refusal::from_id(&id, &args)
        .map(|r| r.to_string())
        .ok_or_else(|| {
            napi::Error::from_reason(format!("no refusal {id:?} takes {} part(s)", args.len()))
        })
}

/// Each `lat` flag that takes a value, and the name its value is shown with
/// (`--out` → `PATH`): `hostopts`' table, which the binary's clap reads too
/// (#1442). The Node launcher takes its value names from here.
#[napi]
#[must_use]
pub fn cli_value_names() -> std::collections::HashMap<String, String> {
    laterite_ags4_hostopts::FLAG_VALUE_NAMES
        .iter()
        .map(|(flag, name)| ((*flag).to_string(), (*name).to_string()))
        .collect()
}

/// The bundled AGS4 editions, oldest first — `["4.0.3", … "4.2"]`.
///
/// GENERATED all the way down: `DictVersion::ALL` is emitted by the reference leaf's
/// build.rs from `ags_dictionary.json`. Exposed so no JS-side list of editions is
/// hand-written — the CLI's `--dict-version` census reads this, and it is the same
/// const the Rust binary and the Python wheel answer with, so the three launchers
/// cannot disagree about which editions exist.
#[napi]
#[must_use]
pub fn editions() -> Vec<String> {
    laterite_ags4_validator::dict::DictVersion::ALL
        .iter()
        .map(|v| v.as_str().to_string())
        .collect()
}

/// The `--on-type-clash` modes merge accepts, in declaration order —
/// `["error", "promote", "coerce", "widen", "round"]`.
///
/// GENERATED, same as [`editions`]: the set is owned by `TypeClashMode::ALL` in
/// laterite-ags4-merge. Exposed so the JS launcher does not keep a hand-written
/// copy — it had two (the census `values` for `merge --on-type-clash`, and the
/// unknown-mode error message in `cli.ts`), and a fourth mode added to the enum
/// would have reached neither (laterite-dev#555).
#[napi]
#[must_use]
pub fn type_clash_modes() -> Vec<String> {
    laterite_ags4_merge::TypeClashMode::ALL
        .iter()
        .map(|m| m.as_str().to_string())
        .collect()
}

/// The `--on-missing-tran` modes merge accepts, in declaration order —
/// `["reconcile", "error"]`.
///
/// GENERATED for the same reason as [`type_clash_modes`], and the reason is that
/// enum's own history: it was hand-copied into the census values and the CLI's
/// error message, and a fourth mode would have reached neither. The sibling
/// option starts with one authority rather than acquiring one after the fact.
#[napi]
#[must_use]
pub fn missing_tran_modes() -> Vec<String> {
    laterite_ags4_merge::MissingTranMode::ALL
        .iter()
        .map(|m| m.as_str().to_string())
        .collect()
}

/// The `--dict-rows` values build and merge accept, in declaration order —
/// `["keep", "prune"]` (#1011). Generated from `DictRows::ALL`, as the two
/// mode lists above are, so the launcher's check and the census read one set.
#[napi]
#[must_use]
pub fn dict_rows_modes() -> Vec<String> {
    laterite_ags4_merge::DictRows::ALL
        .iter()
        .map(|m| m.as_str().to_string())
        .collect()
}

/// The `--row-order` values build and merge accept, in declaration order —
/// `["input", "key"]` (#1008). Generated from `RowOrder::ALL`, as `dictRowsModes`
/// is, so the launcher's check and the census read one set.
#[napi]
#[must_use]
pub fn row_order_modes() -> Vec<String> {
    laterite_ags4_merge::RowOrder::ALL
        .iter()
        .map(|m| m.as_str().to_string())
        .collect()
}

/// The `--on-code-case` values merge accepts, in declaration order —
/// `["keep", "standard"]` (#1010). Generated from `CodeCaseMode::ALL`, as
/// `rowOrderModes` is, so the launcher's check and the census read one set.
#[napi]
#[must_use]
pub fn code_case_modes() -> Vec<String> {
    laterite_ags4_merge::CodeCaseMode::ALL
        .iter()
        .map(|m| m.as_str().to_string())
        .collect()
}

/// The `--on-date-mismatch` values fix accepts, in declaration order —
/// `["values", "unit"]` (#1241). Generated from `DateMismatchMode::ALL`, as
/// `codeCaseModes` is.
#[napi]
#[must_use]
pub fn date_mismatch_modes() -> Vec<String> {
    DateMismatchMode::ALL
        .iter()
        .map(|m| m.as_str().to_string())
        .collect()
}

/// The write `mode` values build and merge accept, default first —
/// `["autofix", "report", "strict"]` (#1419). Generated from `EmitMode::ALL`,
/// as `dateMismatchModes` is, so `lat merge --mode` checks the binary's set.
#[napi]
#[must_use]
pub fn write_modes() -> Vec<String> {
    laterite_ags4_emit::EmitMode::ALL
        .iter()
        .map(|m| m.as_str().to_string())
        .collect()
}

/// The edition `auto` falls back to when a file's `TRAN_AGS` is missing or
/// unrecognised (the union's `fallback_edition`, generated).
#[napi]
#[must_use]
pub fn fallback_edition() -> String {
    laterite_ags4_validator::dict::FALLBACK.as_str().to_string()
}

/// Parent chain from `code` up to the registry root — `[code, parent, …, root]`
/// (a root group returns `[code]`). Raises for an unknown code, so a root is
/// distinguishable from a miss.
///
/// The walk is `laterite_ags4_core::registry::ancestor_chain`, the ONE Rust
/// definition of the group tree — the same leaf function the Python wheel binds
/// (`registry_fns.rs::registry_ancestor_chain`). Node used to re-walk `.parent`
/// pointers in TypeScript (`ts/registry.ts`), a hand-kept-in-sync copy of that
/// logic; routing through the binding removes it so the tree can't drift from the
/// leaf (laterite-dev#532, laterite-dev#527).
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn registry_ancestor_chain(code: String) -> Result<Vec<String>> {
    let reg = laterite_ags4_core::registry::registry();
    if reg.get(&code).is_none() {
        return Err(Error::from_reason(format!("unknown group code: {code:?}")));
    }
    Ok(laterite_ags4_core::registry::ancestor_chain(reg, &code)
        .into_iter()
        .map(|g| g.code.clone())
        .collect())
}

/// The KEY heading names a group inherits from its DIRECT parent — the
/// intersection of its KEY headings with the parent's — sorted for determinism
/// (the TS facade wraps this in a Set). Empty for a root; raises for an unknown
/// code.
///
/// The intersection is `laterite_ags4_core::registry::inherited_key_names`, the
/// same leaf function the Python wheel binds; Node used to re-implement the
/// KEY-intersection logic in TypeScript. Deleting that copy is the point of laterite-dev#532
/// (part of the laterite-dev#527 leaf-convergence arc).
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn registry_inherited_key_names(code: String) -> Result<Vec<String>> {
    let reg = laterite_ags4_core::registry::registry();
    let g = reg
        .get(&code)
        .ok_or_else(|| Error::from_reason(format!("unknown group code: {code:?}")))?;
    let mut names: Vec<String> = laterite_ags4_core::registry::inherited_key_names(reg, g)
        .into_iter()
        .collect();
    names.sort();
    Ok(names)
}

/// Map the surface-level booleans onto core's read policy. Both leniencies are
/// off by default on every read surface — a file the reader cannot represent
/// faithfully is refused; a caller opts in. The mapping is the type's own
/// (`ReadOptions::from_flags`, #923), not this surface's.
fn read_opts_from(
    recover: Option<bool>,
    truncate: Option<bool>,
) -> laterite_ags4_core::ags4_codec::ReadOptions {
    laterite_ags4_core::ags4_codec::ReadOptions::from_flags(
        recover.unwrap_or(false),
        truncate.unwrap_or(false),
    )
}
