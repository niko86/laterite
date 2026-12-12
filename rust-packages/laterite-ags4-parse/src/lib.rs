//! The shared AGS4 parse leaf (#168) — one tolerant tokenizer + one
//! source-true byte/line/char walk, below both `laterite-ags4-core` and
//! `laterite-ags4-validator`.
//!
//! Clean-room, written from the AGS4.1 spec (§4.1.1 Rules 1–7). The two
//! historical parsers converge here: the validator's line-aware
//! `parse` (rich — keeps every line + per-group descriptor lines) and
//! core's `ags4_codec` (lean — byte-offset index for the `.ags.idx`
//! cert). This leaf carries BOTH coordinate systems in a single pass:
//! each record's absolute **byte** offset in the original buffer, its
//! 1-indexed **line** number, and (via [`field_span`]) **char** spans —
//! none back-derived from another.
//!
//! **Representation** (`dec-parse-cell-representation`): the decoded text is
//! retained ONCE, in [`ParsedFile::text`], and every line and cell is a
//! `u32` [`Span`] into it — a THIRD coordinate space (decoded-buffer bytes),
//! distinct from both the original-byte offsets above and `field_span`'s
//! char spans. A cell whose source carried `""` escapes is unescaped once at
//! parse into a fix-up region of the same buffer, so every read stays a
//! plain `&str`.
//!
//! Both consumers adopted it: the validator re-exports the leaf's types from
//! its own `parse` module, and core's `ags4_codec` builds its lean projection
//! on the same walk. The legacy [`parse_bytes`] / [`parse_str`] signatures are
//! preserved verbatim, which is what made each adoption a change of imports
//! rather than of behaviour.
//!
//! **Trim policy:** values/units/types/headings are RAW (untrimmed) — the
//! validator's behaviour. Core's lean projection re-applies `.trim()` in
//! its own `from_shared`, keeping its byte-identical conveniences.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

// --- output types (§3.3) --------------------------------------------

/// A byte span into [`ParsedFile::text`] — the retained DECODED buffer, a
/// second coordinate system beside the original-byte `byte_offset` fields
/// (`dec-parse-cell-representation`). The two genuinely diverge for non-UTF-8
/// encodings and lossy replacement; never read one with the other's offsets.
/// Also distinct from [`field_span`], which returns CHAR offsets.
///
/// Equality compares COORDINATES, not text: two spans (and therefore two
/// [`DataRow`]s or [`RawLine`]s) are equal when they point at the same
/// offsets, which is meaningful within one parse, or across parses of
/// byte-identical input — never as a cross-file text comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    /// The spanned text. `buf` must be the [`ParsedFile::text`] this span was
    /// parsed into ([`ParsedGroup::text`] is the same buffer).
    #[must_use]
    pub fn slice<'a>(&self, buf: &'a str) -> &'a str {
        &buf[self.start as usize..self.end as usize]
    }

    #[must_use]
    pub fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// One source record — a physical line, or several when a quoted field
/// spans a newline (O-47 keeps that one record). Always retained — a line
/// is a [`Span`] over a buffer the parse keeps anyway, so the old opt-in
/// overlay collapsed into the base model — except under
/// [`ParseOptions::locate_only`], which retains no text at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawLine {
    /// 1-indexed PHYSICAL line the record starts on, matching how editors +
    /// python-ags4 report (#1052). Strictly increasing but NOT contiguous
    /// after a spanning field, so find a line by number, never by `index + 1`.
    pub number: u32,
    /// Line content with the trailing CR/LF stripped: a span into
    /// [`ParsedFile::text`] (read via [`ParsedFile::line_text`]).
    pub text: Span,
    /// Whether the line was CR+LF terminated (the `text` loses the CR, so
    /// the evidence is captured here — Rule 2a).
    pub had_crlf: bool,
    // The per-line source byte offset moved to
    // [`ParsedFile::line_byte_offsets`], profile-gated (dec-parse-structure-
    // layout): the validator never read it, and 8 bytes per physical line was
    // most of this struct's weight.
}

/// One DATA row: the slim index into its group's span arena
/// ([`ParsedGroup::row_spans`]). The cells themselves live contiguously in
/// the arena — a per-row `Vec<Span>` heap block was the retained-structure
/// cost queue M6 exists to remove (`dec-parse-structure-layout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataRow {
    /// 1-indexed physical line (the validator's findings/fixes join key).
    pub line: u32,
    /// First cell's index in [`ParsedGroup`]'s span arena.
    first: u32,
    /// Cell count (fields after the leading tag).
    n: u32,
}

impl DataRow {
    /// Number of fields after the leading tag — what `values.len()` was.
    #[must_use]
    pub fn n_values(&self) -> usize {
        self.n as usize
    }

    /// This row's index range in its group's span arena. Meaningful only
    /// against the [`ParsedGroup`] that produced the row.
    #[must_use]
    pub fn span_range(&self) -> std::ops::Range<usize> {
        self.first as usize..(self.first + self.n) as usize
    }
}

/// One GROUP and its descriptor rows + data.
///
/// Equality compares the MODEL — code, lines, descriptor values and span
/// coordinates — and deliberately not the shared buffer: comparing it would
/// make byte-identical groups from different files unequal and cost an
/// O(file) memcmp per comparison. Span-coordinate caveat as on [`Span`].
#[derive(Clone)]
pub struct ParsedGroup {
    /// The shared decoded buffer — the same `Arc` as [`ParsedFile::text`],
    /// cloned in so a group handed out alone (the three long-lived FFI
    /// holders) can still resolve its rows' spans.
    buf: Arc<String>,
    pub code: String,
    pub group_line: u32,
    /// THE cert datum: byte offset of the `"GROUP",…` record start.
    pub group_byte: u64,
    pub heading_line: Option<u32>,
    pub unit_line: Option<u32>,
    pub type_line: Option<u32>,
    pub headings: Vec<String>,
    /// NOT padded — the raw descriptor tail (Rule 4/8 arity needs the real length).
    pub units: Vec<String>,
    /// NOT padded.
    pub types: Vec<String>,
    pub rows: Vec<DataRow>,
    /// The span arena: every DATA row's cells, contiguous, in row order.
    /// Row `i` owns `spans[rows[i].span_range()]` — one allocation per group
    /// instead of one per row (`dec-parse-structure-layout`).
    spans: Vec<Span>,
    /// Source byte offset of each DATA row's record start, parallel to
    /// `rows` — PROFILE-GATED: filled only under
    /// [`ParseOptions::retain_source_offsets`] (the lean/certify profiles),
    /// empty under `validating()` (the rule engine never reads it).
    pub row_byte_offsets: Vec<u64>,
}

impl ParsedGroup {
    /// Raw value at `(col, row)` by position, or `None` for a short/ragged
    /// row. Borrowing accessor every typed-Arrow host feeds to
    /// `laterite_ags4_types::arrow_cols` — keeps typing out of the parse leaf.
    pub fn cell(&self, col: usize, row: usize) -> Option<&str> {
        self.rows.get(row).and_then(|r| self.value_at(r, col))
    }

    /// The row's cell spans, resolved against this group's arena. Meaningful
    /// only for a row this group produced — the arena indices are group-local.
    #[must_use]
    pub fn row_spans(&self, row: &DataRow) -> &[Span] {
        &self.spans[row.span_range()]
    }

    /// Source byte offset of DATA row `i`'s record start, if this parse's
    /// profile retained the per-row source-byte coordinate
    /// ([`ParseOptions::retain_source_offsets`]).
    #[must_use]
    pub fn row_byte_offset(&self, i: usize) -> Option<u64> {
        self.row_byte_offsets.get(i).copied()
    }

    /// Raw value of `row` at `col`, resolved against this group's shared
    /// buffer — the row-relative sibling of [`Self::cell`] for callers
    /// already holding a `&DataRow`. Owning the span/buffer pairing here is
    /// the point: a span read against the wrong buffer is silent corruption,
    /// not an error, so the group the row came from does the read (#844).
    #[must_use]
    pub fn value_at(&self, row: &DataRow, col: usize) -> Option<&str> {
        if col >= row.n_values() {
            return None;
        }
        self.spans
            .get(row.first as usize + col)
            .map(|s| s.slice(&self.buf))
    }

