//! AGS4 merge — reconcile N deliveries of one project into a single file.
//!
//! Real geotechnical delivery is incremental: each AGS4 file carries only the
//! groups/rows captured that round. Merge folds them, **in caller-given argument
//! order**, into one file. The three load-bearing decisions:
//!
//! - **Union, never intersection.** A row (or group) absent from a later file is
//!   silence, not a deletion — a producer simply expressed no opinion on it this
//!   round. So merge only ever *adds* to the accumulated state; nothing a later
//!   file omits is dropped. (There is deliberately no delete/supersede primitive;
//!   a KEY-value correction therefore reads as a new row, not a revision — an
//!   inherent limit of KEY-based identity, documented, not silently handled.)
//! - **Argument order is authority; `TRAN_DATE` only cross-checks.** When two files
//!   carry the same KEY with different content, the later-argument file wins. If
//!   its file-level `TRAN_DATE` predates an earlier file's, that contradiction is
//!   *warned* (advisory), never blocking — because `TRAN_ISNO`/`TRAN_STAT` are
//!   free text (`X`) and only `TRAN_DATE` (`DT`) is machine-orderable, and even
//!   that is file-level, blind to a per-row regression inside an overall-newer
//!   file.
//! - **Type disagreement is settled by a ladder the caller picks a rung of, and
//!   no rung falls through to another (#1276).** Types sit on three levels —
//!   fixed-form numbers (`nDP`, `nSF`, `nSCI`), then `U` (any finite number), then
//!   `X` (anything) — and a heading two files typed differently is settled by
//!   [`TypeClashMode`]: [`Error`](TypeClashMode::Error) refuses (the default);
//!   [`Promote`](TypeClashMode::Promote) joins `nDP` types at the greatest
//!   precision and zero-pads; [`Coerce`](TypeClashMode::Coerce) also lets a column
//!   one file declared `X` join the typed column; [`Widen`](TypeClashMode::Widen)
//!   always finishes, going up only as far as it must (`U` when every type is a
//!   number type, `X` otherwise); [`Round`](TypeClashMode::Round) is the one
//!   lossy rung, taking the *coarsest* `nDP` precision. `Promote`, `Coerce` and
//!   `Round` stop with one error naming every column they could not settle
//!   ([`MergeError::TypeUnsettled`]) — a caller who asked for numbers is never
//!   handed text.
//!
//!   Widen is emission-only: it rewrites the merged TYPE row and nothing else
//!   (plus one `U` row in the `TYPE` group when the file lacks it, so Rule 17
//!   stays clean). Promote and coerce rewrite a cell only by appending zeros to a
//!   decimal (`laterite_ags4_types::pad_decimals` — string-only, never via `f64`,
//!   never rounding). Round rewrites by decimal *text* arithmetic, half away from
//!   zero. None changes how rows were *matched* nor any content-addressed key.
//! - **ABBR codes are rewritten only on request (#1010).** Codes that differ only
//!   by letter case under one heading are always *warned* (`abbr_code_case`), but
//!   rewritten only when the caller names the change ([`MergeOpts::recode`]) or
//!   asks for the edition's spelling ([`CodeCaseMode::Standard`], which acts only
//!   on a single standard match). The rewrite is the shared
//!   [`laterite_ags4_reference::recode`] plan, applied to the inputs BEFORE
//!   reconciliation, so a case-only difference never reaches the revision report;
//!   and unlike promote it can change identity, so a rewrite that would make two
//!   rows share a KEY they did not share is refused ([`MergeError::KeyCollision`])
//!   rather than losing a row.
//!
//! - **Every other value is written as its input had it (#1302).** Merge
//!   changes a value only where the caller asked — the pad or round above, a
//!   code rewrite — and says so. A value that does not fit its column's TYPE is
//!   not merge's to settle: it is written unchanged, the rule that covers it
//!   reports it on the merged file as it would on the input, and the
//!   validator's `fix` on the merged file is the repair, which lists what it
//!   changed. So merge writes through [`laterite_ags4_emit`] under
//!   [`EmitMode::Report`], which repairs nothing. Until #1302 the default was
//!   [`EmitMode::AutoFix`], and two `1DP` files merged plainly turned `8.555`
//!   into `8.6` with nothing said.
//!
//!   A caller of this crate can still set [`MergeOpts::emit_mode`] to
//!   `AutoFix` to have the merged file repaired in the same call. A value a
//!   `*_value_kept_verbatim` warning reports as kept is spared even then
//!   (#1278): the warning has already said it was.
//!
//! Row identity comes from the ONE shared definition
//! ([`laterite_ags4_reference::keychain::key_heading_names_in`]) that
//! `laterite-ags4-diff` also consumes — merge never re-derives "what identifies a
//! row". How a KEY's cells compare is merge's own (#1317): a KEY every input
//! declares a number type is matched by its exact value, so `1.5` and `1.50`
//! are one record and the later file's written form survives; any other KEY,
//! and a value there that is not a number, is matched as text. Diff pairs rows
//! by the same rule (#1331); the content-addressed `_id` still compares KEY
//! text. The merged bytes are written
//! through [`laterite_ags4_emit`], the same byte-faithful writer every other
//! surface uses.

use std::collections::{BTreeSet, HashMap};

use laterite_ags4_emit::Cell;
use laterite_ags4_emit::{
    EmitOpts, GroupInput, KeptCells, emit_ags4_keeping_in, is_numeric_key_type, numeric_key_value,
};
use laterite_ags4_parse::{ParsedFile, ParsedGroup};
use laterite_ags4_reference::dict::{DictVersion, Dictionary};
use laterite_ags4_reference::keychain::{key_heading_names_in, parent_group_in};
use laterite_ags4_reference::recode::{CellEdit, RowRef, plan_rewrite, resolve_mapping};
use laterite_ags4_reference::union::registry;
use laterite_ags4_types::{decimal_places, pad_decimals, parse_value};
use serde_json::Value;

/// What to do when two files declare a different AGS TYPE for the same heading.
///
/// A ladder, each rung trying harder to keep the column a number, with **no
/// hidden fallback**: a rung that cannot settle a column says so rather than
/// quietly doing what another rung does — see `merged_type` for the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeClashMode {
    /// Refuse. Reconciling two independent producers' declared types is
    /// high-stakes and less reversible than a single-file fixup, so any automatic
    /// resolution must be opted into — hence this is the default.
    #[default]
    Error,
    /// Keep the column numeric without losing a digit: when every clashing code
    /// is in the `nDP` family, take **max(n)** and zero-pad the lower-precision
    /// files' cells. Anything else (`nSF`, `nSCI`, `U`, `X`, a non-number type)
    /// is left unsettled and the merge stops ([`MergeError::TypeUnsettled`]).
    ///
    /// Until #1276 the unsettled cases fell back to `X` with a warning, which
    /// handed text to a caller who had asked for numbers.
    ///
    /// **Promote, never demote.** Taking the *lower* precision would round
    /// (`10.00123` → `10.00`) and destroy data, so max is the only admissible
    /// direction here — which also makes the outcome independent of argument
    /// order. [`Round`](Self::Round) is the separate, explicit way to go down.
    ///
    /// The payoff is that a promoted column stays comparable with its typed
    /// sources: `_content_hash` canonicalises `10.00` as a *number* under `2DP`
    /// but as a *string* under `U` or `X`, so a widened merge does not
    /// value-dedup against its own inputs, while a promoted one does.
    Promote,
    /// [`Promote`](Self::Promote), and additionally a column one file declared
    /// `X` joins the typed column: the result is what `Promote` gives the typed
    /// files (their greatest `nDP` precision, or `U` when the only typed code is
    /// `U`). Numeric values are zero-padded, never rounded. A value that cannot
    /// be padded — real text, or more decimal places than the target — is
    /// written byte for byte and counted in one warning per column; Rule 8 then
    /// reports it on the merged file, whatever [`MergeOpts::emit_mode`] is.
    /// Stops like `Promote` when the typed files themselves cannot be joined.
    Coerce,
    /// Always finishes, going up only as far as it must: `U` when every clashing
    /// code is a number type (`nDP`, `nSF`, `nSCI`, `U`), `X` otherwise. It
    /// rewrites **no value**. Every widen warns: to `U` as `type_widened_to_u`;
    /// to `X` as `type_widened` (two different non-`X` types) or
    /// `type_absorbed_by_x` (one non-`X` type meeting `X`).
    Widen,
    /// Merge **down** to the coarsest precision: only when every clashing code
    /// is `nDP`, take **min(n)** and round the finer files' values half away
    /// from zero, on the decimal text (never through a float). The only rung
    /// that loses digits, so it warns with a count, refuses a KEY heading (a
    /// rounded KEY is a different row identity) and refuses any clash that is
    /// not all-`nDP`. No other rung ever rounds.
    Round,
}

impl TypeClashMode {
    /// The wire name — the exact token every surface accepts and reports.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            TypeClashMode::Error => "error",
            TypeClashMode::Promote => "promote",
            TypeClashMode::Coerce => "coerce",
            TypeClashMode::Widen => "widen",
            TypeClashMode::Round => "round",
        }
    }

    /// Every accepted token, in ladder order (`round`, the one lossy rung,
    /// last). The single source for the CLI's value enum, the `.pyi` `Literal`,
    /// and the TS union — so a surface cannot drift on the vocabulary.
    pub const ALL: [TypeClashMode; 5] = [
        TypeClashMode::Error,
        TypeClashMode::Promote,
        TypeClashMode::Coerce,
        TypeClashMode::Widen,
        TypeClashMode::Round,
    ];
}

