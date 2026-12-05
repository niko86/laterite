//! The host-agnostic AGS4 emit orchestrator.
//!
//! Turns per-group cell data (typed from frames/Arrow, or strings from
//! browser JSON) into valid AGS4 bytes:
//!
//!   1. resolve each heading's UNIT/TYPE — **hybrid**: the caller's
//!      explicit value wins, else the per-edition standard dictionary fills,
//!      else — when the build carries a DICT group — the file's own DICT row
//!      for the heading, else, for a KEY the parent group defines, the
//!      parent's, else `""` / `"X"` ([`declared_meta`]);
//!   2. format each cell — typed values via `laterite_ags4_types::ags4_str` (the
//!      canonical AGS4 string per type), string values verbatim (so the
//!      *mode* below is the single owner of any canonicalisation);
//!   3. `write_ags4` the sections;
//!   4. apply the chosen [`EmitMode`] — Strict rejects bad output, Report
//!      returns it with findings, `AutoFix` applies the *safe* mechanical
//!      fixes (the same machinery the web "fix-all-safe" button uses) and
//!      returns the compliant-where-fixable bytes plus residual findings.
//!
//! Steps 1–3 are pure formatting; step 4 reuses the validator's shipped
//! parse / `run_all` / `compute_fixes` / `apply_fixes` — no new fix logic.

use laterite_ags4_parse::builder::ParsedFileBuilder;
use laterite_ags4_types::{Cell, ags4_str};
use laterite_ags4_validator::dict::Dictionary;
use laterite_ags4_validator::effective_dict::EffectiveDict;
use laterite_ags4_validator::findings::{Finding, Findings, Severity, Target};
use laterite_ags4_validator::fixes::{Fix, FixRisk, apply_fixes, compute_fixes};
use laterite_ags4_validator::parse::{ParsedFile, parse_bytes};
use laterite_ags4_validator::{
    CheckOptions, DictVersion, ValidatorError, WorldScope, check_parsed,
};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::error::EmitError;
use crate::row_order::{DictSeen, RowOrder, sort_by_keys};
use crate::writer::{EmitGroup, write_section_recorded};

/// One group's data to emit. `units` / `types` are optional per-heading
/// overrides — `None` (or a blank entry) means "fill from the dictionary",
/// unless [`KeptCells::keep_blank_unit_type`] keeps a blank entry blank.
/// `rows` cells are [`Cell`]s: typed (`Int` / `Float` / `Bool` / `Null`)
/// from frames or Arrow, or `Text` from browser JSON — deliberately not
/// `serde_json::Value`, whose feature-unified footprint dominated
/// `build_ags4`'s peak (#790; `ags-wiki/design/dec-emit-cell-representation.md`).
pub struct GroupInput {
    pub code: String,
    pub headings: Vec<String>,
    pub units: Option<Vec<String>>,
    pub types: Option<Vec<String>>,
    pub rows: Vec<Vec<Cell>>,
}

/// What to do about the validity of the generated output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EmitMode {
    /// Reject (`Err(EmitError::Invalid)`) if the output violates any
    /// error-severity AGS4 rule. A hard gate — nothing is emitted.
    Strict,
    /// Emit unmodified; return the findings for the caller to act on.
    Report,
    /// Emit, then apply the *safe* mechanical fixes and return the
    /// compliant-where-fixable bytes + whatever findings remained. The
    /// default — fits "just give me valid AGS4 from my data".
    #[default]
    AutoFix,
}

impl EmitMode {
    /// The wire name: the token every surface's `mode` takes.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            EmitMode::Strict => "strict",
            EmitMode::Report => "report",
            EmitMode::AutoFix => "autofix",
        }
    }

    /// Every accepted token, the default first. The one list `lat merge
    /// --mode`'s value parser and the launchers' value sets derive from, as
    /// `DictRows::ALL` is for `--dict-rows` (#1419).
    pub const ALL: [EmitMode; 3] = [EmitMode::AutoFix, EmitMode::Report, EmitMode::Strict];
}

/// The transmission a file represents — the caller's half of a synthesised TRAN.
///
/// Lives here, the lowest crate that needs it, so `laterite-ags4-merge` and the
/// emit path describe a transmission with ONE type rather than two that drift.
/// `merge` re-exports it.
///
/// **The dictionary splits TRAN's headings three ways, and this type encodes
/// that split rather than documenting it.**
///
/// * `TRAN_ISNO` (KEY), `TRAN_DATE`, `TRAN_PROD`, `TRAN_RECV`, `TRAN_STAT` are
///   REQUIRED *and* authorial — no engine can know who sent what to whom. They
///   are constructor arguments, so a stamp missing any of them cannot be built.
///   That matters: they are REQUIRED headings, so a partial stamp doesn't just
///   look thin, it trips Rule 10b on every cell it leaves empty. The predecessor
///   of this type took five `Option`s, demanded only two, and let the other three
///   default to `""` — shipping exactly that half-true record.
/// * `TRAN_AGS`, `TRAN_DLIM`, `TRAN_RCON` are REQUIRED-or-OTHER but *derivable*:
///   they describe the syntax of the file the emitter is writing. They are absent
///   from this type on purpose. A caller-supplied value could only contradict the
///   bytes, and "the delimiter is `|`" is not a fact anyone should have to repeat
///   to the thing that chose it. `synth_tran` fills them.
/// * `TRAN_DESC` and `TRAN_REM` are OTHER and authorial — genuinely optional, so
///   they are builder methods rather than constructor arguments.
///
/// `FILE_FSET` is deliberately NOT exposed. It references an associated file set
/// (Rule 20), and offering it without the `FILE` group machinery would let a
/// caller mint a reference to nothing — inventing again, one heading further out.
#[derive(Debug, Clone, Default)]
pub struct TranStamp {
    pub isno: String,
    pub date: String,
    pub prod: String,
    pub recv: String,
    pub stat: String,
    /// The AGS edition. Engine-derived: left empty by `new`, filled by
    /// `synth_tran` from the dictionary in force. `merge` sets it directly
    /// because it resolves the edition from the newest input file.
    pub ags: String,
    /// `TRAN_DESC` — optional, authorial.
    pub desc: Option<String>,
    /// `TRAN_REM` — optional, authorial.
    pub rem: Option<String>,
}

impl TranStamp {
    /// State a transmission. All five are REQUIRED headings, so all five are
    /// required arguments — the type makes a half-stamp unconstructible rather
    /// than leaving it to a rule to report after the fact.
    pub fn new(
        isno: impl Into<String>,
        date: impl Into<String>,
        prod: impl Into<String>,
        recv: impl Into<String>,
        stat: impl Into<String>,
    ) -> TranStamp {
        TranStamp {
            isno: isno.into(),
            date: date.into(),
            prod: prod.into(),
            recv: recv.into(),
            stat: stat.into(),
            ags: String::new(),
            desc: None,
            rem: None,
        }
    }

    /// `TRAN_DESC` — what was transferred.
    #[must_use]
    pub fn with_description(mut self, desc: impl Into<String>) -> TranStamp {
        self.desc = Some(desc.into());
        self
    }

    /// `TRAN_REM` — free remarks.
    #[must_use]
    pub fn with_remarks(mut self, rem: impl Into<String>) -> TranStamp {
        self.rem = Some(rem.into());
        self
    }

    /// Fold a surface's five loose optional values into a stamp, or `None`.
    ///
    /// **The boundary adapter, not a constructor.** Public because the binding
    /// crates need it: CLI flags, Python kwargs and JSON objects all arrive as
    /// independent optionals whatever the type says. Every surface funnels
    /// through here so exactly one place decides what counts as enough — and it
    /// is `all five or nothing`, matching `new`. It used to be issue+date, which
    /// is how the three REQUIRED cells came to be silently empty.
    ///
    /// Prefer `new` wherever the values are already known to be present; reach
    /// for this only at a boundary that genuinely holds five optionals.
    ///
    /// `Err` carries the names of the missing fields: a caller who supplied four
    /// of five made a mistake and should be told which, not handed a silent
    /// `None` that reads identically to "I meant not to stamp one".
    ///
    /// `desc` and `rem` are deliberately OUTSIDE the all-five-or-none rule.
    /// That rule exists because `TRAN_ISNO`/`DATE`/`PROD`/`RECV`/`STAT` are
    /// REQUIRED headings; `TRAN_DESC` and `TRAN_REM` are OTHER, so a stamp with
    /// five parts and no description is complete, and folding them in would
    /// make the optional mandatory. They do not get to be silent either: a
    /// caller who states only a description has stated a partial transmission,
    /// and gets the same `Err` naming the five it lacks rather than a `None`
    /// that discards what they wrote.
    pub fn from_parts(
        isno: Option<String>,
        date: Option<String>,
        prod: Option<String>,
        recv: Option<String>,
        stat: Option<String>,
        desc: Option<String>,
        rem: Option<String>,
    ) -> Result<Option<TranStamp>, TranStampError> {
        let parts = [
            ("issue", &isno),
            ("date", &date),
            ("producer", &prod),
            ("recipient", &recv),
            ("status", &stat),
        ];
        let missing: Vec<&str> = parts
            .iter()
            .filter(|(_, v)| v.as_ref().is_none_or(|s| s.trim().is_empty()))
            .map(|(n, _)| *n)
            .collect();
        let stated = |v: &Option<String>| v.as_ref().is_some_and(|s| !s.trim().is_empty());
        let optionals_stated = stated(&desc) || stated(&rem);
        match missing.len() {
            // Nothing stated at all: no TRAN, and Rule 14 reports the gap. But a
            // description or remark with no transmission behind it is a partial
            // stamp, not an absent one — returning `None` there would drop what
            // the caller wrote and look identical to not asking.
            5 if !optionals_stated => Ok(None),
            0 => {
                let mut stamp = TranStamp::new(
                    isno.unwrap(),
                    date.unwrap(),
                    prod.unwrap(),
                    recv.unwrap(),
                    stat.unwrap(),
                );
                if stated(&desc) {
                    stamp = stamp.with_description(desc.unwrap());
                }
                if stated(&rem) {
                    stamp = stamp.with_remarks(rem.unwrap());
                }
                Ok(Some(stamp))
            }
            _ => Err(TranStampError {
                missing: missing.iter().map(|s| (*s).to_string()).collect(),
            }),
        }
    }
}

/// A partially-stated transmission — some TRAN fields given, others not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranStampError {
    pub missing: Vec<String>,
}

impl std::fmt::Display for TranStampError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "incomplete TRAN: missing {}. All five are REQUIRED headings \
             (TRAN_ISNO/DATE/PROD/RECV/STAT), so a partial stamp would emit a \
             TRAN that fails Rule 10b. Supply all five, or none to omit TRAN \
             and let Rule 14 report the gap.",
            self.missing.join(", ")
        )
    }
}

impl std::error::Error for TranStampError {}

/// Emit options. `edition` selects which AGS4 standard dictionary fills
/// UNIT/TYPE and which rule set validity is judged against.
#[derive(Debug, Clone)]
pub struct EmitOpts {
    pub mode: EmitMode,
    pub edition: DictVersion,
    /// The TRAN row to stamp when synthesis is on and the input carries no TRAN.
    ///
    /// `None` means **emit no TRAN at all** — deliberately, and this is the
    /// point. The engine cannot know who produced a file, for whom, on what
    /// date, at what status; a stub asserting `TBC`/`1900-01-01` still SATISFIES
    /// Rule 14, so a recipient has no way to tell an invented transmission
    /// record from a real one and nothing downstream flags it. A missing TRAN
    /// that reports Rule 14 is strictly more honest than a present one that
    /// lies. Same reasoning already applied to PROJ and DICT: never invent what
    /// only the caller can know.
    pub tran: Option<TranStamp>,
    /// Mint the mandatory metadata catalogs (UNIT / TYPE / TRAN / ABBR) the
    /// input doesn't carry, in every mode (#1069). The opt-in is the caller's
    /// decision, so `mode` doesn't second-guess it: `Report` writes the
    /// caller's groups unchanged and the minted ones after them, `Strict`
    /// judges the completed file, `AutoFix` additionally applies its fixes.
    /// (Until #1069 this was `AutoFix` only — a rule from when synthesis was
    /// on by default, which left the opt-in silently inert in two modes.)
    ///
    /// **Off by default, and opt-in by design.** Synthesis adds whole GROUPS
    /// the caller never wrote; that is the sort of unexpected magic a caller
    /// should ask for rather than discover. Turning it on is a statement that
    /// derived catalogs are wanted.
    ///
    /// Only *derivable* metadata is ever minted: UNIT and TYPE are pure
    /// functions of the data, ABBR comes from the standard table and only when
    /// PA codes are used. PROJ, DICT and TRAN are never synthesised — a project
    /// identity, a schema extension and a record of transmission are authorial
    /// facts. Inventing a DICT parent would turn a loud Rule 18 error into a
    /// silent false statement that Rule 10's relational checks then trust; TRAN
    /// is stamped from `EmitOpts::tran` or omitted, never guessed.
    ///
    /// Separated from `mode` so it can be MEASURED: it is a distinct stage
    /// (step 2.5), and folding it into `AutoFix` meant the only observable
    /// number was the whole mode. `benches/emit.rs` walks write → Report →
    /// AutoFix-without → AutoFix-with to price each stage; the stage costs
    /// ~0.3% of an export, so this flag is not a performance knob.
    pub synthesise_metadata: bool,
    /// What happens to the caller's DICT rows — see [`DictRows`]. `Keep`
    /// (the default) writes them exactly as given.
    pub dict_rows: DictRows,
    /// The order each group's DATA rows are written in — see [`RowOrder`].
    /// `Input` (the default) writes them as given.
    pub row_order: RowOrder,
}

/// What a build or merge does with the DICT rows it is given (#1011).
///
/// Several exporters write a DICT row for every heading they emit, standard
/// ones included, and a merge unions those rows, so a combined file can carry
/// dozens of rows restating the dictionary — some describing a KEY heading
/// as `OTHER` — beside the few that define something. Validation ignores the
/// restatements (the standard definition applies, O-60), but a reader that
/// takes DICT literally cannot tell which rows matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DictRows {
    /// Write DICT exactly as given. The default: the output is byte-identical
    /// to a build that never heard of this option.
    #[default]
    Keep,
    /// Drop each DICT row that redeclares a group or heading in the output
    /// edition's standard dictionary, or declares a user-defined one the
    /// output does not contain. The rows left keep their order, and the DICT
    /// group moves to after the caller's last group — whether a row's heading
    /// is in the output is only known once every group has been seen. With no
    /// row left the group is omitted, unless the output still has a
    /// non-standard heading (Rule 18 then requires a DICT), in which case it
    /// is written unpruned: pruning never adds a finding.
    Prune,
}

impl DictRows {
    /// The wire name — the exact token every surface accepts and reports.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            DictRows::Keep => "keep",
            DictRows::Prune => "prune",
        }
    }

    /// Every accepted token, default first — the one list the CLI's value
    /// enum, the `.pyi` `Literal` and the TS unions derive from or are pinned
    /// to, as `MissingTranMode::ALL` is for merge.
    pub const ALL: [DictRows; 2] = [DictRows::Keep, DictRows::Prune];
}

impl std::str::FromStr for DictRows {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        DictRows::ALL
            .into_iter()
            .find(|m| m.as_str() == s.trim().to_ascii_lowercase())
            .ok_or_else(|| {
                let allowed: Vec<&str> = DictRows::ALL.iter().map(|m| m.as_str()).collect();
                format!(
                    "unknown dict_rows {s:?}; expected one of {}",
                    allowed.join(", ")
                )
            })
    }
}

impl Default for EmitOpts {
    fn default() -> Self {
        // AutoFix + 4.1.1 are the resolved project defaults (see the
        // ags4-output design page, decided 2026-06-12).
        //
        // `synthesise_metadata: false` (2026-07-24). Minting whole GROUPS the
        // caller never asked for is the kind of unexpected magic the caller
        // should opt INTO — the decision is about agency, not cost. The staged
        // benches priced it at ~0.13 ms (0.3% of an export), so there is no
        // performance argument on either side of that choice; it is free to
        // leave off and free to turn on.
        //
        // The consequence is deliberate and must stay documented: a data-only
        // build now reports Rule 14/15/17 rather than silently filling them.
        // See the ags4-output design page.
        EmitOpts {
            mode: EmitMode::AutoFix,
            edition: DictVersion::V4_1_1,
            tran: None,
            synthesise_metadata: false,
            dict_rows: DictRows::Keep,
            row_order: RowOrder::Input,
        }
    }
}

/// The emit result. `findings` are on the *returned* bytes (so, post-fix
/// for `AutoFix`) — empty means clean. `applied` is the list of safe fixes
/// `AutoFix` made (empty for Strict/Report); `fixes_applied` is its length,
/// kept as a convenience so a caller can report a count without the detail.
pub struct EmitResult {
    pub bytes: Vec<u8>,
    pub findings: Findings,
    pub applied: Vec<Fix>,
    pub fixes_applied: usize,
}

/// Build valid AGS4 bytes from typed/string group data per `opts`.
pub fn emit_ags4(groups: &[GroupInput], opts: &EmitOpts) -> Result<EmitResult, EmitError> {
    emit_ags4_keeping(groups, opts, &KeptCells::default())
}

/// Cells whose text the caller has promised stays exactly as written, which
/// [`EmitMode::AutoFix`] therefore must not repair.
///
/// Merge is why this exists (#1278). It tells its caller that a value it could
/// not pad "was kept" and that Rule 8 will report it, and it may then be asked
/// to emit under `AutoFix` (its default until #1302) — whose Rule 8 repair
/// re-renders a too-precise number through `f64`, shortening the very value
/// the warning said was kept. `AutoFix` is right to repair what nobody has
/// spoken for; it is wrong to overrule a decision the caller already reported.
///
/// A cell is named by group, heading and **text**, not by position: emit puts
/// columns in dictionary order and, under [`RowOrder::Key`], sorts rows, so a
/// row index the caller computed does not survive to the written file, while a
/// `Cell::Text` is written verbatim and does. Every cell of that column holding
/// that text is kept — for a caller that decides per value, as merge's pad
/// does, that is exactly the cells it flagged.
///
/// Nothing else is switched off: a kept cell's finding is still reported, and
/// every other repair still applies to the same file.
///
/// It can also keep the blank UNIT and TYPE cells the caller gave
/// ([`Self::keep_blank_unit_type`]). That one is read in every mode, since the
/// dictionary fill it switches off runs in every mode.
#[derive(Debug, Clone, Default)]
pub struct KeptCells(Kept);

/// [`KeptCells`]' contents, behind its one private field so the public shape
/// stays what it was before the blank keep joined the cells.
#[derive(Debug, Clone, Default)]
struct Kept {
    cells: BTreeSet<(String, String, String)>,
    blank_unit_type: bool,
}

impl KeptCells {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep every `group`.`heading` cell whose text is exactly `value`.
    pub fn insert(&mut self, group: &str, heading: &str, value: &str) {
        self.0
            .cells
            .insert((group.to_string(), heading.to_string(), value.to_string()));
    }

    /// Write a UNIT or TYPE cell the caller gave blank as blank, instead of
    /// filling it from the dictionary (or writing `X` for a blank TYPE).
    ///
    /// Merge is why this exists (#1316). A column every input left untyped
    /// has values no input's TYPE judged, so a TYPE the dictionary supplies on
    /// the way out holds them to a type no producer declared, and the merged
    /// file reports Rule 8 findings none of its inputs had. Kept blank, the
    /// column is judged exactly as its inputs were.
    ///
    /// Only a blank the caller *gave* is kept: a group passed with `units` or
    /// `types` as `None`, or a heading past the end of either, still fills.
    pub fn keep_blank_unit_type(&mut self) {
        self.0.blank_unit_type = true;
    }

