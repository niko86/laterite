//! Reconciling several AGS4 deliveries of one project into one file.

use std::path::{Path, PathBuf};

use laterite_ags4_merge::{MergeError, MergeOpts, MissingTranMode, TypeClashMode, merge_parsed_in};
use laterite_ags4_reference::dict::Dictionary;

use super::{
    CodeCase, DictRows, DictSource, Document, RowOrder, WriteMode, custom_overlay, validator_kind,
};
use crate::{Error, ErrorKind};

/// How to settle a heading two files typed differently.
///
/// A ladder: each choice tries harder to keep the column a number, and none
/// quietly does what another does. Types sit on three levels — fixed-form
/// numbers (`nDP`, `nSF`, `nSCI`), then `U` (any finite number), then `X`
/// (anything).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeClash {
    /// Refuse the merge. The default, deliberately: reconciling two independent
    /// producers' declared types is high-stakes and less reversible than a
    /// single-file fixup, so an automatic resolution is something you ask for.
    #[default]
    Refuse,
    /// Always finish, going up only as far as needed: `U` when every clashing
    /// code is a number type, `X` otherwise. No value is rewritten.
    Widen,
    /// Keep the column numeric where that costs no digit: when every clashing
    /// code is in the `nDP` family, take **max(n)** and zero-pad the coarser
    /// files' cells.
    ///
    /// Promote, never demote — taking the lower precision would round `10.00123`
    /// to `10.00` and destroy data. That also makes the outcome independent of
    /// the order the files were given in. Anything outside the `nDP` family is
    /// left unsettled and the merge fails, naming every such column; it never
    /// falls back to text.
    Promote,
    /// [`TypeClash::Promote`], and a column one file declared `X` joins the
    /// typed column. Numeric values are zero-padded, never rounded; a value
    /// that is not a number is kept as written and counted in a [`Note`], and
    /// Rule 8 then reports it on the merged file.
    Coerce,
    /// Merge down to the coarsest `nDP` precision, rounding half away from
    /// zero. The one lossy choice: it leaves a [`Note`] counting the values that
    /// lost a digit, and refuses a KEY heading or a clash that is not all `nDP`.
    Round,
}

impl TypeClash {
    fn to_engine(self) -> TypeClashMode {
        match self {
            TypeClash::Refuse => TypeClashMode::Error,
            TypeClash::Widen => TypeClashMode::Widen,
            TypeClash::Promote => TypeClashMode::Promote,
            TypeClash::Coerce => TypeClashMode::Coerce,
            TypeClash::Round => TypeClashMode::Round,
        }
    }
}

/// What to do when no transmission stamp is supplied and the sources carry
/// TRAN rows of their own.
///
/// Only consulted when you did not call [`Merge::transmission`]; supplying a
/// stamp makes this irrelevant.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MissingTran {
    /// Fold TRAN like any other group and leave a [`Note`]. `TRAN_ISNO` is a KEY
    /// heading and two deliveries carry different issue numbers, so both
    /// transmissions survive — and Rule 14 allows exactly one row.
    ///
    /// The default, so that adding this option changed nothing for anyone.
    #[default]
    Reconcile,
    /// Refuse the merge before any bytes are produced.
    ///
    /// Named [`Refuse`](Self::Refuse) rather than `Error` for the same reason
    /// [`TypeClash::Refuse`] is: at this level it reads as the thing merge does,
    /// not as an error category.
    Refuse,
}

impl MissingTran {
    fn to_engine(self) -> MissingTranMode {
        match self {
            MissingTran::Reconcile => MissingTranMode::Reconcile,
            MissingTran::Refuse => MissingTranMode::Error,
        }
    }
}

/// Something the merge resolved that you may want to look at.
///
/// Advisory, not a failure: the merge completed. Each one names what it settled
/// and where, so a merge stays auditable rather than being a black box that
/// produced a file.
#[derive(Debug, Clone)]
pub struct Note {
    kind: String,
    group: Option<String>,
    heading: Option<String>,
    message: String,
}