    /// `row`'s values materialised as owned strings, padded/truncated to
    /// exactly `n` columns (a ragged row's missing tail fills with `""`) —
    /// the shape every matrix-building emitter re-implemented by hand (#844).
    #[must_use]
    pub fn padded_row_strings(&self, row: &DataRow, n: usize) -> Vec<String> {
        (0..n)
            .map(|i| self.value_at(row, i).unwrap_or("").to_string())
            .collect()
    }

    /// The first DATA row that split into more fields than `declared`
    /// headings, or `None` when every row fits. Its extra values belong to no
    /// heading, so a reader that binds cells by heading cannot keep them: it
    /// refuses the row (see [`excess_fields_refusal`]) or drops them on request.
    ///
    /// `declared` rather than `self.headings.len()`, because core's read codec
    /// moves the headings out of the group before it asks.
    #[must_use]
    pub fn excess_row(&self, declared: usize) -> Option<&DataRow> {
        self.rows.iter().find(|r| r.n_values() > declared)
    }

    /// Column index of a heading by name (de-dups the `position()` dance
    /// the rules each inline).
    #[must_use]
    pub fn col(&self, name: &str) -> Option<usize> {
        self.headings.iter().position(|h| h == name)
    }

    /// The decoded buffer this group's arena spans index — the slicing base
    /// for direct [`Self::row_spans`] reads.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.buf
    }

    /// The shared buffer by refcount (for holders that outlive `&self`).
    #[must_use]
    pub fn shared_text(&self) -> &Arc<String> {
        &self.buf
    }
}

impl PartialEq for ParsedGroup {
    fn eq(&self, other: &Self) -> bool {
        // `buf` deliberately excluded — see the type doc.
        self.code == other.code
            && self.group_line == other.group_line
            && self.group_byte == other.group_byte
            && self.heading_line == other.heading_line
            && self.unit_line == other.unit_line
            && self.type_line == other.type_line
            && self.headings == other.headings
            && self.units == other.units
            && self.types == other.types
            && self.rows == other.rows
            && self.spans == other.spans
            && self.row_byte_offsets == other.row_byte_offsets
    }
}

impl Eq for ParsedGroup {}

impl std::fmt::Debug for ParsedGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Manual: the derive would print the WHOLE shared buffer once per
        // group (a 25 MB file floods a test-failure message group_count times).
        f.debug_struct("ParsedGroup")
            .field(
                "buf",
                &format_args!("Arc<String>({} bytes)", self.buf.len()),
            )
            .field("code", &self.code)
            .field("group_line", &self.group_line)
            .field("group_byte", &self.group_byte)
            .field("heading_line", &self.heading_line)
            .field("unit_line", &self.unit_line)
            .field("type_line", &self.type_line)
            .field("headings", &self.headings)
            .field("units", &self.units)
            .field("types", &self.types)
            .field("rows", &self.rows)
            .field(
                "spans",
                &format_args!("Vec<Span>({} cells)", self.spans.len()),
            )
            .field(
                "row_byte_offsets",
                &format_args!("Vec<u64>({} rows)", self.row_byte_offsets.len()),
            )
            .finish()
    }
}

/// One `"GROUP",…` record as it appears in the source — EVERY occurrence, including
/// a code's second and later declarations.
///
/// [`ParsedFile::groups`] is first-seen-wins, which is right for the typed view (a
/// redeclared group's rows all attach to the one entry). It is wrong for a *locator*:
/// the byte index built from it spanned only the FIRST section, so slicing a
/// redeclared group re-parsed part of the file and silently returned fewer rows than
/// the whole-file parse — no error, no warning. A cert cannot vouch for a location it
/// cannot state, so the index needs every span, and that means every record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupRecord {
    pub code: String,
    /// Byte offset of the `"GROUP"` record in the ORIGINAL bytes.
    pub byte_offset: u64,
    /// 1-indexed source line of the record.
    pub line: u32,
}

/// A parsed AGS4 file. The validator's `ParsedFile` plus byte fields,
/// `total_bytes`, and `byte_offsets_source_true`.
#[derive(Clone)]
pub struct ParsedFile {
    /// The retained decoded text, ONE copy for the whole file: every line's
    /// body (terminators dropped — [`RawLine::had_crlf`] keeps the evidence),
    /// with the once-unescaped value of every `""`-escaped cell appended as
    /// a fix-up run directly after its own line's body — fix-ups are
    /// INTERLEAVED between line bodies, so consecutive [`RawLine`] spans are
    /// NOT contiguous; slice per span, never across spans. Every [`Span`]
    /// indexes this buffer; each [`ParsedGroup`] shares it by refcount.
    ///
    /// `Arc<String>` rather than `Arc<str>` deliberately: `Arc<str>::from`
    /// COPIES the buffer, and that whole-file transient sat exactly at the
    /// operation peak the M4 spike was minted to lower — `Arc::new(String)`
    /// adopts the built buffer zero-copy. The capacity slack it keeps is the
    /// dropped terminators, ~a few % of the file.
    pub text: Arc<String>,
    /// First-seen wins on duplicate GROUP codes.
    pub groups: BTreeMap<String, ParsedGroup>,
    /// GROUP codes in appearance order.
    pub group_order: Vec<String>,
    /// EVERY `"GROUP"` record, in source order — duplicates included. `group_order`
    /// is the de-duplicated view of this; anything that needs to LOCATE bytes must
    /// read this instead (see [`GroupRecord`]).
    pub group_records: Vec<GroupRecord>,
    /// Every record, in source order — empty only under
    /// [`ParseOptions::locate_only`].
    pub raw_lines: Vec<RawLine>,
    /// Source byte offset of each record's start in the ORIGINAL
    /// bytes (BOM included — byte 0 is genuinely byte 0), parallel to
    /// `raw_lines`. PROFILE-GATED: filled only under
    /// [`ParseOptions::retain_source_offsets`], empty under `validating()`.
    pub line_byte_offsets: Vec<u64>,
    /// How many RECORDS the file holds — one per [`RawLine`], so it falls
    /// short of the last physical line after a quoted field spanning a
    /// newline. Compare a line number against `raw_lines`, not this.
    pub total_lines: u32,
    /// File began with a UTF-8 BOM (`EF BB BF`).
    pub has_bom: bool,
    /// Source length — the index's last-section EOF bound.
    pub total_bytes: u64,
    /// Every record's `byte_offset` indexes the ORIGINAL bytes (no decode
    /// substitution / non-borrow shifted a record start). Guards the cert
    /// against corruption — note: NOT gated on `!has_bom` (the BOM's bytes
    /// are counted, so offsets stay true through it).
    pub byte_offsets_source_true: bool,
}

impl ParsedFile {
    /// A retained line's text ([`RawLine::text`] resolved against the shared
    /// decoded buffer).
    #[must_use]
    pub fn line_text<'a>(&'a self, line: &RawLine) -> &'a str {
        line.text.slice(&self.text)
    }

    /// Source byte offset of record `i` (0-based index into `raw_lines`,
    /// NOT a line number — see [`RawLine::number`]), if this parse's profile retained the per-line
    /// source-byte coordinate ([`ParseOptions::retain_source_offsets`]).
    #[must_use]
    pub fn line_byte_offset(&self, i: usize) -> Option<u64> {
        self.line_byte_offsets.get(i).copied()
    }
}

impl std::fmt::Debug for ParsedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Manual: the derive would print the whole retained buffer.
        f.debug_struct("ParsedFile")
            .field(
                "text",
                &format_args!("Arc<String>({} bytes)", self.text.len()),
            )
            .field("groups", &self.groups)
            .field("group_order", &self.group_order)
            .field("group_records", &self.group_records)
            .field("raw_lines", &self.raw_lines)
            .field(
                "line_byte_offsets",
                &format_args!("Vec<u64>({} lines)", self.line_byte_offsets.len()),
            )
            .field("total_lines", &self.total_lines)
            .field("has_bom", &self.has_bom)
            .field("total_bytes", &self.total_bytes)
            .field("byte_offsets_source_true", &self.byte_offsets_source_true)
            .finish()
    }
}

// --- options + errors (§3.2) ----------------------------------------