    /// Whether nothing is kept: no cell [`Self::insert`] named, and no blank
    /// UNIT or TYPE.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.cells.is_empty() && !self.0.blank_unit_type
    }

    /// Whether `f` points at a kept cell of the file `parsed` describes.
    fn holds(&self, parsed: &ParsedFile, f: &Finding) -> bool {
        let (Target::Cell, Some(line), Some(ci)) =
            (f.location.target, f.line, f.location.field_index)
        else {
            return false;
        };
        let ci = ci as usize;
        let Some(g) = parsed.groups.get(&f.group) else {
            return false;
        };
        let (Some(heading), Ok(ri)) = (
            g.headings.get(ci),
            g.rows.binary_search_by_key(&line, |r| r.line),
        ) else {
            return false;
        };
        g.value_at(&g.rows[ri], ci).is_some_and(|v| {
            self.0
                .cells
                .contains(&(f.group.clone(), heading.clone(), v.to_string()))
        })
    }

    /// `found` without the findings on kept cells — what the fix engine is
    /// shown, so it prices no repair for them. Dropping the finding rather
    /// than the fix keeps this independent of which rule or fix kind is
    /// involved: no cell-level repair is ever computed for a kept cell.
    fn withheld(&self, parsed: &ParsedFile, found: &Findings) -> Findings {
        let mut shown = found.clone();
        for items in shown.values_mut() {
            items.retain(|f| !self.holds(parsed, f));
        }
        shown
    }
}

/// [`emit_ags4`], leaving the cells in `kept` exactly as written under
/// [`EmitMode::AutoFix`] — see [`KeptCells`]. With `kept` empty this *is*
/// `emit_ags4`; under `Strict` and `Report`, which repair nothing, the cells
/// it names are never read (its blank UNIT/TYPE keep is, in every mode).
pub fn emit_ags4_keeping(
    groups: &[GroupInput],
    opts: &EmitOpts,
    kept: &KeptCells,
) -> Result<EmitResult, EmitError> {
    emit_ags4_keeping_in(groups, opts, kept, &Dictionary::bundled(opts.edition))
}

/// [`emit_ags4_keeping`] against `dict` rather than the bundled edition
/// `opts.edition` names — so a custom dictionary (a
/// [`Dictionary::layered`] overlay) decides everything the dictionary decides
/// here: the column order, the UNIT/TYPE a blank cell is filled from, the
/// keys [`RowOrder::Key`] sorts by, which DICT rows [`DictRows::Prune`] counts
/// as restating it, and the findings the validity mode judges by. Merge
/// writes through this when it is given a custom dictionary (#1305).
pub fn emit_ags4_keeping_in(
    groups: &[GroupInput],
    opts: &EmitOpts,
    kept: &KeptCells,
    dict: &Dictionary,
) -> Result<EmitResult, EmitError> {
    let mut stream = EmitStream::new(opts, dict);
    stream.keep_blank_type = kept.0.blank_unit_type;
    look_ahead_cells(&mut stream, groups, dict);
    for g in groups {
        // Per-group: the formatted copy is written and dropped before the
        // next group formats — no whole-file OwnedGroup slab exists
        // (dec-emit-streamed-verdict).
        let og = owned_group(g, dict, stream.declared(), kept.0.blank_unit_type);
        stream.push(og)?;
    }
    stream.finish_keeping(kept)
}

/// Like [`emit_ags4`], but consuming its input, group by group.
///
/// Behaviourally identical; the difference is the peak. Under the borrowed
/// entry the caller's groups stay live behind the borrow until the emit
/// returns, co-resident with the formatted copy, the written bytes and the
/// validating re-parse. Here each group's input drops the moment its cells
/// are formatted, so the input copy and the re-parse never peak together.
/// Measured with `examples/heap_profile.rs` (#789, then #790 — which also
/// shrank the cells themselves from `serde_json::Value` to [`Cell`]): the
/// input copy was the single largest slice of the emit's live-at-peak bytes.
pub fn emit_ags4_owned(groups: Vec<GroupInput>, opts: &EmitOpts) -> Result<EmitResult, EmitError> {
    let dict = Dictionary::bundled(opts.edition);
    let mut stream = EmitStream::new(opts, &dict);
    look_ahead_cells(&mut stream, &groups, &dict);
    for g in groups {
        // `g` is consumed per iteration: its cell rows free here, not at
        // return — and the formatted copy drops inside `push`, so input,
        // formatted copy and verdict never peak together.
        stream.push(owned_group_consuming(g, &dict, stream.declared()))?;
    }
    stream.finish()
}

/// The cell doors' DICT lookahead: a formatted copy of each DICT group (a few
/// rows, so the copy is cheap) recorded before the stream writes anything, so
/// a group the DICT defines resolves its UNIT/TYPE (#1205) and, under
/// [`RowOrder::Key`], its keys from the DICT wherever it sits in `groups`. A
/// build without a DICT does no work here.
fn look_ahead_cells(stream: &mut EmitStream, groups: &[GroupInput], dict: &Dictionary) {
    for g in groups.iter().filter(|g| g.code == "DICT") {
        // DICT is a standard group: its own fill never reads a DICT. Only its
        // rows are recorded, so its UNIT/TYPE resolution is immaterial here.
        stream.look_ahead(&owned_group(g, dict, None, false));
    }
}

/// Steps 1–2 for one group: resolve UNIT/TYPE (hybrid) + format every cell.
/// `OwnedGroup` holds Strings; the writer borrows them for the write.
/// `declared` is the stream's view of the file's DICT ([`EmitStream::declared`]);
/// `keep_blank` is [`KeptCells::keep_blank_unit_type`].
fn owned_group(
    g: &GroupInput,
    dict: &Dictionary,
    declared: Option<&EffectiveDict>,
    keep_blank: bool,
) -> OwnedGroup {
    let (units, types) = resolved_meta(g, dict, declared, keep_blank);
    let rows: Vec<Vec<String>> = g.rows.iter().map(|row| format_row(row, &types)).collect();
    OwnedGroup {
        code: g.code.clone(),
        headings: g.headings.clone(),
        units,
        types,
        rows,
    }
}

/// [`owned_group`], consuming: each input row's cells free as soon as that
/// row is formatted, so a large group's input copy and its formatted copy
/// never fully coexist — the live set trades one for the other row by row.
/// (Per-GROUP consumption alone does not get that: the measured TREL is one
/// group of 2.4M rows, and its whole input was still live at the moment its
/// last row formatted.)
fn owned_group_consuming(
    g: GroupInput,
    dict: &Dictionary,
    declared: Option<&EffectiveDict>,
) -> OwnedGroup {
    let (units, types) = resolved_meta(&g, dict, declared, false);
    let rows: Vec<Vec<String>> = g
        .rows
        .into_iter()
        .map(|row| format_row(&row, &types))
        .collect();
    OwnedGroup {
        code: g.code,
        headings: g.headings,
        units,
        types,
        rows,
    }
}

fn resolved_meta(
    g: &GroupInput,
    dict: &Dictionary,
    declared: Option<&EffectiveDict>,
    keep_blank: bool,
) -> (Vec<String>, Vec<String>) {
    resolved_meta_parts(
        &g.code,
        &g.headings,
        g.units.as_ref(),
        g.types.as_ref(),
        dict,
        declared,
        keep_blank,
    )
}

/// [`resolved_meta`] over loose parts — shared with the Arrow door
/// (`arrow_in`), whose group is not a [`GroupInput`], so the hybrid
/// caller-wins/dictionary-fills resolution stays in exactly one place.
///
/// `declared` is `None` until the build has shown a DICT row, and then the
/// fill is exactly the standard dictionary's: a build without a DICT writes
/// the bytes it always did. `keep_blank` writes a blank the caller gave
/// instead of filling it ([`KeptCells::keep_blank_unit_type`]).
pub(crate) fn resolved_meta_parts(
    code: &str,
    headings: &[String],
    units: Option<&Vec<String>>,
    types: Option<&Vec<String>>,
    dict: &Dictionary,
    declared: Option<&EffectiveDict>,
    keep_blank: bool,
) -> (Vec<String>, Vec<String>) {
    let fill = |i: usize, meta: Meta| -> String {
        let heading = &headings[i];
        match declared {
            Some(ed) => {
                declared_meta(ed, code, heading, meta).unwrap_or_else(|| meta.fallback().into())
            }
            None => match meta {
                Meta::Unit => dict_unit(dict, code, heading),
                Meta::Type => dict_type(dict, code, heading),
            },
        }
    };
    let resolved_units: Vec<String> = (0..headings.len())
        .map(|i| resolve_meta(units, i, keep_blank, || fill(i, Meta::Unit)))
        .collect();
    let resolved_types: Vec<String> = (0..headings.len())
        .map(|i| resolve_meta(types, i, keep_blank, || fill(i, Meta::Type)))
        .collect();
    (resolved_units, resolved_types)
}

/// Which of a heading's two metadata rows a fill is for.
#[derive(Clone, Copy)]
enum Meta {
    Unit,
    Type,
}

impl Meta {
    /// What a heading no dictionary defines gets: no unit, free text.
    fn fallback(self) -> &'static str {
        match self {
            Meta::Unit => "",
            Meta::Type => "X",
        }
    }
}

/// A heading's UNIT or TYPE as the build's dictionaries define it, once the
/// build carries a DICT (#1205), or `None` for the [`Meta::fallback`].
///
/// The order: the standard edition's definition for this group, else the
/// file's own DICT row for it, else — for a KEY the parent group defines —
/// the parent's, walking up the declared parent chain. A user-defined group
/// repeats its parent's keys, and before this the fill knew neither: every
/// column of a DICT-defined group was written `X` and unitless, so its TYPE
/// row contradicted its own DICT on every column and its keys were typed
/// unlike the parent's.
///
/// The standard definition is authoritative wherever it exists, blank unit
/// included, because a DICT row redeclaring a standard heading does not
/// change it (O-60) — and it keeps every standard heading's fill exactly what
/// it was without a DICT. A DICT row with a blank value falls through to the
/// parent, since a blank `DICT_UNIT` or `DICT_DTYP` states nothing. The
/// parent's definition comes from the dictionaries alone, never from a
/// caller's per-group override, so a group's fill does not depend on the
/// order the groups arrive in.
fn declared_meta(ed: &EffectiveDict, code: &str, heading: &str, meta: Meta) -> Option<String> {
    let mut group = code;
    // A DICT that parents A on B and B on A is malformed but parses.
    let mut walked: Vec<&str> = Vec::new();
    loop {
        if walked.contains(&group) {
            return None;
        }
        walked.push(group);
        if let Some(h) = ed.heading(group, heading) {
            // Above the group itself, only a KEY is inherited.
            if group != code && !h.status.to_ascii_uppercase().contains("KEY") {
                return None;
            }
            let value = match meta {
                Meta::Unit => h.unit,
                Meta::Type => h.ags_type,
            };
            if !value.is_empty() || ed.std().heading(group, heading).is_some() {
                return Some(value.to_string());
            }
        }
        group = ed.parent(group).filter(|p| !p.is_empty())?;
    }
}

fn format_row(row: &[Cell], types: &[String]) -> Vec<String> {
    row.iter()
        .enumerate()
        .map(|(i, cell)| format_cell(cell, types.get(i).map_or("X", String::as_str)))
        .collect()
}

/// Steps 2.5–4 as a STREAM: each formatted group is written (and its
/// verdict structure recorded) the moment it arrives, then dropped — for
/// both doors, so no whole-file `OwnedGroup` slab ever exists — and the
/// verdict is assembled from the writer's own records instead of a
/// `parse_bytes` of the bytes it just wrote (`dec-emit-streamed-verdict`).
/// The old pipeline held the parse hold TWICE at the peak: the caller's
/// retained `ParsedFile` plus the validating parse-back, co-peak shoulders
/// that backed each other up (#848 — only fixing both moved the peak).
pub(crate) struct EmitStream<'a> {
    builder: ParsedFileBuilder,
    opts: &'a EmitOpts,
    dict: &'a Dictionary<'a>,
    /// step 2.5's catalogues, filled as the groups stream — `Some` only when
    /// synthesis is on (`AutoFix` + opt-in), exactly the old batch condition.
    synth: Option<SynthAccumulator>,
    /// `Some` only under [`DictRows::Prune`]: the held DICT and what the
    /// output contains, which its rows are judged against at assembly.
    prune: Option<DictPrune>,
    /// The DICT rows recorded so far: the UNIT/TYPE fill of a heading the
    /// standard edition does not know reads them (#1205), and so do the key
    /// declarations [`RowOrder::Key`] sorts a user-defined group by.
    dict_seen: DictSeen,
    /// The standard edition with [`Self::dict_seen`] layered over it — `None`
    /// until a DICT row has been recorded, so a build without one fills from
    /// the standard edition exactly as before.
    declared: Option<EffectiveDict<'a>>,
    /// [`RowOrder::Key`]: sort each group's rows by its keys.
    sort_rows: bool,
    /// [`KeptCells::keep_blank_unit_type`]: write a blank TYPE cell blank
    /// rather than as the writer's `X` default.
    keep_blank_type: bool,
    wrote_any: bool,
}

/// [`DictRows::Prune`]'s state across the stream. The DICT is held rather
/// than written where it arrives because whether a user-defined row's heading
/// is in the output is only known once the last group has been pushed — and
/// a session door (`ArrowEmitSession`) never sees the groups ahead of time.
#[derive(Default)]
struct DictPrune {
    held: Vec<OwnedGroup>,
    groups: BTreeSet<String>,
    /// `(group, heading)` for every heading written.
    headings: BTreeSet<(String, String)>,
}

impl DictPrune {
    fn record(&mut self, og: &OwnedGroup) {
        self.groups.insert(og.code.clone());
        for h in &og.headings {
            self.headings.insert((og.code.clone(), h.clone()));
        }
    }

    /// Whether a user-defined group is in the output: present as a group, or
    /// the home of a heading another group borrows (Rule 19b looks the prefix
    /// up in the DICT, so that group's rows still have a reader).
    fn has_group(&self, code: &str) -> bool {
        self.groups.contains(code)
            || self
                .headings
                .iter()
                .any(|(_, h)| h.split_once('_').is_some_and(|(p, _)| p == code))
    }

    /// Whether a user-defined heading is in the output: under its group, or
    /// borrowed into another group from the group its DICT row names.
    fn has_heading(&self, group: &str, heading: &str) -> bool {
        self.headings
            .contains(&(group.to_string(), heading.to_string()))
            || self.headings.iter().any(|(_, h)| {
                h == heading && heading.split_once('_').is_some_and(|(p, _)| p == group)
            })
    }

    /// Any heading the standard edition does not define for its group — what
    /// Rule 9 reports and Rule 18 then requires a DICT for.
    fn has_non_standard_heading(&self, dict: &Dictionary) -> bool {
        self.headings
            .iter()
            .any(|(g, h)| g != "DICT" && dict.heading(g, h).is_none())
    }

    /// The DICT as written under `Prune`, or `None` to omit it. Rows the main
    /// Rule 18 checks cannot place (a blank `DICT_GRP`, a heading row with no
    /// heading) are kept: they define nothing this could judge redundant.
    fn pruned(&self, mut og: OwnedGroup, dict: &Dictionary) -> Option<OwnedGroup> {
        let col = |name: &str| og.headings.iter().position(|h| h == name);
        let Some(gi) = col("DICT_GRP") else {
            return Some(og); // unreadable: nothing can be judged, so nothing goes
        };
        let (ti, hi) = (col("DICT_TYPE"), col("DICT_HDNG"));
        let keep: Vec<bool> = og
            .rows
            .iter()
            .map(|row| {
                let grp = dict_cell(row, Some(gi));
                if grp.is_empty() {
                    return true;
                }
                if dict_cell(row, ti).eq_ignore_ascii_case("GROUP") {
                    return dict.group(grp).is_none() && self.has_group(grp);
                }
                let hdng = dict_cell(row, hi);
                hdng.is_empty()
                    || (dict.heading(grp, hdng).is_none() && self.has_heading(grp, hdng))
            })
            .collect();
        if !keep.contains(&true) {
            return self.has_non_standard_heading(dict).then_some(og);
        }
        let mut verdicts = keep.into_iter();
        og.rows.retain(|_| verdicts.next().unwrap_or(true));
        Some(og)
    }
}

/// One DICT cell, trimmed; `""` for a missing column or a short row.
fn dict_cell(row: &[String], i: Option<usize>) -> &str {
    i.and_then(|i| row.get(i)).map_or("", |v| v.trim())
}

impl<'a> EmitStream<'a> {
    pub(crate) fn new(opts: &'a EmitOpts, dict: &'a Dictionary<'a>) -> Self {
        // The opt-in alone decides, whatever the mode (#1069): a data-only
        // build (notably a typed PROJ graph, which can't reach the parentless
        // root-metadata groups) still yields a valid file — mint UNIT/TYPE
        // (derived from the data) and ABBR (when PA codes are used) for
        // whichever are absent, plus TRAN when the caller stamped one. PROJ
        // is never synthesized (real project identity), so a missing PROJ
        // stays a Rule 13 finding.
        let synth = opts.synthesise_metadata.then(SynthAccumulator::default);
        EmitStream {
            builder: ParsedFileBuilder::new(),
            opts,
            dict,
            synth,
            prune: (opts.dict_rows == DictRows::Prune).then(DictPrune::default),
            dict_seen: DictSeen::default(),
            declared: None,
            sort_rows: opts.row_order == RowOrder::Key,
            keep_blank_type: false,
            wrote_any: false,
        }
    }

    /// One group's section through the recording writer: the borrow view is
    /// built HERE and only here — `push` and `assemble`'s synthesised loop
    /// carried this block verbatim twice, which is exactly the shape that
    /// drifts one field at a time (#857).
    fn write_group(&mut self, og: &OwnedGroup) -> Result<(), EmitError> {
        let view = EmitGroup {
            code: &og.code,
            headings: og.headings.iter().map(String::as_str).collect(),
            units: og.units.iter().map(String::as_str).collect(),
            types: og.types.iter().map(String::as_str).collect(),
            rows: &og.rows,
        };
        let blank_type = if self.keep_blank_type { "" } else { "X" };
        write_section_recorded(&mut self.builder, &view, !self.wrote_any, blank_type)?;
        self.wrote_any = true;
        Ok(())
    }

    /// Write one formatted group's section and record its verdict structure.
    /// Consumes the group ON PURPOSE (the streamed join's whole point): its
    /// cells free when this returns, not at finish — by-reference would let a
    /// caller keep the formatted slab alive across the stream.
    #[allow(clippy::needless_pass_by_value)]
    pub(crate) fn push(&mut self, og: OwnedGroup) -> Result<(), EmitError> {
        let mut og = in_dictionary_order(og, self.dict, self.declared.as_ref());
        if og.code == "DICT" && !self.dict_seen.looked_ahead {
            self.record_dict(&og);
        }
        if self.sort_rows {
            // Sorted here, per group, because every door's rows meet here
            // and are already the strings the TYPE line describes; a merge
            // has finished reconciling by the time its groups arrive, so
            // ordering can never change which row won.
            sort_by_keys(
                &og.code,
                &og.headings,
                &og.types,
                &mut og.rows,
                &self.dict_seen,
                self.dict,
            );
        }
        if let Some(prune) = &mut self.prune {
            if og.code == "DICT" {
                // Folded into the catalogues only once pruned, at assembly:
                // a dropped row's PA codes must not reach a synthesised ABBR.
                prune.held.push(og);
                return Ok(());
            }
            prune.record(&og);
        }
        self.write_group_folded(&og)
    }

    /// Write a blank TYPE cell blank, as [`KeptCells::keep_blank_unit_type`]
    /// does, for a door that hands every group over with its UNIT and TYPE
    /// rows already decided.
    #[cfg(feature = "arrow")]
    pub(crate) fn keep_blank_types(&mut self) {
        self.keep_blank_type = true;
    }

    /// Record a DICT group's declarations before any group is written.
    /// Called for every DICT up front, or for none.
    pub(crate) fn look_ahead(&mut self, dict_group: &OwnedGroup) {
        self.record_dict(dict_group);
        self.dict_seen.looked_ahead = true;
    }