impl std::str::FromStr for TypeClashMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        TypeClashMode::ALL
            .into_iter()
            .find(|m| m.as_str() == s.trim().to_ascii_lowercase())
            .ok_or_else(|| {
                let allowed: Vec<&str> = TypeClashMode::ALL.iter().map(|m| m.as_str()).collect();
                format!(
                    "unknown on_type_clash {s:?}; expected one of {}",
                    allowed.join(", ")
                )
            })
    }
}

/// What to do when no merge-transmission stamp is supplied and the inputs carry
/// TRAN rows of their own.
///
/// Only consulted on the no-stamp path: supplying a [`TranStamp`] synthesises one
/// TRAN and this is never read. The sibling of [`TypeClashMode`], and deliberately
/// the same shape — "merge found something it will not resolve unilaterally, and
/// the caller may settle it" is one pattern, not two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MissingTranMode {
    /// Fold TRAN like any other group and warn. `TRAN_ISNO` is a KEY heading and
    /// distinct issue numbers do not collide, so each input's transmission
    /// normally survives — which is more rows than Rule 14 permits.
    ///
    /// The default, and it stays the default: flipping it is a breaking change on
    /// every surface, and the engine half publishes to an append-only registry
    /// where a version can never be withdrawn.
    #[default]
    Reconcile,
    /// Refuse, before any bytes are emitted. Merge's posture elsewhere is to
    /// refuse rather than guess — a type clash refuses by default, a UNIT conflict
    /// is fatal in every mode, and [`TranStamp::from_parts`] makes a half-stated
    /// stamp unconstructible rather than leaving a rule to report it afterwards.
    /// This makes the same refusal available one level up, opt-in.
    Error,
}

impl MissingTranMode {
    /// The wire name — the exact token every surface accepts and reports.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            MissingTranMode::Reconcile => "reconcile",
            MissingTranMode::Error => "error",
        }
    }

    /// Every accepted token, default first. The single source for the CLI's value
    /// enum, the `.pyi` `Literal` and the TS union — a fourth mode reaching some
    /// surfaces and not others is exactly what `TypeClashMode` was hand-copied
    /// into risking, so nothing downstream may retype these.
    pub const ALL: [MissingTranMode; 2] = [MissingTranMode::Reconcile, MissingTranMode::Error];
}

impl std::str::FromStr for MissingTranMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        MissingTranMode::ALL
            .into_iter()
            .find(|m| m.as_str() == s.trim().to_ascii_lowercase())
            .ok_or_else(|| {
                let allowed: Vec<&str> = MissingTranMode::ALL.iter().map(|m| m.as_str()).collect();
                format!(
                    "unknown on_missing_tran {s:?}; expected one of {}",
                    allowed.join(", ")
                )
            })
    }
}

/// Caller-supplied metadata for the merged file's own TRAN row. The merged file
/// genuinely *is* a new transmission, so it gets a fresh TRAN describing that
/// transmission (not a copy of any input's) — see the module note on TRAN.
///
/// Re-exported from [`laterite_ags4_emit`] rather than defined here: the emit
/// path needs the same fields for the same reason, and two identical structs
/// one crate apart is a hand-copy waiting to drift. Merge's public API is
/// unchanged — `laterite_ags4_merge::TranStamp` still resolves.
pub use laterite_ags4_emit::TranStamp;

/// Merge options.
#[derive(Debug, Clone)]
pub struct MergeOpts {
    pub on_type_clash: TypeClashMode,
    pub edition: DictVersion,
    /// What the write does about findings on the merged file. `Report` (the
    /// default, #1302) writes every value as merge left it; `Strict` refuses
    /// a file with an error-severity finding; `AutoFix` also applies the
    /// validator's safe repairs, which is the one way a value changes that
    /// neither `warnings` nor `revisions` names.
    pub emit_mode: EmitMode,
    /// When `Some`, the merged output carries one synthesised TRAN row from this
    /// stamp (with input ISNOs/dates recorded in `TRAN_REM` for provenance).
    /// When `None`, TRAN is reconciled like any other group and a warning notes
    /// no merge-transmission stamp was supplied. Reconciliation keeps rows with
    /// distinct KEYs and `TRAN_ISNO` is one, so each input's transmission
    /// normally survives — leaving more TRAN rows than Rule 14 permits.
    pub tran: Option<TranStamp>,
    /// Whether that no-stamp path warns (the default) or refuses. Read ONLY when
    /// `tran` is `None`; a supplied stamp makes it irrelevant.
    pub on_missing_tran: MissingTranMode,
    /// What happens to the inputs' unioned DICT rows. `Keep` (the default)
    /// writes them as reconciled; `Prune` drops the ones restating the
    /// standard dictionary or defining something the merged file lacks —
    /// the case #1011 came from, where each delivery's exporter restated the
    /// dictionary and the union piled the restatements up. See [`DictRows`].
    pub dict_rows: DictRows,
    /// The order the merged rows are written in. `Input` (the default) is
    /// first-seen order across the inputs; `Key` sorts each group by its KEY
    /// headings (#1008), which un-interleaves the deliveries. Applied by the
    /// emit, after reconciliation, so it never changes which row wins, nor
    /// `revisions` or `warnings`. See [`RowOrder`].
    pub row_order: RowOrder,
    /// Whether ABBR codes differing only by letter case are left as written
    /// (`Keep`, the default) or settled on the edition's spelling where exactly
    /// one standard code matches (`Standard`). The `abbr_code_case` warning fires
    /// either way. See [`CodeCaseMode`].
    pub on_code_case: CodeCaseMode,
    /// Caller-named rewrites, `{heading: {from_code: to_code}}`, applied before
    /// `on_code_case` and before reconciliation. A heading no input types `PA`,
    /// or a code no input uses under it, is refused ([`MergeError::Recode`]).
    pub recode: Recode,
}

/// Re-exported from [`laterite_ags4_reference::recode`], where the rewrite
/// lives: merge and the validator's `fix` settle codes by one rule.
pub use laterite_ags4_reference::recode::{CaseSet, CodeCaseMode, Recode, Spelling};

/// Re-exported from [`laterite_ags4_emit`], where the pruning happens: merge
/// hands the option straight to the emit it ends in, so build and merge prune
/// by one rule.
pub use laterite_ags4_emit::DictRows;

/// Re-exported from [`laterite_ags4_emit`], where the sort happens: build and
/// merge order rows by one rule.
pub use laterite_ags4_emit::RowOrder;

/// Re-exported from [`laterite_ags4_emit`], the write merge ends in: the type
/// of [`MergeOpts::emit_mode`], so a caller can set it without naming the
/// emit crate, as `lat merge --mode` does (#1419).
pub use laterite_ags4_emit::EmitMode;

impl Default for MergeOpts {
    fn default() -> Self {
        MergeOpts {
            on_type_clash: TypeClashMode::Error,
            edition: DictVersion::V4_1_1,
            emit_mode: EmitMode::Report,
            tran: None,
            on_missing_tran: MissingTranMode::Reconcile,
            dict_rows: DictRows::Keep,
            row_order: RowOrder::Input,
            on_code_case: CodeCaseMode::Keep,
            recode: Recode::new(),
        }
    }
}

/// A non-fatal note about something merge resolved (recency contradiction, a
/// type promoted, coerced, widened, rounded or absorbed by `X`, a missing
/// merge-TRAN stamp).
///
/// The `Serialize` derive IS the wire shape of every `merge --json`'s
/// `warnings` array — the launcher bindings serialise this struct rather than
/// hand-mapping its fields, so the shape has one author (#542).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MergeWarning {
    pub kind: &'static str,
    pub group: Option<String>,
    pub heading: Option<String>,
    pub message: String,
    /// The case-variant set an `abbr_code_case` warning is about — every
    /// spelling with the inputs that used it, the single standard match
    /// (`suggested`, null when there is none) and the spelling the rewrite
    /// settled on (`resolved`, null when it was left as written) — so a caller
    /// can build a `recode` from it. Absent from every other kind's wire shape.
    #[serde(rename = "case", skip_serializing_if = "Option::is_none")]
    pub case: Option<CaseSet>,
}

/// A fatal merge failure.
#[derive(Debug)]
pub enum MergeError {
    /// Strict mode hit a heading two files typed differently.
    TypeConflict {
        group: String,
        heading: String,
        types: Vec<String>,
    },
    /// `promote`, `coerce` or `round` met one or more headings it will not
    /// settle. Every such column is named at once — the merge is reconciled to
    /// the end before refusing, so a caller fixes the inputs in one pass rather
    /// than one column per attempt. Nothing is written.
    TypeUnsettled {
        mode: TypeClashMode,
        columns: Vec<UnsettledColumn>,
    },
    /// Two files declare different (non-empty) UNITs for one heading. Fatal in
    /// EVERY mode, unlike [`MergeError::TypeConflict`] — see `merged_unit` for
    /// why there is no lenient path (no absorber exists, and picking one silently
    /// mislabels the other file's values).
    UnitConflict {
        group: String,
        heading: String,
        units: Vec<String>,
    },
    /// No merge-transmission stamp was supplied, the inputs carry TRAN rows of
    /// their own, and the caller asked to be refused rather than warned
    /// ([`MissingTranMode::Error`]). Raised before emit, so nothing is written.
    MissingTran,
    /// A `recode` entry the inputs cannot honour — named, never ignored.
    Recode(String),
    /// The requested code rewrite would make rows that had distinct KEYs share
    /// one, and reconciling them would silently lose a row. Raised before
    /// reconciliation, so nothing is written.
    KeyCollision {
        group: String,
        /// The KEY the rows would share.
        key: Vec<String>,
        /// Each row's KEY before the rewrite, with the input it came from.
        rows: Vec<(usize, Vec<String>)>,
    },
    /// The byte-emission stage failed.
    Emit(String),
}