/// How to decode bytes that aren't valid in `encoding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidUtf8 {
    /// Hard-fail with [`ParseError::NotUtf8`] (core's lean strict path).
    Reject,
    /// Substitute `U+FFFD` and carry on (the validator's path — keeps the
    /// structure parseable so later rules still run; see O-32).
    LossyReplace,
}

/// Parse knobs. The legacy entry points pin these; consumers can opt into
/// the lean profile.
#[derive(Debug, Clone, Copy)]
pub struct ParseOptions {
    pub encoding: &'static encoding_rs::Encoding,
    pub on_invalid_utf8: InvalidUtf8,
    /// Hard-fail on a structural violation — a HEADING/UNIT/TYPE/DATA row before
    /// any GROUP, or a GROUP row with no code ([`ParseError::Structure`]).
    /// OFF by default: the lenient walk skips orphan rows so the validator's
    /// rule engine can still run and report *every* problem (a strict parser
    /// stops at the first error). Core's *read* path opts IN — a data reader
    /// fails fast on structurally-broken input (#168 Phase 5, fork 3).
    pub strict_structure: bool,
    /// Locate GROUP records only — skip HEADING/UNIT/TYPE/DATA materialisation.
    ///
    /// The cert/index path needs `group_records` + `group_order` and nothing
    /// else, but it used to pay for the whole row model and discard it: on a
    /// 25 MB file that is ~418k lines tokenised into owned `String`s to keep
    /// ~123 GROUP records. Under this flag the walk is IDENTICAL — same line
    /// spans, same decode, same UTF-8 rejection, same AGS3 sniff, same
    /// first-seen-wins `group_order` — it just stops building what the caller
    /// then drops. `groups` comes back with empty headings/units/types/rows,
    /// so it is NOT a read profile; `index_ags4_bytes` is the only caller.
    pub locate_only: bool,
    /// Retain the per-row/per-line SOURCE byte offsets
    /// ([`ParsedGroup::row_byte_offsets`], [`ParsedFile::line_byte_offsets`]).
    /// ON under `lean()` (the certify/read profiles keep the source-byte
    /// coordinate system), OFF under `validating()` — the rule engine reads
    /// none of them, and their per-row/per-line `u64`s were most of the
    /// retained structure's weight beyond the arena
    /// (`dec-parse-structure-layout`). The group-level coordinates
    /// (`group_byte`, `group_records`, `total_bytes`,
    /// `byte_offsets_source_true`) are NOT gated: every profile records
    /// them, so the cert index works from any parse.
    pub retain_source_offsets: bool,
}

impl ParseOptions {
    /// Lean: UTF-8, reject invalid bytes loudly, lenient structure (the
    /// caller opts into `strict_structure` if it wants hard-fails). Since the
    /// span rewrite the profiles differ ONLY in decode policy — the old
    /// raw-line-retention knob died with the representation that made it
    /// expensive (a retained line costs ~a span).
    #[must_use]
    pub fn lean() -> Self {
        ParseOptions {
            encoding: encoding_rs::UTF_8,
            on_invalid_utf8: InvalidUtf8::Reject,
            strict_structure: false,
            locate_only: false,
            retain_source_offsets: true,
        }
    }
    /// Validating: UTF-8, lossy-replace, lenient structure (the validator
    /// twin — never crashes, reports problems as findings). Drops the
    /// per-row/per-line source byte offsets: no rule reads them.
    #[must_use]
    pub fn validating() -> Self {
        ParseOptions {
            on_invalid_utf8: InvalidUtf8::LossyReplace,
            retain_source_offsets: false,
            ..ParseOptions::lean()
        }
    }
}

/// The leaf's parse failures. Payloads mirror the validator's terminals so
/// `impl From<ParseError> for ValidatorError` (Phase 2) is lossless.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// No GROUP rows — not an AGS4 file.
    NotAgs4(String),
    /// A recognised-but-unsupported edition (AGS3 markers).
    UnsupportedEdition { found: String },
    /// `Reject` mode hit invalid bytes for `encoding`.
    NotUtf8,
    /// A strict-structure violation, raised ONLY under
    /// [`ParseOptions::strict_structure`] (core's read profile — #168 Phase 5):
    /// a HEADING/UNIT/TYPE/DATA row before any GROUP, or a GROUP row with no
    /// code. Carries the exact message core's csv reader used (`error_mapping.rs`
    /// pins these). The lenient default never raises this — the validator keeps
    /// parsing so its rule engine can report *every* problem as a finding.
    Structure(String),
    /// The retained decoded buffer would exceed the `u32` span space (≈4 GiB
    /// of decoded text). Raised instead of silently truncating an offset.
    TooLarge,
}

// --- legacy entry points (signatures preserved verbatim) -------------

/// Parse from in-memory bytes with the given encoding — the validating
/// profile (lossy decode, raw lines retained). Legacy signature, used by
/// every current `parse_bytes(&bytes, encoding)` call site.
pub fn parse_bytes(
    bytes: &[u8],
    encoding: &'static encoding_rs::Encoding,
) -> Result<ParsedFile, ParseError> {
    parse_bytes_opts(
        bytes,
        ParseOptions {
            encoding,
            ..ParseOptions::validating()
        },
    )
}

/// [`parse_bytes`] for a READ: the same walk, but a byte `encoding` does not
/// decode is [`ParseError::NotUtf8`] rather than `U+FFFD`.
///
/// Validation decodes lossily so its rules can report the byte (O-32); a read
/// hands the text back, and a replaced byte would be a cell the file does not
/// hold, so every library's `read` refuses instead (#1377). Naming an encoding
/// changes which decoding applies, never whether it may substitute: the
/// single-byte encodings decode every byte, and UTF-8 named outright still
/// refuses a byte that is not UTF-8.
pub fn parse_bytes_lossless(
    bytes: &[u8],
    encoding: &'static encoding_rs::Encoding,
) -> Result<ParsedFile, ParseError> {
    parse_bytes_opts(
        bytes,
        ParseOptions {
            encoding,
            on_invalid_utf8: InvalidUtf8::Reject,
            ..ParseOptions::validating()
        },
    )
}

/// Parse from an in-memory string. Equivalent to `parse_bytes` over the
/// string's UTF-8 bytes with the validating profile.
pub fn parse_str(text: &str) -> Result<ParsedFile, ParseError> {
    parse_bytes_opts(text.as_bytes(), ParseOptions::validating())
}

/// Resolve a caller-supplied encoding label to an `encoding_rs` encoding — the
/// single source of truth every surface (`read`/`validate`/`fix` on Python,
/// Node, and the browser) shares, so a label means the same thing everywhere.
///
/// `None` or empty ⇒ UTF-8. The common legacy-producer spellings are accepted
/// explicitly — the ones WHATWG's `for_label` does NOT know — and anything else
/// flows through `for_label`. Returns `None` for a genuinely unknown label.
///
/// **An unknown label is an ERROR on every surface. Never a fallback.** A caller
/// who asks for `cp1252x` has made a typo, and quietly decoding as UTF-8 instead is
/// a corruption vector: the bytes `C3 A9` are `é` in UTF-8 and `Ã©` in cp1252, both
/// decode cleanly, and the file then validates "clean" with the wrong text in it.
/// Node and the browser used to fall back to UTF-8 here while Python raised.
///
/// The explicit arms exist because `for_label` rejects these spellings (probed, not
/// assumed):
///   * `latin-1` (hyphenated) — WHATWG knows `latin1`, not `latin-1`.
///   * `latin9` / `latin-9` — WHATWG knows `l9`, `iso-8859-15`, `csisolatin9`, but
///     neither of these. They were only accepted by a private table inside the `lat`
///     CLI, so `--encoding latin-9` worked on the binary and was rejected by the
///     Python library. Promoted here so one label means one thing everywhere.
#[must_use]
pub fn resolve_encoding(label: Option<&str>) -> Option<&'static encoding_rs::Encoding> {
    let Some(label) = label else {
        return Some(encoding_rs::UTF_8);
    };
    match label.trim().to_ascii_lowercase().as_str() {
        "" | "utf-8" | "utf8" => Some(encoding_rs::UTF_8),
        // Latin-1 ≈ Windows-1252 except 0x80–0x9F; for AGS4 we treat them as the
        // same, cp1252 being the strict superset python-ags4 uses.
        "cp1252" | "windows-1252" | "latin1" | "latin-1" | "iso-8859-1" => {
            Some(encoding_rs::WINDOWS_1252)
        }
        "latin9" | "latin-9" => Some(encoding_rs::ISO_8859_15),
        other => encoding_rs::Encoding::for_label(other.as_bytes()),
    }
}

