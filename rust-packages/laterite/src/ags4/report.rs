//! What a validation run found.

use std::collections::BTreeMap;

/// How serious a finding is.
///
/// `#[non_exhaustive]`: the engine's severity set is a format-work concern and
/// may gain a level, which must not break a consumer's `match`.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// The file breaks the standard.
    Error,
    /// Suspicious but permitted — a malformed DICT, a nonstandard abbreviation.
    Warning,
    /// Informational only.
    Fyi,
}

impl Severity {
    /// The stable wire token, shared with the Python, Node and `lat` surfaces.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Fyi => "fyi",
        }
    }
}

/// One thing wrong with a file.
pub struct Finding {
    pub(crate) rule: String,
    /// The engine's own finding, kept whole: [`Report::to_json`] renders the
    /// engine's shape, location fields included, and holding the engine's
    /// record is what lets it do so without a second copy of every finding.
    pub(crate) inner: laterite_ags4_validator::Finding,
}

impl Finding {
    /// The rule label, e.g. `"AGS Format Rule 8"`.
    #[must_use]
    pub fn rule(&self) -> &str {
        &self.rule
    }

    /// The group the finding is about; empty when it is about the file itself.
    #[must_use]
    pub fn group(&self) -> &str {
        &self.inner.group
    }

    /// Human-readable detail.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.inner.desc
    }

    /// 1-indexed line in the source file, when the finding has one.
    #[must_use]
    pub fn line(&self) -> Option<u32> {
        self.inner.line
    }

    /// How serious.
    #[must_use]
    pub fn severity(&self) -> Severity {
        // Exhaustive on purpose: the engine's `Severity` is not
        // `#[non_exhaustive]`, so a new level there SHOULD stop this compiling
        // until someone decides what it means here.
        match self.inner.severity {
            laterite_ags4_validator::findings::Severity::Error => Severity::Error,
            laterite_ags4_validator::findings::Severity::Warning => Severity::Warning,
            laterite_ags4_validator::findings::Severity::Fyi => Severity::Fyi,
        }
    }
}

/// A rule that [`Validate::max_findings_per_rule`](super::Validate::max_findings_per_rule)
/// cut: it kept its first [`shown`](Truncation::shown) findings of
/// [`total`](Truncation::total).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Truncation {
    pub(crate) rule: String,
    pub(crate) shown: usize,
    pub(crate) total: usize,
}

impl Truncation {
    /// The rule label, e.g. `"AGS Format Rule 2a"`.
    #[must_use]
    pub fn rule(&self) -> &str {
        &self.rule
    }

    /// How many of its findings the report holds.
    #[must_use]
    pub fn shown(&self) -> usize {
        self.shown
    }

    /// How many findings the rule made.
    #[must_use]
    pub fn total(&self) -> usize {
        self.total
    }
}

/// How the edition a run judged by was chosen — see [`Report::resolution`].
///
/// `#[non_exhaustive]` for the reason [`Severity`] is: the engine's resolution
/// ladder is format work and may gain a rung.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Resolution {
    /// Named by the caller, through [`Validate::edition`](super::Validate::edition).
    Forced,
    /// The file's `TRAN_AGS` names a bundled edition exactly.
    Exact,
    /// The newest bundled patch of the `TRAN_AGS` major.minor (`4.1.5` reads
    /// as `4.1.1`).
    Guessed,
    /// No usable `TRAN_AGS`, so the bundled default.
    Fallback,
    /// A custom dictionary's base edition, detected from the dictionary itself.
    Structural,
    /// A custom dictionary given as a full replacement: no bundled edition
    /// contributes.
    Replacement,
}