/// One heading a non-default [`TypeClashMode`] declined to settle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsettledColumn {
    pub group: String,
    pub heading: String,
    /// The distinct TYPE codes the files declared, sorted.
    pub types: Vec<String>,
    /// Why this mode leaves it alone.
    pub reason: &'static str,
}

impl std::fmt::Display for MergeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MergeError::TypeConflict {
                group,
                heading,
                types,
            } => write!(
                f,
                "type conflict in {group}.{heading}: files declared {types:?}. Resolve it in the \
                 source files, or choose how merge should settle it: on_type_clash=promote keeps \
                 the column numeric when every code is nDP (max precision, values zero-padded); \
                 on_type_clash=coerce also lets a column declared X join the typed one; \
                 on_type_clash=widen always finishes (U when every code is a number type, X \
                 otherwise; no value rewritten); on_type_clash=round takes the coarsest nDP and \
                 rounds."
            ),
            MergeError::TypeUnsettled { mode, columns } => {
                let named: Vec<String> = columns
                    .iter()
                    .map(|c| {
                        format!(
                            "{}.{} (files declared {:?}: {})",
                            c.group, c.heading, c.types, c.reason
                        )
                    })
                    .collect();
                write!(
                    f,
                    "type conflict: on_type_clash={} could not settle {} column(s): {}. Nothing \
                     was written and no column was turned to text. Resolve them in the source \
                     files, or pass on_type_clash=widen, which always finishes (U when every \
                     code is a number type, X otherwise; no value rewritten).",
                    mode.as_str(),
                    columns.len(),
                    named.join("; ")
                )
            }
            MergeError::UnitConflict {
                group,
                heading,
                units,
            } => write!(
                f,
                "unit conflict in {group}.{heading}: files declared {units:?}. Merge will not \
                 convert units, and no mode can absorb this — picking one would silently mislabel \
                 the other file's values. Reconcile the UNIT row in the source files."
            ),
            MergeError::MissingTran => write!(
                f,
                "no merge TRAN stamp supplied and on_missing_tran=error: the merged file is a new \
                 transmission and needs its own TRAN row. Reconciling instead keeps each input's \
                 TRAN — TRAN_ISNO is a KEY heading, so distinct issue numbers do not collide — \
                 and more than one row fails Rule 14, which requires exactly one. Supply a \
                 transmission stamp to synthesise that single row, or pass \
                 on_missing_tran=reconcile to merge TRAN like any other group and be warned \
                 instead of refused."
            ),
            MergeError::Recode(e) => write!(f, "{e}"),
            MergeError::KeyCollision { group, key, rows } => {
                let was: Vec<String> = rows
                    .iter()
                    .map(|(i, k)| format!("{k:?} (input {i})"))
                    .collect();
                write!(
                    f,
                    "key collision in {group}: the requested code rewrite gives the rows {} \
                     the same KEY {key:?}, and merging them would lose a row. Leave that \
                     heading's codes as written (on_code_case=keep, no recode for it), or \
                     correct the rows in the source files.",
                    was.join(", ")
                )
            }
            MergeError::Emit(e) => write!(f, "emit failed: {e}"),
        }
    }
}

impl std::error::Error for MergeError {}

/// One row whose content a later file revised. Records what changed so a merge
/// is auditable — the closest we can get to per-row staleness detection, since
/// AGS4 carries no per-row timestamp (a stale row inside an overall-newer file
/// can't be auto-detected, only surfaced here for a human to review).
/// The `Serialize` derive IS the wire shape of every `merge --json`'s
/// `revisions` array (`winner_file` stays snake on the wire — a TS surface
/// that wants `winnerFile` renames at its own API boundary, not here) (#542).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RevisionNote {
    pub group: String,
    /// The KEY tuple identifying the revised row.
    pub key: Vec<String>,
    /// Heading names whose value the winning file changed (typed comparison, so a
    /// formatting-only difference is not reported).
    pub changed: Vec<String>,
    /// Argument index of the file that supplied the winning content.
    pub winner_file: usize,
}

/// The merged file plus any advisory warnings and the per-row revision report.
#[derive(Debug)]
pub struct MergeResult {
    pub bytes: Vec<u8>,
    pub warnings: Vec<MergeWarning>,
    pub revisions: Vec<RevisionNote>,
}

/// Merge `files` (in argument order — later wins a KEY conflict) into one AGS4 file.
pub fn merge_parsed(files: &[ParsedFile], opts: &MergeOpts) -> Result<MergeResult, MergeError> {
    merge_parsed_in(files, opts, &Dictionary::bundled(opts.edition))
}