/// A HEADING row with the whitespace around each name trimmed, as `lat read`
/// reads it, or `None` when no name carries any.
///
/// The parse keeps headings raw, because the validator judges them as written.
/// A library read binds its columns by name, and `" LOCA_NATE "` named a column
/// no dictionary lookup could find while `lat read` called it `LOCA_NATE`
/// (#1416). Here, below the Python, Node and browser readers, so all three trim
/// alike; each trims before it tests for a repeat or recovers one, so a padded
/// name and a plain one are one name, as they are to `lat read`.
#[must_use]
pub fn trimmed_headings<S: AsRef<str>>(headings: &[S]) -> Option<Vec<String>> {
    headings
        .iter()
        .any(|h| h.as_ref().trim().len() != h.as_ref().len())
        .then(|| {
            headings
                .iter()
                .map(|h| h.as_ref().trim().to_string())
                .collect()
        })
}

/// The first heading a HEADING row names a second time, or `None` when every
/// name is its own (AGS4 Rule 7).
///
/// The one test of "this group cannot be a table": two columns would share a
/// name. Here, below every reader and the validator, so that no two of them
/// can disagree about which groups repeat a heading; a source scan
/// (`tests/test_one_repeated_heading_detector.py`) fails on any other copy.
/// Names are compared as given; trim them first, as the readers do.
#[must_use]
pub fn repeated_heading<S: AsRef<str>>(headings: &[S]) -> Option<&str> {
    let mut seen: std::collections::HashSet<&str> =
        std::collections::HashSet::with_capacity(headings.len());
    headings
        .iter()
        .map(AsRef::as_ref)
        .find(|heading| !seen.insert(heading))
}

/// The names a reader gives a HEADING row when asked to recover a repeated
/// heading: the 2nd..nth occurrence of a name become `NAME__2`, `NAME__3`, …,
/// counted per distinct name, so a third `A` is `A__3`, not `A__2__2`. Names
/// are taken as given; a reader that trims does so first.
///
/// Here, below every reader, so that `lat read --recover-duplicate-headings`,
/// the Rust crate and the Python, Node and browser libraries cannot name the
/// same column two ways. A generated name can be one the group already has (a
/// heading written `A__2`), and then the result still names one heading twice:
/// the caller checks it, and refuses the group rather than merge two columns.
#[must_use]
pub fn suffix_repeated_headings<S: AsRef<str>>(headings: &[S]) -> Vec<String> {
    let mut seen: std::collections::HashMap<&str, usize> =
        std::collections::HashMap::with_capacity(headings.len());
    headings
        .iter()
        .map(|heading| {
            let heading = heading.as_ref();
            let n = seen.entry(heading).or_insert(0);
            *n += 1;
            if *n == 1 {
                heading.to_string()
            } else {
                format!("{heading}__{n}")
            }
        })
        .collect()
}

/// Why a reader refuses a DATA row with more fields than its group declares
/// headings ([`ParsedGroup::excess_row`]): the row at `line` of `group` split
/// into `found` fields under `declared` headings. `remedy` is the option that
/// reads it with the extra values dropped, as the caller spells it.
///
/// Here, below every reader, so that `lat read`, the Rust crate and the
/// Python, Node and browser libraries refuse such a row in one sentence and
/// differ only in how each names its option.
#[must_use]
pub fn excess_fields_refusal(
    group: &str,
    line: u32,
    found: usize,
    declared: usize,
    remedy: &str,
) -> String {
    format!(
        "row at line {line} in group {group:?} has {found} field(s) but {group:?} \
         declares {declared} heading(s) (AGS4 Rules 4/5) — the extra value(s) \
         belong to no heading, so this row cannot be read faithfully; the usual \
         cause is a value containing a comma that lost its quotes. Re-read with \
         {remedy} to discard them deliberately."
    )
}

/// [`excess_fields_refusal`] for the first group of `pf`, in file order, that
/// holds a DATA row with more fields than headings, or `None` when every row
/// fits.
///
/// For the readers that take a whole file at once, `diff` and `merge` in the
/// libraries: they bind cells by heading as `read` does, so they refuse the
/// same row in the same sentence rather than compare or merge it without its
/// extra values (#1416).
#[must_use]
pub fn first_excess_fields_refusal(pf: &ParsedFile, remedy: &str) -> Option<String> {
    pf.group_order.iter().find_map(|code| {
        let g = pf.groups.get(code)?;
        let row = g.excess_row(g.headings.len())?;
        Some(excess_fields_refusal(
            code,
            row.line,
            row.n_values(),
            g.headings.len(),
            remedy,
        ))
    })
}

// --- the one-pass byte+line+char walk (§3.4) ------------------------

const BOM: &[u8] = &[0xEF, 0xBB, 0xBF];

/// Decode one line's bytes (BOM already stripped by the caller for line 1).
/// `LossyReplace` keeps `U+FFFD`; `Reject` fails on any invalid byte. For
/// the single-byte encodings the validator accepts (UTF-8/cp1252/latin1)
/// per-line decode equals whole-buffer decode (a record start is a `\n`
/// byte — decode-invariant). Returns `(text, had_replacement, borrowed)`.
fn decode_line<'a>(
    body: &'a [u8],
    encoding: &'static encoding_rs::Encoding,
    on_invalid: InvalidUtf8,
) -> Result<(Cow<'a, str>, bool, bool), ParseError> {
    let (cow, had_repl) = encoding.decode_without_bom_handling(body);
    if on_invalid == InvalidUtf8::Reject && had_repl {
        return Err(ParseError::NotUtf8);
    }
    let borrowed = matches!(cow, Cow::Borrowed(_));
    // Deliberately NOT `into_owned()`. Every line used to allocate a String
    // here even when the caller only needed a `&str` to tokenize and then
    // dropped it. Retention is one append into the shared buffer now, so no
    // per-line ownership exists anywhere.
    Ok((cow, had_repl, borrowed))
}

// --- the shared quote-aware line splitter (#422) --------------------

/// How a line was terminated. AGS4 Rule 2a mandates `Crlf`; `Lf` (Unix) and
/// `Cr` (classic-Mac) are non-conforming terminators the reader still splits on
/// but the validator flags. `Unterminated` is a final line with no terminator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineTerminator {
    /// `\r\n` — the only AGS4-conforming terminator.
    Crlf,
    /// lone `\n` (Unix) — Rule 2a.
    Lf,
    /// lone `\r` (classic Mac) — Rule 2a. Recognised as a terminator here so a
    /// lone-CR row separator is not mistaken for an *embedded* CR (#422).
    Cr,
    /// End of input with no terminator (unterminated final line).
    Unterminated,
}

impl LineTerminator {
    /// The terminator as a string (all terminators are ASCII).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            LineTerminator::Crlf => "\r\n",
            LineTerminator::Lf => "\n",
            LineTerminator::Cr => "\r",
            LineTerminator::Unterminated => "",
        }
    }
}

/// One line located by the quote-aware walk: the byte range of its body (the
/// terminator excluded) in the buffer, how it was terminated, and where to
/// resume. `start..body_end` is always a valid slice; for a `&str` buffer it is
/// also a char boundary (every delimiter is ASCII).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineSpan {
    /// Byte offset of the line body start.
    pub start: usize,
    /// Byte offset one past the body (before any terminator).
    pub body_end: usize,
    pub term: LineTerminator,
    /// Byte offset to resume the walk from (past the terminator).
    pub next: usize,
}

/// The five data descriptors as they open a row (`"GROUP"`, …). Used only by the
/// unterminated-quote recovery backstop below.
const QUOTED_DESCRIPTORS: [&[u8]; 5] = [
    b"\"GROUP\"",
    b"\"HEADING\"",
    b"\"UNIT\"",
    b"\"TYPE\"",
    b"\"DATA\"",
];