impl Note {
    /// What sort of note this is — a recency contradiction, a type promoted,
    /// coerced, widened, rounded or absorbed by `X` (`type_absorbed_by_x`: one
    /// typed column met a file declaring it `X`), a missing merge transmission.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The group it concerns, when it concerns one.
    #[must_use]
    pub fn group(&self) -> Option<&str> {
        self.group.as_deref()
    }

    /// The heading it concerns, when it concerns one.
    #[must_use]
    pub fn heading(&self) -> Option<&str> {
        self.heading.as_deref()
    }

    /// The explanation, in full.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// One row a later file revised.
///
/// AGS4 carries no per-row timestamp, so a stale row inside an
/// otherwise-newer file cannot be detected automatically. This is the closest
/// thing available: a record of what the winning file changed, for a person to
/// review.
#[derive(Debug, Clone)]
pub struct Revision {
    group: String,
    key: Vec<String>,
    changed: Vec<String>,
    winner: usize,
}

impl Revision {
    /// The group the revised row is in.
    #[must_use]
    pub fn group(&self) -> &str {
        &self.group
    }

    /// The KEY values identifying the row.
    #[must_use]
    pub fn key(&self) -> &[String] {
        &self.key
    }

    /// The headings whose value the winning file changed.
    ///
    /// A typed comparison, so a formatting-only difference is not reported here
    /// — the same rule [`diff`](super::diff) follows.
    #[must_use]
    pub fn changed(&self) -> &[String] {
        &self.changed
    }

    /// Which input supplied the winning content, by its index in the sources
    /// you passed.
    #[must_use]
    pub fn winner(&self) -> usize {
        self.winner
    }
}

/// What a merge produced.
pub struct Merged {
    text: String,
    notes: Vec<Note>,
    revisions: Vec<Revision>,
}

impl Merged {
    /// The merged AGS4 bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    /// Take ownership of the merged bytes.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.text.into_bytes()
    }

    /// The merged AGS4 as text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Take ownership of the merged text.
    #[must_use]
    pub fn into_text(self) -> String {
        self.text
    }

    /// What the merge settled along the way — see [`Note`].
    #[must_use]
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    /// The rows a later file revised — see [`Revision`].
    #[must_use]
    pub fn revisions(&self) -> &[Revision] {
        &self.revisions
    }

    /// Write the merged bytes to `path`.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        let path = path.as_ref();
        std::fs::write(path, self.bytes()).map_err(|e| {
            Error::with_source(ErrorKind::Io, format!("cannot write {}", path.display()), e)
        })
    }
}

/// One input to a merge.
enum Source<'a> {
    Path(PathBuf),
    Bytes(Vec<u8>),
    /// As with [`diff_documents`](super::diff_documents), a document is merged
    /// as it stands now — edits included — not as the file it was read from.
    Document(&'a Document),
}

impl Source<'_> {
    fn bytes(&self) -> Result<Vec<u8>, Error> {
        match self {
            Source::Path(p) => std::fs::read(p).map_err(|e| {
                Error::with_source(ErrorKind::Io, format!("cannot read {}", p.display()), e)
            }),
            Source::Bytes(b) => Ok(b.clone()),
            Source::Document(doc) => super::write(doc)
                .mode(WriteMode::Report)
                .to_bytes()
                .map(super::Written::into_bytes),
        }
    }

    fn describe(&self) -> String {
        match self {
            Source::Path(p) => format!("path {}", p.display()),
            Source::Bytes(b) => format!("{} bytes", b.len()),
            Source::Document(doc) => format!("document of {} groups", doc.len()),
        }
    }
}