/// [`merge_parsed`] against `dict` rather than the bundled edition
/// `opts.edition` names — the way a custom dictionary (a
/// [`Dictionary::layered`] overlay) reaches a merge (#1305).
///
/// `dict` is the dictionary for everything merge asks one: which rows are the
/// same row and which heading `round` may not touch (its KEYs), which group a
/// revised parent's children are, the standard ABBR spellings, and, through
/// the write, the column order, the UNIT/TYPE of a synthesised TRAN, the
/// keys `row_order` sorts by and which DICT rows `dict_rows` prunes. A UNIT or
/// TYPE every input left blank is written blank, not filled (#1316). Its
/// edition (`dict.version()`) stands in for `opts.edition`, which is not read:
/// a merge-TRAN's `TRAN_AGS` names it, as it names the edition merged against.
pub fn merge_parsed_in(
    files: &[ParsedFile],
    opts: &MergeOpts,
    dict: &Dictionary,
) -> Result<MergeResult, MergeError> {
    let dict = *dict;
    let edition = dict.version();
    let mut warnings = Vec::new();
    let mut revisions = Vec::new();

    // --- recency cross-check: warn if argument order contradicts TRAN_DATE ----
    recency_warnings(files, &mut warnings);

    // --- ABBR code case: warn always, rewrite only on request (#1010) ----------
    // Planned over the INPUTS, before any group is reconciled, so a case-only
    // difference the caller settled is gone before reconciliation compares
    // rows — it can never surface as a revision. The plan is the shared one
    // the validator's `fix` uses; merge's own policy is only what follows it:
    // a KEY collision refuses, where `fix` skips the set.
    let resolution = resolve_mapping(files, &dict, &opts.recode, opts.on_code_case)
        .map_err(|e| MergeError::Recode(e.to_string()))?;
    for set in resolution.case_sets {
        warnings.push(code_case_warning(set, opts.on_code_case));
    }
    let rewrite = plan_rewrite(files, &dict, &resolution.mapping);
    if let Some(c) = rewrite.collisions.into_iter().next() {
        return Err(MergeError::KeyCollision {
            group: c.group,
            key: c.key,
            rows: c.rows.into_iter().map(|(i, _, k)| (i, k)).collect(),
        });
    }
    // The plan arrives sorted (group, then position), so each group's share
    // is one contiguous slice, searched by position as its cells are read.
    let (cells, dropped) = (rewrite.edits, rewrite.dropped);

    // --- group processing order: PROJ, then TRAN, then the rest sorted --------
    let mut codes: BTreeSet<&str> = BTreeSet::new();
    for f in files {
        for c in f.groups.keys() {
            codes.insert(c.as_str());
        }
    }
    let mut ordered: Vec<&str> = Vec::new();
    for lead in ["PROJ", "TRAN"] {
        if codes.remove(lead) {
            ordered.push(lead);
        }
    }
    // A supplied merge-TRAN stamp always yields a TRAN group, even when no input
    // carried one — otherwise the stamp is silently dropped and emit injects its
    // own generic placeholder TRAN instead. Slot it right after PROJ (AGS order).
    if opts.tran.is_some() && !ordered.contains(&"TRAN") {
        let pos = usize::from(ordered.first() == Some(&"PROJ"));
        ordered.insert(pos, "TRAN");
    }
    ordered.extend(codes.iter().copied());

    // --- reconcile each group into a GroupInput --------------------------------
    let mut inputs: Vec<GroupInput> = Vec::with_capacity(ordered.len());
    let mut unsettled: Vec<UnsettledColumn> = Vec::new();
    let mut kept_cells = KeptCells::new();
    let mut widened_to_u = false;
    for code in ordered {
        // TRAN is special: the merged file is a NEW transmission, so synthesise
        // its TRAN rather than reconcile the inputs' (see module note). With no
        // stamp, fall through to ordinary reconciliation + a warning. "Newest wins"
        // never fires here: TRAN_ISNO is a KEY heading, distinct transmission
        // numbers do not collide, and so every input's TRAN row survives.
        if code == "TRAN" {
            match &opts.tran {
                Some(stamp) => {
                    inputs.push(synthesise_tran(files, stamp, edition));
                    continue;
                }
                // Refuse where the warning would have fired, not merely where a
                // stamp is absent: with no input TRAN either, emit injects one
                // placeholder row and the merged file satisfies Rule 14 anyway.
                // Same trigger as the warning, stricter response.
                None if opts.on_missing_tran == MissingTranMode::Error => {
                    return Err(MergeError::MissingTran);
                }
                None => warnings.push(MergeWarning {
                    kind: "tran_not_stamped",
                    group: Some("TRAN".into()),
                    heading: None,
                    message: "no merge TRAN stamp supplied; TRAN was reconciled like any \
                              other group, so each input's TRAN row survives unless another \
                              input's TRAN_ISNO collides with it — more than one surviving \
                              row fails Rule 14, which requires exactly one"
                        .into(),
                    case: None,
                }),
            }
        }
        let (input, widened) = reconcile_group(
            code,
            files,
            opts,
            &dict,
            GroupEdits::of(code, &cells, &dropped),
            &mut warnings,
            &mut revisions,
            &mut unsettled,
            &mut kept_cells,
        )?;
        widened_to_u |= widened;
        inputs.push(input);
    }

    // Refuse only now, with every group reconciled, so the one error names
    // every column the mode would not settle — not just the first it met.
    if !unsettled.is_empty() {
        return Err(MergeError::TypeUnsettled {
            mode: opts.on_type_clash,
            columns: unsettled,
        });
    }

    // A column widened to `U` uses a code no input need have declared (`2DP` +
    // `1DP` → `U`), and Rule 17 rejects a TYPE the file's `TYPE` group lacks.
    // Every other resolution lands on a code some input already declared, whose
    // row rides in with the group union. The description is the code itself,
    // as emit writes for a catalogue row it mints: there is no dictionary of
    // type descriptions to draw on. A file with no `TYPE` group at all is left
    // alone — it declares none of its types, which is not merge's to repair.
    if widened_to_u
        && let Some(g) = inputs.iter_mut().find(|g| g.code == "TYPE")
        && let Some(ti) = g.headings.iter().position(|h| h == "TYPE_TYPE")
        && !g
            .rows
            .iter()
            .any(|r| matches!(r.get(ti), Some(Cell::Text(t)) if t.trim() == "U"))
    {
        let row = g
            .headings
            .iter()
            .map(|h| match h.as_str() {
                "TYPE_TYPE" | "TYPE_DESC" => Cell::Text("U".to_string()),
                _ => Cell::Null,
            })
            .collect();
        g.rows.push(row);
    }

    // --- coarse parent-child consistency flag ---------------------------------
    // Merge reconciles each group independently, so a revised parent (e.g. a LOCA
    // whose GL changed) can leave its children (SAMP, …) referencing the old
    // assumption if they weren't re-supplied. AGS4 has no cross-group consistency
    // check and we can't invent one, but we CAN flag it: one advisory per revised
    // parent that has child groups in this merge, so a human verifies them.
    let present_codes: BTreeSet<&str> = files
        .iter()
        .flat_map(|f| f.groups.keys().map(String::as_str))
        .collect();
    let revised: BTreeSet<&str> = revisions.iter().map(|r| r.group.as_str()).collect();
    // Registry order first, as before, then the groups only a custom
    // dictionary knows; the parent each has is `dict`'s say where it has one.
    let reg = registry();
    let candidates: Vec<&str> = reg
        .iter()
        .map(|g| g.code.as_str())
        .chain(
            present_codes
                .iter()
                .copied()
                .filter(|c| reg.get(c).is_none()),
        )
        .collect();
    for parent in &revised {
        let children: Vec<String> = candidates
            .iter()
            .filter(|c| {
                present_codes.contains(**c) && parent_group_in(&dict, c).as_deref() == Some(*parent)
            })
            .map(|c| (*c).to_string())
            .collect();
        if !children.is_empty() {
            warnings.push(MergeWarning {
                kind: "parent_revised_check_children",
                group: Some(parent.to_string()),
                heading: None,
                message: format!(
                    "{parent} was revised; verify child group(s) {children:?} are still \
                     consistent (merge performs no cross-group consistency check)"
                ),
                case: None,
            });
        }
    }

    // --- emit through the byte-faithful writer --------------------------------
    let emit_opts = EmitOpts {
        mode: opts.emit_mode,
        edition,
        // Metadata synthesis inherits the default, which is now OFF (2026-07-24).
        // A merge combines files the caller already has; inventing catalogs on
        // top of that is exactly the surprise the opt-in exists to prevent.
        dict_rows: opts.dict_rows,
        row_order: opts.row_order,
        ..EmitOpts::default()
    };
    // Nothing is repaired under the default `Report`. A caller who set
    // `AutoFix` gets its repairs — but not on the cells a
    // `*_value_kept_verbatim` warning has just told them were kept.
    //
    // A UNIT or TYPE every input left blank is written blank (#1316): filled
    // from the dictionary, a TYPE judges values no input's TYPE judged, and
    // the merged file reports Rule 8 findings none of its inputs had. Only
    // the reconciled groups give blanks; a synthesised TRAN gives no UNIT or
    // TYPE at all, so it still fills.
    kept_cells.keep_blank_unit_type();
    let out = emit_ags4_keeping_in(&inputs, &emit_opts, &kept_cells, &dict)
        .map_err(|e| MergeError::Emit(e.to_string()))?;
    Ok(MergeResult {
        bytes: out.bytes,
        warnings,
        revisions,
    })
}

/// One group's share of the code rewrite: its rewritten cells and the ABBR
/// rows that collapsed into another, each sorted by position. Slices rather
/// than maps — the edits are already sorted, and a map type per key shape is
/// code the browser engine has to carry.
#[derive(Clone, Copy)]
struct GroupEdits<'a> {
    cells: &'a [CellEdit],
    dropped: &'a [RowRef],
}

impl<'a> GroupEdits<'a> {
    /// `code`'s slice of the sorted edits, or `None` when the rewrite does
    /// not touch it — the common case, which then reads cells as before.
    fn of(code: &str, cells: &'a [CellEdit], dropped: &'a [RowRef]) -> Option<Self> {
        let cells = &cells[cells.partition_point(|e| e.group.as_str() < code)..];
        let cells = &cells[..cells.partition_point(|e| e.group == code)];
        let dropped = &dropped[dropped.partition_point(|d| d.group.as_str() < code)..];
        let dropped = &dropped[..dropped.partition_point(|d| d.group == code)];
        (!cells.is_empty() || !dropped.is_empty()).then_some(GroupEdits { cells, dropped })
    }

    fn cell(self, input: usize, row: usize, col: usize) -> Option<&'a str> {
        self.cells
            .binary_search_by(|e| (e.input, e.row, e.col).cmp(&(input, row, col)))
            .ok()
            .map(|i| self.cells[i].value.as_str())
    }

    fn is_dropped(self, input: usize, row: usize) -> bool {
        self.dropped
            .binary_search_by(|d| (d.input, d.row).cmp(&(input, row)))
            .is_ok()
    }
}

/// The `abbr_code_case` warning for one case-variant set: what the inputs
/// wrote, and what (if anything) was done about it.
fn code_case_warning(set: CaseSet, mode: CodeCaseMode) -> MergeWarning {
    let spelled: Vec<String> = set
        .spellings
        .iter()
        .map(|s| {
            let ins: Vec<String> = s.inputs.iter().map(ToString::to_string).collect();
            let noun = if s.inputs.len() == 1 {
                "input"
            } else {
                "inputs"
            };
            format!("{:?} ({noun} {})", s.code, ins.join(", "))
        })
        .collect();
    let outcome = match (&set.resolved, &set.suggested) {
        (Some(r), _) => format!("rewritten to {r:?}"),
        (None, Some(s)) if mode == CodeCaseMode::Keep => format!(
            "kept as written; the standard spelling is {s:?}, which on_code_case=standard \
             would apply"
        ),
        (None, Some(s)) => format!("left as written; the standard spelling is {s:?}"),
        (None, None) => "left as written: no single standard code matches them, so name the \
                         spelling with recode"
            .to_string(),
    };
    MergeWarning {
        kind: "abbr_code_case",
        group: Some("ABBR".into()),
        heading: Some(set.heading.clone()),
        message: format!(
            "ABBR codes under {} differ only by letter case: {}; {outcome}",
            set.heading,
            spelled.join(", ")
        ),
        case: Some(set),
    }
}

/// The `(heading -> column index)` map for a parsed group, for cell lookup.
fn heading_index(headings: &[String]) -> HashMap<&str, usize> {
    headings
        .iter()
        .enumerate()
        .map(|(i, h)| (h.as_str(), i))
        .collect()
}

/// A cell of a parsed group's row by heading name; `None` if the group doesn't
/// carry that heading, `Some("")` for a short/ragged row (carried-but-empty).
fn cell<'a>(
    idx: &HashMap<&str, usize>,
    g: &'a ParsedGroup,
    row: &laterite_ags4_parse::DataRow,
    h: &str,
) -> Option<&'a str> {
    idx.get(h).map(|&i| g.value_at(row, i).unwrap_or(""))
}

/// [`cell`], seen through the code rewrite: a rewritten cell reads its new
/// value, so reconciliation never sees the spelling the caller settled.
#[allow(clippy::too_many_arguments)]
fn cell_edited<'a>(
    idx: &HashMap<&str, usize>,
    g: &'a ParsedGroup,
    edits: Option<GroupEdits<'a>>,
    fi: usize,
    ri: usize,
    row: &laterite_ags4_parse::DataRow,
    h: &str,
) -> Option<&'a str> {
    let ci = *idx.get(h)?;
    if let Some(v) = edits.and_then(|e| e.cell(fi, ri, ci)) {
        return Some(v);
    }
    Some(g.value_at(row, ci).unwrap_or(""))
}