/// Does the buffer at `at` begin a new row (a quoted data descriptor)? The
/// recovery backstop: an *unterminated* quote would otherwise swallow every
/// following row as embedded content; AGS4's fixed descriptor vocabulary lets us
/// resync at the next obvious row boundary, bounding the runaway to one row.
fn starts_with_descriptor(bytes: &[u8], at: usize) -> bool {
    let rest = &bytes[at.min(bytes.len())..];
    QUOTED_DESCRIPTORS.iter().any(|d| rest.starts_with(d))
}

/// Byte offset just past the terminator at `j` (`\r\n` is two bytes, else one).
fn terminator_end(bytes: &[u8], j: usize) -> usize {
    if bytes[j] == b'\r' && bytes.get(j + 1) == Some(&b'\n') {
        j + 2
    } else {
        j + 1
    }
}

/// Build the `LineSpan` ending at the terminator byte `j` (in `start..`).
fn terminate_at(bytes: &[u8], start: usize, j: usize) -> LineSpan {
    let term = if bytes[j] == b'\r' {
        if bytes.get(j + 1) == Some(&b'\n') {
            LineTerminator::Crlf
        } else {
            LineTerminator::Cr
        }
    } else {
        LineTerminator::Lf
    };
    LineSpan {
        start,
        body_end: j,
        term,
        next: terminator_end(bytes, j),
    }
}

/// The states of AGS4's CSV grammar, mirroring [`split_ags_line`]: a `"` only
/// *opens* a field at a field boundary; after a field's closing `"` we skip junk
/// to the next comma **quote-blind**. Tracking the same states here means a CR/LF
/// is classed as a line terminator in exactly the positions where `split_ags_line`
/// treats it as between/after fields — so line boundaries and field boundaries
/// never disagree (the property `split_ags_line` ⇄ splitter agreement pins).
#[derive(Clone, Copy)]
enum QState {
    /// At the start of a field (line start, or just after a comma).
    FieldStart,
    /// Inside a quoted field — a CR/LF here is embedded content, not a boundary.
    Quoted,
    /// After a quoted field closed; skipping junk to the next comma (quote-blind).
    AfterClose,
    /// Inside an unquoted field; reading to the next comma.
    Unquoted,
}

/// Find the next line starting at `start`, **quote-aware and universal-newline**:
/// a CR/LF *outside* a quoted field terminates the line (`\r\n`/`\n`/lone `\r`);
/// a CR/LF *inside* a quoted field is embedded content and does NOT split —
/// UNLESS the next line begins with a data descriptor (the unterminated-quote
/// backstop). `memchr3` keeps the scan at SIMD speed on the common (long,
/// delimiter-sparse) runs.
///
/// Also returns how many physical newlines the body EMBEDS, counted here
/// because this is the one place that already finds them: a reported line
/// is the physical line an editor shows (#1052), so the record after a
/// spanning field starts that many lines further on. An embedded `\r\n` is
/// one newline, as it is to an editor.
fn next_line(bytes: &[u8], start: usize) -> (LineSpan, u32) {
    let n = bytes.len();
    let mut embedded = 0u32;
    let mut i = start;
    let mut state = QState::FieldStart;
    let eof = |embedded| {
        (
            LineSpan {
                start,
                body_end: n,
                term: LineTerminator::Unterminated,
                next: n,
            },
            embedded,
        )
    };
    loop {
        match state {
            QState::FieldStart => {
                if i >= n {
                    return eof(embedded);
                }
                match bytes[i] {
                    b'"' => {
                        state = QState::Quoted;
                        i += 1;
                    }
                    b'\r' | b'\n' => return (terminate_at(bytes, start, i), embedded),
                    // Any other byte begins an unquoted field; reprocess it there.
                    _ => state = QState::Unquoted,
                }
            }
            QState::Quoted => match memchr::memchr3(b'"', b'\r', b'\n', &bytes[i..]) {
                None => return eof(embedded),
                Some(off) => {
                    let j = i + off;
                    if bytes[j] == b'"' {
                        if bytes.get(j + 1) == Some(&b'"') {
                            i = j + 2; // doubled "" — escaped quote, stay in the field
                        } else {
                            state = QState::AfterClose; // closing quote
                            i = j + 1;
                        }
                    } else {
                        // CR/LF inside quotes → embedded content, unless the next
                        // line is clearly a new row (unterminated-quote recovery).
                        if starts_with_descriptor(bytes, terminator_end(bytes, j)) {
                            return (terminate_at(bytes, start, j), embedded);
                        }
                        // A `\r` whose `\n` follows is counted at the `\n`
                        // — the rule `embedded_newlines` restates for the
                        // builder; a unit test holds the two together.
                        if bytes[j] == b'\n' || bytes.get(j + 1) != Some(&b'\n') {
                            embedded += 1;
                        }
                        i = j + 1;
                    }
                }
            },
            // AfterClose and Unquoted scan identically (quote-blind to the next
            // comma/CR/LF) — they only differ in how they were entered, not in
            // what to do next, so clippy's match_same_arms is right to merge them.
            QState::AfterClose | QState::Unquoted => {
                match memchr::memchr3(b',', b'\r', b'\n', &bytes[i..]) {
                    None => return eof(embedded),
                    Some(off) => {
                        let j = i + off;
                        if bytes[j] == b',' {
                            state = QState::FieldStart;
                            i = j + 1;
                        } else {
                            // CR/LF outside quotes
                            return (terminate_at(bytes, start, j), embedded);
                        }
                    }
                }
            }
        }
    }
}

/// Physical newlines inside an already-split record body, by the rule
/// [`next_line`] counts with as it walks (an embedded `\r\n` is one). For a
/// writer that authored the body rather than walked it — the builder.
pub(crate) fn embedded_newlines(body: &[u8]) -> u32 {
    let mut n = 0u32;
    for j in memchr::memchr2_iter(b'\r', b'\n', body) {
        if body[j] == b'\n' || body.get(j + 1) != Some(&b'\n') {
            n = n.saturating_add(1);
        }
    }
    n
}

/// Iterator over the quote-aware [`LineSpan`]s of a buffer — the ONE line model
/// the parser and `apply_fixes` share, numbered through [`numbered_line_spans`]
/// so their line numbers agree by construction (fix edits carry parser line
/// numbers and must land on the same line the fixer reconstructs). A buffer
/// that ends exactly at a terminator yields no phantom trailing blank line.
pub struct LineSpans<'a> {
    bytes: &'a [u8],
    pos: usize,
    done: bool,
    /// The physical line the next span starts on.
    line: u32,
}

impl LineSpans<'_> {
    /// The next span with the physical line it starts on.
    fn next_numbered(&mut self) -> Option<(u32, LineSpan)> {
        if self.done || self.pos > self.bytes.len() {
            return None;
        }
        if self.pos == self.bytes.len() {
            // An empty buffer yields nothing; a non-empty one has already
            // emitted its last line (its terminator ended at len).
            self.done = true;
            return None;
        }
        let (span, embedded) = next_line(self.bytes, self.pos);
        self.pos = span.next;
        let line = self.line;
        // Saturating: a u32 of lines is ~40+ GB of file, far past the u32
        // span space `append_text` already refuses.
        self.line = self.line.saturating_add(1).saturating_add(embedded);
        Some((line, span))
    }
}

impl Iterator for LineSpans<'_> {
    type Item = LineSpan;
    fn next(&mut self) -> Option<LineSpan> {
        self.next_numbered().map(|(_, span)| span)
    }
}

/// Quote-aware line spans over raw bytes. Positional: the Nth span is the
/// Nth record, which is NOT line N after a quoted field spanning a newline —
/// number with [`numbered_line_spans`].
#[must_use]
pub fn line_spans(bytes: &[u8]) -> LineSpans<'_> {
    LineSpans {
        bytes,
        pos: 0,
        done: false,
        line: 1,
    }
}

/// [`line_spans`] with each span's 1-indexed PHYSICAL start line — the ONE
/// numbering the parser and `apply_fixes` share, so a fix's line lands on
/// the record the parser reported (#1052).
pub struct NumberedLineSpans<'a>(LineSpans<'a>);