/// A pending merge. Configure it, then [`Merge::run`].
pub struct Merge<'a> {
    sources: Vec<Source<'a>>,
    on_type_clash: TypeClash,
    on_missing_tran: MissingTran,
    edition: Option<String>,
    encoding: Option<String>,
    mode: WriteMode,
    tran: Option<laterite_ags4_emit::TranStamp>,
    dictionary: Option<DictSource>,
    dictionary_replace: bool,
    dict_rows: DictRows,
    row_order: RowOrder,
    on_code_case: CodeCase,
    recode: laterite_ags4_merge::Recode,
    truncate_excess_fields: bool,
}

fn pending(sources: Vec<Source<'_>>) -> Merge<'_> {
    Merge {
        sources,
        on_type_clash: TypeClash::default(),
        on_missing_tran: MissingTran::default(),
        edition: None,
        encoding: None,
        // Not `WriteMode::default()`: a merge writes each value as its input
        // had it, and repairing on the way out is the caller's to ask for
        // (#1302).
        mode: WriteMode::Report,
        tran: None,
        dictionary: None,
        dictionary_replace: false,
        dict_rows: DictRows::default(),
        row_order: RowOrder::default(),
        on_code_case: CodeCase::default(),
        recode: laterite_ags4_merge::Recode::new(),
        truncate_excess_fields: false,
    }
}

/// Merge AGS4 files on disk into one.
///
/// **Order is meaning**: a later file wins a KEY conflict, so the sources go
/// oldest first. Rows are identified by their group's dictionary KEY headings,
/// not by position, so a re-sorted borehole list still merges onto its prior
/// self rather than doubling it.
///
/// Fewer than two sources is an error rather than a passthrough — merging one
/// file is a question with no answer, and silently returning it would hide a
/// caller who meant to pass more.
#[must_use]
pub fn merge<I, P>(sources: I) -> Merge<'static>
where
    I: IntoIterator<Item = P>,
    P: AsRef<Path>,
{
    pending(
        sources
            .into_iter()
            .map(|p| Source::Path(p.as_ref().to_path_buf()))
            .collect(),
    )
}

/// Merge AGS4 documents already in memory — see [`merge`].
#[must_use]
pub fn merge_bytes<I, B>(sources: I) -> Merge<'static>
where
    I: IntoIterator<Item = B>,
    B: Into<Vec<u8>>,
{
    pending(
        sources
            .into_iter()
            .map(|b| Source::Bytes(b.into()))
            .collect(),
    )
}

/// Merge read handles — see [`merge`].
///
/// Each document is merged as it stands now, including any edit, for the same
/// reason [`diff_documents`](super::diff_documents) compares the current
/// content.
#[must_use]
pub fn merge_documents<'a, I>(sources: I) -> Merge<'a>
where
    I: IntoIterator<Item = &'a Document>,
{
    pending(sources.into_iter().map(Source::Document).collect())
}

impl<'a> Merge<'a> {
    /// How to settle a heading two files typed differently — see [`TypeClash`].
    #[must_use]
    pub fn on_type_clash(mut self, mode: TypeClash) -> Merge<'a> {
        self.on_type_clash = mode;
        self
    }

    /// What to do when no [`transmission`](Merge::transmission) stamp is
    /// supplied — see [`MissingTran`].
    #[must_use]
    pub fn on_missing_tran(mut self, mode: MissingTran) -> Merge<'a> {
        self.on_missing_tran = mode;
        self
    }

    /// Merge against a specific AGS4 edition. See [`editions`](super::editions).
    ///
    /// Without it, the edition is the one the newest (last) source's
    /// `TRAN_AGS` names, as `lat merge` resolves it, falling back to the
    /// bundled default when that names none.
    #[must_use]
    pub fn edition(mut self, edition: impl Into<String>) -> Merge<'a> {
        self.edition = Some(edition.into());
        self
    }

    /// Merge under a custom AGS4 dictionary — an `.ags` file with a `DICT`
    /// group, or JSON in the bundled dictionary's shape — layered over a base
    /// edition detected from the dictionary itself, or the one
    /// [`edition`](Merge::edition) names.
    ///
    /// It is the dictionary for everything a merge asks one: the KEY headings
    /// that decide which rows are the same row (so a group only it defines is
    /// merged on its KEYs rather than on whole rows), a revised parent's
    /// children, and, as the merged file is written, its column order, the
    /// UNIT/TYPE of a stamped TRAN, and the findings [`mode`](Merge::mode)
    /// judges by.
    #[must_use]
    pub fn dictionary(mut self, path: impl AsRef<Path>) -> Merge<'a> {
        self.dictionary = Some(DictSource::Path(path.as_ref().to_path_buf()));
        self
    }

    /// [`dictionary`](Merge::dictionary), from a dictionary already in memory.
    #[must_use]
    pub fn dictionary_bytes(mut self, bytes: impl Into<Vec<u8>>) -> Merge<'a> {
        self.dictionary = Some(DictSource::Bytes(bytes.into()));
        self
    }

    /// Treat the [`dictionary`](Merge::dictionary) as a full replacement: no
    /// bundled edition contributes. Cannot be combined with
    /// [`edition`](Merge::edition), which would name a base to replace.
    #[must_use]
    pub fn dictionary_replace(mut self, yes: bool) -> Merge<'a> {
        self.dictionary_replace = yes;
        self
    }

    /// Decode every source with this encoding instead of UTF-8 — a WHATWG label.
    ///
    /// A byte the encoding does not decode is refused with
    /// [`ErrorKind::NotAgs4`], as [`read`](super::read) refuses it, rather than
    /// merged into the output as U+FFFD.
    #[must_use]
    pub fn encoding(mut self, label: impl Into<String>) -> Merge<'a> {
        self.encoding = Some(label.into());
        self
    }

    /// Merge a DATA row that split into more fields than its group declares
    /// headings without the extra values, instead of refusing the merge.
    ///
    /// Off by default, as on [`Read::truncate_excess_fields`](super::Read::truncate_excess_fields):
    /// merge binds cells by heading, so the extra values would otherwise be
    /// dropped from the merged file without a word. The refusal is
    /// [`ErrorKind::Other`], as `read` gives it.
    #[must_use]
    pub fn truncate_excess_fields(mut self, yes: bool) -> Merge<'a> {
        self.truncate_excess_fields = yes;
        self
    }

    /// What to do about the validity of the merged output — see [`WriteMode`].
    ///
    /// The default here is [`WriteMode::Report`], not `AutoFix` (#1302): a
    /// merge writes every value as its input had it, and a value that does
    /// not fit its column's TYPE is reported by [`validate`](super::validate)
    /// on the merged file, as it would be on the input. Pass
    /// [`WriteMode::AutoFix`] to have the safe repairs applied in the same
    /// call; nothing in [`Merged`] lists what they changed, which
    /// [`fix`](super::fix) on the merged file does.
    #[must_use]
    pub fn mode(mut self, mode: WriteMode) -> Merge<'a> {
        self.mode = mode;
        self
    }

    /// State the transmission the merged file represents, producing one
    /// synthesised `TRAN` row with the inputs' issue numbers and dates recorded
    /// in `TRAN_REM` for provenance.
    ///
    /// Without it, `TRAN` is reconciled like any other group and a [`Note`]
    /// records that no merge transmission was supplied. Reconciliation keeps
    /// rows with distinct KEYs, and `TRAN_ISNO` is one, so each input's
    /// transmission normally survives and the result carries more TRAN rows
    /// than Rule 14 permits. Not inventing one is still the honest outcome: a
    /// merged file's transmission is a fact about the merge, and only you know
    /// it.
    #[must_use]
    pub fn transmission(
        mut self,
        issue_number: impl Into<String>,
        date: impl Into<String>,
        producer: impl Into<String>,
        recipient: impl Into<String>,
        status: impl Into<String>,
    ) -> Merge<'a> {
        self.tran = Some(laterite_ags4_emit::TranStamp::new(
            issue_number,
            date,
            producer,
            recipient,
            status,
        ));
        self
    }

    /// What to do with the inputs' `DICT` rows — see [`DictRows`]. Pruning
    /// matters most here: a merge unions every input's restatements of the
    /// standard dictionary.
    #[must_use]
    pub fn dict_rows(mut self, dict_rows: DictRows) -> Merge<'a> {
        self.dict_rows = dict_rows;
        self
    }

    /// The order each group's rows are written in — see [`RowOrder`].
    /// Reordering changes no row's content, and no [`Revision`] or [`Note`].
    #[must_use]
    pub fn row_order(mut self, row_order: RowOrder) -> Merge<'a> {
        self.row_order = row_order;
        self
    }

    /// What to do with ABBR codes that differ only by case across the inputs —
    /// see [`CodeCase`]. A [`Note`] lists every such set whichever you choose.
    /// Applied after [`recode`](Merge::recode), never to a code it names.
    #[must_use]
    pub fn on_code_case(mut self, mode: CodeCase) -> Merge<'a> {
        self.on_code_case = mode;
        self
    }

    /// Rewrite ABBR code `from` to `to` under `heading`, in the `ABBR` group and
    /// in every cell of a `PA` column with that heading. Call once per rewrite.
    ///
    /// Refused with [`ErrorKind::InvalidArgument`] when no input types
    /// `heading` as `PA` or uses `from` under it, rather than ignored: a
    /// rewrite that silently did nothing would look like one that worked. A
    /// rewrite that would give two rows one KEY refuses the merge with
    /// [`ErrorKind::KeyCollision`].
    #[must_use]
    pub fn recode(
        mut self,
        heading: impl Into<String>,
        from: impl Into<String>,
        to: impl Into<String>,
    ) -> Merge<'a> {
        super::add_recode(&mut self.recode, heading.into(), from.into(), to.into());
        self
    }

    /// Do it.
    pub fn run(self) -> Result<Merged, Error> {
        if self.sources.len() < 2 {
            return Err(Error::new(
                ErrorKind::InvalidArgument,
                format!(
                    "merge needs at least two files, and was given {}",
                    self.sources.len()
                ),
            ));
        }

        let enc = laterite_ags4_parse::resolve_encoding(self.encoding.as_deref())
            .ok_or_else(|| super::bad_encoding(self.encoding.as_deref().unwrap_or_default()))?;

        // Lossless, as `read` is: a byte the encoding does not decode is refused
        // as not AGS4, never merged into the output as U+FFFD (#1382).
        let mut parsed = Vec::with_capacity(self.sources.len());
        for (i, source) in self.sources.iter().enumerate() {
            let bytes = source.bytes()?;
            parsed.push(
                laterite_ags4_parse::parse_bytes_lossless(&bytes, enc)
                    .map_err(laterite_ags4_validator::ValidatorError::from)
                    .map_err(|e| {
                        Error::with_source(
                            validator_kind(e.kind()),
                            format!("cannot read source {i} as AGS4"),
                            e,
                        )
                    })?,
            );
        }
        if !self.truncate_excess_fields {
            for (i, pf) in parsed.iter().enumerate() {
                super::refuse_excess_fields(pf, || format!("cannot read source {i} as AGS4"))?;
            }
        }

        let forced = self
            .edition
            .as_deref()
            .map(super::resolve_edition)
            .transpose()?;
        let custom = custom_overlay(
            self.dictionary.as_ref(),
            self.dictionary_replace,
            forced,
            self.encoding.as_deref(),
        )?;
        // The edition comes from the NEWEST (last) source's TRAN_AGS unless one
        // is pinned, as `lat merge` and every binding resolve it: the fallback
        // alone merged a 4.0 delivery against 4.1.1's KEYs (#1416).
        let dict = match &custom {
            Some(overlay) => Dictionary::layered(overlay),
            None => Dictionary::bundled(
                laterite_ags4_validator::resolve_dict_version(
                    forced,
                    parsed
                        .last()
                        .and_then(laterite_ags4_validator::tran_ags_of)
                        .as_deref(),
                )
                .map_or(laterite_ags4_reference::dict::FALLBACK, |(dv, _)| dv),
            ),
        };

        let opts = MergeOpts {
            on_type_clash: self.on_type_clash.to_engine(),
            on_missing_tran: self.on_missing_tran.to_engine(),
            edition: dict.version(),
            emit_mode: super::emit_mode(self.mode),
            tran: self.tran,
            dict_rows: self.dict_rows.to_engine(),
            row_order: self.row_order.to_engine(),
            on_code_case: self.on_code_case.to_engine(),
            recode: self.recode,
        };

        let result = merge_parsed_in(&parsed, &opts, &dict).map_err(|e| {
            // Kind by variant here, not by a token, because merge is the one
            // engine that does NOT publish a `kind()`. The tokens are still the
            // siblings' — `type_conflict`, `unit_conflict` — so a caller routing
            // on `kind_str()` reads the same thing whichever surface answered.
            let kind = match &e {
                MergeError::TypeConflict { .. } | MergeError::TypeUnsettled { .. } => {
                    ErrorKind::TypeConflict
                }
                MergeError::UnitConflict { .. } => ErrorKind::UnitConflict,
                MergeError::MissingTran => ErrorKind::MissingTran,
                // A recode naming what the inputs do not have is the caller's
                // argument, as the other surfaces class it.
                MergeError::Recode(_) => ErrorKind::InvalidArgument,
                MergeError::KeyCollision { .. } => ErrorKind::KeyCollision,
                MergeError::Emit(_) => ErrorKind::Emit,
            };
            // The engine's own message carries the remedy — which mode settles a
            // type clash, and why nothing settles a unit one — so it is the
            // message rather than a cause. Restating it here would print it
            // twice under `{:#}`.
            Error::new(kind, e.to_string())
        })?;

        Ok(Merged {
            // The merged bytes come from our own emitter, so they are UTF-8 by
            // construction — same argument as `Written::text`, surfaced as an
            // error rather than unwrapped for the same reason.
            text: String::from_utf8(result.bytes).map_err(|e| {
                Error::with_source(
                    ErrorKind::Emit,
                    "the merge produced bytes that are not UTF-8",
                    e,
                )
            })?,
            notes: result
                .warnings
                .into_iter()
                .map(|w| Note {
                    kind: w.kind.to_string(),
                    group: w.group,
                    heading: w.heading,
                    message: w.message,
                })
                .collect(),
            revisions: result
                .revisions
                .into_iter()
                .map(|r| Revision {
                    group: r.group,
                    key: r.key,
                    changed: r.changed,
                    winner: r.winner_file,
                })
                .collect(),
        })
    }
}

// --- Debug -------------------------------------------------------------
//
// Shape and settings, never cell values — see the note in `document.rs`.

impl std::fmt::Debug for Merge<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Merge")
            .field(
                "sources",
                &self
                    .sources
                    .iter()
                    .map(Source::describe)
                    .collect::<Vec<_>>(),
            )
            .field("on_type_clash", &self.on_type_clash)
            .field("on_missing_tran", &self.on_missing_tran)
            .field("edition", &self.edition)
            .field("encoding", &self.encoding)
            .field("mode", &self.mode)
            .field("transmission", &self.tran.is_some())
            .field(
                "dictionary",
                &self.dictionary.as_ref().map(DictSource::describe),
            )
            .field("dictionary_replace", &self.dictionary_replace)
            .field("dict_rows", &self.dict_rows)
            .field("row_order", &self.row_order)
            .field("on_code_case", &self.on_code_case)
            .field("recode", &self.recode)
            .field("truncate_excess_fields", &self.truncate_excess_fields)
            .finish()
    }
}

impl std::fmt::Debug for Merged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Merged")
            .field("bytes", &self.text.len())
            .field("notes", &self.notes.len())
            .field("revisions", &self.revisions.len())
            .finish_non_exhaustive()
    }
}