/// Warn when a file later in argument order carries an earlier `TRAN_DATE` than
/// one before it — argument order still wins, this is advisory only.
fn recency_warnings(files: &[ParsedFile], warnings: &mut Vec<MergeWarning>) {
    let mut running_max: Option<(usize, String)> = None; // (file index, normalised date)
    for (i, f) in files.iter().enumerate() {
        let Some(date) = tran_field(f, "TRAN_DATE") else {
            continue;
        };
        // parse_value normalises DT to a zero-padded "%Y-%m-%d %H:%M:%S", so
        // lexical order == chronological order. TRAN_DATE's declared unit is
        // yyyy-mm-dd, so compare the DATE portion only — a same-day AM/PM re-issue
        // (a producer who informally wrote a full timestamp) must not false-warn.
        let day = match parse_value(Some(&date), "DT") {
            Value::String(s) => s.get(..10).map(str::to_string).unwrap_or(s),
            _ => continue, // unparseable date → can't cross-check this file
        };
        match &running_max {
            Some((prev_i, prev)) if day < *prev => {
                warnings.push(MergeWarning {
                    kind: "recency_contradiction",
                    group: Some("TRAN".into()),
                    heading: Some("TRAN_DATE".into()),
                    message: format!(
                        "file[{i}] is later in argument order but its TRAN_DATE ({date}) \
                         predates file[{prev_i}]'s ({prev}); argument order still wins"
                    ),
                    case: None,
                });
            }
            _ => {}
        }
        if running_max.as_ref().is_none_or(|(_, d)| day > *d) {
            running_max = Some((i, day));
        }
    }
}

/// Read a single-value field from a file's (single-row) TRAN group.
fn tran_field(f: &ParsedFile, heading: &str) -> Option<String> {
    let g = f.groups.get("TRAN")?;
    let idx = heading_index(&g.headings);
    let row = g.rows.first()?;
    cell(&idx, g, row, heading).map(str::to_string)
}

/// The merged UNIT for a heading. **A genuine disagreement is fatal in EVERY
/// mode — there is no lenient path.**
///
/// This is the one place merge is *less* forgiving than for TYPE, and the
/// asymmetry is the whole point: **TYPE has a universal absorber, UNIT has
/// none.** Two files that type a column differently can always fall back to `X`,
/// which holds any bytes losslessly. There is no supertype of metres and
/// millimetres. And merge must never *convert* — AGS units are free text, not a
/// unit system.
///
/// So the only choices for a unit clash are (a) pick one and silently mislabel
/// the other file's values, or (b) refuse. Merge used to do (a) — "first
/// non-empty wins" — which is **undetectable data corruption**: given `LOCA_GL`
/// in `m` (`10.00`) and in `mm` (`10500.00`), both values are valid `2DP`
/// numbers under the surviving `m` label, so *nothing downstream can catch it*
/// and the borehole's level silently becomes 10,500 metres. A `DT` clash
/// (`yyyy-mm-dd` vs `dd/mm/yyyy`, whose format lives in the UNIT row) at least
/// trips Rule 8 on the merged file; the numeric case trips nothing, ever. Hence
/// (b), in every mode. (laterite#501.)
///
/// **Blank is not a disagreement.** An empty UNIT means "unspecified", so
/// blank-vs-`m` resolves to `m` (and all-blank resolves to empty, which is
/// written blank, #1316). Only two *different non-empty* units conflict.
fn merged_unit(code: &str, heading: &str, declared: &[String]) -> Result<String, MergeError> {
    let distinct: BTreeSet<&str> = declared
        .iter()
        .map(String::as_str)
        .filter(|u| !u.is_empty())
        .collect();
    match distinct.len() {
        0 => Ok(String::new()),
        1 => Ok(distinct.iter().next().unwrap().to_string()),
        _ => Err(MergeError::UnitConflict {
            group: code.to_string(),
            heading: heading.to_string(),
            units: distinct
                .iter()
                .map(std::string::ToString::to_string)
                .collect(),
        }),
    }
}

/// What reconciliation does to the cells of one column once its TYPE is settled.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CellRule {
    /// The producers' bytes are emitted untouched — every column with no clash,
    /// and every widened one.
    Verbatim,
    /// Every non-blank cell is zero-padded to exactly `places` decimal places.
    /// `coerced` records that an `X` column joined, which decides only the kind
    /// of the kept-verbatim warning.
    Pad { places: usize, coerced: bool },
    /// Coerced to `U`: no cell is rewritten (`U` holds any finite number as
    /// written), but values that are not finite numbers are counted and warned.
    Finite,
    /// Cells from files that declared a finer precision are rounded to `places`.
    Round { places: usize },
}

impl CellRule {
    /// Whether the merged column is a number whatever each file declared — so
    /// a revision is judged on the number, not across a `2DP`/`X` type boundary.
    fn numeric(self) -> bool {
        !matches!(self, CellRule::Verbatim)
    }
}

/// How one heading's TYPE was resolved across the files that declare it.
struct TypeResolution {
    /// The TYPE the merged file declares for this column.
    ty: String,
    rule: CellRule,
    /// `widen` joined number types as `U`: the one resolution whose code no
    /// input need have declared, so the merged `TYPE` group may lack its row.
    widened_to_u: bool,
}

/// Where a declared TYPE code sits on the ladder's three levels.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    /// `nDP` — the one family with a lossless join (pad) and a lossy one (round).
    Dp(usize),
    /// `nSF` / `nSCI` — numbers, but their digit count is a claim about measured
    /// precision, so they are never padded or rounded.
    Fixed,
    /// `U` — any finite number.
    U,
    /// `X` — anything.
    X,
    /// Everything else (`DT`, `ID`, `PA`, `YN`, `T`, `DMS`, `MC`, `XN`, `RL`, an
    /// unknown code, …). Not a number type: Rule 8 does not hold `XN` or `MC`
    /// values to a numeric form, so a clash involving one can only widen to `X`.
    Other,
}