impl Iterator for NumberedLineSpans<'_> {
    type Item = (u32, LineSpan);
    fn next(&mut self) -> Option<(u32, LineSpan)> {
        self.0.next_numbered()
    }
}

/// Quote-aware line spans paired with the physical line each starts on.
#[must_use]
pub fn numbered_line_spans(bytes: &[u8]) -> NumberedLineSpans<'_> {
    NumberedLineSpans(line_spans(bytes))
}

/// Append one run of decoded text to the retained buffer, returning the
/// offset it landed at. The ONE site that guards the `u32` span space — past
/// it, an offset would silently truncate, so the parse refuses instead.
fn append_text(buf: &mut String, s: &str) -> Result<u32, ParseError> {
    let base = buf.len();
    // checked_add, not `+`: on a 32-bit target (wasm is a shipped surface)
    // `u32::MAX as usize == usize::MAX`, so a plain addition would wrap
    // before the comparison could ever refuse.
    match base.checked_add(s.len()) {
        Some(end) if u32::try_from(end).is_ok() => {}
        _ => return Err(ParseError::TooLarge),
    }
    buf.push_str(s);
    // In range by the guard two lines up — the one place that proves it.
    #[allow(clippy::cast_possible_truncation)]
    Ok(base as u32)
}

/// Build a [`Span`] from `usize` bounds already proven in range: every bound
/// here is ≤ a buffer length [`append_text`] guarded against `u32::MAX`.
#[allow(clippy::cast_possible_truncation)]
fn span_at(start: usize, end: usize) -> Span {
    Span {
        start: start as u32,
        end: end as u32,
    }
}

/// One field's logical value materialised: the span's slice, unescaped only
/// when the tokenizer flagged a `""` (the rare case pays; the common one is
/// a plain copy).
fn owned_field(line: &str, f: &FieldSpan) -> String {
    let s = &line[f.start..f.end];
    if f.has_escape {
        unescape_doubled(s)
    } else {
        s.to_string()
    }
}

/// Everything after the leading tag, as owned unescaped values — the
/// descriptor rows (HEADING/UNIT/TYPE) stay `Vec<String>`: one line per
/// group, nowhere near the cell hold the span rewrite exists to kill.
fn owned_rest(line: &str, spans: &[FieldSpan]) -> Vec<String> {
    spans.iter().skip(1).map(|f| owned_field(line, f)).collect()
}

pub fn parse_bytes_opts(bytes: &[u8], opts: ParseOptions) -> Result<ParsedFile, ParseError> {
    let has_bom = bytes.starts_with(BOM); // sniff BEFORE any strip (Rule 1)
    let total_bytes = bytes.len() as u64;

    let mut groups: BTreeMap<String, ParsedGroup> = BTreeMap::new();
    let mut group_order: Vec<String> = Vec::new();
    let mut group_records: Vec<GroupRecord> = Vec::new();
    let mut raw_lines: Vec<RawLine> = Vec::new();
    let mut line_byte_offsets: Vec<u64> = Vec::new();
    // The locator profile retains no lines/rows, so there is nothing to
    // hang an offset on — the group-level records carry its coordinates.
    let retain_offsets = opts.retain_source_offsets && !opts.locate_only;
    let mut current: Option<String> = None;
    let mut looks_ags3 = false;
    let mut source_true = true;

    // The retained decoded buffer (`ParsedFile::text`). Reserved at the
    // source size once: decoded output tracks it closely for the
    // ASCII-compatible encodings this walk accepts, and the locate-only
    // profile retains nothing so reserves nothing.
    let mut buf = String::new();
    if !opts.locate_only {
        buf.reserve(bytes.len());
    }
    // Tokenizer scratch, reused across lines — bounds, not Strings.
    let mut fspans: Vec<FieldSpan> = Vec::new();

    // Physical, not per-record: a quoted field spanning a newline moves every
    // later record's line on (#1052). `total_lines` stays the record count.
    let mut records = 0u32;
    for (number, span) in numbered_line_spans(bytes) {
        let byte_offset = span.start as u64; // absolute, BOM included
        records += 1;
        // `had_crlf` stays "was this CRLF-terminated" (Rule 2a). A lone `\r`
        // (classic Mac) or lone `\n` (Unix) terminator is now a genuine split
        // point like `\r\n`, but reported as improper rather than swallowed as
        // an embedded CR — #422. An embedded CR/LF *inside* a quoted field is
        // NOT a terminator, so it stays in `body` for Rule 6 to flag (O-2).
        let had_crlf = span.term == LineTerminator::Crlf;
        let mut body = &bytes[span.start..span.body_end];
        // Strip a leading BOM for DECODE only; byte_offset stays 0.
        if records == 1 && body.starts_with(BOM) {
            body = &body[BOM.len()..];
        }
        let (text, had_repl, borrowed) = decode_line(body, opts.encoding, opts.on_invalid_utf8)?;
        if had_repl || !borrowed {
            source_true = false;
        }

        // Retain the line body up front; the DATA arm below reuses the same
        // copy for its value spans, so a line's bytes are resident ONCE (the
        // doubled residency the old owned overlay paid is gone). The locator
        // profile retains no text at all.
        let line_base: Option<u32> = if opts.locate_only {
            None
        } else {
            Some(append_text(&mut buf, &text)?)
        };

        // No phantom trailing blank: `line_spans` stops when the buffer ends
        // exactly at a terminator (a file ending in `\r\n`/`\n`/`\r` yields no
        // extra empty line), matching the old memchr walk's behaviour.

        let trimmed_empty = text.trim().is_empty();
        if !trimmed_empty {
            // Read the tag by BORROWING field 0, then split only when the tag
            // says the rest of the line is wanted. The old order — split every
            // line into owned Strings, then look at [0] — paid for the whole
            // row on lines whose tag alone decides the outcome.
            //
            // `first_field` cannot unescape (a borrowed slice can't shrink), so
            // it differs from `split_ags_line[0]` on a tag containing `""` — and
            // on junk before an opening quote (`junk"DATA"`), where it reads the
            // quoted content and the splitter keeps the raw field. No AGS4
            // descriptor and no AGS3 marker (`**`, `<UNITS>`, `<CONT>`) contains
            // a quote, so every arm below reads the same either way.
            //
            // Non-empty after trim ⇒ non-empty field 0, so this never skips a
            // line the old `!fields.is_empty()` guard would have processed.
            if let Some(tag) = scan::first_field(&text) {
                // A locator needs GROUP and nothing else; the full walk needs
                // every descriptor row. An unrecognised tag needs neither — it
                // is only sniffed for AGS3 markers, which live in the tag.
                let needs_fields = match tag {
                    "GROUP" => true,
                    "HEADING" | "UNIT" | "TYPE" | "DATA" => !opts.locate_only,
                    _ => false,
                };
                if needs_fields {
                    split_ags_line_spans(&text, &mut fspans);
                } else {
                    fspans.clear();
                }
                match tag {
                    "GROUP" => {
                        let code = fspans
                            .get(1)
                            .map(|f| owned_field(&text, f))
                            .unwrap_or_default();
                        if opts.strict_structure && code.is_empty() {
                            return Err(ParseError::Structure(
                                "GROUP row missing group code".into(),
                            ));
                        }
                        // EVERY occurrence, before the first-seen-wins insert below —
                        // this is what a locator must be built from.
                        group_records.push(GroupRecord {
                            code: code.clone(),
                            byte_offset,
                            line: number,
                        });
                        groups.entry(code.clone()).or_insert_with(|| {
                            group_order.push(code.clone());
                            ParsedGroup {
                                // Placeholder until the buffer is complete —
                                // every group is re-pointed at the shared Arc
                                // at the end of the walk (unrelated to the
                                // buffer's escape fix-up runs).
                                buf: Arc::default(),
                                code: code.clone(),
                                group_line: number,
                                group_byte: byte_offset,
                                heading_line: None,
                                unit_line: None,
                                type_line: None,
                                headings: Vec::new(),
                                units: Vec::new(),
                                types: Vec::new(),
                                rows: Vec::new(),
                                spans: Vec::new(),
                                row_byte_offsets: Vec::new(),
                            }
                        });
                        // A duplicate GROUP still re-points "current" so its
                        // rows attach somewhere; the dup is reported from
                        // group_order vs groups by the validator.
                        current = Some(code);
                    }
                    // Locate-only stops here: the descriptor rows are exactly
                    // the model this profile exists not to build. Matched
                    // BEFORE the real arms (and not folded into `_`) so an
                    // AGS3 sniff can never see a descriptor tag.
                    "HEADING" | "UNIT" | "TYPE" | "DATA" if opts.locate_only => {
                        // Skipping the model must not skip the GUARD. The
                        // orphan-row check reads only `current`, which this
                        // profile still maintains, so it costs nothing here —
                        // and the message stays byte-identical to the full
                        // walk's (core's `error_mapping` pins these strings).
                        if opts.strict_structure
                            && current.as_ref().and_then(|c| groups.get(c)).is_none()
                        {
                            return Err(ParseError::Structure(format!(
                                "{tag} row before any GROUP"
                            )));
                        }
                    }
                    "HEADING" => {
                        if let Some(g) = current.as_ref().and_then(|c| groups.get_mut(c)) {
                            g.heading_line = Some(number);
                            g.headings = owned_rest(&text, &fspans);
                        } else if opts.strict_structure {
                            return Err(ParseError::Structure(
                                "HEADING row before any GROUP".into(),
                            ));
                        }
                    }
                    "UNIT" => {
                        if let Some(g) = current.as_ref().and_then(|c| groups.get_mut(c)) {
                            g.unit_line = Some(number);
                            g.units = owned_rest(&text, &fspans);
                        } else if opts.strict_structure {
                            return Err(ParseError::Structure("UNIT row before any GROUP".into()));
                        }
                    }
                    "TYPE" => {
                        if let Some(g) = current.as_ref().and_then(|c| groups.get_mut(c)) {
                            g.type_line = Some(number);
                            g.types = owned_rest(&text, &fspans);
                        } else if opts.strict_structure {
                            return Err(ParseError::Structure("TYPE row before any GROUP".into()));
                        }
                    }
                    "DATA" => {
                        if let Some(g) = current.as_ref().and_then(|c| groups.get_mut(c)) {
                            // locate_only is the only profile that skips the
                            // buffer, and it never reaches this arm.
                            let base = line_base.expect("DATA arm implies a retained line");
                            // Cells append to the group's arena, not a per-row
                            // Vec: one heap block per GROUP, not per row
                            // (dec-parse-structure-layout). The arena index is
                            // u32 like the span space it points into; a file
                            // dense enough to overflow it refuses like the
                            // buffer would.
                            let first =
                                u32::try_from(g.spans.len()).map_err(|_| ParseError::TooLarge)?;
                            for f in fspans.iter().skip(1) {
                                if f.has_escape {
                                    // Unescaped ONCE, here, into the buffer's
                                    // fix-up region; every later read of this
                                    // cell is a plain `&str` slice.
                                    let fixed = unescape_doubled(&text[f.start..f.end]);
                                    let start = append_text(&mut buf, &fixed)? as usize;
                                    g.spans.push(span_at(start, start + fixed.len()));
                                } else {
                                    let base = base as usize;
                                    g.spans.push(span_at(base + f.start, base + f.end));
                                }
                            }
                            // Fits u32: bounded by the arena growth just
                            // guarded above.
                            #[allow(clippy::cast_possible_truncation)]
                            let n = (g.spans.len() - first as usize) as u32;
                            g.rows.push(DataRow {
                                line: number,
                                first,
                                n,
                            });
                            if retain_offsets {
                                g.row_byte_offsets.push(byte_offset);
                            }
                        } else if opts.strict_structure {
                            return Err(ParseError::Structure("DATA row before any GROUP".into()));
                        }
                    }
                    _ => {
                        if tag.starts_with("**") || tag == "<UNITS>" || tag == "<CONT>" {
                            looks_ags3 = true;
                        }
                    }
                }
            }
        }

        if let Some(base) = line_base {
            raw_lines.push(RawLine {
                number,
                text: span_at(base as usize, base as usize + text.len()),
                had_crlf,
            });
            if retain_offsets {
                line_byte_offsets.push(byte_offset);
            }
        }
    }

    if group_order.is_empty() {
        if looks_ags3 {
            return Err(ParseError::UnsupportedEdition {
                found: "3.x (AGS3 format)".to_string(),
            });
        }
        return Err(ParseError::NotAgs4("no GROUP rows found".to_string()));
    }

    let total_lines = records; // every record counted (raw_lines may be empty)
    // ONE buffer of decoded text for the whole file, ADOPTED (not copied)
    // into the Arc and shared into each group by refcount so a group handed
    // out alone can still resolve its spans.
    let text = Arc::new(buf);
    for g in groups.values_mut() {
        g.buf = Arc::clone(&text);
    }
    Ok(ParsedFile {
        text,
        groups,
        group_order,
        group_records,
        raw_lines,
        line_byte_offsets,
        total_lines,
        has_bom,
        total_bytes,
        byte_offsets_source_true: source_true,
    })
}