    fn record_dict(&mut self, dict_group: &OwnedGroup) {
        self.dict_seen
            .record(&dict_group.headings, &dict_group.rows);
        let file = self.dict_seen.file_dict();
        if !file.is_empty() {
            self.declared = Some(EffectiveDict::new(*self.dict, file));
        }
    }

    /// The file's DICT over the standard edition, for a door to resolve the
    /// next group's UNIT/TYPE with — `None` while no DICT row has been seen.
    /// A one-call door has recorded every DICT ahead; a session only those
    /// pushed so far.
    pub(crate) fn declared(&self) -> Option<&EffectiveDict<'a>> {
        self.declared.as_ref()
    }

    fn write_group_folded(&mut self, og: &OwnedGroup) -> Result<(), EmitError> {
        if let Some(acc) = &mut self.synth {
            acc.fold(og);
        }
        self.write_group(og)
    }

    /// Write the held DICT (pruned), then the synthesised groups (last,
    /// preserving the batch pipeline's byte order), and assemble the
    /// writer-built verdict: the emitted bytes adopted as the verdict's
    /// buffer, no `parse_bytes` run.
    pub(crate) fn assemble(mut self) -> Result<(ParsedFile, usize), EmitError> {
        if let Some(mut prune) = self.prune.take() {
            for og in std::mem::take(&mut prune.held) {
                if let Some(og) = prune.pruned(og, self.dict) {
                    self.write_group_folded(&og)?;
                }
            }
        }
        if let Some(acc) = self.synth.take() {
            for og in acc.synthesised(self.dict, self.opts.tran.as_ref()) {
                let og = in_dictionary_order(og, self.dict, self.declared.as_ref());
                self.write_group(&og)?;
            }
        }
        // A zero-group build fails exactly as the parse-back used to:
        // through the walk's own NotAgs4, worded identically.
        self.builder
            .finish()
            .map_err(|e| EmitError::Reparse(ValidatorError::from(e).to_string()))
    }

    /// Assemble, judge, apply the validity mode.
    pub(crate) fn finish(self) -> Result<EmitResult, EmitError> {
        self.finish_keeping(&KeptCells::default())
    }

    /// [`Self::finish`], with `kept` cells left out of `AutoFix`'s repairs.
    pub(crate) fn finish_keeping(self, kept: &KeptCells) -> Result<EmitResult, EmitError> {
        let (opts, dict) = (self.opts, *self.dict);
        let (parsed, emitted_len) = self.assemble()?;
        judge(parsed, emitted_len, opts, kept, &dict)
    }

    /// Assemble and STOP — the unchecked doors' finisher (#858). The rule
    /// engine never runs; the bytes are byte-identical to `finish` under
    /// `Report` (a test per door pins it), because the two share `assemble`
    /// and diverge only here.
    pub(crate) fn finish_unchecked(self) -> Result<Vec<u8>, EmitError> {
        let (parsed, emitted_len) = self.assemble()?;
        Ok(reclaim_bytes(parsed, emitted_len))
    }
}

/// The one `EmitOpts` shape the unchecked doors are allowed to feed the
/// stream (#858): no mode dispatch ever happens (`finish_unchecked` has no
/// judge to hand it to), no TRAN stamping and no catalog synthesis — both
/// are judge-era conveniences whose absence Report would have REPORTED, and
/// unchecked has nothing to report with. `synthesise_metadata: false` is
/// what keeps the synth accumulator from arming (since #1069 the mode no
/// longer does), so the assembly is the judged Report door's, bit for bit.
pub(crate) fn unchecked_opts(edition: DictVersion) -> EmitOpts {
    EmitOpts {
        mode: EmitMode::Report,
        edition,
        tran: None,
        synthesise_metadata: false,
        // The unchecked doors take only an edition; #1011 asked for pruning
        // on the judged build and merge, where its no-new-finding promise can
        // be seen to hold.
        dict_rows: DictRows::Keep,
        // Likewise taken by the judged doors only, so the unchecked doors'
        // signatures stay an edition alone.
        row_order: RowOrder::Input,
    }
}

/// Build AGS4 bytes from typed/string group data with NO validity verdict —
/// [`emit_ags4_owned`]'s assembly under `Report`, minus the judge (#858).
///
/// The caller is choosing to ship unchecked bytes: nothing here confirms the
/// output satisfies any AGS4 rule, and nothing downstream will. The verdict
/// is most of what [`emit_ags4`] spends its time on (the decomposition is on
/// #858), so this exists for the caller who validates elsewhere or not at
/// all — a pipeline's inner loop, a file bound for an external checker. Same
/// hybrid UNIT/TYPE fills, same cell formatting, same section order: a test
/// pins the bytes equal to the judged `Report` build's.
pub fn emit_ags4_unchecked(
    groups: Vec<GroupInput>,
    edition: DictVersion,
) -> Result<Vec<u8>, EmitError> {
    let opts = unchecked_opts(edition);
    let dict = Dictionary::bundled(edition);
    let mut stream = EmitStream::new(&opts, &dict);
    look_ahead_cells(&mut stream, &groups, &dict);
    for g in groups {
        // Consuming, like `emit_ags4_owned`: unchecked exists for the
        // caller counting costs, so it takes the door with the lower peak.
        stream.push(owned_group_consuming(g, &dict, stream.declared()))?;
    }
    stream.finish_unchecked()
}

/// Step 4, over the CONSTRUCTED verdict: run the rule engine, apply the
/// validity mode. The happy path never parses — the bytes leave through
/// [`reclaim_bytes`], zero-copy out of the verdict's buffer.
fn judge(
    parsed: ParsedFile,
    emitted_len: usize,
    opts: &EmitOpts,
    kept: &KeptCells,
    dict: &Dictionary,
) -> Result<EmitResult, EmitError> {
    let dict = *dict;
    let mut copts = CheckOptions::default();
    copts.dict_version = Some(dict.version());
    // Content-only by construction: bytes produced in memory have no
    // directory to sit beside, so there is no world to look at.
    let found = check_parsed(&parsed, &dict, &copts, &WorldScope::None)
        .map_err(|e| EmitError::Reparse(e.to_string()))?
        .findings;
    match opts.mode {
        EmitMode::Report => Ok(EmitResult {
            bytes: reclaim_bytes(parsed, emitted_len),
            findings: found,
            applied: Vec::new(),
            fixes_applied: 0,
        }),
        EmitMode::Strict => {
            let errors = found
                .values()
                .flatten()
                .filter(|f| f.severity == Severity::Error)
                .count();
            if errors > 0 {
                Err(EmitError::Invalid(found))
            } else {
                Ok(EmitResult {
                    bytes: reclaim_bytes(parsed, emitted_len),
                    findings: found,
                    applied: Vec::new(),
                    fixes_applied: 0,
                })
            }
        }
        EmitMode::AutoFix => {
            // `compute_fixes` reads exactly the inventory the constructed
            // verdict populates (#848), so no parse runs to price the fixes.
            //
            // A kept cell's finding is hidden from the pricing only: `found`
            // itself is returned untouched, and the residual pass below
            // reports the cell again on the fixed bytes.
            let withheld = (!kept.0.cells.is_empty()).then(|| kept.withheld(&parsed, &found));
            let safe: Vec<_> = compute_fixes(&parsed, withheld.as_ref().unwrap_or(&found), dict)
                .into_iter()
                .filter(|f| f.risk == FixRisk::Safe)
                .collect();
            if safe.is_empty() {
                return Ok(EmitResult {
                    bytes: reclaim_bytes(parsed, emitted_len),
                    findings: found,
                    applied: Vec::new(),
                    fixes_applied: 0,
                });
            }
            // The rare path — actual safe fixes exist. The verdict buffer's
            // emitted prefix IS the text (`apply_fixes` wants `&str`); the
            // emitter never writes a BOM, so has_bom = false.
            let fixed = apply_fixes(&parsed.text[..emitted_len], false, &safe);
            drop(parsed);
            let fixed_bytes = fixed.into_bytes();
            // Residual findings on the *fixed* output — a genuinely different
            // document, so this bounded re-parse is real work, not a repeat.
            let (_, residual) = validate(&fixed_bytes, &dict)?;
            Ok(EmitResult {
                bytes: fixed_bytes,
                findings: residual,
                fixes_applied: safe.len(),
                applied: safe,
            })
        }
    }
}

/// Take the emitted bytes back out of the verdict's buffer: drop the parse
/// (each group holds a refcount on the buffer), unwrap it at refcount 1,
/// truncate the fix-up tail. Zero-copy on the invariant path — the
/// `unwrap_or_else` copy is a defensive fallback for a leaked refcount, not
/// a code path anything is expected to take.
fn reclaim_bytes(parsed: ParsedFile, emitted_len: usize) -> Vec<u8> {
    let text = Arc::clone(&parsed.text);
    drop(parsed);
    let mut s = Arc::try_unwrap(text).unwrap_or_else(|a| (*a).clone());
    s.truncate(emitted_len);
    s.into_bytes()
}

/// Owned mirror of an emit group — `EmitGroup` borrows `&str`s, so we
/// build owned Strings first then borrow them for the write.
///
/// `pub(crate)`: this is the JOIN POINT of the two input doors (#790). The
/// JSON/document door ([`owned_group`]) and the Arrow door
/// (`arrow_in::owned_group_from_arrow`) each produce one of these, and
/// everything after — synthesis, write, validate, mode — is a single code
/// path. A differential test holds the doors equal here, so the type stays
/// crate-internal: it is a meeting place, not a surface.
pub(crate) struct OwnedGroup {
    pub(crate) code: String,
    pub(crate) headings: Vec<String>,
    pub(crate) units: Vec<String>,
    pub(crate) types: Vec<String>,
    pub(crate) rows: Vec<Vec<String>>,
}

/// Put a group's headings — and every UNIT, TYPE and DATA cell with them — in
/// the order Rule 7 checks: the edition's standard headings in dictionary
/// order, then the headings the build's DICT group declares for the group, in
/// the order it lists them (Rules 9 and 18a), then any heading neither knows,
/// in the order it arrived.
///
/// Emit used to write whatever order it was handed, so a merge whose later
/// input introduced a heading (#994), a stamped TRAN with a description
/// (#993), or a caller frame with its columns in any other order came out
/// failing Rule 7, and autofix does not repair order. Doing it here, the one
/// place every group is written from, covers every producer at once.
///
/// The order is the validator's own: `declared` is the standard edition with
/// the build's DICT layered over it, the same [`EffectiveDict`] Rule 7 reads
/// the written file with, so the two cannot disagree about where a
/// user-defined heading goes. Placing those in arrival order instead wrote a
/// frame whose DICT headings came in another order as a Rule 7 failure
/// (#1391). `declared` is `None` while the build has shown no DICT row: a
/// one-call door reads every DICT ahead, while a session orders a group only
/// by a DICT pushed before it.
///
/// Left exactly as given: a group neither dictionary knows, one with a row
/// whose width differs from its HEADING row, and a group only the DICT defines
/// when the DICT leaves some of its headings out. The validity mode reports
/// all three, and a permutation would only guess — in the last, the headings
/// a DICT omits are typically the inherited keys that lead the row, and no
/// dictionary says where they go.
fn in_dictionary_order(
    mut og: OwnedGroup,
    dict: &Dictionary,
    declared: Option<&EffectiveDict>,
) -> OwnedGroup {
    let Some(perm) = dictionary_permutation(&og.code, &og.headings, &og.rows, dict, declared)
    else {
        return og; // already in order — the common case costs no row work
    };
    // Moves each cell rather than cloning it: a permuted group costs one
    // Vec per row, never a copy of its strings.
    let permute = |v: &mut Vec<String>| {
        let mut old = std::mem::take(v);
        *v = perm.iter().map(|&i| std::mem::take(&mut old[i])).collect();
    };
    permute(&mut og.headings);
    permute(&mut og.units);
    permute(&mut og.types);
    og.rows.iter_mut().for_each(permute);
    og
}

/// The permutation [`in_dictionary_order`] applies — `perm[to] = from` — or
/// `None` when the group is left as given, which includes a group already in
/// order. Apart so [`write_ags4_in_dictionary_order`] orders borrowed groups by
/// the same ranking rather than a second copy of it.
fn dictionary_permutation<S: AsRef<str>>(
    code: &str,
    headings: &[S],
    rows: &[Vec<String>],
    dict: &Dictionary,
    declared: Option<&EffectiveDict>,
) -> Option<Vec<usize>> {
    let order: Cow<'_, [&str]> = match declared {
        Some(ed) => Cow::Owned(ed.headings(code)),
        None => dict.group_headings(code),
    };
    let width = headings.len();
    if order.is_empty() || rows.iter().any(|r| r.len() != width) {
        return None;
    }
    // Each heading's place in `order`, looked up once rather than per
    // comparison; `None` for a heading neither dictionary knows.
    let ranks: Vec<Option<usize>> = headings
        .iter()
        .map(|h| order.iter().position(|o| *o == h.as_ref()))
        .collect();
    if dict.group(code).is_none() && ranks.contains(&None) {
        return None;
    }
    let mut perm: Vec<usize> = (0..width).collect();
    // Stable, so duplicate or unknown headings keep their incoming order.
    perm.sort_by_key(|&i| ranks[i].map_or((1, i), |rank| (0, rank)));
    if perm.iter().enumerate().all(|(to, &from)| to == from) {
        return None;
    }
    Some(perm)
}

/// [`write_ags4`](crate::write_ags4), with each group's headings, and every
/// UNIT, TYPE and DATA cell with them, first put in the order Rule 7 checks:
/// the standard headings in dictionary order, then the ones the groups' own
/// DICT declares, in the order it lists them, then any heading neither knows,
/// in the order it arrived. The ordering is the one every build and merge
/// writes with, so a door that hands this its groups writes what they do.
///
/// The edition is the one the groups' own `TRAN_AGS` names, resolved as
/// validation resolves it, because that is the edition Rule 7 will read the
/// written file against; with none, or one no edition is bundled for, the
/// validator's fallback.
///
/// Nothing else changes: no UNIT or TYPE is filled, so a blank TYPE cell is
/// written blank where [`write_ags4`](crate::write_ags4) writes `X` (#1416), no
/// cell is formatted and nothing is judged. Excel import is why this exists
/// (#1394): a sheet's columns arrive in whatever order the workbook has them,
/// and writing them in that order failed Rule 7.
///
/// # Errors
///
/// As [`write_ags4`](crate::write_ags4).
pub fn write_ags4_in_dictionary_order<W: std::io::Write>(
    out: &mut W,
    groups: &[EmitGroup<'_>],
) -> Result<(), EmitError> {
    let tran_ags = groups.iter().find(|g| g.code == "TRAN").and_then(|g| {
        let ci = g.headings.iter().position(|h| *h == "TRAN_AGS")?;
        g.rows.first()?.get(ci).map(String::as_str)
    });
    let edition = laterite_ags4_validator::resolve_dict_version(None, tran_ags)
        .map_or(laterite_ags4_validator::dict::FALLBACK, |(v, _)| v);
    let dict = Dictionary::bundled(edition);
    let mut seen = DictSeen::default();
    for g in groups.iter().filter(|g| g.code == "DICT") {
        let headings: Vec<String> = g.headings.iter().map(|h| (*h).to_string()).collect();
        seen.record(&headings, g.rows);
    }
    let file = seen.file_dict();
    let declared = (!file.is_empty()).then(|| EffectiveDict::new(dict, file));
    let perms: Vec<Option<Vec<usize>>> = groups
        .iter()
        .map(|g| dictionary_permutation(g.code, &g.headings, g.rows, &dict, declared.as_ref()))
        .collect();
    // The view borrows its rows, so a moved group's are built first and held
    // here; a group already in order is borrowed as it came.
    let moved: Vec<Option<Vec<Vec<String>>>> = groups
        .iter()
        .zip(&perms)
        .map(|(g, perm)| {
            let perm = perm.as_ref()?;
            Some(
                g.rows
                    .iter()
                    .map(|r| perm.iter().map(|&i| r[i].clone()).collect())
                    .collect(),
            )
        })
        .collect();
    let views: Vec<EmitGroup<'_>> = groups
        .iter()
        .zip(perms.iter().zip(&moved))
        .map(|(g, (perm, rows))| match (perm, rows) {
            (Some(perm), Some(rows)) => EmitGroup {
                code: g.code,
                headings: pick(&g.headings, perm),
                units: pick(&g.units, perm),
                types: pick(&g.types, perm),
                rows,
            },
            _ => EmitGroup {
                code: g.code,
                headings: g.headings.clone(),
                units: g.units.clone(),
                types: g.types.clone(),
                rows: g.rows,
            },
        })
        .collect();
    // A blank TYPE is the producer's to fill: `X` here would declare a type
    // the sheet never stated, and hide the cell Rule 2b's check reports.
    crate::writer::write_sections(out, &views, "")
}

/// `cells` in `perm`'s order. A UNIT or TYPE row shorter than the headings
/// pads with `""`, which the writer fills exactly as it fills a missing cell.
fn pick<'s>(cells: &[&'s str], perm: &[usize]) -> Vec<&'s str> {
    perm.iter()
        .map(|&i| cells.get(i).copied().unwrap_or(""))
        .collect()
}

/// Hybrid metadata resolution: the caller's explicit non-blank value
/// wins; otherwise the dictionary fallback (`fill`) fills — unless
/// `keep_blank`, when a blank the caller gave is written as given.
fn resolve_meta(
    overrides: Option<&Vec<String>>,
    i: usize,
    keep_blank: bool,
    fill: impl FnOnce() -> String,
) -> String {
    match overrides.and_then(|v| v.get(i)) {
        Some(s) if keep_blank || !s.trim().is_empty() => s.clone(),
        _ => fill(),
    }
}

fn dict_unit(dict: &Dictionary, code: &str, heading: &str) -> String {
    dict.heading(code, heading)
        .map(|e| e.unit.to_string())
        .unwrap_or_default()
}

fn dict_type(dict: &Dictionary, code: &str, heading: &str) -> String {
    // Out-of-dictionary headings default to "X" (free text) — write_ags4
    // also defaults a blank TYPE to "X", so this is belt-and-braces.
    dict.heading(code, heading)
        .map_or_else(|| "X".to_string(), |e| e.ags_type.to_string())
}

/// Format one cell to its AGS4 string. Typed values go through the
/// canonical `ags4_str`; string values emit verbatim so the validity
/// *mode* is the single owner of canonicalisation (Report = unchanged,
/// `AutoFix`'s text fixer pads/normalises, Strict rejects).
fn format_cell(value: &Cell, ags_type: &str) -> String {
    match value {
        Cell::Text(s) => s.clone(),
        _ => ags4_str(value, ags_type),
    }
}

/// Parse bytes + run all rules at the given edition. Since the writer-built
/// verdict (`dec-emit-streamed-verdict`) this runs on ONE path only: the
/// residual validation of `apply_fixes`' output — a genuinely different
/// document from the one the writer recorded, so the parse is real work.
/// The happy path's verdict is constructed by the writer and never parses.
///
/// Content-only by construction: the emitter re-validates bytes it just produced
/// in memory, which have no directory to sit beside, so there is no world to look
/// at ([`WorldScope::None`]) and `check_files` stays default-off.
fn validate(bytes: &[u8], dict: &Dictionary) -> Result<(ParsedFile, Findings), EmitError> {
    let parsed =
        parse_bytes(bytes, encoding_rs::UTF_8).map_err(|e| EmitError::Reparse(e.to_string()))?;
    let mut opts = CheckOptions::default();
    opts.dict_version = Some(dict.version());
    let found = check_parsed(&parsed, dict, &opts, &WorldScope::None)
        .map_err(|e| EmitError::Reparse(e.to_string()))?
        .findings;
    Ok((parsed, found))
}