fn level(code: &str) -> Level {
    let t = code.trim().to_ascii_uppercase();
    if let Some(n) = decimal_places(&t) {
        return Level::Dp(n);
    }
    let counted = |suffix: &str| {
        t.strip_suffix(suffix)
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    match t.as_str() {
        "U" => Level::U,
        "X" => Level::X,
        _ if counted("SCI") || counted("SF") => Level::Fixed,
        _ => Level::Other,
    }
}

/// Resolve the merged TYPE for one heading — the single decision point for
/// [`TypeClashMode`] (#1276).
///
/// Agreement (0 or 1 distinct declared code) is not a clash and never rewrites
/// anything. On a genuine disagreement:
///
/// | Clash | `error` | `promote` | `coerce` | `widen` | `round` |
/// | --- | --- | --- | --- | --- | --- |
/// | `2DP` + `1DP` | stops | `2DP`, padded | `2DP`, padded | `U` | `1DP`, rounded |
/// | `2DP` + `3SF` / `2SCI` | stops | stops | stops | `U` | stops |
/// | `2DP` + `U` | stops | stops | stops | `U` | stops |
/// | `2DP` + `X` | stops | stops | `2DP`, padded | `X` | stops |
/// | `U` + `X` | stops | stops | `U` | `X` | stops |
/// | a number type + a non-number type | stops | stops | stops | `X` | stops |
///
/// `error` stops at once with [`MergeError::TypeConflict`]. The other three
/// that can stop push onto `unsettled` and carry on, so the caller's one error
/// names every such column; the placeholder resolution they return is never
/// emitted.
///
/// - **Promote** is `max(n)DP`, never `min`: the only direction that cannot
///   round a value away, which also makes it independent of argument order.
///   `nSF`/`nSCI` are excluded because padding one would *overstate measured
///   precision* (`3SF` → `5SF` asserts two digits the instrument never resolved).
/// - **Coerce** treats `X` as "the producer did not say", so the target is what
///   promote gives the typed files. With `nSF`/`nSCI` as the typed side it
///   stops: an `X` value cannot be re-rendered to a significant-figure form
///   without inventing precision.
/// - **Widen** goes to `U` when every code is a number type and to `X`
///   otherwise, and warns under a kind that says which.
/// - **Round** is `min(n)DP`, refused on a KEY heading.
///
/// Every resolution except widen-to-`U` lands on a code an input already
/// declared, so its row in the file's `TYPE` group arrives with the group
/// union; `merge_parsed` adds the `U` row for the one that may not.
fn merged_type(
    code: &str,
    heading: &str,
    declared: &[String],
    opts: &MergeOpts,
    dict: &Dictionary,
    warnings: &mut Vec<MergeWarning>,
    unsettled: &mut Vec<UnsettledColumn>,
) -> Result<TypeResolution, MergeError> {
    let plain = |ty: String| TypeResolution {
        ty,
        rule: CellRule::Verbatim,
        widened_to_u: false,
    };

    let distinct: BTreeSet<&str> = declared
        .iter()
        .map(String::as_str)
        .filter(|t| !t.is_empty())
        .collect();
    if distinct.len() < 2 {
        // No declared type anywhere → written blank (#1316); one → it wins.
        return Ok(plain(distinct.first().copied().unwrap_or("").to_string()));
    }

    // A genuine disagreement.
    let types = || -> Vec<String> {
        distinct
            .iter()
            .map(std::string::ToString::to_string)
            .collect()
    };
    let mode = opts.on_type_clash;
    if mode == TypeClashMode::Error {
        return Err(MergeError::TypeConflict {
            group: code.to_string(),
            heading: heading.to_string(),
            types: types(),
        });
    }
    let mut warn = |kind: &'static str, message: String| {
        warnings.push(MergeWarning {
            kind,
            group: Some(code.to_string()),
            heading: Some(heading.to_string()),
            message,
            case: None,
        });
    };
    let mut stop = |reason: &'static str| {
        unsettled.push(UnsettledColumn {
            group: code.to_string(),
            heading: heading.to_string(),
            types: types(),
            reason,
        });
        // Never emitted: `merge_parsed` refuses once every group is walked.
        Ok(plain(String::new()))
    };

    let levels: Vec<Level> = distinct.iter().map(|t| level(t)).collect();
    // `Some(places)` iff every code in `ls` is nDP.
    let all_dp = |ls: &[Level]| -> Option<Vec<usize>> {
        ls.iter()
            .map(|l| match l {
                Level::Dp(n) => Some(*n),
                _ => None,
            })
            .collect()
    };

    match mode {
        TypeClashMode::Error => unreachable!("returned above"),
        TypeClashMode::Promote | TypeClashMode::Coerce => {
            let typed: Vec<Level> = levels.iter().copied().filter(|l| *l != Level::X).collect();
            let has_x = typed.len() < levels.len();
            if has_x && mode == TypeClashMode::Promote {
                return stop(
                    "promote joins only nDP types; a column declared X needs coerce or widen",
                );
            }
            // `typed` is empty only when the codes differ in spelling alone
            // (`X` and `x`), which leaves no typed column to join.
            if let Some(n) = all_dp(&typed).and_then(|places| places.into_iter().max()) {
                let ty = format!("{n}DP");
                if has_x {
                    warn(
                        "type_coerced",
                        format!(
                            "files disagree on TYPE {distinct:?} for {code}.{heading}; coerced to \
                             {ty}: the column declared X joins the typed one, and values are \
                             zero-padded to {n} decimal places, never rounded"
                        ),
                    );
                } else {
                    warn(
                        "type_promoted",
                        format!(
                            "files disagree on TYPE {distinct:?} for {code}.{heading}; promoted to {ty} (the greatest \
                             precision declared) and zero-padded the lower-precision values — no \
                             digit is changed, but the merged file asserts {n} decimal places"
                        ),
                    );
                }
                return Ok(TypeResolution {
                    ty,
                    rule: CellRule::Pad {
                        places: n,
                        coerced: has_x,
                    },
                    widened_to_u: false,
                });
            }
            if has_x && typed == [Level::U] {
                warn(
                    "type_coerced",
                    format!(
                        "files disagree on TYPE {distinct:?} for {code}.{heading}; coerced to U: \
                         the column declared X joins the typed one, and no value is rewritten"
                    ),
                );
                return Ok(TypeResolution {
                    ty: "U".to_string(),
                    rule: CellRule::Finite,
                    widened_to_u: false,
                });
            }
            stop(if mode == TypeClashMode::Promote {
                "promote joins only nDP types"
            } else {
                "coerce joins X only to nDP types or to U, and typed files only when all are nDP"
            })
        }
        TypeClashMode::Round => {
            let Some(places) = all_dp(&levels) else {
                return stop("round applies only when every type is nDP");
            };
            // A rounded KEY is a different row identity: two rows the inputs
            // kept apart could collide, and a child's reference to its parent
            // would stop matching. Same definition of KEY reconciliation uses;
            // a group no dictionary keys has no KEY to protect.
            if key_heading_names_in(dict, code)
                .iter()
                .any(|k| k == heading)
            {
                return stop("round never rewrites a KEY heading, whose value identifies the row");
            }
            let n = places.into_iter().min().expect("2+ distinct codes");
            // The count is only known once the cells are walked, so the one
            // warning for this heading is raised there (`reconcile_rows`).
            Ok(TypeResolution {
                ty: format!("{n}DP"),
                rule: CellRule::Round { places: n },
                widened_to_u: false,
            })
        }
        TypeClashMode::Widen => {
            if levels
                .iter()
                .all(|l| matches!(l, Level::Dp(_) | Level::Fixed | Level::U))
            {
                // Its own kind: `type_widened` has always meant "now X", and a
                // caller filtering on it to find columns that stopped being
                // numbers must not start catching ones that did not.
                warn(
                    "type_widened_to_u",
                    format!(
                        "files disagree on TYPE {distinct:?} for {code}.{heading}; every one is a \
                         number type, so widened to U (any number) — no value is rewritten"
                    ),
                );
                return Ok(TypeResolution {
                    widened_to_u: true,
                    ..plain("U".to_string())
                });
            }
            let non_x: Vec<&str> = distinct.iter().copied().filter(|t| *t != "X").collect();
            if let [typed] = non_x[..] {
                // Its own kind, not `type_widened`: merge made no choice here (once
                // one file says `X` a widen can only reach `X`), but the file that
                // declared `typed` still stops reading as that type. The message
                // names the column because the CLI prints only the message.
                warn(
                    "type_absorbed_by_x",
                    format!(
                        "files disagree on TYPE {distinct:?} for {code}.{heading}; X absorbs \
                         {typed}, so the merged column is X (values kept as raw text) and no \
                         longer reads as {typed}"
                    ),
                );
            } else {
                warn(
                    "type_widened",
                    format!(
                        "files disagree on TYPE {distinct:?} for {code}.{heading}; widened to X \
                         (values kept as raw text)"
                    ),
                );
            }
            Ok(plain("X".to_string()))
        }
    }
}

/// Round a decimal to exactly `n` places, **half away from zero**, on its text.
/// Returns the rounded text and whether a non-zero digit was dropped; `None` for
/// anything outside the `-?\d+(\.\d*)?` grammar (kept verbatim by the caller).
///
/// String arithmetic, never `f64`: `2.675` is not representable and a float
/// rounds it to `2.67`, and past 2^53 a float cannot hold the digits at all.
/// A value with fewer than `n` places is zero-padded, like `pad_decimals`.
fn round_decimals(raw: &str, n: usize) -> Option<(String, bool)> {
    let s = raw.trim();
    let body = s.strip_prefix('-').unwrap_or(s);
    let (int_part, frac) = body.split_once('.').unwrap_or((body, ""));
    if int_part.is_empty()
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (kept, dropped) = frac.split_at(n.min(frac.len()));
    // int digits + kept fraction digits, as one number to carry through.
    let mut digits: Vec<u8> = int_part.bytes().chain(kept.bytes()).collect();
    digits.resize(int_part.len() + n, b'0');
    if dropped.bytes().next().is_some_and(|d| d >= b'5') {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }
            i -= 1;
            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let lost = dropped.bytes().any(|d| d != b'0');
    let split = digits.len() - n;
    let text = String::from_utf8(digits).expect("ASCII digits");
    let (i, f) = text.split_at(split);
    // `-0.04` rounds to zero, and zero carries no sign.
    let sign = if s.starts_with('-') && text.bytes().any(|d| d != b'0') {
        "-"
    } else {
        ""
    };
    Some(if n == 0 {
        (format!("{sign}{i}"), lost)
    } else {
        (format!("{sign}{i}.{f}"), lost)
    })
}