pub mod builder;
pub mod scan;

// --- tokenizer + char-span tracker (lifted verbatim from the validator) ---

/// Split one AGS4 line into fields. AGS4 wraps every field in double quotes
/// and doubles embedded quotes (`""`). Tolerant: an unquoted field is read
/// up to the next comma; an unterminated quote consumes to end-of-line.
/// Returns owned, unescaped values.
///
/// A thin adapter over [`split_ags_line_spans`] — ONE state machine decides
/// the field bounds, and this materialises them. The two cannot disagree by
/// construction, which is what lets the parser keep cells as spans while
/// every legacy caller keeps its owned `Vec<String>`.
#[must_use]
pub fn split_ags_line(line: &str) -> Vec<String> {
    let mut spans: Vec<FieldSpan> = Vec::new();
    split_ags_line_spans(line, &mut spans);
    spans.iter().map(|f| owned_field(line, f)).collect()
}

/// One field's LOGICAL-value bounds within a line, in BYTE offsets relative
/// to the line start (the quotes excluded; junk between a closing quote and
/// the next comma excluded). `has_escape` marks a quoted value that still
/// carries doubled `""` escapes, so a span alone cannot represent it — the
/// reader must unescape (the parser does, once, into the buffer's fix-up
/// region).
///
/// Distinct from `scan::RawField`, which is the display/judging scanner with
/// its own policy axis; THIS is the tolerant reader's tokenizer
/// ([`split_ags_line`] semantics, exactly — mid-field quotes read verbatim
/// in unquoted fields, unterminated quotes salvage to end-of-line).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSpan {
    pub start: usize,
    pub end: usize,
    pub has_escape: bool,
}

/// Collapse doubled quotes (`""` → `"`), left to right — the unescape
/// [`split_ags_line`] has always applied to quoted fields.
fn unescape_doubled(s: &str) -> String {
    s.replace("\"\"", "\"")
}