/// Step 2.5's catalogues, accumulated as the groups STREAM — the batch
/// `synthesise_metadata(&[OwnedGroup], …)` walked the whole formatted set,
/// which no longer exists ([`EmitStream`] drops each group after writing
/// it). Same derivations, same order, same output (the differential test
/// pins the accumulator against the batch computation): UNIT and TYPE are
/// pure derivations of the data; ABBR is minted when (and only when) the
/// data uses PA picklist codes (Rule 16); TRAN is written only from a
/// caller-supplied `TranStamp`, never invented. PROJ is deliberately never
/// synthesized — it carries real project identity, not derivable metadata,
/// so a missing PROJ stays a Rule 13 finding.
#[derive(Default)]
struct SynthAccumulator {
    present: BTreeSet<String>,
    units: BTreeSet<String>,
    types: BTreeSet<String>,
    /// Distinct `(heading, raw cell)` pairs from PA-typed columns. RAW —
    /// the concatenator that splits them can arrive in a later group's
    /// `TRAN_RCON`, so splitting waits for `synthesised`.
    pa_cells: BTreeSet<(String, String)>,
    /// The first non-blank `TRAN_RCON` seen (Rule 16a's concatenator).
    rcon: Option<String>,
}

impl SynthAccumulator {
    /// Fold one streamed group's contribution into the catalogues, via the
    /// same collectors the batch path used one group at a time.
    fn fold(&mut self, g: &OwnedGroup) {
        self.present.insert(g.code.clone());
        self.units.extend(collect_units(std::iter::once(g)));
        self.types.extend(collect_types(std::iter::once(g)));
        collect_pa_cells(g, &mut self.pa_cells);
        if self.rcon.is_none() {
            self.rcon = tran_rcon(g);
        }
    }

    /// The synthesised groups, in the batch pipeline's order — each folded
    /// into the catalogues the NEXT one derives from, reproducing the batch
    /// `chain(owned, synth)` reads.
    fn synthesised(mut self, dict: &Dictionary, tran: Option<&TranStamp>) -> Vec<OwnedGroup> {
        let mut synth: Vec<OwnedGroup> = Vec::new();

        // TRAN first: its DT `TRAN_DATE` introduces the `yyyy-mm-dd` unit and
        // the `DT` type that the UNIT/TYPE catalogs below must then cover.
        //
        // Only when the caller supplied one. Without a stamp we emit NO TRAN
        // and let Rule 14 report it — see `EmitOpts::tran` for why a
        // placeholder is worse than an absence.
        if let Some(t) = tran
            && !self.present.contains("TRAN")
        {
            let g = synth_tran(dict, t);
            self.units.extend(collect_units(std::iter::once(&g)));
            self.types.extend(collect_types(std::iter::once(&g)));
            synth.push(g);
        }
        // UNIT: one row per distinct unit used across all groups (Rule 15).
        //
        // Skipped when nothing uses a unit. An empty catalog is not a neutral
        // no-op — a group with no DATA rows is itself a Rule 2 error, so
        // minting one would trade a Rule 15 finding for a Rule 2 finding and
        // call it synthesis. This became reachable when TRAN stopped being
        // minted unconditionally: its `yyyy-mm-dd` on TRAN_DATE was quietly
        // the thing guaranteeing at least one unit existed.
        if !self.present.contains("UNIT") && !self.units.is_empty() {
            synth.push(synth_catalog("UNIT", "UNIT_UNIT", "UNIT_DESC", &self.units));
        }
        // TYPE: one row per distinct type code used (Rule 17). Force `X` —
        // every synthesized metadata group is all-`X`, so the catalog must
        // self-cover (which also covers the UNIT catalog just minted).
        if !self.present.contains("TYPE") {
            let mut types = std::mem::take(&mut self.types);
            types.insert("X".to_string());
            synth.push(synth_catalog("TYPE", "TYPE_TYPE", "TYPE_DESC", &types));
        }
        // ABBR: only when the data uses PA picklist codes (Rule 16) — one row
        // per distinct (heading, code), description from the standard ABBR
        // table (fallback: the code itself). PA values split on the
        // concatenator the same way Rule 16 reads it (the file's `TRAN_RCON`,
        // else the AGS `+`) — from the CALLER's groups only, as the batch
        // computation read them.
        if !self.present.contains("ABBR") {
            let concat = self.rcon.as_deref().unwrap_or("+");
            let abbrs = abbreviations_from_pa_cells(&self.pa_cells, dict, concat);
            if !abbrs.is_empty() {
                synth.push(synth_abbr(abbrs));
            }
        }
        synth
    }
}

// The collection rule itself — trim, the header-literal exclusions, the
// PU harvest — is `crate::catalog` (#924), shared with forge's
// whole-file minting so the dogfood corpus can manufacture every case this
// emitter handles. This adapter is emit's half of the seam.
impl crate::catalog::GroupView for OwnedGroup {
    fn units(&self) -> &[String] {
        &self.units
    }
    fn types(&self) -> &[String] {
        &self.types
    }
    fn row_count(&self) -> usize {
        self.rows.len()
    }
    fn cell(&self, row: usize, col: usize) -> Option<&str> {
        self.rows.get(row)?.get(col).map(String::as_str)
    }
}

/// Distinct non-empty units used (Rule 15) — see `catalog::units_used`.
fn collect_units<'a>(groups: impl Iterator<Item = &'a OwnedGroup>) -> BTreeSet<String> {
    crate::catalog::units_used(groups)
}

/// Distinct non-empty type codes used (Rule 17) — see `catalog::types_used`.
fn collect_types<'a>(groups: impl Iterator<Item = &'a OwnedGroup>) -> BTreeSet<String> {
    crate::catalog::types_used(groups)
}

/// A two-column catalog group (UNIT or TYPE): the KEY symbol + a DESC that
/// falls back to the symbol itself (the validator only requires DESC be
/// non-empty, and the dictionary carries no unit/type description catalog).
fn synth_catalog(code: &str, key: &str, desc: &str, symbols: &BTreeSet<String>) -> OwnedGroup {
    OwnedGroup {
        code: code.to_string(),
        headings: vec![key.to_string(), desc.to_string()],
        units: vec![String::new(), String::new()],
        types: vec!["X".to_string(), "X".to_string()],
        rows: symbols.iter().map(|s| vec![s.clone(), s.clone()]).collect(),
    }
}

/// The TRAN row for a synthesised transmission, built from the CALLER's
/// [`TranStamp`].
///
/// `TRAN_DLIM`/`TRAN_RCON` are the AGS standard `"|"`/`"+"`, and an empty
/// `stamp.ags` falls back to the edition's expected value (so no
/// unrecognised-edition warning). Every other field comes from the caller.
///
/// This function used to write `"TBC"` and `"1900-01-01"` when it had nothing
/// better, which produced a file that SATISFIED Rule 14 while asserting a
/// transmission that never happened. It is now unreachable without a stamp.
fn synth_tran(dict: &Dictionary, stamp: &TranStamp) -> OwnedGroup {
    // The five authorial cells, then the three the emitter knows because it is
    // writing the file: the edition in force, and the delimiter + concatenator
    // this emitter uses. `stamp.ags` wins only for `merge`, which resolves the
    // edition from its newest input rather than from `opts.edition`.
    let mut headings = vec![
        "TRAN_ISNO",
        "TRAN_DATE",
        "TRAN_PROD",
        "TRAN_STAT",
        "TRAN_AGS",
        "TRAN_RECV",
        "TRAN_DLIM",
        "TRAN_RCON",
    ];
    let mut units = vec!["", "yyyy-mm-dd", "", "", "", "", "", ""];
    let mut row = vec![
        stamp.isno.clone(),
        stamp.date.clone(),
        stamp.prod.clone(),
        stamp.stat.clone(),
        if stamp.ags.trim().is_empty() {
            dict.tran_ags().to_string()
        } else {
            stamp.ags.clone()
        },
        stamp.recv.clone(),
        "|".to_string(),
        "+".to_string(),
    ];

    // OTHER headings, emitted only when stated. An empty TRAN_DESC column is not
    // free: every heading present must also be covered by the TYPE catalog, so a
    // column nobody filled buys a catalog row that describes nothing.
    for (name, value) in [("TRAN_DESC", &stamp.desc), ("TRAN_REM", &stamp.rem)] {
        if let Some(v) = value {
            headings.push(name);
            units.push("");
            row.push(v.clone());
        }
    }

    OwnedGroup {
        code: "TRAN".to_string(),
        types: headings
            .iter()
            .map(|h| if *h == "TRAN_DATE" { "DT" } else { "X" }.to_string())
            .collect(),
        headings: headings.into_iter().map(String::from).collect(),
        units: units.into_iter().map(String::from).collect(),
        rows: vec![row],
    }
}