/// Reconcile one group across all files into a single emit-ready `GroupInput`,
/// appending any per-row revisions to `revisions` and every cell a rewrite
/// could not apply to — and so kept as written — to `kept_cells`. The `bool`
/// says whether any of its columns was widened to `U` (`TypeResolution::widened_to_u`).
#[allow(clippy::too_many_arguments)]
fn reconcile_group(
    code: &str,
    files: &[ParsedFile],
    opts: &MergeOpts,
    dict: &Dictionary,
    edits: Option<GroupEdits<'_>>,
    warnings: &mut Vec<MergeWarning>,
    revisions: &mut Vec<RevisionNote>,
    unsettled: &mut Vec<UnsettledColumn>,
    kept_cells: &mut KeptCells,
) -> Result<(GroupInput, bool), MergeError> {
    // The files that carry this group, paired with their argument index.
    let present: Vec<(usize, &ParsedGroup)> = files
        .iter()
        .enumerate()
        .filter_map(|(i, f)| f.groups.get(code).map(|g| (i, g)))
        .collect();

    // Union headings: first file's order, then any new heading appended in
    // first-seen order (a later file only ever widens the schema).
    let mut union_h: Vec<String> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for (_, g) in &present {
        for h in &g.headings {
            if seen.insert(h.as_str()) {
                union_h.push(h.clone());
            }
        }
    }
    let union_idx: HashMap<&str, usize> = union_h
        .iter()
        .enumerate()
        .map(|(i, h)| (h.as_str(), i))
        .collect();

    // Merged UNIT (must agree — see `merged_unit`) and TYPE (agree, else the
    // caller's rung of the ladder — see `merged_type`, which also hands back what
    // to do with the column's cells).
    let mut units: Vec<String> = vec![String::new(); union_h.len()];
    let mut types: Vec<String> = vec![String::new(); union_h.len()];
    let mut rules: Vec<CellRule> = vec![CellRule::Verbatim; union_h.len()];
    let mut widened_to_u = false;
    for (ui, h) in union_h.iter().enumerate() {
        let mut declared_types: Vec<String> = Vec::new();
        let mut declared_units: Vec<String> = Vec::new();
        for (_, g) in &present {
            let hidx = heading_index(&g.headings);
            if let Some(&ci) = hidx.get(h.as_str()) {
                if let Some(u) = g.units.get(ci) {
                    declared_units.push(u.clone());
                }
                if let Some(t) = g.types.get(ci) {
                    declared_types.push(t.clone());
                }
            }
        }
        units[ui] = merged_unit(code, h, &declared_units)?;
        let resolved = merged_type(code, h, &declared_types, opts, dict, warnings, unsettled)?;
        types[ui] = resolved.ty;
        rules[ui] = resolved.rule;
        widened_to_u |= resolved.widened_to_u;
    }

    // Row identity: the ONE shared definition (`key_heading_names_in`), filtered to
    // the KEY headings present in this group's union schema (a child that doesn't
    // carry an ancestor KEY — e.g. LOCA without PROJ_ID — keys on what it has).
    // This is the same source `laterite-ags4-diff` consumes; merge never
    // re-derives it. A registered group with no KEY present, or a custom /
    // passthrough group, has no spec identity → it dedups only rows identical
    // across the WHOLE union schema (safe: never merges distinct rows, never loses
    // data; exact cross-delivery re-sends collapse, everything else is kept).
    // `dict` is the say a custom dictionary has, so a user-defined group it
    // keys is merged on its KEYs (#1305).
    let named = key_heading_names_in(dict, code);
    let ks: Vec<&str> = named
        .iter()
        .map(String::as_str)
        .filter(|k| union_idx.contains_key(k))
        .collect();
    let (id_headings, keyed): (Vec<&str>, bool) = if ks.is_empty() {
        (union_h.iter().map(String::as_str).collect(), false)
    } else {
        (ks, true)
    };
    // A KEY is matched by value where every input that carries it declares
    // a number type (#1317), so `1.5` under `1DP` and `1.50` under `2DP` are
    // one record, as the non-KEY cells already compare. The types are the
    // ones `row_order = key` sorts as numbers, by its exact comparison, so
    // the sort never ties two rows merge kept apart. One input typing it
    // otherwise, or leaving it blank, keeps the column exact text: that
    // producer did not say its KEYs are numbers.
    let by_value: Vec<bool> = id_headings
        .iter()
        .map(|h| {
            keyed
                && present.iter().all(|(_, g)| {
                    g.headings
                        .iter()
                        .position(|x| x == h)
                        .is_none_or(|ci| g.types.get(ci).is_some_and(|t| is_numeric_key_type(t)))
                })
        })
        .collect();

    let rows = reconcile_rows(
        code,
        &present,
        &union_h,
        &union_idx,
        &id_headings,
        &by_value,
        keyed,
        &rules,
        edits,
        warnings,
        revisions,
        kept_cells,
    );

    Ok((
        GroupInput {
            code: code.to_string(),
            headings: union_h,
            units: Some(units),
            types: Some(types),
            rows,
        },
        widened_to_u,
    ))
}

/// A resolved cell: its raw value plus the AGS type the winning file declared for
/// it, kept so a later overwrite is compared TYPED (via `parse_value`), not by raw
/// bytes — so `"1.0"` → `"1.00"` is a byte-level win but not a reported revision.
#[derive(Clone)]
struct MCell {
    value: String,
    ty: String,
}

/// One part of a row's identity: a KEY matched by value carries its exact
/// number (`numeric_key_value`); everything else, including a value in such
/// a column that is not a number, carries its text.
#[derive(Clone, PartialEq, Eq, Hash)]
enum KeyPart {
    Number(String),
    Text(String),
}

/// Fold rows by their identity tuple, later file wins a conflicting cell,
/// union-not-intersection (an id-tuple only an earlier file carried survives).
/// For keyed groups, records TYPED revisions and warns on within-file duplicate
/// KEYs; for unkeyed groups (`keyed == false`), `id_headings` is the whole union,
/// so only exact-identical rows collapse and no revision/dup semantics apply.
/// A KEY flagged in `by_value` is matched on its number (#1317); its cell
/// then takes the later file's form like any other cell, and never counts as
/// a revision, since the match has already said the two are one value.
#[allow(clippy::too_many_arguments)]
fn reconcile_rows(
    code: &str,
    present: &[(usize, &ParsedGroup)],
    union_h: &[String],
    union_idx: &HashMap<&str, usize>,
    id_headings: &[&str],
    by_value: &[bool],
    keyed: bool,
    rules: &[CellRule],
    edits: Option<GroupEdits<'_>>,
    warnings: &mut Vec<MergeWarning>,
    revisions: &mut Vec<RevisionNote>,
    kept_cells: &mut KeptCells,
) -> Vec<Vec<Cell>> {
    let mut order: Vec<Vec<Option<MCell>>> = Vec::new();
    let mut created_by: Vec<usize> = Vec::new();
    let mut pos: HashMap<Vec<KeyPart>, usize> = HashMap::new();
    let no_identity = id_headings.is_empty();
    let mut dup_warned = false;
    let mut matched_by_value: Vec<bool> = vec![false; union_h.len()];
    for (h, &v) in id_headings.iter().zip(by_value) {
        if let Some(&ui) = union_idx.get(h) {
            matched_by_value[ui] = v;
        }
    }

    for (fi, g) in present {
        let idx = heading_index(&g.headings);
        let type_of = |h: &str| -> String {
            idx.get(h)
                .and_then(|&ci| g.types.get(ci))
                .cloned()
                .unwrap_or_default()
        };
        let mut seen_this_file: std::collections::HashSet<Vec<KeyPart>> =
            std::collections::HashSet::new();

        for (ri, row) in g.rows.iter().enumerate() {
            // An ABBR row the rewrite collapsed into another is not carried.
            if edits.is_some_and(|e| e.is_dropped(*fi, ri)) {
                continue;
            }
            let at = |h: &str| cell_edited(&idx, g, edits, *fi, ri, row, h);
            let row_key = || -> Vec<String> {
                id_headings
                    .iter()
                    .map(|k| at(k).unwrap_or("").to_string())
                    .collect()
            };
            let identity = || -> Vec<KeyPart> {
                id_headings
                    .iter()
                    .zip(by_value)
                    .map(|(k, &num)| {
                        let v = at(k).unwrap_or("");
                        match num.then(|| numeric_key_value(v)).flatten() {
                            Some(n) => KeyPart::Number(n),
                            None => KeyPart::Text(v.to_string()),
                        }
                    })
                    .collect()
            };

            // Locate (or create) this row's slot.
            let (slot, from_earlier_file) = if no_identity {
                order.push(vec![None; union_h.len()]);
                created_by.push(*fi);
                (order.len() - 1, false)
            } else {
                let key = identity();
                if keyed && !seen_this_file.insert(key.clone()) && !dup_warned {
                    warnings.push(MergeWarning {
                        kind: "duplicate_key_in_file",
                        group: Some(code.to_string()),
                        heading: None,
                        message: format!(
                            "file[{fi}] has more than one {code} row with the same KEY \
                             {:?} (a data-quality error); later wins, but review the source",
                            row_key()
                        ),
                        case: None,
                    });
                    dup_warned = true;
                }
                if let Some(&p) = pos.get(&key) {
                    (p, created_by[p] != *fi)
                } else {
                    order.push(vec![None; union_h.len()]);
                    created_by.push(*fi);
                    let p = order.len() - 1;
                    pos.insert(key, p);
                    (p, false)
                }
            };

            // Overwrite every cell THIS file carries (later wins); leave the rest.
            let mut changed: Vec<String> = Vec::new();
            for h in &g.headings {
                let (Some(&ui), Some(v)) = (union_idx.get(h.as_str()), at(h)) else {
                    continue;
                };
                let nt = type_of(h);
                // A revision = a cell an EARLIER file set whose RAW value changed
                // AND the change isn't formatting-only. Identical raw bytes are
                // never a revision, even when the column's TYPE widened around them
                // (e.g. 2DP→X) — the type change would otherwise make equal bytes
                // compare unequal across the type boundary.
                if keyed
                    && from_earlier_file
                    && !matched_by_value[ui]
                    && let Some(old) = &order[slot][ui]
                    && old.value != v
                    && value_changed(old, v, &nt, rules[ui])
                {
                    changed.push(h.clone());
                }
                order[slot][ui] = Some(MCell {
                    value: v.to_string(),
                    ty: nt,
                });
            }
            if from_earlier_file && !changed.is_empty() {
                revisions.push(RevisionNote {
                    group: code.to_string(),
                    key: row_key(),
                    changed,
                    winner_file: *fi,
                });
            }
        }
    }

    // `Option<MCell>` cells → emit `Cell`s. A not-carried cell is Null (→ blank);
    // a carried cell is the producer's raw text, verbatim.
    //
    // The exception is a column whose clash was settled by rewriting — the one
    // place reconciliation itself rewrites data (a requested code rewrite was
    // applied before it, as the cells were read):
    //
    // - PROMOTED or COERCED (`Pad`): each non-blank cell is zero-padded to n
    //   decimal places so it satisfies Rule 8 under the merged TYPE.
    //   `pad_decimals` is string-only and refuses any pad it can't do
    //   losslessly, so a value it turns down is kept byte-for-byte, never rounded.
    // - ROUNDED (`Round`): a cell from a file that declared a finer precision is
    //   rounded to n places. A cell from a file already at n is left alone even
    //   if it is invalid there — that file did not clash with the target.
    // - COERCED TO `U` (`Finite`): nothing is rewritten; only counted.
    //
    // Every cell counted in `kept` is also named in `kept_cells`, so an emit
    // the caller set to repair still leaves it alone: the warning below says
    // the value was kept, and a repair applied afterwards would make that
    // false (#1278).
    let mut kept: Vec<usize> = vec![0; union_h.len()];
    let mut lost_digits: Vec<usize> = vec![0; union_h.len()];
    let rows: Vec<Vec<Cell>> = order
        .into_iter()
        .map(|cells| {
            cells
                .into_iter()
                .enumerate()
                .map(|(ui, c)| {
                    let Some(m) = c else { return Cell::Null };
                    // Blank means "no opinion", not zero — never pad it into one.
                    if m.value.trim().is_empty() {
                        return Cell::Text(m.value);
                    }
                    match rules[ui] {
                        CellRule::Verbatim => Cell::Text(m.value),
                        CellRule::Pad { places, .. } => {
                            if let Some(padded) = pad_decimals(&m.value, places) {
                                Cell::Text(padded)
                            } else {
                                kept[ui] += 1;
                                kept_cells.insert(code, &union_h[ui], &m.value);
                                Cell::Text(m.value)
                            }
                        }
                        CellRule::Finite => {
                            // Rule 8's own test for `U`: `f64`'s parser also reads
                            // `nan` and `inf`, which no field can hold.
                            if !m.value.trim().parse::<f64>().is_ok_and(f64::is_finite) {
                                kept[ui] += 1;
                                kept_cells.insert(code, &union_h[ui], &m.value);
                            }
                            Cell::Text(m.value)
                        }
                        CellRule::Round { places } => {
                            if decimal_places(&m.ty) == Some(places) {
                                Cell::Text(m.value)
                            } else if let Some((rounded, lost)) = round_decimals(&m.value, places) {
                                lost_digits[ui] += usize::from(lost);
                                Cell::Text(rounded)
                            } else {
                                kept[ui] += 1;
                                kept_cells.insert(code, &union_h[ui], &m.value);
                                Cell::Text(m.value)
                            }
                        }
                    }
                })
                .collect()
        })
        .collect();

    for (ui, rule) in rules.iter().enumerate() {
        let (count, h) = (kept[ui], &union_h[ui]);
        let mut warn = |kind: &'static str, message: String| {
            warnings.push(MergeWarning {
                kind,
                group: Some(code.to_string()),
                heading: Some(h.clone()),
                message,
                case: None,
            });
        };
        match *rule {
            // A cell that refused the pad carried either non-numeric text or MORE
            // decimal places than the promoted type — and since the promoted type is
            // the greatest precision any file declared, that cell already violated its
            // OWN declared TYPE upstream. Merge keeps it verbatim (rounding it would be
            // the data loss promote exists to avoid) and says so, rather than letting it
            // surface as a bare Rule 8 error on the merged file with no explanation of
            // where it came from.
            CellRule::Pad {
                places,
                coerced: false,
            } if count > 0 => warn(
                "promote_value_kept_verbatim",
                format!(
                    "{count} value(s) in {code}.{h} could not be zero-padded to the promoted TYPE \
                     {places}DP and were \
                     kept byte-for-byte (merge never rounds). They were already invalid for the \
                     TYPE their own file declared, and will trip Rule 8 on the merged file — fix \
                     them at source"
                ),
            ),
            // Under coerce the same refusal is expected rather than a fault at
            // source: a column declared `X` may hold real text, or a number with
            // more places than the typed files use, and neither broke any rule
            // where it was written. The message says what the pad takes rather
            // than what the value is: `+1`, `.5` and `1e3` are numbers with few
            // enough places, and are kept all the same.
            CellRule::Pad {
                places,
                coerced: true,
            } if count > 0 => warn(
                "coerce_value_kept_verbatim",
                format!(
                    "{count} value(s) in {code}.{h} were kept as written under the coerced TYPE \
                     {places}DP. merge zero-pads a value written as plain digits, with an \
                     optional minus sign and up to {places} decimal places, and never rounds. \
                     Anything else is kept: text, more decimal places, or a number written \
                     another way, such as +1, .5 or 1e3. Rule 8 reports them on the merged file"
                ),
            ),
            CellRule::Finite if count > 0 => warn(
                "coerce_value_kept_verbatim",
                format!(
                    "{count} value(s) in {code}.{h} are not finite numbers and were kept \
                     byte-for-byte under the coerced TYPE U. Rule 8 reports them on the merged \
                     file"
                ),
            ),
            CellRule::Verbatim | CellRule::Pad { .. } | CellRule::Finite => {}
            // Always raised, count of zero included: it is this heading's one
            // type warning, and "rounded, nothing lost" is still a settled clash.
            CellRule::Round { places } => {
                warn(
                    "type_rounded",
                    format!(
                        "files disagree on TYPE for {code}.{h}; rounded to {places}DP (the \
                         coarsest precision declared), half away from zero. {} value(s) lost a \
                         non-zero digit (a value that only dropped trailing zeros is not counted)",
                        lost_digits[ui]
                    ),
                );
                if count > 0 {
                    warn(
                        "round_value_kept_verbatim",
                        format!(
                            "{count} value(s) in {code}.{h} could not be rounded to {places}DP \
                             and were kept as written. merge rounds a value written as plain \
                             digits, with an optional minus sign and decimal places. Anything \
                             else is kept: text, or a number written another way, such as +1, .5 \
                             or 1e3. Rule 8 reports them on the merged file"
                        ),
                    );
                }
            }
        }
    }
    rows
}