impl Resolution {
    /// The stable wire token, shared with the Python, Node and `lat` surfaces
    /// (`"forced"`, `"exact"`, `"guessed"`, `"fallback"`, `"structural"`,
    /// `"replacement"`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Resolution::Forced => "forced",
            Resolution::Exact => "exact",
            Resolution::Guessed => "guessed",
            Resolution::Fallback => "fallback",
            Resolution::Structural => "structural",
            Resolution::Replacement => "replacement",
        }
    }

    /// Exhaustive on purpose, like the severity mapping in `convert`: the
    /// engine's enum is not `#[non_exhaustive]`, so a new rung there should
    /// stop this compiling until someone decides what it is called here.
    pub(crate) fn from_engine(r: laterite_ags4_validator::DictResolution) -> Resolution {
        use laterite_ags4_validator::DictResolution as R;
        match r {
            R::Forced => Resolution::Forced,
            R::ExactTranAgs => Resolution::Exact,
            R::GuessedPatch => Resolution::Guessed,
            R::Fallback => Resolution::Fallback,
            R::StructuralBase => Resolution::Structural,
            R::Replacement => Resolution::Replacement,
        }
    }
}

/// What a run knew about itself besides its findings: which input it judged,
/// against which edition, and what the caller asked the verdict to count.
pub(crate) struct Provenance {
    /// The label the JSON renderings name the input by — the path as given,
    /// `<bytes>` or `<text>`, as the Python surface labels them.
    pub(crate) file: String,
    pub(crate) edition: laterite_ags4_validator::DictVersion,
    pub(crate) resolution: laterite_ags4_validator::DictResolution,
    pub(crate) warnings_as_errors: bool,
}

/// The result of validating a file.
pub struct Report {
    findings: Vec<Finding>,
    truncated: Vec<Truncation>,
    /// The cut in the engine's own shape, for the JSON renderings.
    engine_truncated: laterite_ags4_validator::findings::Truncated,
    /// Every finding by tier, kept or not, and the verdict over them.
    verdict: laterite_ags4_validator::verdict::Verdict,
    certified: bool,
    revalidate_reason: Option<String>,
    file: String,
    edition: &'static str,
    resolution: Resolution,
}

impl Report {
    /// Counted by the engine's one verdict, so a finding a cap did not keep still
    /// counts here.
    pub(crate) fn new(
        found: laterite_ags4_validator::findings::Collected,
        certified: bool,
        revalidate_reason: Option<String>,
        provenance: Provenance,
    ) -> Report {
        let verdict = laterite_ags4_validator::verdict::Verdict::of(
            &found.findings,
            &found.truncated,
            provenance.warnings_as_errors,
        );
        Report {
            truncated: found
                .truncated
                .iter()
                .map(|(rule, t)| Truncation {
                    rule: rule.clone(),
                    shown: t.shown,
                    total: t.total,
                })
                .collect(),
            verdict,
            findings: super::convert(found.findings),
            engine_truncated: found.truncated,
            certified,
            revalidate_reason,
            file: provenance.file,
            edition: provenance.edition.as_str(),
            resolution: Resolution::from_engine(provenance.resolution),
        }
    }