/// One group's contribution to Rule 16a's concatenator: the first row's
/// non-blank `TRAN_RCON` of a TRAN group, else `None`. The accumulator keeps
/// the first `Some` it sees — the batch scan's first-non-blank-wins.
fn tran_rcon(g: &OwnedGroup) -> Option<String> {
    if g.code != "TRAN" {
        return None;
    }
    let ci = g.headings.iter().position(|h| h == "TRAN_RCON")?;
    let v = g.rows.first().and_then(|r| r.get(ci))?.trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// One group's distinct `(heading, raw cell)` pairs from `PA`-typed columns,
/// into `seen`. RAW: the concatenator that splits a cell into codes can be
/// declared by a TRAN group that streams later, so splitting waits until
/// every group has passed ([`abbreviations_from_pa_cells`]). Distinct pairs
/// bound the hold to the picklist's vocabulary, not the row count.
fn collect_pa_cells(g: &OwnedGroup, seen: &mut BTreeSet<(String, String)>) {
    for (ci, ty) in g.types.iter().enumerate() {
        if ty.trim() == "PA" {
            let heading = g.headings.get(ci).map_or("", String::as_str);
            for row in &g.rows {
                if let Some(cell) = row.get(ci)
                    && !cell.is_empty()
                {
                    seen.insert((heading.to_string(), cell.clone()));
                }
            }
        }
    }
}

/// Distinct `(heading, code, desc)` triples from the accumulated PA cells
/// (Rule 16). Each cell splits on `concat` (matching Rule 16a); the
/// description is the standard ABBR table's, falling back to the code.
///
/// Each code is listed exactly as the cell holds it, untrimmed: Rule 16 looks
/// a part up as written, so a trimmed listing made a padded cell fail against
/// the very ABBR minted from it (#1203). Only an empty part is skipped — Rule
/// 16 does not read one as an abbreviation either.
fn abbreviations_from_pa_cells(
    pa_cells: &BTreeSet<(String, String)>,
    dict: &Dictionary,
    concat: &str,
) -> Vec<[String; 3]> {
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for (heading, cell) in pa_cells {
        for code in cell.split(concat) {
            if !code.is_empty() {
                seen.insert((heading.clone(), code.to_string()));
            }
        }
    }
    seen.into_iter()
        .map(|(h, c)| {
            let desc = dict
                .abbr_desc(&h, &c)
                .map_or_else(|| c.clone(), str::to_string);
            [h, c, desc]
        })
        .collect()
}

/// The ABBR group from collected `(heading, code, desc)` triples.
fn synth_abbr(rows: Vec<[String; 3]>) -> OwnedGroup {
    OwnedGroup {
        code: "ABBR".to_string(),
        headings: vec![
            "ABBR_HDNG".to_string(),
            "ABBR_CODE".to_string(),
            "ABBR_DESC".to_string(),
        ],
        units: vec![String::new(), String::new(), String::new()],
        types: vec!["X".to_string(), "X".to_string(), "X".to_string()],
        rows: rows.into_iter().map(|r| r.to_vec()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cell shorthand — the role `json!` played before #790.
    fn c(v: impl Into<Cell>) -> Cell {
        v.into()
    }

    /// THE EQUIVALENCE CONTRACT (dec-emit-streamed-verdict): the writer-built
    /// verdict must be indistinguishable from a real `parse_bytes` of the
    /// same bytes, held with BOTH definitions —
    ///
    /// 1. **findings equality**: `check_parsed` over the constructed object
    ///    and over the re-parse yields identical findings;
    /// 2. **field equality on the read-inventory** (`groups`, `group_order`,
    ///    `raw_lines`, `has_bom`, line text, descriptor rows/lines, per-row
    ///    line numbers and values — plus the group-level coordinates), which
    ///    localises a failure when the first definition fires.
    ///
    /// This test is the contract's ENFORCEMENT, not scaffolding — it stays
    /// for as long as the constructed verdict does. Span COORDINATES are
    /// deliberately not compared: the two buffers lay out differently
    /// (terminators, fix-up placement) and only resolved values are claims.
    fn assert_constructed_verdict_equals_reparse(groups: &[GroupInput], opts: &EmitOpts) {
        let dict = Dictionary::bundled(opts.edition);
        let mut stream = EmitStream::new(opts, &dict);
        for g in groups {
            stream
                .push(owned_group(g, &dict, stream.declared(), false))
                .expect("push");
        }
        let (built, emitted_len) = stream.assemble().expect("assemble");
        let bytes = &built.text.as_bytes()[..emitted_len];
        let reparsed = parse_bytes(bytes, encoding_rs::UTF_8).expect("re-parse");

        // Definition 2 first: it localises.
        assert_eq!(built.group_order, reparsed.group_order);
        assert_eq!(built.total_lines, reparsed.total_lines);
        assert_eq!(built.has_bom, reparsed.has_bom);
        assert_eq!(built.total_bytes, reparsed.total_bytes);
        assert_eq!(built.group_records, reparsed.group_records);
        assert_eq!(
            built.byte_offsets_source_true,
            reparsed.byte_offsets_source_true
        );
        assert_eq!(built.raw_lines.len(), reparsed.raw_lines.len());
        for (bl, pl) in built.raw_lines.iter().zip(&reparsed.raw_lines) {
            assert_eq!(bl.number, pl.number);
            assert_eq!(bl.had_crlf, pl.had_crlf, "line {}", pl.number);
            assert_eq!(
                built.line_text(bl),
                reparsed.line_text(pl),
                "line {}",
                pl.number
            );
        }
        for code in &reparsed.group_order {
            let bg = &built.groups[code];
            let pg = &reparsed.groups[code];
            assert_eq!(bg.group_line, pg.group_line, "{code}");
            assert_eq!(bg.group_byte, pg.group_byte, "{code}");
            assert_eq!(bg.heading_line, pg.heading_line, "{code}");
            assert_eq!(bg.unit_line, pg.unit_line, "{code}");
            assert_eq!(bg.type_line, pg.type_line, "{code}");
            assert_eq!(bg.headings, pg.headings, "{code}");
            assert_eq!(bg.units, pg.units, "{code}");
            assert_eq!(bg.types, pg.types, "{code}");
            assert_eq!(bg.rows.len(), pg.rows.len(), "{code}");
            for (br, pr) in bg.rows.iter().zip(&pg.rows) {
                assert_eq!(br.line, pr.line, "{code}");
                assert_eq!(br.n_values(), pr.n_values(), "{code} line {}", pr.line);
                for i in 0..pr.n_values() {
                    assert_eq!(
                        bg.value_at(br, i),
                        pg.value_at(pr, i),
                        "{code} line {} col {i}",
                        pr.line
                    );
                }
            }
        }

        // Definition 1: the findings.
        let mut copts = CheckOptions::default();
        copts.dict_version = Some(opts.edition);
        let f_built = check_parsed(&built, &dict, &copts, &WorldScope::None).expect("check built");
        let f_reparsed =
            check_parsed(&reparsed, &dict, &copts, &WorldScope::None).expect("check reparse");
        assert_eq!(f_built, f_reparsed, "findings must be identical");
    }

    /// The differential over the awkward shapes the writer can produce: a
    /// clean typed build; escaped quotes and non-ASCII; ragged rows both
    /// short AND long of the headings; a duplicate group code (first-seen-
    /// wins on the verdict side); an empty group; blank cells.
    #[test]
    fn constructed_verdict_matches_a_real_parse_across_awkward_shapes() {
        let opts = EmitOpts {
            mode: EmitMode::Report,
            ..EmitOpts::default()
        };
        // Clean typed build.
        assert_constructed_verdict_equals_reparse(
            &[
                proj(),
                GroupInput {
                    code: "LOCA".into(),
                    headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
                    units: None,
                    types: None,
                    rows: vec![vec![c("BH01"), c(12.3)], vec![c("BH02"), Cell::Null]],
                },
            ],
            &opts,
        );
        // Escapes, non-ASCII, blanks, ragged short + long rows.
        assert_constructed_verdict_equals_reparse(
            &[
                proj(),
                GroupInput {
                    code: "LOCA".into(),
                    headings: vec!["LOCA_ID".into(), "LOCA_REM".into()],
                    units: None,
                    types: None,
                    rows: vec![
                        vec![c("BH01"), c("say \"hi\" — 10° ✓")],
                        vec![c("BH02")],
                        vec![c("BH03"), c(""), c("extra beyond the headings")],
                        vec![c("\"\"")],
                    ],
                },
            ],
            &opts,
        );
        // A duplicate group code: the verdict must keep ONE entry whose
        // descriptor rows are the LAST section's and whose data rows are
        // both sections' — the walk's first-seen-wins semantics.
        assert_constructed_verdict_equals_reparse(
            &[
                proj(),
                GroupInput {
                    code: "LOCA".into(),
                    headings: vec!["LOCA_ID".into()],
                    units: None,
                    types: None,
                    rows: vec![vec![c("BH01")]],
                },
                GroupInput {
                    code: "LOCA".into(),
                    headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
                    units: None,
                    types: None,
                    rows: vec![vec![c("BH02"), c(1.5)]],
                },
            ],
            &opts,
        );
        // An empty group (no headings, no rows) beside a real one.
        assert_constructed_verdict_equals_reparse(
            &[
                proj(),
                GroupInput {
                    code: "ZZZZ".into(),
                    headings: vec![],
                    units: None,
                    types: None,
                    rows: vec![],
                },
            ],
            &opts,
        );
    }

    /// The differential under SYNTHESIS: the accumulator-derived catalogues
    /// stream out as sections whose re-parse agrees with the constructed
    /// verdict — TRAN stamp, UNIT/TYPE catalogues, PA-driven ABBR included.
    #[test]
    fn constructed_verdict_matches_a_real_parse_under_synthesis() {
        let opts = EmitOpts {
            synthesise_metadata: true,
            tran: Some(stamp()),
            ..EmitOpts::default()
        };
        assert_constructed_verdict_equals_reparse(
            &[
                proj(),
                GroupInput {
                    code: "LOCA".into(),
                    headings: vec!["LOCA_ID".into(), "LOCA_TYPE".into()],
                    units: None,
                    types: None,
                    rows: vec![vec![c("BH01"), c("TP")]],
                },
            ],
            &opts,
        );
    }

    /// The streamed accumulator against the batch computation it replaced:
    /// folding group-at-a-time yields the same synthesised groups as the
    /// whole-set reads (`chain(owned, synth)`) the batch pipeline made —
    /// pinned over a shape that exercises every catalogue (units from UNIT
    /// rows and PU columns, types, PA cells split on a caller `TRAN_RCON`).
    #[test]
    fn the_accumulator_reproduces_the_batch_synthesis() {
        let dict = Dictionary::bundled(DictVersion::V4_1_1);
        let groups = [
            OwnedGroup {
                code: "TRAN".into(),
                headings: vec!["TRAN_RCON".into()],
                units: vec![String::new()],
                types: vec!["X".into()],
                rows: vec![vec!["~".into()]],
            },
            OwnedGroup {
                code: "LOCA".into(),
                headings: vec!["LOCA_ID".into(), "LOCA_TYPE".into(), "LOCA_XTRA".into()],
                units: vec![String::new(), String::new(), "m".into()],
                types: vec!["ID".into(), "PA".into(), "PU".into()],
                rows: vec![
                    vec!["BH01".into(), "TP~CP".into(), "kPa".into()],
                    vec!["BH02".into(), "TP".into(), String::new()],
                ],
            },
        ];
        let mut acc = SynthAccumulator::default();
        for g in &groups {
            acc.fold(g);
        }
        let synth = acc.synthesised(&dict, Some(&stamp()));

        // The batch reads, restated inline (the shape synthesise_metadata
        // had): TRAN present -> no TRAN synth; UNIT from all groups' unit
        // rows + PU cells; TYPE from all types + forced X; ABBR from PA
        // cells split on the caller's TRAN_RCON.
        let codes: Vec<&str> = synth.iter().map(|g| g.code.as_str()).collect();
        assert_eq!(codes, ["UNIT", "TYPE", "ABBR"], "TRAN present, not minted");
        let unit_rows: Vec<&str> = synth[0].rows.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(unit_rows, ["kPa", "m"], "UNIT row + PU column, blanks out");
        let type_rows: Vec<&str> = synth[1].rows.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(type_rows, ["ID", "PA", "PU", "X"], "all types + forced X");
        let abbr_rows: Vec<(String, String)> = synth[2]
            .rows
            .iter()
            .map(|r| (r[0].clone(), r[1].clone()))
            .collect();
        assert_eq!(
            abbr_rows,
            [
                ("LOCA_TYPE".to_string(), "CP".to_string()),
                ("LOCA_TYPE".to_string(), "TP".to_string()),
            ],
            "PA cells split on the caller's ~ concatenator, deduped"
        );
    }

    fn proj() -> GroupInput {
        GroupInput {
            code: "PROJ".into(),
            headings: vec!["PROJ_ID".into(), "PROJ_NAME".into()],
            units: None,
            types: None,
            rows: vec![vec![c("P1"), c("Demo project")]],
        }
    }

    #[test]
    fn typed_numeric_is_canonical_by_construction() {
        // A typed Float under a 2DP heading formats to "12.30" with no
        // fixing needed.
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
            units: None,
            types: None,
            rows: vec![vec![c("BH01"), c(12.3)]],
        };
        let r = emit_ags4(&[proj(), loca], &EmitOpts::default()).unwrap();
        let text = String::from_utf8(r.bytes).unwrap();
        assert!(
            text.contains("\"12.30\""),
            "expected canonical 2DP, got:\n{text}"
        );
    }

    #[test]
    fn dict_fills_unit_and_type() {
        // LOCA_GL is a 2DP heading with unit "m" in the standard dict;
        // we supply neither, so the dict fills both.
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
            units: None,
            types: None,
            rows: vec![vec![c("BH01"), c(12.3)]],
        };
        let r = emit_ags4(
            &[proj(), loca],
            &EmitOpts {
                mode: EmitMode::Report,
                ..Default::default()
            },
        )
        .unwrap();
        let text = String::from_utf8(r.bytes).unwrap();
        assert!(
            text.contains("\"TYPE\",\"ID\",\"2DP\""),
            "dict TYPE fill, got:\n{text}"
        );
        assert!(
            text.contains("\"UNIT\",\"\",\"m\""),
            "dict UNIT fill, got:\n{text}"
        );
    }

    #[test]
    fn report_emits_string_verbatim() {
        // A string "12.3" under 2DP stays verbatim in Report mode.
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
            units: None,
            types: None,
            rows: vec![vec![c("BH01"), c("12.3")]],
        };
        let r = emit_ags4(
            &[proj(), loca],
            &EmitOpts {
                mode: EmitMode::Report,
                ..Default::default()
            },
        )
        .unwrap();
        let text = String::from_utf8(r.bytes).unwrap();
        assert!(
            text.contains("\"12.3\""),
            "Report should not pad, got:\n{text}"
        );
        assert_eq!(r.fixes_applied, 0);
    }

    /// #858: the unchecked door's whole contract is BYTE IDENTITY with the
    /// judged `Report` door — same fills, same formatting, same section
    /// order; the only thing removed is the verdict. Held on a clean build
    /// AND a dirty one (no PROJ, a ragged row, a non-canonical string under
    /// a 2DP fill): the dirty case is where a judge influencing the bytes
    /// would show, and asserting Report actually OBJECTED to it keeps the
    /// identity falsifiable.
    #[test]
    fn unchecked_bytes_equal_the_judged_report_bytes() {
        let clean = || {
            vec![
                proj(),
                GroupInput {
                    code: "LOCA".into(),
                    headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
                    units: None,
                    types: None,
                    rows: vec![vec![c("BH01"), c(12.3)], vec![c("BH02"), Cell::Null]],
                },
            ]
        };
        let dirty = || {
            vec![GroupInput {
                code: "LOCA".into(),
                headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
                units: None,
                types: None,
                rows: vec![vec![c("BH01"), c("12.3")], vec![c("BH02")]],
            }]
        };
        let opts = EmitOpts {
            mode: EmitMode::Report,
            ..EmitOpts::default()
        };

        let judged = emit_ags4(&clean(), &opts).unwrap();
        assert_eq!(
            emit_ags4_unchecked(clean(), opts.edition).unwrap(),
            judged.bytes,
            "clean build: unchecked bytes must be the judged Report bytes"
        );

        let judged = emit_ags4(&dirty(), &opts).unwrap();
        assert!(
            judged.findings.values().flatten().count() > 0,
            "the dirty fixture must draw findings, or the identity proves nothing"
        );
        assert_eq!(
            emit_ags4_unchecked(dirty(), opts.edition).unwrap(),
            judged.bytes,
            "dirty build: the judge must not have been shaping the bytes"
        );
    }

    /// #858: a zero-group build refuses through the unchecked door exactly
    /// as through the judged one, worded identically — the refusal lives in
    /// `assemble`, upstream of the judge, and must not drift between doors.
    #[test]
    fn unchecked_zero_group_build_fails_like_the_judged_door() {
        let Err(judged) = emit_ags4(
            &[],
            &EmitOpts {
                mode: EmitMode::Report,
                ..EmitOpts::default()
            },
        ) else {
            panic!("a zero-group judged build must refuse");
        };
        let Err(unchecked) = emit_ags4_unchecked(vec![], DictVersion::V4_1_1) else {
            panic!("a zero-group unchecked build must refuse");
        };
        assert_eq!(unchecked.to_string(), judged.to_string());
    }

    #[test]
    fn autofix_pads_a_string_numeric() {
        // The flagship default-mode behaviour: a string "12.3" under a
        // 2DP heading is non-compliant (Rule 8), so AutoFix's safe
        // ReformatNumeric fix pads it to "12.30" and reports the fix.
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
            units: None,
            types: None,
            rows: vec![vec![c("BH01"), c("12.3")]],
        };
        let r = emit_ags4(&[proj(), loca], &EmitOpts::default()).unwrap();
        let text = String::from_utf8(r.bytes).unwrap();
        assert!(r.fixes_applied >= 1, "AutoFix should apply >=1 safe fix");
        assert!(
            text.contains("\"12.30\""),
            "AutoFix should pad to 2DP, got:\n{text}"
        );
        assert!(
            !text.contains("\"12.3\""),
            "the un-padded value should be gone, got:\n{text}"
        );
    }

    /// A kept cell is spared the repair and still reported; the same text
    /// under another heading, and another value under the same heading, are
    /// repaired as ever (#1278).
    #[test]
    fn autofix_leaves_a_kept_cell_as_written_and_repairs_the_rest() {
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into(), "LOCA_NATE".into()],
            units: None,
            types: None,
            rows: vec![
                vec![c("BH01"), c("8.555"), c("8.555")],
                vec![c("BH02"), c("12.3"), c("1.00")],
            ],
        };
        let mut kept = KeptCells::new();
        kept.insert("LOCA", "LOCA_GL", "8.555");
        let r = emit_ags4_keeping(&[proj(), loca], &EmitOpts::default(), &kept).unwrap();
        let written = parse_bytes(&r.bytes, encoding_rs::UTF_8).unwrap();
        let g = &written.groups["LOCA"];
        let at = |row: usize, h: &str| g.cell(g.col(h).unwrap(), row).unwrap();
        assert_eq!(at(0, "LOCA_GL"), "8.555", "kept");
        assert_ne!(at(0, "LOCA_NATE"), "8.555", "same text, not kept");
        assert_eq!(at(1, "LOCA_GL"), "12.30", "same heading, not kept");
        assert_eq!(r.fixes_applied, 2, "LOCA_NATE's 8.555 and LOCA_GL's 12.3");
        let kept_findings: Vec<_> = r
            .findings
            .values()
            .flatten()
            .filter(|f| f.desc.contains("8.555"))
            .collect();
        assert_eq!(kept_findings.len(), 1, "the kept cell is still reported");
    }

    #[test]
    fn round_trips_through_the_parser() {
        // Build -> parse -> the groups + rows survive.
        let r = emit_ags4(
            &[proj()],
            &EmitOpts {
                mode: EmitMode::Report,
                ..Default::default()
            },
        )
        .unwrap();
        let parsed = parse_bytes(&r.bytes, encoding_rs::UTF_8).unwrap();
        assert!(
            parsed.groups.contains_key("PROJ"),
            "PROJ group should survive the round trip"
        );
    }

    fn loca() -> GroupInput {
        GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
            units: None,
            types: None,
            rows: vec![vec![c("BH01"), c(12.3)]],
        }
    }

    /// Four of five is an ERROR naming the gaps, and zero of five is `None`.
    ///
    /// These are different answers to different questions and they used to be
    /// the same one: the old rule minted a stamp on issue+date and let the other
    /// three default to `""`, so "I forgot the producer" and "I meant not to
    /// stamp a TRAN" both produced a file, one of them silently wrong.
    #[test]
    fn a_partial_stamp_is_an_error_but_an_empty_one_is_simply_no_tran() {
        let none = TranStamp::from_parts(None, None, None, None, None, None, None).unwrap();
        assert!(none.is_none(), "nothing stated means no TRAN, not an error");

        let err = TranStamp::from_parts(
            Some("1".into()),
            Some("2026-07-30".into()),
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(err.missing, ["producer", "recipient", "status"]);
        // The message must name the gaps: a caller four-fifths of the way there
        // needs to know WHICH, not merely that something is wrong.
        let msg = err.to_string();
        for m in ["producer", "recipient", "status"] {
            assert!(msg.contains(m), "message should name {m}: {msg}");
        }

        // Whitespace is not a value — " " in a REQUIRED cell is still a Rule 10b
        // failure, so it counts as missing rather than sneaking past the check.
        let blank = TranStamp::from_parts(
            Some("1".into()),
            Some("2026-07-30".into()),
            Some("   ".into()),
            Some("r".into()),
            Some("s".into()),
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(blank.missing, ["producer"]);
    }

    /// `desc`/`rem` reach the stamp through the boundary adapter, stay outside
    /// the all-five rule, and cannot be stated on their own.
    ///
    /// They had no parameter here at all, so every surface that did not repeat
    /// the `with_description`/`with_remarks` trick after the fold dropped them
    /// silently — which was Python on both merge and build, and the CLI, which
    /// had no flags for them either (#730). The seam claimed to be the single
    /// owner of stamp policy; it now is.
    #[test]
    fn description_and_remarks_cross_the_boundary_without_joining_the_five() {
        let five = || {
            (
                Some("1".to_string()),
                Some("2026-07-30".to_string()),
                Some("p".to_string()),
                Some("r".to_string()),
                Some("s".to_string()),
            )
        };
        let (i, d, p, r, st) = five();
        let stamp = TranStamp::from_parts(i, d, p, r, st, Some("DESC".into()), Some("REM".into()))
            .unwrap()
            .expect("five parts is a stamp");
        assert_eq!(stamp.desc.as_deref(), Some("DESC"));
        assert_eq!(stamp.rem.as_deref(), Some("REM"));

        // Optional means optional: five parts and neither of these is complete.
        let (i, d, p, r, st) = five();
        let bare = TranStamp::from_parts(i, d, p, r, st, None, None)
            .unwrap()
            .expect("five parts is still a stamp without them");
        assert_eq!(bare.desc, None);
        assert_eq!(bare.rem, None);

        // Whitespace is not a value here either — consistent with the five.
        let (i, d, p, r, st) = five();
        let blankish =
            TranStamp::from_parts(i, d, p, r, st, Some("  ".into()), Some(String::new()))
                .unwrap()
                .unwrap();
        assert_eq!(blankish.desc, None, "whitespace is not a description");
        assert_eq!(blankish.rem, None, "empty is not a remark");

        // A description with no transmission behind it is a PARTIAL stamp, not
        // an absent one. Returning None would discard what the caller wrote and
        // read identically to not asking for a TRAN at all.
        let err = TranStamp::from_parts(None, None, None, None, None, Some("DESC".into()), None)
            .unwrap_err();
        assert_eq!(
            err.missing,
            ["issue", "date", "producer", "recipient", "status"]
        );

        // ...but nothing stated anywhere is still simply no TRAN.
        assert!(
            TranStamp::from_parts(None, None, None, None, None, None, None)
                .unwrap()
                .is_none()
        );
    }

    /// Every distinct value lands in its own heading, and the three derivable
    /// cells are filled by the emitter.
    ///
    /// Five same-typed fields in a row are a transposition waiting to happen —
    /// swap two and nothing fails to compile. Distinct sentinel values make a
    /// swap visible. The `TRAN_AGS`/`DLIM`/`RCON` assertions pin the other half
    /// of the contract: the caller CANNOT state them, so the engine must.
    #[test]
    fn each_tran_value_lands_in_its_own_heading_and_the_rest_are_derived() {
        let stamp = TranStamp::new("ISNO-1", "2026-07-30", "PROD-2", "RECV-3", "STAT-4")
            .with_description("DESC-5")
            .with_remarks("REM-6");
        let res = emit_ags4(
            &[proj(), loca()],
            &EmitOpts {
                synthesise_metadata: true,
                tran: Some(stamp),
                ..Default::default()
            },
        )
        .unwrap();
        let text = String::from_utf8(res.bytes).unwrap();
        let tran = text
            .lines()
            .skip_while(|l| !l.contains("\"TRAN\""))
            .take(6)
            .collect::<Vec<_>>()
            .join("\n");

        let headings: Vec<&str> = tran
            .lines()
            .find(|l| l.starts_with("\"HEADING\""))
            .unwrap()
            .split(',')
            .map(|c| c.trim_matches('"'))
            .collect();
        let data: Vec<&str> = tran
            .lines()
            .find(|l| l.starts_with("\"DATA\""))
            .unwrap()
            .split(',')
            .map(|c| c.trim_matches('"'))
            .collect();
        let cell = |h: &str| {
            let i = headings.iter().position(|x| *x == h).unwrap_or_else(|| {
                panic!("TRAN should carry {h}:\n{tran}");
            });
            data[i]
        };

        assert_eq!(cell("TRAN_ISNO"), "ISNO-1");
        assert_eq!(cell("TRAN_DATE"), "2026-07-30");
        assert_eq!(cell("TRAN_PROD"), "PROD-2");
        assert_eq!(cell("TRAN_RECV"), "RECV-3");
        assert_eq!(cell("TRAN_STAT"), "STAT-4");
        assert_eq!(cell("TRAN_DESC"), "DESC-5");
        assert_eq!(cell("TRAN_REM"), "REM-6");
        // Derived, not stated: absent from TranStamp entirely.
        assert!(!cell("TRAN_AGS").is_empty(), "the edition must be filled");
        assert_eq!(cell("TRAN_DLIM"), "|");
        assert_eq!(cell("TRAN_RCON"), "+");
    }

    // --- dictionary heading order (#993, #994) ------------------------------

    /// `code`'s HEADING, UNIT and DATA rows as the emitted bytes re-parse.
    fn emitted_group(bytes: &[u8], code: &str) -> (Vec<String>, Vec<String>, Vec<Vec<String>>) {
        let p = parse_bytes(bytes, encoding_rs::UTF_8).unwrap();
        let g = &p.groups[code];
        let rows = g
            .rows
            .iter()
            .map(|r| {
                (0..g.headings.len())
                    .map(|i| g.value_at(r, i).unwrap_or_default().to_string())
                    .collect()
            })
            .collect();
        (g.headings.clone(), g.units.clone(), rows)
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    const RULE_7: &str = "AGS Format Rule 7";

    #[test]
    fn caller_columns_are_written_in_dictionary_order_with_their_cells() {
        // LOCA_TYPE precedes LOCA_FDEP in the dictionary; the caller had them
        // the other way round. Every row of the section must move together.
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: strings(&["LOCA_ID", "LOCA_FDEP", "LOCA_TYPE"]),
            units: None,
            types: None,
            rows: vec![vec![c("BH1"), c(10.0), c("CP")]],
        };
        let opts = EmitOpts {
            mode: EmitMode::Report,
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), loca], &opts).unwrap();
        let (headings, units, rows) = emitted_group(&r.bytes, "LOCA");
        assert_eq!(headings, strings(&["LOCA_ID", "LOCA_TYPE", "LOCA_FDEP"]));
        assert_eq!(units, strings(&["", "", "m"]));
        assert_eq!(rows, vec![strings(&["BH1", "CP", "10.00"])]);
        assert!(!r.findings.contains_key(RULE_7), "{:?}", r.findings);
    }

    #[test]
    fn a_stamped_tran_with_description_and_remarks_is_in_dictionary_order() {
        // #993: TRAN_DESC used to be appended after TRAN_RCON.
        let stamp = stamp().with_description("what").with_remarks("why");
        let opts = EmitOpts {
            synthesise_metadata: true,
            tran: Some(stamp),
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), loca()], &opts).unwrap();
        let (headings, _, _) = emitted_group(&r.bytes, "TRAN");
        assert_eq!(
            headings,
            strings(&[
                "TRAN_ISNO",
                "TRAN_DATE",
                "TRAN_PROD",
                "TRAN_STAT",
                "TRAN_DESC",
                "TRAN_AGS",
                "TRAN_RECV",
                "TRAN_DLIM",
                "TRAN_RCON",
                "TRAN_REM",
            ])
        );
        assert!(r.findings.is_empty(), "{:?}", r.findings);
    }

    #[test]
    fn unknown_headings_follow_the_standard_ones_in_arrival_order() {
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: strings(&["LOCA_XTRB", "LOCA_ID", "LOCA_XTRA", "LOCA_TYPE"]),
            units: None,
            types: None,
            rows: vec![vec![c("b"), c("BH1"), c("a"), c("CP")]],
        };
        let opts = EmitOpts {
            mode: EmitMode::Report,
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), loca], &opts).unwrap();
        let (headings, _, rows) = emitted_group(&r.bytes, "LOCA");
        assert_eq!(
            headings,
            strings(&["LOCA_ID", "LOCA_TYPE", "LOCA_XTRB", "LOCA_XTRA"])
        );
        assert_eq!(rows, vec![strings(&["BH1", "CP", "b", "a"])]);
    }

    #[test]
    fn a_dict_defined_heading_listed_in_dict_order_passes_rule_7() {
        let dict = GroupInput {
            code: "DICT".into(),
            headings: strings(&[
                "DICT_TYPE",
                "DICT_GRP",
                "DICT_HDNG",
                "DICT_STAT",
                "DICT_DTYP",
                "DICT_DESC",
            ]),
            units: None,
            types: None,
            rows: vec![vec![
                c("HEADING"),
                c("LOCA"),
                c("LOCA_XTRA"),
                c("OTHER"),
                c("X"),
                c("An extra heading"),
            ]],
        };
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: strings(&["LOCA_XTRA", "LOCA_TYPE", "LOCA_ID"]),
            units: None,
            types: None,
            rows: vec![vec![c("x"), c("CP"), c("BH1")]],
        };
        let opts = EmitOpts {
            mode: EmitMode::Report,
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), dict, loca], &opts).unwrap();
        let (headings, _, _) = emitted_group(&r.bytes, "LOCA");
        assert_eq!(headings, strings(&["LOCA_ID", "LOCA_TYPE", "LOCA_XTRA"]));
        assert!(!r.findings.contains_key(RULE_7), "{:?}", r.findings);
    }

    // --- user-defined headings in DICT order (#1391) -------------------------

    /// TRET's own headings, as the issue names them, against their values.
    /// `SLEN`, `CMC` and `VSTC` are user-defined: the DICT below lists them in
    /// that order, while the standard ones are `TESN`, `SDIA`, `IMC`, `FMC`.
    const TRET_CELLS: [(&str, &str); 7] = [
        ("TRET_TESN", "1"),
        ("TRET_SDIA", "38.00"),
        ("TRET_SLEN", "76.00"),
        ("TRET_IMC", "21"),
        ("TRET_FMC", "19"),
        ("TRET_CMC", "20"),
        ("TRET_VSTC", "4"),
    ];

    /// Where Rules 7, 9 and 18a put them: standard in dictionary order, then
    /// user-defined in DICT order.
    const TRET_WRITTEN: [&str; 7] = [
        "TRET_TESN",
        "TRET_SDIA",
        "TRET_IMC",
        "TRET_FMC",
        "TRET_SLEN",
        "TRET_CMC",
        "TRET_VSTC",
    ];

    /// A complete, valid build whose TRET frame carries its own headings in
    /// `order` (after the inherited keys), with the DICT declaring the three
    /// user-defined ones LAST, after the group it orders — the case a
    /// streaming emitter can only get right by reading the DICT ahead.
    fn tret_build(order: &[&str]) -> Vec<GroupInput> {
        let group = |code: &str, cols: &[(&str, &str)]| GroupInput {
            code: code.into(),
            headings: cols.iter().map(|(h, _)| (*h).to_string()).collect(),
            units: None,
            types: None,
            rows: vec![cols.iter().map(|(_, v)| c(*v)).collect()],
        };
        let samp: [(&str, &str); 5] = [
            ("LOCA_ID", "BH1"),
            ("SAMP_TOP", "1.00"),
            ("SAMP_REF", "1"),
            ("SAMP_TYPE", "U"),
            ("SAMP_ID", "S1"),
        ];
        let spec: Vec<(&str, &str)> = samp
            .iter()
            .copied()
            .chain([("SPEC_REF", "1"), ("SPEC_DPTH", "1.10")])
            .collect();
        let tret: Vec<(&str, &str)> = spec
            .iter()
            .copied()
            .chain(order.iter().map(|h| {
                *TRET_CELLS
                    .iter()
                    .find(|(name, _)| name == h)
                    .expect("a TRET heading")
            }))
            .collect();
        let declare = |h: &str, dtyp: &str, unit: &str, desc: &str| {
            vec![
                c("HEADING"),
                c("TRET"),
                c(h),
                c("OTHER"),
                c(dtyp),
                c(desc),
                c(unit),
                c(""),
                c(""),
                c(""),
            ]
        };
        let dict = GroupInput {
            code: "DICT".into(),
            headings: strings(&[
                "DICT_TYPE",
                "DICT_GRP",
                "DICT_HDNG",
                "DICT_STAT",
                "DICT_DTYP",
                "DICT_DESC",
                "DICT_UNIT",
                "DICT_EXMP",
                "DICT_PGRP",
                "DICT_REM",
            ]),
            units: None,
            types: None,
            rows: vec![
                declare("TRET_SLEN", "2DP", "mm", "Specimen length after trimming"),
                declare("TRET_CMC", "X", "%", "Water content after consolidation"),
                declare("TRET_VSTC", "X", "", "Test cell reference"),
            ],
        };
        vec![
            group("PROJ", &[("PROJ_ID", "P1")]),
            group("LOCA", &[("LOCA_ID", "BH1")]),
            group("SAMP", &samp),
            group("TREG", &spec),
            group("TRET", &tret),
            dict,
        ]
    }

    /// The issue's two frames: its own example's order, and that reversed.
    fn tret_orders() -> [Vec<&'static str>; 2] {
        let forward: Vec<&str> = TRET_CELLS.iter().map(|(h, _)| *h).collect();
        let reversed = forward.iter().rev().copied().collect();
        [forward, reversed]
    }

    fn tret_opts(mode: EmitMode) -> EmitOpts {
        EmitOpts {
            mode,
            synthesise_metadata: true,
            tran: Some(stamp()),
            ..EmitOpts::default()
        }
    }

    /// TRET's own headings, after its inherited keys, as `bytes` wrote them.
    fn tret_written(bytes: &[u8]) -> Vec<String> {
        emitted_group(bytes, "TRET")
            .0
            .into_iter()
            .filter(|h| h.starts_with("TRET_"))
            .collect()
    }

    /// The reversed frame wrote `VSTC, CMC, SLEN` and failed Rule 7 before
    /// this: user-defined headings went out in arrival order.
    #[test]
    fn user_defined_headings_follow_the_dict_in_every_mode() {
        for order in tret_orders() {
            for mode in [EmitMode::Report, EmitMode::AutoFix, EmitMode::Strict] {
                let r = emit_ags4(&tret_build(&order), &tret_opts(mode))
                    .unwrap_or_else(|e| panic!("{order:?} {mode:?}: {e}"));
                assert_eq!(tret_written(&r.bytes), TRET_WRITTEN, "{order:?} {mode:?}");
                assert!(
                    r.findings.is_empty(),
                    "{order:?} {mode:?}: {:?}",
                    r.findings
                );
            }
        }
    }

    /// Each cell moves with its heading, UNIT and TYPE rows included.
    #[test]
    fn a_reordered_user_defined_heading_keeps_its_cells() {
        let reversed = &tret_orders()[1];
        let r = emit_ags4(&tret_build(reversed), &tret_opts(EmitMode::Report)).unwrap();
        let (headings, units, rows) = emitted_group(&r.bytes, "TRET");
        let at = |h: &str| headings.iter().position(|x| x == h).unwrap();
        for (h, v) in TRET_CELLS {
            assert_eq!(rows[0][at(h)], v, "{h}");
        }
        assert_eq!(units[at("TRET_SLEN")], "mm");
        assert_eq!(units[at("TRET_CMC")], "%");
    }

    /// The other cell doors write the same bytes: the consuming one, and the
    /// unchecked one (whose bytes are the judged Report build's).
    #[test]
    fn every_cell_door_orders_user_defined_headings_by_the_dict() {
        let reversed = &tret_orders()[1];
        let judged = emit_ags4(&tret_build(reversed), &tret_opts(EmitMode::Report))
            .unwrap()
            .bytes;
        let owned = emit_ags4_owned(tret_build(reversed), &tret_opts(EmitMode::Report))
            .unwrap()
            .bytes;
        assert_eq!(owned, judged);
        let bare = EmitOpts {
            mode: EmitMode::Report,
            ..EmitOpts::default()
        };
        let unchecked = emit_ags4_unchecked(tret_build(reversed), bare.edition).unwrap();
        assert_eq!(
            unchecked,
            emit_ags4(&tret_build(reversed), &bare).unwrap().bytes
        );
        assert_eq!(tret_written(&unchecked), TRET_WRITTEN);
    }

    /// The writer door Excel import uses orders by the same function: the
    /// DICT read from the groups it is given, each cell moved with its
    /// heading, and nothing filled (#1394).
    #[test]
    fn the_ordering_writer_door_orders_as_build_does() {
        let reversed = &tret_orders()[1];
        let groups = tret_build(reversed);
        let rows: Vec<Vec<Vec<String>>> = groups
            .iter()
            .map(|g| {
                g.rows
                    .iter()
                    .map(|r| r.iter().map(|v| format_cell(v, "X")).collect())
                    .collect()
            })
            .collect();
        let views: Vec<EmitGroup<'_>> = groups
            .iter()
            .zip(&rows)
            .map(|(g, rows)| EmitGroup {
                code: &g.code,
                headings: g.headings.iter().map(String::as_str).collect(),
                units: Vec::new(),
                types: Vec::new(),
                rows,
            })
            .collect();
        let mut out = Vec::new();
        write_ags4_in_dictionary_order(&mut out, &views).unwrap();
        assert_eq!(tret_written(&out), TRET_WRITTEN);
        let (headings, units, written) = emitted_group(&out, "TRET");
        let at = |h: &str| headings.iter().position(|x| x == h).unwrap();
        for (h, v) in TRET_CELLS {
            assert_eq!(written[0][at(h)], v, "{h}");
        }
        assert!(units.iter().all(String::is_empty), "{units:?}");
    }

    /// A heading the DICT does not list keeps its arrival order, after the
    /// ones it does; Rule 9 still reports it.
    #[test]
    fn an_undeclared_heading_follows_the_declared_ones_in_arrival_order() {
        let mut groups = tret_build(&["TRET_VSTC", "TRET_CMC", "TRET_SLEN", "TRET_TESN"]);
        let tret = groups.iter_mut().find(|g| g.code == "TRET").unwrap();
        tret.headings.insert(7, "TRET_XTRB".into());
        tret.headings.insert(9, "TRET_XTRA".into());
        tret.rows[0].insert(7, c("b"));
        tret.rows[0].insert(9, c("a"));
        let r = emit_ags4(&groups, &tret_opts(EmitMode::Report)).unwrap();
        assert_eq!(
            tret_written(&r.bytes),
            strings(&[
                "TRET_TESN",
                "TRET_SLEN",
                "TRET_CMC",
                "TRET_VSTC",
                "TRET_XTRB",
                "TRET_XTRA"
            ])
        );
        assert!(
            r.findings.contains_key("AGS Format Rule 9"),
            "{:?}",
            r.findings
        );
    }

    /// A group only the DICT defines is put in the order the DICT lists its
    /// headings; with no DICT it is still left as given (above).
    #[test]
    fn a_dict_defined_group_is_written_in_dict_order() {
        let r = emit_ags4(
            &[
                proj(),
                loca_with(&["LOCA_ID"], &["BH1"]),
                GroupInput {
                    code: "XLAB".into(),
                    headings: strings(&["XLAB_VAL", "LOCA_ID"]),
                    units: None,
                    types: None,
                    rows: vec![vec![c("1.5"), c("BH1")]],
                },
                dict_of(&[
                    ["GROUP", "XLAB", "", ""],
                    ["HEADING", "XLAB", "LOCA_ID", "KEY"],
                    ["HEADING", "XLAB", "XLAB_VAL", "OTHER"],
                ]),
            ],
            &EmitOpts {
                mode: EmitMode::Report,
                ..EmitOpts::default()
            },
        )
        .unwrap();
        let (headings, _, rows) = emitted_group(&r.bytes, "XLAB");
        assert_eq!(headings, strings(&["LOCA_ID", "XLAB_VAL"]));
        assert_eq!(rows, vec![strings(&["BH1", "1.5"])]);
        assert!(!r.findings.contains_key(RULE_7), "{:?}", r.findings);
    }

    #[test]
    fn an_unknown_group_and_a_ragged_group_are_left_as_given() {
        // Nothing to order an unknown group by, and a row narrower than its
        // HEADING row has no well-defined permutation — both are the validity
        // mode's to report, not the emitter's to guess at.
        let custom = GroupInput {
            code: "ZZZZ".into(),
            headings: strings(&["ZZZZ_B", "ZZZZ_A"]),
            units: None,
            types: None,
            rows: vec![vec![c("b"), c("a")]],
        };
        let ragged = GroupInput {
            code: "LOCA".into(),
            headings: strings(&["LOCA_ID", "LOCA_FDEP", "LOCA_TYPE"]),
            units: None,
            types: None,
            rows: vec![vec![c("BH1"), c(1.0)]],
        };
        let opts = EmitOpts {
            mode: EmitMode::Report,
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), custom, ragged], &opts).unwrap();
        assert_eq!(
            emitted_group(&r.bytes, "ZZZZ").0,
            strings(&["ZZZZ_B", "ZZZZ_A"])
        );
        assert_eq!(
            emitted_group(&r.bytes, "LOCA").0,
            strings(&["LOCA_ID", "LOCA_FDEP", "LOCA_TYPE"])
        );
    }

    /// A DICT of `(TYPE, GRP, HDNG, STAT)` rows.
    fn dict_of(rows: &[[&str; 4]]) -> GroupInput {
        GroupInput {
            code: "DICT".into(),
            headings: strings(&["DICT_TYPE", "DICT_GRP", "DICT_HDNG", "DICT_STAT"]),
            units: None,
            types: None,
            rows: rows
                .iter()
                .map(|r| r.iter().map(|v| c(*v)).collect())
                .collect(),
        }
    }

    fn loca_with(headings: &[&str], row: &[&str]) -> GroupInput {
        GroupInput {
            code: "LOCA".into(),
            headings: strings(headings),
            units: None,
            types: None,
            rows: vec![row.iter().map(|v| c(*v)).collect()],
        }
    }

    fn with_dict_rows(dict_rows: DictRows) -> EmitOpts {
        EmitOpts {
            mode: EmitMode::Report,
            dict_rows,
            ..EmitOpts::default()
        }
    }

    /// Every finding as `(rule, line-free desc)` — line numbers move when
    /// DICT does, so the promise is compared on what is reported.
    fn reported(f: &Findings) -> BTreeSet<(String, String)> {
        f.iter()
            .flat_map(|(rule, items)| items.iter().map(move |x| (rule.clone(), x.desc.clone())))
            .collect()
    }

    #[test]
    fn prune_keeps_only_the_user_rows_the_output_uses() {
        let inputs = || {
            vec![
                proj(),
                dict_of(&[
                    ["HEADING", "LOCA", "LOCA_ID", "OTHER"], // standard: dropped
                    ["GROUP", "LOCA", "", ""],               // standard group: dropped
                    ["HEADING", "LOCA", "LOCA_XTRA", "OTHER"], // used: kept
                    ["HEADING", "LOCA", "LOCA_GONE", "OTHER"], // unused: dropped
                    ["HEADING", "PROJ", "PROJ_NAME", "OTHER"], // standard: dropped
                ]),
                loca_with(&["LOCA_ID", "LOCA_XTRA"], &["BH1", "x"]),
            ]
        };
        let keep = emit_ags4(&inputs(), &with_dict_rows(DictRows::Keep)).unwrap();
        let prune = emit_ags4(&inputs(), &with_dict_rows(DictRows::Prune)).unwrap();
        let (_, _, rows) = emitted_group(&prune.bytes, "DICT");
        assert_eq!(
            rows,
            vec![strings(&["HEADING", "LOCA", "LOCA_XTRA", "OTHER"])]
        );
        // Pruning never adds a finding.
        let added: Vec<_> = reported(&prune.findings)
            .difference(&reported(&keep.findings))
            .cloned()
            .collect();
        assert!(added.is_empty(), "prune added {added:?}");
        // The DICT is written after the caller's last group.
        let order = parse_bytes(&prune.bytes, encoding_rs::UTF_8)
            .unwrap()
            .group_order;
        assert_eq!(order, strings(&["PROJ", "LOCA", "DICT"]));
    }

    #[test]
    fn keep_is_the_default_and_writes_dict_as_given() {
        let inputs = vec![
            proj(),
            dict_of(&[["HEADING", "PROJ", "PROJ_NAME", "OTHER"]]),
        ];
        let default = emit_ags4(
            &inputs,
            &EmitOpts {
                mode: EmitMode::Report,
                ..EmitOpts::default()
            },
        )
        .unwrap();
        let keep = emit_ags4(&inputs, &with_dict_rows(DictRows::Keep)).unwrap();
        assert_eq!(default.bytes, keep.bytes);
        assert_eq!(
            emitted_group(&keep.bytes, "DICT").2,
            vec![strings(&["HEADING", "PROJ", "PROJ_NAME", "OTHER"])]
        );
    }

    #[test]
    fn prune_omits_a_dict_left_empty_when_rule_18_does_not_need_it() {
        let inputs = vec![
            proj(),
            dict_of(&[
                ["HEADING", "PROJ", "PROJ_NAME", "OTHER"],
                ["HEADING", "ZZZZ", "ZZZZ_ID", "KEY"], // a group the output lacks
            ]),
        ];
        let r = emit_ags4(&inputs, &with_dict_rows(DictRows::Prune)).unwrap();
        let order = parse_bytes(&r.bytes, encoding_rs::UTF_8)
            .unwrap()
            .group_order;
        assert_eq!(order, strings(&["PROJ"]));
    }

    #[test]
    fn prune_keeps_the_dict_whole_when_rule_18_still_needs_one() {
        // LOCA_XTRA is non-standard and the DICT never declared it, so Rule 9
        // fires either way; omitting the DICT would add a Rule 18 finding.
        let inputs = || {
            vec![
                proj(),
                dict_of(&[["HEADING", "LOCA", "LOCA_ID", "KEY"]]),
                loca_with(&["LOCA_ID", "LOCA_XTRA"], &["BH1", "x"]),
            ]
        };
        let keep = emit_ags4(&inputs(), &with_dict_rows(DictRows::Keep)).unwrap();
        let prune = emit_ags4(&inputs(), &with_dict_rows(DictRows::Prune)).unwrap();
        assert_eq!(
            emitted_group(&prune.bytes, "DICT").2,
            vec![strings(&["HEADING", "LOCA", "LOCA_ID", "KEY"])]
        );
        assert_eq!(reported(&prune.findings), reported(&keep.findings));
    }

    #[test]
    fn prune_keeps_the_home_rows_of_a_borrowed_user_heading() {
        // ZZZZ_REF is borrowed into LOCA from a user group the output does not
        // carry; Rule 19b looks ZZZZ up in the DICT, so its rows stay.
        let inputs = || {
            vec![
                proj(),
                dict_of(&[
                    ["GROUP", "ZZZZ", "", ""],
                    ["HEADING", "ZZZZ", "ZZZZ_REF", "OTHER"],
                    ["HEADING", "LOCA", "ZZZZ_REF", "OTHER"],
                ]),
                loca_with(&["LOCA_ID", "ZZZZ_REF"], &["BH1", "r"]),
            ]
        };
        let keep = emit_ags4(&inputs(), &with_dict_rows(DictRows::Keep)).unwrap();
        let prune = emit_ags4(&inputs(), &with_dict_rows(DictRows::Prune)).unwrap();
        assert_eq!(emitted_group(&prune.bytes, "DICT").2.len(), 3);
        assert_eq!(reported(&prune.findings), reported(&keep.findings));
    }

    #[test]
    fn dict_rows_tokens_round_trip_and_refuse_the_unknown() {
        for m in DictRows::ALL {
            assert_eq!(m.as_str().parse::<DictRows>().unwrap(), m);
        }
        assert_eq!(" Prune ".parse::<DictRows>().unwrap(), DictRows::Prune);
        let err = "trim".parse::<DictRows>().unwrap_err();
        assert!(err.contains("keep, prune"), "{err}");
        assert_eq!(DictRows::default(), DictRows::Keep);
    }

    fn stamp() -> TranStamp {
        TranStamp::new(
            "1",
            "2026-07-30",
            "Acme Ground Engineering",
            "Client Ltd",
            "FINAL",
        )
    }

    /// Opting in WITH a stamp yields a valid file in one call. The
    /// `..Default::default()` spread is deliberate: this must keep passing if
    /// other defaults move.
    #[test]
    fn autofix_synthesises_missing_metadata_groups_when_asked() {
        let opts = EmitOpts {
            synthesise_metadata: true,
            tran: Some(stamp()),
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), loca()], &opts).unwrap();
        let text = String::from_utf8(r.bytes.clone()).unwrap();
        for g in ["TRAN", "UNIT", "TYPE"] {
            assert!(
                text.contains(&format!("\"GROUP\",\"{g}\"")),
                "opted-in AutoFix should synthesise the {g} group, got:\n{text}"
            );
        }
        // The synthesized file is valid — no error-severity findings.
        let errors = r
            .findings
            .values()
            .flatten()
            .filter(|f| f.severity == Severity::Error)
            .count();
        assert_eq!(
            errors, 0,
            "synthesised build should be error-free, findings:\n{:?}",
            r.findings
        );
    }

    /// The TRAN row carries the CALLER's values, not placeholders.
    ///
    /// Guards the actual defect: a stub reading `TBC`/`1900-01-01` SATISFIES
    /// Rule 14, so a recipient cannot distinguish an invented transmission from
    /// a real one. Asserting the absence of those two literals is the point —
    /// if they ever come back, this file is lying again and passing while it
    /// does.
    #[test]
    fn synthesised_tran_carries_caller_values_not_placeholders() {
        let opts = EmitOpts {
            synthesise_metadata: true,
            tran: Some(stamp()),
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), loca()], &opts).unwrap();
        let text = String::from_utf8(r.bytes).unwrap();
        for v in [
            "2026-07-30",
            "Acme Ground Engineering",
            "Client Ltd",
            "FINAL",
        ] {
            assert!(text.contains(v), "TRAN should carry {v:?}, got:\n{text}");
        }
        assert!(
            !text.contains("TBC") && !text.contains("1900-01-01"),
            "no placeholder may survive into a synthesised TRAN, got:\n{text}"
        );
    }

    /// Synthesis WITHOUT a stamp mints no TRAN and lets Rule 14 report it.
    ///
    /// The honest half of the contract: the engine cannot know who transmitted
    /// what to whom, so it declines to say. A caller who wants a clean file
    /// supplies the transmission; a caller who does not gets told what is
    /// missing rather than handed a fiction that validates.
    #[test]
    fn synthesis_without_a_stamp_omits_tran_and_reports_rule_14() {
        let opts = EmitOpts {
            synthesise_metadata: true,
            tran: None,
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), loca()], &opts).unwrap();
        let text = String::from_utf8(r.bytes.clone()).unwrap();
        assert!(
            !text.contains("\"GROUP\",\"TRAN\""),
            "no TRAN may be invented without a stamp, got:\n{text}"
        );
        assert!(
            r.findings.contains_key("AGS Format Rule 14"),
            "the missing TRAN must be REPORTED, not silently absent: {:?}",
            r.findings
        );
        // UNIT/TYPE are still derivable, so they are still minted.
        for g in ["UNIT", "TYPE"] {
            assert!(
                text.contains(&format!("\"GROUP\",\"{g}\"")),
                "{g} is derivable and should still be synthesised, got:\n{text}"
            );
        }
    }

    /// The NEW default: `AutoFix` still fixes what the caller wrote, but does not
    /// invent groups they didn't. This is the behaviour change, so it is pinned
    /// directly rather than inferred from the opt-in test's absence.
    #[test]
    fn autofix_does_not_synthesise_by_default() {
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
            units: None,
            types: None,
            rows: vec![vec![c("BH01"), c(12.3)]],
        };
        let r = emit_ags4(&[proj(), loca], &EmitOpts::default()).unwrap();
        let text = String::from_utf8(r.bytes.clone()).unwrap();
        for g in ["TRAN", "UNIT", "TYPE"] {
            assert!(
                !text.contains(&format!("\"GROUP\",\"{g}\"")),
                "default AutoFix must not mint {g}, got:\n{text}"
            );
        }
        // And the gaps are REPORTED rather than silently filled — the whole
        // point of opting in is that the caller can see what they declined.
        let labels: Vec<&str> = r.findings.keys().map(String::as_str).collect();
        assert!(
            labels.iter().any(|l| l.contains("Rule 14"))
                && labels.iter().any(|l| l.contains("Rule 15"))
                && labels.iter().any(|l| l.contains("Rule 17")),
            "missing catalogs should surface as findings, got: {labels:?}"
        );
    }

    #[test]
    fn autofix_synthesises_abbr_for_pa_codes_when_asked() {
        // A PA-coded value (LOCA_TYPE is a PA heading) needs an ABBR definition
        // (Rule 16); AutoFix mints ABBR covering exactly the codes used, and the
        // file is valid.
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_TYPE".into()],
            units: None,
            types: None,
            rows: vec![vec![c("BH01"), c("TP")]],
        };
        let opts = EmitOpts {
            synthesise_metadata: true,
            // Stamped, so the file can reach error-free — this test is about
            // ABBR, and an unstamped build would fail on Rule 14 for unrelated
            // reasons (see `synthesis_without_a_stamp_omits_tran_...`).
            tran: Some(stamp()),
            ..EmitOpts::default()
        };
        let r = emit_ags4(&[proj(), loca], &opts).unwrap();
        let text = String::from_utf8(r.bytes.clone()).unwrap();
        assert!(
            text.contains("\"GROUP\",\"ABBR\""),
            "opted-in AutoFix should synthesise ABBR, got:\n{text}"
        );
        assert!(
            text.contains("\"DATA\",\"LOCA_TYPE\",\"TP\""),
            "ABBR should define LOCA_TYPE/TP, got:\n{text}"
        );
        let errors = r
            .findings
            .values()
            .flatten()
            .filter(|f| f.severity == Severity::Error)
            .count();
        assert_eq!(
            errors, 0,
            "PA-coded build should be error-free, findings:\n{:?}",
            r.findings
        );
    }

    /// Synthesis follows the opt-in, not the mode (#1069). A caller who asks
    /// for the derived groups gets them in Report too — without `AutoFix`'s
    /// value fixes, which is the combination the issue could not reach — and
    /// the caller's own groups are written exactly as Report writes them.
    #[test]
    fn report_mode_synthesises_when_asked_and_leaves_the_data_as_given() {
        let plain = emit_ags4(
            &[proj(), loca()],
            &EmitOpts {
                mode: EmitMode::Report,
                ..EmitOpts::default()
            },
        )
        .unwrap();
        let asked = emit_ags4(
            &[proj(), loca()],
            &EmitOpts {
                mode: EmitMode::Report,
                synthesise_metadata: true,
                tran: Some(stamp()),
                ..EmitOpts::default()
            },
        )
        .unwrap();
        let text = String::from_utf8(asked.bytes.clone()).unwrap();
        for g in ["TRAN", "UNIT", "TYPE"] {
            assert!(
                text.contains(&format!("\"GROUP\",\"{g}\"")),
                "opted-in Report should synthesise the {g} group, got:\n{text}"
            );
        }
        // Synthesised groups are written last, so the caller's groups are a
        // byte-for-byte prefix of the opted-in output: nothing was fixed.
        assert!(
            asked.bytes.starts_with(&plain.bytes),
            "Report must write the caller's groups unchanged before the synthesised ones"
        );
        assert!(asked.applied.is_empty() && asked.fixes_applied == 0);
        let errors = asked
            .findings
            .values()
            .flatten()
            .filter(|f| f.severity == Severity::Error)
            .count();
        assert_eq!(errors, 0, "findings:\n{:?}", asked.findings);
    }

    /// Strict judges the file synthesis completed, so an opted-in, stamped
    /// data-only build passes rather than being rejected for the very groups
    /// the caller asked to have minted (#1069).
    #[test]
    fn strict_mode_judges_the_synthesised_file_when_asked() {
        let r = emit_ags4(
            &[proj(), loca()],
            &EmitOpts {
                mode: EmitMode::Strict,
                synthesise_metadata: true,
                tran: Some(stamp()),
                ..EmitOpts::default()
            },
        );
        let r = r.expect("opted-in Strict should accept the synthesised file");
        let text = String::from_utf8(r.bytes).unwrap();
        assert!(text.contains("\"GROUP\",\"TRAN\""), "got:\n{text}");
    }

    #[test]
    fn report_mode_does_not_synthesize() {
        // Without the opt-in, Report leaves the file as given — a missing
        // TRAN is not minted (the flag, not the mode, decides: #1069).
        let r = emit_ags4(
            &[proj()],
            &EmitOpts {
                mode: EmitMode::Report,
                ..Default::default()
            },
        )
        .unwrap();
        let text = String::from_utf8(r.bytes).unwrap();
        assert!(
            !text.contains("\"GROUP\",\"TRAN\""),
            "Report must not synthesize TRAN, got:\n{text}"
        );
    }

    #[test]
    fn strict_mode_rejects_error_findings_and_accepts_a_clean_file() {
        // Pins the Strict gate: `count(severity == Error)` and `errors > 0`.
        // Without the opt-in nothing is synthesised, so a genuinely clean
        // fixture must carry PROJ + TRAN + the UNIT/TYPE catalogs itself
        // (mirroring `synthesise_metadata`).
        let strict = EmitOpts {
            mode: EmitMode::Strict,
            ..Default::default()
        };
        let cat = |code: &str, key: &str, desc: &str, syms: &[&str]| GroupInput {
            code: code.into(),
            headings: vec![key.into(), desc.into()],
            units: Some(vec![String::new(), String::new()]),
            types: Some(vec!["X".into(), "X".into()]),
            rows: syms.iter().map(|s| vec![c(*s), c(*s)]).collect(),
        };
        let tran = || GroupInput {
            code: "TRAN".into(),
            headings: [
                "TRAN_ISNO",
                "TRAN_DATE",
                "TRAN_PROD",
                "TRAN_STAT",
                "TRAN_AGS",
                "TRAN_RECV",
                "TRAN_DLIM",
                "TRAN_RCON",
            ]
            .map(String::from)
            .to_vec(),
            units: Some(
                ["", "yyyy-mm-dd", "", "", "", "", "", ""]
                    .map(String::from)
                    .to_vec(),
            ),
            types: Some(
                ["X", "DT", "X", "X", "X", "X", "X", "X"]
                    .map(String::from)
                    .to_vec(),
            ),
            rows: vec![vec![
                c("1"),
                c("1900-01-01"),
                c("TBC"),
                c("TBC"),
                c("4.1.1"),
                c("TBC"),
                c("|"),
                c("+"),
            ]],
        };
        let clean_file = || {
            vec![
                proj(),
                tran(),
                cat("UNIT", "UNIT_UNIT", "UNIT_DESC", &["yyyy-mm-dd"]),
                cat("TYPE", "TYPE_TYPE", "TYPE_DESC", &["DT", "ID", "X"]),
            ]
        };
        let clean = emit_ags4(&clean_file(), &strict);
        assert!(
            clean.is_ok(),
            "a complete file passes Strict, err: {:?}",
            clean.as_ref().err()
        );

        // The same file plus a duplicate-KEY LOCA (Rule 10a error) → Strict Err.
        let mut with_dup = clean_file();
        with_dup.push(GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into()],
            units: None,
            types: None,
            rows: vec![vec![c("BH01")], vec![c("BH01")]],
        });
        let bad = emit_ags4(&with_dup, &strict);
        assert!(
            matches!(bad, Err(EmitError::Invalid(_))),
            "error findings ⇒ Strict Err (was_ok={})",
            bad.is_ok()
        );
    }

    #[test]
    fn explicit_unit_override_wins_but_a_blank_one_falls_back_to_the_dict() {
        // LOCA_GL carries UNIT "m" in the dict. An explicit non-blank UNIT
        // override must WIN; a blank ("") override must FALL BACK to the dict —
        // pinning the `Some(s) if !s.trim().is_empty()` guard both ways.
        let base = |units: Option<Vec<String>>| GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
            units,
            types: None,
            rows: vec![vec![c("BH01"), c(12.3)]],
        };
        let opts = EmitOpts {
            mode: EmitMode::Report,
            ..Default::default()
        };
        let win = emit_ags4(
            &[proj(), base(Some(vec![String::new(), "furlong".into()]))],
            &opts,
        )
        .unwrap();
        let tw = String::from_utf8(win.bytes).unwrap();
        assert!(
            tw.contains("\"UNIT\",\"\",\"furlong\""),
            "explicit override wins, got:\n{tw}"
        );
        let fallback = emit_ags4(
            &[proj(), base(Some(vec![String::new(), String::new()]))],
            &opts,
        )
        .unwrap();
        let tf = String::from_utf8(fallback.bytes).unwrap();
        assert!(
            tf.contains("\"UNIT\",\"\",\"m\""),
            "blank override falls back to the dict, got:\n{tf}"
        );
    }

    /// `keep_blank_unit_type` writes a blank the caller gave as blank, TYPE
    /// included (which the writer would otherwise write as `X`), while a
    /// group with no overrides at all still fills (#1316).
    #[test]
    fn a_kept_blank_unit_or_type_is_written_blank_and_none_still_fills() {
        let loca = |units: Option<Vec<String>>, types: Option<Vec<String>>| GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_GL".into()],
            units,
            types,
            rows: vec![vec![c("BH01"), c("12.3")]],
        };
        let opts = EmitOpts {
            mode: EmitMode::Report,
            ..Default::default()
        };
        let mut kept = KeptCells::new();
        kept.keep_blank_unit_type();
        assert!(!kept.is_empty(), "a blank keep is something kept");
        let units = || Some(vec![String::new(), String::new()]);
        let types = || Some(vec!["ID".to_string(), String::new()]);
        let text = |groups: &[GroupInput], kept: &KeptCells| {
            String::from_utf8(emit_ags4_keeping(groups, &opts, kept).unwrap().bytes).unwrap()
        };

        let kept_out = text(&[proj(), loca(units(), types())], &kept);
        assert!(kept_out.contains("\"UNIT\",\"\",\"\"\r\n"), "{kept_out}");
        assert!(kept_out.contains("\"TYPE\",\"ID\",\"\"\r\n"), "{kept_out}");

        let filled = text(&[proj(), loca(units(), types())], &KeptCells::new());
        assert!(filled.contains("\"UNIT\",\"\",\"m\"\r\n"), "{filled}");
        assert!(filled.contains("\"TYPE\",\"ID\",\"2DP\"\r\n"), "{filled}");

        let none = text(&[proj(), loca(None, None)], &kept);
        assert!(none.contains("\"UNIT\",\"\",\"m\"\r\n"), "{none}");
        assert!(none.contains("\"TYPE\",\"ID\",\"2DP\"\r\n"), "{none}");
    }

    #[test]
    fn report_mode_emits_a_dt_string_verbatim_not_through_ags4_str() {
        // A DT-typed STRING with a `T00:00:00` tail: `ags4_str` would drop the
        // midnight time, but format_cell's `Value::String` arm emits strings
        // verbatim so the validity MODE owns canonicalisation. Report keeps it.
        let loca = GroupInput {
            code: "LOCA".into(),
            headings: vec!["LOCA_ID".into(), "LOCA_STAR".into()], // LOCA_STAR is DT
            units: None,
            types: None,
            rows: vec![vec![c("BH01"), c("2023-02-22T00:00:00")]],
        };
        let r = emit_ags4(
            &[proj(), loca],
            &EmitOpts {
                mode: EmitMode::Report,
                ..Default::default()
            },
        )
        .unwrap();
        let t = String::from_utf8(r.bytes).unwrap();
        assert!(
            t.contains("\"2023-02-22T00:00:00\""),
            "DT string stays verbatim in Report, got:\n{t}"
        );
    }

    #[test]
    fn collect_units_gathers_unit_rows_and_pu_columns_only() {
        // The rule is shared (`catalog::units_used`, #924); this pins it
        // THROUGH the OwnedGroup adapter — forge pins the same expected set
        // over the same logical input through its own Group adapter, which
        // is what "converged" means here. Only PU-typed columns contribute
        // data-cell units; blank PU cells are skipped.
        let g = OwnedGroup {
            code: "X".into(),
            headings: vec!["A".into(), "B".into()],
            units: vec!["m".into(), "UNIT".into()], // "m" kept; literal "UNIT" excluded
            types: vec!["PU".into(), "X".into()],   // col A is PU, col B is not
            rows: vec![
                vec!["kPa".into(), "notpu".into()], // kPa from the PU col; B ignored
                vec![String::new(), "blankpu".into()], // blank PU cell skipped
            ],
        };
        let units = collect_units(std::iter::once(&g));
        assert!(units.contains("m"), "UNIT-row value: {units:?}");
        assert!(units.contains("kPa"), "PU-column value: {units:?}");
        assert!(
            !units.contains("notpu"),
            "non-PU column must not contribute: {units:?}"
        );
        assert!(
            !units.contains(""),
            "blank PU cell must be skipped: {units:?}"
        );
        assert!(
            !units.contains("UNIT"),
            "the literal UNIT header excluded: {units:?}"
        );
    }

    #[test]
    fn collect_types_excludes_blanks_and_the_literal_type() {
        // `!t.is_empty() && t != "TYPE"` — a blank or the literal "TYPE"
        // is dropped; flipping `&&` to `||` would admit them. Pinned through
        // the OwnedGroup adapter (the rule is `catalog::types_used`, #924).
        let g = OwnedGroup {
            code: "X".into(),
            headings: vec!["A".into(), "B".into(), "C".into()],
            units: vec![String::new(), String::new(), String::new()],
            types: vec!["ID".into(), String::new(), "TYPE".into()],
            rows: vec![],
        };
        let types: Vec<String> = collect_types(std::iter::once(&g)).into_iter().collect();
        assert_eq!(types, vec!["ID".to_string()], "only the real type survives");
    }

    #[test]
    fn tran_rcon_reads_the_concatenator_else_none() {
        // Not a TRAN group → no contribution (the accumulator then defaults
        // to the AGS standard "+").
        let loca = OwnedGroup {
            code: "LOCA".into(),
            headings: vec![],
            units: vec![],
            types: vec![],
            rows: vec![],
        };
        assert_eq!(tran_rcon(&loca), None);
        // A TRAN group with an explicit non-blank TRAN_RCON wins — pins the
        // code=="TRAN", heading=="TRAN_RCON", first-row and non-blank guards
        // all at once.
        let tran = OwnedGroup {
            code: "TRAN".into(),
            headings: vec!["TRAN_DLIM".into(), "TRAN_RCON".into()],
            units: vec![String::new(), String::new()],
            types: vec!["X".into(), "X".into()],
            rows: vec![vec!["|".into(), "~".into()]],
        };
        assert_eq!(tran_rcon(&tran).as_deref(), Some("~"));
        // A blank TRAN_RCON is no contribution either — the accumulator must
        // keep looking rather than adopt an empty concatenator.
        let blank = OwnedGroup {
            code: "TRAN".into(),
            headings: vec!["TRAN_RCON".into()],
            units: vec![String::new()],
            types: vec!["X".into()],
            rows: vec![vec!["  ".into()]],
        };
        assert_eq!(tran_rcon(&blank), None);
    }

    // --- row_order (#1008) -------------------------------------------------

    fn rows_of(code: &str, headings: &[&str], rows: &[&[&str]]) -> GroupInput {
        GroupInput {
            code: code.into(),
            headings: strings(headings),
            units: None,
            types: None,
            rows: rows
                .iter()
                .map(|r| r.iter().map(|v| c(*v)).collect())
                .collect(),
        }
    }

    const SAMP_KEYS: [&str; 6] = [
        "LOCA_ID",
        "SAMP_TOP",
        "SAMP_REF",
        "SAMP_TYPE",
        "SAMP_ID",
        "SAMP_REM",
    ];

    fn ordered(groups: &[GroupInput], row_order: RowOrder) -> Vec<u8> {
        let opts = EmitOpts {
            mode: EmitMode::Report,
            row_order,
            ..EmitOpts::default()
        };
        emit_ags4(groups, &opts).unwrap().bytes
    }

    /// One column of a group as written, in written order.
    fn column(bytes: &[u8], code: &str, heading: &str) -> Vec<String> {
        let (headings, _, rows) = emitted_group(bytes, code);
        let i = headings.iter().position(|h| h == heading).unwrap();
        rows.into_iter().map(|mut r| r.swap_remove(i)).collect()
    }

    #[test]
    fn key_order_sorts_by_the_key_chain_parent_first() {
        // The issue's merge, already reconciled: deliveries interleaved.
        let samp = rows_of(
            "SAMP",
            &SAMP_KEYS,
            &[
                &["BH10", "2.00", "2", "D", "", ""],
                &["BH2", "1.00", "1", "B", "", ""],
                &["BH2", "0.50", "1", "ES", "", ""],
                &["BH1", "3.00", "3", "B", "", ""],
            ],
        );
        let bytes = ordered(&[proj(), samp], RowOrder::Key);
        assert_eq!(
            emitted_group(&bytes, "SAMP").2,
            vec![
                strings(&["BH1", "3.00", "3", "B", "", ""]),
                strings(&["BH2", "0.50", "1", "ES", "", ""]),
                strings(&["BH2", "1.00", "1", "B", "", ""]),
                strings(&["BH10", "2.00", "2", "D", "", ""]),
            ]
        );
    }

    #[test]
    fn a_numeric_key_compares_by_exact_value() {
        let samp = rows_of(
            "SAMP",
            &SAMP_KEYS,
            &[
                &["BH1", "n/a", "1", "B", "", "unparsable"],
                &["BH1", "10.00", "1", "B", "", "ten"],
                &["BH1", "", "1", "B", "", "blank"],
                &["BH1", "1.0", "2", "B", "", "one, ref 2"],
                &["BH1", "9.50", "1", "B", "", "nine and a half"],
                &["BH1", "0.5", "1", "B", "", "half"],
                &["BH1", "1.00", "1", "B", "", "one, ref 1"],
                &["BH1", "0.25", "1", "B", "", "quarter"],
            ],
        );
        let bytes = ordered(&[proj(), samp], RowOrder::Key);
        // 10.00 > 9.50 (as text it would sort first) and 0.25 < 0.5 (natural
        // order would read 25 > 5); 1.0 == 1.00, so SAMP_REF decides rather
        // than the raw strings; the unparsable value follows every parsed
        // one; blank last.
        assert_eq!(
            column(&bytes, "SAMP", "SAMP_REM"),
            strings(&[
                "quarter",
                "half",
                "one, ref 1",
                "one, ref 2",
                "nine and a half",
                "ten",
                "unparsable",
                "blank"
            ])
        );
    }

    #[test]
    fn a_key_declared_x_sorts_in_natural_order_not_by_value() {
        // The TYPE line, not the dictionary, decides: SAMP_TOP declared X.
        let mut samp = rows_of(
            "SAMP",
            &SAMP_KEYS,
            &[
                &["BH1", "1.10", "1", "B", "", ""],
                &["BH1", "1.9", "1", "B", "", ""],
            ],
        );
        samp.types = Some(strings(&["ID", "X", "X", "PA", "ID", "X"]));
        let bytes = ordered(&[proj(), samp], RowOrder::Key);
        // Natural order reads "1.10" as the runs 1 . 10, so it follows "1.9" —
        // the reverse of their values.
        assert_eq!(
            column(&bytes, "SAMP", "SAMP_TOP"),
            strings(&["1.9", "1.10"])
        );
    }

    #[test]
    fn rows_that_tie_on_every_key_keep_their_input_order() {
        let samp = rows_of(
            "SAMP",
            &SAMP_KEYS,
            &[
                &["BH2", "1.00", "1", "B", "", "first"],
                &["BH1", "1.00", "1", "B", "", "other"],
                &["BH2", "1.0", "1", "B", "", "second"],
                &["BH2", "1.00", "1", "B", "", "third"],
            ],
        );
        let bytes = ordered(&[proj(), samp], RowOrder::Key);
        assert_eq!(
            column(&bytes, "SAMP", "SAMP_REM"),
            strings(&["other", "first", "second", "third"])
        );
    }

    #[test]
    fn metadata_and_keyless_groups_keep_their_input_order() {
        let groups = vec![
            proj(),
            rows_of(
                "TRAN",
                &["TRAN_ISNO", "TRAN_DATE"],
                &[&["2", "2026-01-02"], &["1", "2026-01-01"]],
            ),
            rows_of(
                "ABBR",
                &["ABBR_HDNG", "ABBR_CODE", "ABBR_DESC"],
                &[
                    &["SAMP_TYPE", "U", "Undisturbed"],
                    &["SAMP_TYPE", "B", "Bulk"],
                ],
            ),
            rows_of(
                "TYPE",
                &["TYPE_TYPE", "TYPE_DESC"],
                &[&["X", "Text"], &["ID", "Id"]],
            ),
            rows_of(
                "UNIT",
                &["UNIT_UNIT", "UNIT_DESC"],
                &[&["m", "metre"], &["%", "percent"]],
            ),
            dict_of(&[
                ["HEADING", "ZZZZ", "ZZZZ_B", "OTHER"],
                ["HEADING", "ZZZZ", "ZZZZ_A", "OTHER"],
            ]),
            // A user group its DICT gives no KEY: nothing to sort by.
            rows_of("ZZZZ", &["ZZZZ_B", "ZZZZ_A"], &[&["2", "b"], &["1", "a"]]),
        ];
        let key = ordered(&groups, RowOrder::Key);
        assert_eq!(key, ordered(&groups, RowOrder::Input));
        assert_eq!(column(&key, "TRAN", "TRAN_ISNO"), strings(&["2", "1"]));
        assert_eq!(column(&key, "UNIT", "UNIT_UNIT"), strings(&["m", "%"]));
    }

    #[test]
    fn a_dict_defined_group_sorts_by_its_declared_keys() {
        let dict = || GroupInput {
            code: "DICT".into(),
            headings: strings(&[
                "DICT_TYPE",
                "DICT_GRP",
                "DICT_HDNG",
                "DICT_STAT",
                "DICT_PGRP",
            ]),
            units: None,
            types: None,
            rows: [
                ["GROUP", "XMON", "", "", "LOCA"],
                ["HEADING", "XMON", "XMON_ID", "KEY", ""],
                ["HEADING", "XMON", "LOCA_ID", "KEY", ""],
                ["HEADING", "XMON", "XMON_REM", "OTHER", ""],
            ]
            .iter()
            .map(|r| r.iter().map(|v| c(*v)).collect())
            .collect(),
        };
        let xmon = || {
            rows_of(
                "XMON",
                &["LOCA_ID", "XMON_ID", "XMON_REM"],
                &[
                    &["BH2", "A", "3"],
                    &["BH10", "A", "4"],
                    &["BH1", "B", "2"],
                    &["BH1", "A", "1"],
                ],
            )
        };
        // The parent's key (LOCA_ID) leads, though DICT declares it second.
        let bytes = ordered(&[proj(), dict(), xmon()], RowOrder::Key);
        assert_eq!(
            column(&bytes, "XMON", "XMON_REM"),
            strings(&["1", "2", "3", "4"])
        );
        // The one-call doors read the DICT ahead, so where it sits does not
        // matter (merge writes it alphabetically, after any `A`–`C` group).
        for late in [
            ordered(&[proj(), xmon(), dict()], RowOrder::Key),
            emit_ags4_owned(
                vec![proj(), xmon(), dict()],
                &EmitOpts {
                    mode: EmitMode::Report,
                    row_order: RowOrder::Key,
                    ..EmitOpts::default()
                },
            )
            .unwrap()
            .bytes,
        ] {
            assert_eq!(
                column(&late, "XMON", "XMON_REM"),
                strings(&["1", "2", "3", "4"])
            );
        }
        // Without the option, nothing moves.
        assert_eq!(
            column(
                &ordered(&[proj(), dict(), xmon()], RowOrder::Input),
                "XMON",
                "XMON_REM"
            ),
            strings(&["3", "4", "2", "1"])
        );
    }

    #[test]
    fn input_is_the_default_and_writes_rows_as_given() {
        let groups = || {
            vec![
                proj(),
                rows_of(
                    "SAMP",
                    &SAMP_KEYS,
                    &[
                        &["BH2", "1.00", "1", "B", "", ""],
                        &["BH1", "1.00", "1", "B", "", ""],
                    ],
                ),
            ]
        };
        let default = emit_ags4(
            &groups(),
            &EmitOpts {
                mode: EmitMode::Report,
                ..EmitOpts::default()
            },
        )
        .unwrap()
        .bytes;
        assert_eq!(ordered(&groups(), RowOrder::Input), default);
        assert_eq!(
            column(&default, "SAMP", "LOCA_ID"),
            strings(&["BH2", "BH1"])
        );
        assert_eq!(
            column(&ordered(&groups(), RowOrder::Key), "SAMP", "LOCA_ID"),
            strings(&["BH1", "BH2"])
        );
    }

    // ---- sample-child fixtures for the synthesis tests ----

    /// The SAMP keys every sample-child group repeats.
    const KEYS: [&str; 5] = ["LOCA_ID", "SAMP_TOP", "SAMP_REF", "SAMP_TYPE", "SAMP_ID"];
    const KEY_CELLS: [&str; 5] = ["BH1", "1.00", "1", "U", "S1"];

    fn sample_chain() -> Vec<GroupInput> {
        vec![
            proj(),
            rows_of("LOCA", &["LOCA_ID"], &[&["BH1"]]),
            rows_of("SAMP", &KEYS, &[&KEY_CELLS]),
        ]
    }

    /// A sample-child group: the SAMP keys, then `extra` headings and cells.
    fn sample_child(code: &str, extra: &[(&str, &str)]) -> GroupInput {
        let mut headings: Vec<&str> = KEYS.to_vec();
        let mut cells: Vec<&str> = KEY_CELLS.to_vec();
        for (h, v) in extra {
            headings.push(h);
            cells.push(v);
        }
        rows_of(code, &headings, &[&cells])
    }

    /// Opted-in synthesis with a stamped TRAN, so a build can reach error-free.
    fn synthesising(mode: EmitMode) -> EmitOpts {
        EmitOpts {
            mode,
            synthesise_metadata: true,
            tran: Some(stamp()),
            ..EmitOpts::default()
        }
    }

    /// `groups` with `more` appended.
    fn with(
        mut groups: Vec<GroupInput>,
        more: impl IntoIterator<Item = GroupInput>,
    ) -> Vec<GroupInput> {
        groups.extend(more);
        groups
    }

    // ---- #1203: ABBR lists each PA code exactly as the cell holds it ----

    const RULE_16: &str = "AGS Format Rule 16";

    fn rucs(mode_cell: &str) -> GroupInput {
        sample_child(
            "RUCS",
            &[
                ("SPEC_REF", "1"),
                ("SPEC_DPTH", "1.10"),
                ("RUCS_MODE", mode_cell),
            ],
        )
    }

    fn abbr_codes(bytes: &[u8], heading: &str) -> Vec<String> {
        emitted_group(bytes, "ABBR")
            .2
            .into_iter()
            .filter(|r| r[0] == heading)
            .map(|mut r| r.swap_remove(1))
            .collect()
    }

    fn rule_16(f: &Findings) -> Vec<String> {
        f.get(RULE_16)
            .map(|v| v.iter().map(|x| x.desc.clone()).collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_padded_pa_code_is_listed_as_written_and_passes_rule_16() {
        for mode in [EmitMode::Report, EmitMode::AutoFix] {
            let r = emit_ags4(
                &with(sample_chain(), [rucs("Single shear ")]),
                &synthesising(mode),
            )
            .unwrap();
            assert_eq!(rule_16(&r.findings), Vec::<String>::new(), "{mode:?}");
            // Whatever the mode did to the cell, ABBR agrees with it.
            let cell = column(&r.bytes, "RUCS", "RUCS_MODE");
            assert_eq!(abbr_codes(&r.bytes, "RUCS_MODE"), cell, "{mode:?}");
            if mode == EmitMode::Report {
                assert_eq!(cell, strings(&["Single shear "]));
            }
        }
    }

    #[test]
    fn concatenated_codes_are_listed_per_part_as_written() {
        let tran = || {
            rows_of(
                "TRAN",
                &[
                    "TRAN_ISNO",
                    "TRAN_DATE",
                    "TRAN_PROD",
                    "TRAN_STAT",
                    "TRAN_AGS",
                    "TRAN_RECV",
                    "TRAN_DLIM",
                    "TRAN_RCON",
                ],
                &[&["1", "2026-07-30", "A", "FINAL", "4.1.1", "B", "|", "&"]],
            )
        };
        for mode in [EmitMode::Report, EmitMode::AutoFix] {
            let r = emit_ags4(
                &with(sample_chain(), [tran(), rucs("Single shear &  Other")]),
                &synthesising(mode),
            )
            .unwrap();
            assert_eq!(rule_16(&r.findings), Vec::<String>::new(), "{mode:?}");
            if mode == EmitMode::Report {
                assert_eq!(
                    abbr_codes(&r.bytes, "RUCS_MODE"),
                    strings(&["  Other", "Single shear "])
                );
            }
        }
    }

    #[test]
    fn unpadded_codes_list_exactly_as_before() {
        let cells: BTreeSet<(String, String)> =
            [("H", "TP"), ("H", "A+B"), ("H", "A++C"), ("G", "X")]
                .iter()
                .map(|(h, v)| ((*h).to_string(), (*v).to_string()))
                .collect();
        let dict = Dictionary::bundled(DictVersion::V4_1_1);
        let got: Vec<(String, String)> = abbreviations_from_pa_cells(&cells, &dict, "+")
            .into_iter()
            .map(|[h, c, _]| (h, c))
            .collect();
        let want: Vec<(String, String)> =
            [("G", "X"), ("H", "A"), ("H", "B"), ("H", "C"), ("H", "TP")]
                .iter()
                .map(|(h, c)| ((*h).to_string(), (*c).to_string()))
                .collect();
        assert_eq!(got, want);
    }

    // ---- #1205: a heading only the file's own DICT declares ----

    /// The issue's XLAB group, one row.
    fn xlab() -> GroupInput {
        sample_child(
            "XLAB",
            &[
                ("SPEC_REF", "1"),
                ("SPEC_DPTH", "1.10"),
                ("XLAB_VAL", "12.345"),
            ],
        )
    }

    /// A full-width DICT: one `GROUP` row per `(group, parent)`, then one
    /// `HEADING` row per `(group, heading, status, type, unit)`.
    fn full_dict(groups: &[(&str, &str)], headings: &[[&str; 5]]) -> GroupInput {
        let cols = [
            "DICT_TYPE",
            "DICT_GRP",
            "DICT_HDNG",
            "DICT_STAT",
            "DICT_DTYP",
            "DICT_DESC",
            "DICT_UNIT",
            "DICT_EXMP",
            "DICT_PGRP",
        ];
        let mut rows: Vec<Vec<&str>> = Vec::new();
        for (g, parent) in groups {
            rows.push(vec!["GROUP", g, "", "", "", "A user group", "", "", parent]);
        }
        for [g, h, stat, ty, unit] in headings {
            rows.push(vec!["HEADING", g, h, stat, ty, h, unit, "", ""]);
        }
        let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
        rows_of("DICT", &cols, &rows)
    }

    /// The issue's DICT: every XLAB column declared.
    fn xlab_dict() -> GroupInput {
        full_dict(
            &[("XLAB", "SAMP")],
            &[
                ["XLAB", "LOCA_ID", "KEY", "ID", ""],
                ["XLAB", "SAMP_TOP", "KEY", "2DP", "m"],
                ["XLAB", "SAMP_REF", "KEY", "X", ""],
                ["XLAB", "SAMP_TYPE", "KEY", "PA", ""],
                ["XLAB", "SAMP_ID", "KEY", "ID", ""],
                ["XLAB", "SPEC_REF", "KEY", "X", ""],
                ["XLAB", "SPEC_DPTH", "KEY", "2DP", "m"],
                ["XLAB", "XLAB_VAL", "OTHER", "2DP", "kPa"],
            ],
        )
    }

    /// `(units, types)` of one emitted group.
    fn emitted_meta(bytes: &[u8], code: &str) -> (Vec<String>, Vec<String>) {
        let p = parse_bytes(bytes, encoding_rs::UTF_8).unwrap();
        let g = &p.groups[code];
        (g.units.clone(), g.types.clone())
    }

    #[test]
    fn a_dict_declared_heading_takes_its_type_and_unit_from_the_dict() {
        // The issue's reproduction, with the DICT both before and after the
        // group it defines: the one-call doors read it ahead.
        for groups in [
            with(sample_chain(), [xlab(), xlab_dict()]),
            with(sample_chain(), [xlab_dict(), xlab()]),
        ] {
            let r = emit_ags4(&groups, &synthesising(EmitMode::AutoFix)).unwrap();
            let (units, types) = emitted_meta(&r.bytes, "XLAB");
            assert_eq!(
                types,
                strings(&["ID", "2DP", "X", "PA", "ID", "X", "2DP", "2DP"])
            );
            assert_eq!(units, strings(&["", "m", "", "", "", "", "m", "kPa"]));
            // The value now follows its declared 2DP like any typed heading.
            assert_eq!(column(&r.bytes, "XLAB", "XLAB_VAL"), strings(&["12.35"]));
        }
    }

    #[test]
    fn a_callers_type_still_overrides_the_dict_row() {
        let mut x = xlab();
        x.types = Some(strings(&["", "", "", "", "", "", "", "3DP"]));
        x.units = Some(strings(&["", "", "", "", "", "", "", "MPa"]));
        let r = emit_ags4(
            &with(sample_chain(), [x, xlab_dict()]),
            &synthesising(EmitMode::Report),
        )
        .unwrap();
        let (units, types) = emitted_meta(&r.bytes, "XLAB");
        assert_eq!(types[7], "3DP");
        assert_eq!(units[7], "MPa");
        assert_eq!(types[1], "2DP", "a blank override still fills from DICT");
    }

    #[test]
    fn a_key_heading_the_dict_omits_takes_the_parent_groups_type() {
        // XLAB declares only its own columns; YLAB, XLAB's child, declares
        // only its result. Every inherited key resolves up the chain: SAMP's
        // from the standard SAMP, SPEC_DPTH from XLAB's DICT row.
        let dict = full_dict(
            &[("XLAB", "SAMP"), ("YLAB", "XLAB")],
            &[
                ["XLAB", "SPEC_REF", "KEY", "X", ""],
                ["XLAB", "SPEC_DPTH", "KEY", "2DP", "m"],
                ["XLAB", "XLAB_VAL", "OTHER", "2DP", "kPa"],
                ["YLAB", "YLAB_RES", "OTHER", "1DP", "%"],
            ],
        );
        let ylab = sample_child(
            "YLAB",
            &[
                ("SPEC_REF", "1"),
                ("SPEC_DPTH", "1.10"),
                ("YLAB_RES", "4.0"),
            ],
        );
        let r = emit_ags4(
            &with(sample_chain(), [xlab(), ylab, dict]),
            &synthesising(EmitMode::Report),
        )
        .unwrap();
        let want_types = ["ID", "2DP", "X", "PA", "ID", "X", "2DP"];
        let want_units = ["", "m", "", "", "", "", "m"];
        for (code, last_type, last_unit) in [("XLAB", "2DP", "kPa"), ("YLAB", "1DP", "%")] {
            let (units, types) = emitted_meta(&r.bytes, code);
            assert_eq!(types[..7], strings(&want_types), "{code}");
            assert_eq!(units[..7], strings(&want_units), "{code}");
            assert_eq!(
                (types[7].as_str(), units[7].as_str()),
                (last_type, last_unit)
            );
        }
    }

    #[test]
    fn the_groups_own_dict_row_wins_over_its_parents_definition() {
        let dict = full_dict(
            &[("XLAB", "SAMP")],
            &[["XLAB", "SAMP_TOP", "KEY", "3DP", "mm"]],
        );
        let r = emit_ags4(
            &with(sample_chain(), [xlab(), dict]),
            &synthesising(EmitMode::Report),
        )
        .unwrap();
        let (units, types) = emitted_meta(&r.bytes, "XLAB");
        assert_eq!((types[1].as_str(), units[1].as_str()), ("3DP", "mm"));
    }

    #[test]
    fn without_a_dict_an_undeclared_heading_stays_x_and_unitless() {
        let r = emit_ags4(
            &with(sample_chain(), [xlab()]),
            &synthesising(EmitMode::Report),
        )
        .unwrap();
        let (units, types) = emitted_meta(&r.bytes, "XLAB");
        assert_eq!(types, strings(&["X"; 8]));
        assert_eq!(units, strings(&[""; 8]));
    }

    #[test]
    fn the_unchecked_door_fills_from_the_dict_like_the_judged_one() {
        let groups = || with(sample_chain(), [xlab(), xlab_dict()]);
        let judged = emit_ags4(
            &groups(),
            &EmitOpts {
                mode: EmitMode::Report,
                ..EmitOpts::default()
            },
        )
        .unwrap()
        .bytes;
        let unchecked = emit_ags4_unchecked(groups(), DictVersion::V4_1_1).unwrap();
        assert_eq!(unchecked, judged);
        assert_eq!(emitted_meta(&unchecked, "XLAB").1[7], "2DP");
    }
}