/// Whether a later file's cell is a different VALUE from the one it replaces.
///
/// Compared typed, each side under the TYPE its own file declared — so
/// `"1.0"` → `"1.00"` is not a revision. Where the merged column is a number
/// whatever each file called it, the two sides are compared as numbers instead:
/// under coerce `8.50` (`2DP`) and `8.5` (`X`) are one value, and under round
/// two values that land on the same rounded text are one value, because the
/// merged file cannot tell them apart. Anything that is not a number on either
/// side falls back to the per-file comparison.
fn value_changed(old: &MCell, new: &str, new_ty: &str, rule: CellRule) -> bool {
    if let CellRule::Round { places } = rule
        && let (Some(a), Some(b)) = (
            round_decimals(&old.value, places),
            round_decimals(new, places),
        )
    {
        return a.0 != b.0;
    }
    if rule.numeric() {
        // Any decimal-class code: `parse_value` reads the number, not the
        // precision, so this is the one canonical cast applied to both sides.
        let (a, b) = (
            parse_value(Some(&old.value), "1DP"),
            parse_value(Some(new), "1DP"),
        );
        if !a.is_null() && !b.is_null() {
            return a != b;
        }
    }
    parse_value(Some(&old.value), &old.ty) != parse_value(Some(new), new_ty)
}

/// Build the merged file's own single-row TRAN from the caller's stamp, recording
/// the input files' ISNO/DATE in `TRAN_REM` so the merge is self-documenting.
fn synthesise_tran(files: &[ParsedFile], stamp: &TranStamp, edition: DictVersion) -> GroupInput {
    let provenance = {
        let parts: Vec<String> = files
            .iter()
            .filter_map(|f| {
                let isno = tran_field(f, "TRAN_ISNO").unwrap_or_default();
                let date = tran_field(f, "TRAN_DATE").unwrap_or_default();
                if isno.is_empty() && date.is_empty() {
                    None
                } else {
                    Some(format!("ISNO={isno} ({date})"))
                }
            })
            .collect();
        format!(
            "Merged from {} deliveries: {}",
            parts.len(),
            parts.join("; ")
        )
    };

    // TRAN_REM carries merge's provenance — a derived fact, not the caller's.
    // A caller-supplied remark doesn't replace it: both are true, so both are
    // written. Dropping either would make the row a partial account of itself.
    let remarks = match &stamp.rem {
        Some(r) if !r.trim().is_empty() => format!("{provenance}; {r}"),
        _ => provenance,
    };

    let mut headings = vec![
        "TRAN_ISNO".to_string(),
        "TRAN_DATE".to_string(),
        "TRAN_PROD".to_string(),
        "TRAN_STAT".to_string(),
        "TRAN_AGS".to_string(),
        "TRAN_RECV".to_string(),
        "TRAN_DLIM".to_string(),
        "TRAN_RCON".to_string(),
        "TRAN_REM".to_string(),
    ];
    let mut row = vec![
        Cell::Text(stamp.isno.clone()),
        Cell::Text(stamp.date.clone()),
        Cell::Text(stamp.prod.clone()),
        Cell::Text(stamp.stat.clone()),
        // TRAN_AGS is REQUIRED and derivable: the edition merge resolved is the
        // edition the output is written against. `TranStamp::new` leaves it
        // empty precisely so callers can't contradict it — fill it here, the
        // same way emit's `synth_tran` does.
        Cell::Text(if stamp.ags.trim().is_empty() {
            edition.as_str().to_string()
        } else {
            stamp.ags.clone()
        }),
        Cell::Text(stamp.recv.clone()),
        // The delimiter and concatenator describe the file being WRITTEN, so
        // they are emit's standard `|` / `+`, never an input's. Omitting them
        // was not neutral: with no TRAN_RCON, Rule 16 cannot split `B+D`, so a
        // merge of two valid files failed it (#995). The literals match emit's
        // `synth_tran`; `merged_tran_record_link_characters_match_build`
        // fails if the two ever disagree.
        Cell::Text("|".to_string()),
        Cell::Text("+".to_string()),
        Cell::Text(remarks),
    ];
    if let Some(d) = &stamp.desc {
        headings.push("TRAN_DESC".to_string());
        row.push(Cell::Text(d.clone()));
    }
    GroupInput {
        code: "TRAN".to_string(),
        headings,
        units: None, // let emit fill UNIT/TYPE from the dictionary
        types: None,
        rows: vec![row],
    }
}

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