/// The tokenizer's span core: [`split_ags_line`]'s exact state machine, in
/// bytes, yielding bounds instead of allocating. `out` is cleared and reused
/// so a caller walking many lines allocates nothing in the steady state.
/// Byte offsets are safe to slice with: every bound lands on an ASCII
/// delimiter or the position after one, which UTF-8 guarantees is a char
/// boundary.
pub fn split_ags_line_spans(line: &str, out: &mut Vec<FieldSpan>) {
    out.clear();
    let b = line.as_bytes();
    let n = b.len();
    let mut i = 0usize;
    loop {
        if i >= n {
            break;
        }
        if b[i] == b'"' {
            i += 1; // consume opening quote
            let start = i;
            let mut has_escape = false;
            let end;
            loop {
                if i >= n {
                    end = i; // unterminated — tolerate, salvage to end-of-line
                    break;
                }
                if b[i] == b'"' {
                    if b.get(i + 1) == Some(&b'"') {
                        has_escape = true; // escaped quote
                        i += 2;
                    } else {
                        end = i; // closing quote
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push(FieldSpan {
                start,
                end,
                has_escape,
            });
            if i < n && b[i] == b',' {
                i += 1;
                continue;
            }
            // Junk between a closing quote and the next comma is skipped,
            // exactly as the owned splitter always has.
            while i < n {
                let c = b[i];
                i += 1;
                if c == b',' {
                    break;
                }
            }
            if i >= n {
                break;
            }
        } else {
            let start = i;
            while i < n && b[i] != b',' {
                i += 1;
            }
            out.push(FieldSpan {
                start,
                end: i,
                has_escape: false,
            });
            if i < n && b[i] == b',' {
                i += 1;
                continue;
            }
            break;
        }
    }
}

/// Char-offset span of the content INSIDE the quotes of the raw-line field
/// at position `field_index + 1` (the `+1` skips the leading tag). Half-open
/// `(start, end)` in CHARS (Unicode scalars), not bytes. `None` if the line
/// has fewer fields than requested.
#[must_use]
pub fn field_span(line: &str, field_index: u32) -> Option<(u32, u32)> {
    let target = field_index as usize + 1;
    let mut pos: u32 = 0;
    let mut field = 0usize;
    let mut chars = line.chars().peekable();

    loop {
        match chars.peek().copied() {
            None => return None,
            Some('"') => {
                chars.next();
                pos += 1;
                let start = pos;
                let mut end = pos;
                loop {
                    match chars.next() {
                        None => break,
                        Some('"') => {
                            if chars.peek() == Some(&'"') {
                                chars.next();
                                pos += 2;
                                end = pos;
                            } else {
                                pos += 1;
                                break;
                            }
                        }
                        Some(_) => {
                            pos += 1;
                            end = pos;
                        }
                    }
                }
                if field == target {
                    return Some((start, end));
                }
                while let Some(&c) = chars.peek() {
                    chars.next();
                    pos += 1;
                    if c == ',' {
                        break;
                    }
                }
                field += 1;
            }
            Some(_) => {
                let start = pos;
                let mut end = pos;
                while let Some(&c) = chars.peek() {
                    if c == ',' {
                        break;
                    }
                    chars.next();
                    pos += 1;
                    end = pos;
                }
                if field == target {
                    return Some((start, end));
                }
                if chars.peek() == Some(&',') {
                    chars.next();
                    pos += 1;
                }
                field += 1;
            }
        }
    }
}
// --- offset-preserving field tokenizer (laterite-dev#533) -----------------------
//
// RETIRED 2026-07-24. `AgsSpan` + `tokenize_spans` were a third hand-written
// implementation of the AGS4 line grammar; `scan::RawField` is a strict
// superset of what they returned (the same four bounds, plus `quoted`,
// `has_escape` and `had_comma`), so callers use `scan::scan_line(line, DISPLAY)`
// directly. See `scan.rs` for why the value policy is a parameter.
//
// The one deliberate change: bounds are BYTES, not code points. Rust callers
// index `&str` by byte and previously could not use the offsets at all — which
// is exactly why `AgsSpan` carried an owned `text` copy of every field. The
// browser still needs code points, so that conversion now happens in the wasm
// adapter that actually has the requirement, instead of every consumer paying
// for a materialised string it mostly did not want.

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

#[cfg(test)]
mod tests {
    use super::{embedded_newlines, numbered_line_spans, repeated_heading};
    use proptest::prelude::*;

    #[test]
    fn repeated_heading_names_the_first_name_given_twice() {
        assert_eq!(repeated_heading(&["A", "B", "C"]), None);
        assert_eq!(repeated_heading::<&str>(&[]), None);
        // B is the first to come round again, though A is the first repeated name.
        assert_eq!(repeated_heading(&["A", "B", "B", "A"]), Some("B"));
        assert_eq!(
            repeated_heading(&["A".to_string(), "A".to_string()]),
            Some("A")
        );
    }

    proptest! {
        /// The walk counts embedded newlines as it goes; the builder counts a
        /// body it authored with `embedded_newlines`. Two statements of one
        /// rule can drift, so every record's line must be the last one's plus
        /// one plus what its body embeds — on input that includes unterminated
        /// quotes and the descriptor backstop, not just well-formed rows.
        #[test]
        fn the_walk_and_the_helper_count_embedded_newlines_alike(
            parts in prop::collection::vec(
                prop_oneof![
                    Just("\""), Just(","), Just("\r"), Just("\n"), Just("\r\n"),
                    Just("a"), Just("\"DATA\""),
                ],
                0..40,
            )
        ) {
            let src = parts.concat();
            let bytes = src.as_bytes();
            let spans: Vec<_> = numbered_line_spans(bytes).collect();
            for pair in spans.windows(2) {
                let ((line, span), (next, _)) = (pair[0], pair[1]);
                let body = &bytes[span.start..span.body_end];
                prop_assert_eq!(next, line + 1 + embedded_newlines(body), "{:?}", src);
            }
        }
    }

    #[test]
    fn a_read_refuses_the_byte_validation_replaces() {
        use super::{ParseError, parse_bytes, parse_bytes_lossless};
        let src = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"DATA\",\"P\xB0\"\r\n";
        let lossy = parse_bytes(src, encoding_rs::UTF_8).expect("validation reads on");
        assert!(lossy.text.contains('\u{fffd}'));
        assert!(matches!(
            parse_bytes_lossless(src, encoding_rs::UTF_8),
            Err(ParseError::NotUtf8)
        ));
        let named =
            parse_bytes_lossless(src, encoding_rs::WINDOWS_1252).expect("cp1252 decodes it");
        assert!(named.text.contains('\u{b0}'));
    }

    #[test]
    fn a_repeat_is_suffixed_by_its_count_and_the_rest_are_kept() {
        use super::suffix_repeated_headings;
        assert_eq!(
            suffix_repeated_headings(&["A", "B", "A", "C", "A", "B"]),
            ["A", "B", "A__2", "C", "A__3", "B__2"]
        );
        assert_eq!(suffix_repeated_headings(&["A", "B"]), ["A", "B"]);
        assert!(suffix_repeated_headings::<&str>(&[]).is_empty());
        // Case is the file's: two spellings are two headings.
        assert_eq!(suffix_repeated_headings(&["A", "a"]), ["A", "a"]);
        // A name the group already has is not avoided; the caller sees the
        // result still repeats one and refuses the group.
        assert_eq!(
            suffix_repeated_headings(&["A", "A", "A__2"]),
            ["A", "A__2", "A__2"]
        );
    }

    #[test]
    fn the_first_row_wider_than_its_headings_is_the_one_refused() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\"DATA\",\"P1\",\"Demo\"\r\n\
\"DATA\",\"P2\",\"Demo\",\"EXTRA\"\r\n\"DATA\",\"P3\",\"Demo\",\"A\",\"B\"\r\n";
        let parsed = super::parse_str(src).unwrap();
        let group = &parsed.groups["PROJ"];
        let row = group.excess_row(group.headings.len()).expect("a wide row");
        assert_eq!((row.line, row.n_values()), (6, 3));
        // A short row is not one: it pads, and loses nothing.
        assert!(group.excess_row(4).is_none());
        let refusal = super::excess_fields_refusal("PROJ", 6, 3, 2, "the option");
        assert!(
            refusal.starts_with(
                "row at line 6 in group \"PROJ\" has 3 field(s) but \"PROJ\" declares 2 heading(s)"
            ),
            "{refusal}"
        );
        assert!(
            refusal.ends_with("Re-read with the option to discard them deliberately."),
            "{refusal}"
        );
        // The whole-file form names the same row, and nothing for a file
        // whose rows all fit.
        assert_eq!(
            super::first_excess_fields_refusal(&parsed, "the option"),
            Some(refusal)
        );
        let fits =
            super::parse_str(&src.replace(",\"EXTRA\"", "").replace(",\"A\",\"B\"", "")).unwrap();
        assert!(super::first_excess_fields_refusal(&fits, "the option").is_none());
    }

    #[test]
    fn trimmed_headings_trims_each_name_and_is_none_when_none_needs_it() {
        assert_eq!(
            super::trimmed_headings(&[" LOCA_ID", "LOCA_NATE ", "\tX"]),
            Some(vec!["LOCA_ID".into(), "LOCA_NATE".into(), "X".into()])
        );
        assert!(super::trimmed_headings(&["LOCA_ID", "LOCA_NATE"]).is_none());
    }
}