    /// Did the file pass?
    ///
    /// Errors always fail. Warnings fail only under
    /// [`Validate::warnings_as_errors`](super::Validate::warnings_as_errors),
    /// and FYIs never do — so without that this stays true when warnings are
    /// present, which is why it is a distinct question from "did the run
    /// produce findings".
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.verdict.is_valid()
    }

    /// Every finding the report holds, ordered by rule then by the order the
    /// engine emitted them, so two runs over the same file are diffable. Under
    /// [`Validate::max_findings_per_rule`](super::Validate::max_findings_per_rule)
    /// that is each rule's first findings; [`Report::truncated`] says which rules
    /// had more.
    #[must_use]
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// The findings regrouped into the engine's map, for its renderers. Built
    /// on each render rather than held: [`Report::findings`] is the one
    /// resident copy, and it is already in the map's order. A capped rule
    /// never stores an empty list, so nothing is lost by rebuilding.
    fn engine_findings(&self) -> laterite_ags4_validator::Findings {
        let mut map = laterite_ags4_validator::Findings::new();
        for run in self.findings.chunk_by(|a, b| a.rule == b.rule) {
            map.insert(
                run[0].rule.clone(),
                run.iter().map(|f| f.inner.clone()).collect(),
            );
        }
        map
    }

    /// The same findings, grouped under their rule label, in rule order — the
    /// shape of the Python surface's `Report.by_rule()`.
    ///
    /// Each slice holds the findings the report kept, so under a per-rule cap
    /// its length is the cap; [`Report::truncated`] has each cut rule's total.
    #[must_use]
    pub fn by_rule(&self) -> BTreeMap<&str, &[Finding]> {
        let mut out = BTreeMap::new();
        // `findings()` is already in rule order, so each rule is one run.
        for run in self.findings().chunk_by(|a, b| a.rule == b.rule) {
            out.insert(run[0].rule.as_str(), run);
        }
        out
    }

    /// The report as JSON, byte-identical to `lat validate --json` and to the
    /// Python surface's `Report.to_json()` for the same run:
    /// `{file, findings: {rule: [...]}}`, plus `truncated` when a cap cut a
    /// rule. `file` is the path as given, `<bytes>` or `<text>`.
    ///
    /// Rendered on each call, not held.
    #[must_use]
    pub fn to_json(&self) -> String {
        laterite_ags4_validator::findings::findings_json(
            &self.file,
            &self.engine_findings(),
            &self.engine_truncated,
        )
    }

    /// The report as NDJSON, one finding per line, byte-identical to `lat
    /// validate --ndjson` and to the Python surface's `Report.to_ndjson()`.
    /// Empty when there are no findings; a capped run that cut a rule ends with
    /// one `{"truncated": ...}` record.
    #[must_use]
    pub fn to_ndjson(&self) -> String {
        laterite_ags4_validator::findings::findings_ndjson(
            &self.engine_findings(),
            &self.engine_truncated,
        )
    }

    /// The AGS4 edition the file was judged against (`"4.1.1"`, …), whether
    /// you forced it, `TRAN_AGS` named it, or the bundled default stood in. With
    /// a custom dictionary, the edition it was layered over.
    #[must_use]
    pub fn edition(&self) -> &str {
        self.edition
    }

    /// How [`Report::edition`] was chosen — see [`Resolution`].
    #[must_use]
    pub fn resolution(&self) -> Resolution {
        self.resolution
    }

    /// The rules a per-rule cap cut, in rule order. Empty when nothing was cut,
    /// which is always the case without a cap.
    #[must_use]
    pub fn truncated(&self) -> &[Truncation] {
        &self.truncated
    }

    /// Did an offered certificate stand in for the rule engine?
    ///
    /// Always `false` when no certificate was offered. It never means "nothing
    /// was checked": if `check_files` was on, the on-disk half ran regardless —
    /// a certificate is a statement about bytes, and a directory is not part of
    /// them.
    #[must_use]
    pub fn certified(&self) -> bool {
        self.certified
    }

    /// Why an offered certificate was NOT used, if one was offered and rejected.
    ///
    /// `None` when none was offered, or when it was accepted. Worth surfacing
    /// rather than swallowing: without it, a stale certificate looks exactly
    /// like a working one from the outside — same verdict, quietly paying for a
    /// full validation every time.
    #[must_use]
    pub fn revalidate_reason(&self) -> Option<&str> {
        self.revalidate_reason.as_deref()
    }

    /// How many findings at this severity — every one the run made, including
    /// any a per-rule cap did not keep.
    #[must_use]
    pub fn count(&self, severity: Severity) -> usize {
        match severity {
            Severity::Error => self.verdict.errors,
            Severity::Warning => self.verdict.warnings,
            Severity::Fyi => self.verdict.fyi,
        }
    }

    /// Were there no findings at all, at any severity?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.verdict.total() == 0
    }
}

impl std::fmt::Debug for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Finding")
            .field("rule", &self.rule)
            .field("group", &self.group())
            .field("line", &self.line())
            .field("severity", &self.severity())
            .field("description", &self.description())
            .finish_non_exhaustive()
    }
}

/// Counts, not the findings themselves: a report over a bad file can carry
/// thousands, and a panic message is not where anyone wants them.
impl std::fmt::Debug for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Report")
            .field("valid", &self.is_valid())
            .field("errors", &self.count(Severity::Error))
            .field("warnings", &self.count(Severity::Warning))
            .field("fyi", &self.count(Severity::Fyi))
            .field("edition", &self.edition)
            .field("resolution", &self.resolution)
            .finish_non_exhaustive()
    }
}
