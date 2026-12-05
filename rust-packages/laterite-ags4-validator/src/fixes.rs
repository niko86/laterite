//! Safe automatic fixes for a subset of AGS4 rule violations.
//!
//! This is a **separate** surface from [`crate::findings`] on purpose:
//! the `Finding`/`Location` JSON is a byte-faithful oracle (cross-checked
//! against python-ags4 and guarded by `line_only_finding_serializes_minimally`),
//! so a fix is never a field on a finding. Instead [`compute_fixes`] reads
//! the parsed file + the findings and emits a parallel `Vec<Fix>`; the UI
//! previews them and hands the user-selected subset back to [`apply_fixes`].
//! The validator engine (and its parity tests) are wholly untouched.
//!
//! **Scope = the full *safe* fix set.** A fix is included only when its
//! correct rewrite is unambiguous from the file alone:
//!
//!  * **Rule 2a** — normalise every line ending to CRLF (byte-level).
//!  * **Rule 1 (BOM)** — strip a leading UTF-8 BOM (byte-level, safe).
//!  * **Rule 1 (non-ASCII)** — RISKY transliterate: `ascii_fold` (deunicode)
//!    folds every non-ASCII char to a sensible ASCII equivalent (µ→"u",
//!    °→"deg", ß→"ss", accents→base) and the un-representable — incl. the
//!    U+FFFD corruption marker — to "?". A guess, so opt-in only.
//!  * **Rule 5** — re-quote a DATA row whose fields are not enclosed in
//!    double quotes, but *only* when the repair is provably lossless (#778):
//!    the row must bind without excess fields (#776's discriminator — an
//!    overflowing row is the one where nobody can say which split belongs to
//!    which heading), tokenize cleanly, and the re-quoted line must split
//!    back to the identical field list. Everything else stays declined.
//!  * **Rule 6** — delete an embedded CR inside a row.
//!  * **Rule 7** — rename a duplicate HEADING `X` to `X_1` (or `X_2` …).
//!    *Conditionally* safe: it can surface a Rule 9 unknown-heading
//!    finding, so the label flags that — we don't hide it.
//!  * **Rule 10a** — remove a DATA row that repeats an earlier row of its
//!    group in every field. Safe: the copy says nothing the first row does
//!    not. Rows that share a KEY and differ anywhere else are a conflict only
//!    a person can settle, and are left as Rule 10a reports them.
//!  * **Rule 11a/11b** — insert the spec-default `TRAN_DLIM` (`|`) /
//!    `TRAN_RCON` (`+`) into an empty cell of a column `TRAN` declares.
//!  * **Rule 16 (concatenator)** — **Risky**: when `TRAN` lacks either column
//!    and a `PA` value would pass split on the default `+` (O-64), add the
//!    absent columns and fill an empty one, both with their defaults. Kind
//!    `insert_tran_rcon`, as the concatenator is what it repairs. Nothing
//!    without a `TRAN` group, which Rule 14 reports.
//!  * **Rule 8** — reformat a numeric cell (nDP/nSCI/nSF) to its declared
//!    precision, but *only* when the cell actually parses as `f64` (never
//!    touch a non-numeric cell — that's a different, unsafe defect).
//!  * **Rule 8 (dates)** — make a `DT` column follow the UNIT it declares,
//!    whatever format that is, judged by the whole column (#1241). When every
//!    non-blank value shares one other form, ONE fix rewrites them all: **Safe**
//!    when each reads with certainty (day > 12, day == month, year-first, or a
//!    spelled month), **Risky** when day and month cannot be told apart in at
//!    least one (read day-first, a guess). A column where only some values are
//!    off gets nothing safe: each readable odd value is its own **Risky** fix.
//!    A column whose every value is month-first with a second number above 12
//!    is one **Risky** fix, read month-first; one that only looks month-first
//!    gets nothing at either tier (#1342). A value that is no real date in any
//!    reading is never changed.
//!  * **Rule 8 (dates, on request)** — [`DateMismatchMode::Unit`] settles the
//!    same disagreement the other way: the UNIT cell is rewritten to declare
//!    the values as they stand, and the new unit is listed in the `UNIT` group
//!    when it is missing. **Risky**, and only for a column whose every value
//!    shares one form.
//!  * **Rule 16** — trim the surrounding whitespace off a `PA` value whose
//!    every failing part is, once trimmed, a code ABBR already defines under
//!    that heading (`" D"` → `"D"`, `"B + D"` → `"B+D"`). Safe: it picks no
//!    code, it only removes padding from one the file already names. A cell
//!    with any part that stays undefined is left whole.
//!  * **Rule 16 (on request)** — rewrite ABBR codes the caller names
//!    ([`CodeRewrite`], #1024): a `recode` mapping, or the edition's single
//!    standard spelling of a case-variant set. Never computed unless asked
//!    for, and never chosen here: the "did you mean" closeness behind the
//!    Rule 16 FYIs only suggests. The rewrite is the shared
//!    `laterite_ags4_reference::recode` plan merge uses; where merge refuses a
//!    rewrite that would give two rows one KEY, `fix` leaves that set as
//!    written and says so ([`SkippedRewrite`]).
//!
//! Apply ordering + the expected-value guard live in [`apply_fixes`]: a
//! span carries the text it *expects* to find, so a stale/over-applied
//! edit is skipped rather than corrupting the file.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::dict::Dictionary;
use crate::effective_dict::EffectiveDict;
use crate::findings::{Findings, Target};
use crate::parse::{ParsedFile, field_span, split_ags_line};
use crate::rules::date_columns::{DateColumn, Reading, Shape, date_columns};
use crate::rules::groups::{AbbrLookup, DEFAULT_DLIM, DEFAULT_RCON};
use crate::rules::typed_values::{format_ndp, format_nsci, format_nsf};
use laterite_ags4_reference::recode::{Mapping, Rewrite, plan_rewrite, resolve_mapping};
// The rewrite's vocabulary, re-exported so a surface that only depends on the
// validator (the browser engine) names it without a second dependency.
pub use laterite_ags4_reference::recode::{CodeCaseMode, Recode, RecodeError};

/// One in-line text edit: replace the char range `[start, end)` on a
/// 1-based source `line` with `replacement`. `expected` is the text the
/// span is believed to currently hold — [`apply_fixes`] compares the live
/// slice against it and skips the edit if they differ, so a fix computed
/// against a now-stale line can never silently corrupt content. Char
/// offsets are Unicode scalars (not bytes), matching [`field_span`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpanEdit {
    pub line: u32,
    pub start: u32,
    pub end: u32,
    pub replacement: String,
    pub expected: String,
}

/// Which kind of fix this is — drives the UI grouping/label and tells the
/// applier whether the work is byte-level (BOM / CRLF, no spans) or a set
/// of in-line [`SpanEdit`]s. `snake_case` in JSON to match the TS union.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixKind {
    NormalizeCrlf,
    StripBom,
    StripEmbeddedCr,
    RenameDuplicateHeading,
    InsertTranDlim,
    InsertTranRcon,
    ReformatNumeric,
    CanonicalizeDatetime,
    NormalizeTypography,
    PadShortRow,
    QuoteUnquotedRow,
    TrimAbbreviation,
    /// A caller-requested ABBR code rewrite ([`CodeRewrite`]). One of the two
    /// kinds that remove lines: an edit spanning a whole line and replacing it
    /// with nothing deletes that line, terminator and all — an ABBR row whose
    /// code collapsed into one the file already declares.
    RecodeAbbreviation,
    /// Remove a DATA row that repeats an earlier row of its group in every
    /// field. The other kind that removes lines, by the same whole-line edit.
    RemoveDuplicateRow,
    /// Rewrite a `DT` column's UNIT cell to declare its values as they stand
    /// ([`DateMismatchMode::Unit`]). The one kind that adds a line: an edit
    /// at the end of the `UNIT` group's last line whose replacement starts
    /// with a line break carries the row listing the new unit.
    RewriteDatetimeUnit,
}

/// How confident the fix is. `Safe` rewrites are unambiguous from the file
/// alone and apply with `fix-all-safe`; `Risky` ones *guess intent* (a lossy
/// or potentially-surprising rewrite) and are excluded from the bulk action —
/// the UI surfaces them separately for explicit opt-in. The field is what
/// lets the engine offer fixes that were previously skipped as "unsafe to
/// auto-apply" (e.g. typographic→ASCII substitution) instead of withholding
/// them entirely. `snake_case` in JSON to match the TS union.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixRisk {
    Safe,
    Risky,
}

impl FixKind {
    /// The wire spelling — the serde `snake_case` rename, and held equal to
    /// it by test. Host bindings building the `applied` ledger call this
    /// instead of a JSON round-trip or their own literals: before it existed
    /// the py/node pair had drifted into one mechanism each, which is one
    /// serde rename away from two surfaces spelling the same fix differently
    /// (#937).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NormalizeCrlf => "normalize_crlf",
            Self::StripBom => "strip_bom",
            Self::StripEmbeddedCr => "strip_embedded_cr",
            Self::RenameDuplicateHeading => "rename_duplicate_heading",
            Self::InsertTranDlim => "insert_tran_dlim",
            Self::InsertTranRcon => "insert_tran_rcon",
            Self::ReformatNumeric => "reformat_numeric",
            Self::CanonicalizeDatetime => "canonicalize_datetime",
            Self::NormalizeTypography => "normalize_typography",
            Self::PadShortRow => "pad_short_row",
            Self::QuoteUnquotedRow => "quote_unquoted_row",
            Self::TrimAbbreviation => "trim_abbreviation",
            Self::RecodeAbbreviation => "recode_abbreviation",
            Self::RemoveDuplicateRow => "remove_duplicate_row",
            Self::RewriteDatetimeUnit => "rewrite_datetime_unit",
        }
    }
}

impl FixRisk {
    /// See [`FixKind::as_str`] — same contract, same agreement test.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Risky => "risky",
        }
    }
}

/// One proposed fix. `edits` is empty for the two byte-level kinds
/// (`NormalizeCrlf`/`StripBom` operate on the whole document, not a span).
/// `rule` is the exact rule-label const (`"AGS Format Rule 8"`, …) so the
/// UI can cross-link back to the originating finding section. `line` is
/// the anchor line for ordering/preview (`None` for whole-file kinds).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fix {
    pub kind: FixKind,
    pub label: String,
    pub rule: String,
    pub line: Option<u32>,
    /// Safe (bulk-applicable) vs risky (opt-in only) — see [`FixRisk`].
    pub risk: FixRisk,
    pub edits: Vec<SpanEdit>,
}

pub type Fixes = Vec<Fix>;

impl SpanEdit {
    /// Whether this edit deletes its whole line — only ever honoured on the
    /// two kinds that drop rows, [`FixKind::RecodeAbbreviation`] and
    /// [`FixKind::RemoveDuplicateRow`].
    fn removes_line(&self) -> bool {
        self.start == 0
            && self.replacement.is_empty()
            && self.end as usize == self.expected.chars().count()
    }
}

impl Fix {
    /// Whether applying `edit`, one of this fix's own, deletes its line
    /// outright rather than rewriting it: the test [`apply_fixes`] applies, so
    /// a preview that asks here shows what applying will do.
    #[must_use]
    pub fn removes_line(&self, edit: &SpanEdit) -> bool {
        matches!(
            self.kind,
            FixKind::RecodeAbbreviation | FixKind::RemoveDuplicateRow
        ) && edit.removes_line()
    }
}

// Rule-label consts. Kept local (the rule modules' own consts are
// private) — these must stay string-identical to them; the compute tests
// exercise each so drift is caught.
const RULE_1: &str = "AGS Format Rule 1";
const RULE_2A: &str = "AGS Format Rule 2a";
const RULE_4: &str = "AGS Format Rule 4";
const RULE_5: &str = "AGS Format Rule 5";
const RULE_6: &str = "AGS Format Rule 6";
const RULE_7: &str = "AGS Format Rule 7";
const RULE_8: &str = "AGS Format Rule 8";
const RULE_10A: &str = "AGS Format Rule 10a";
const RULE_11A: &str = "AGS Format Rule 11a";
const RULE_11B: &str = "AGS Format Rule 11b";
const RULE_16: &str = "AGS Format Rule 16";

/// The rule suffixes the fix engine can repair (the `RULE_*` consts above, sans
/// the `"AGS Format Rule "` prefix) — the single source for the catalogue's
/// `fixable` flag (`crate::catalogue`). The `fixable_labels_match_rule_consts`
/// test keeps it in lock-step with the consts, so a new fix can't leave the
/// catalogue's `fixable` stale.
pub const FIXABLE_RULE_LABELS: &[&str] = &[
    "1", "2a", "4", "5", "6", "7", "8", "10a", "11a", "11b", "16",
];

/// Rule 5's `NotEnclosed` desc, string-identical to `rules::line_format`'s (the
/// compute test drives the real validator, so drift is caught). The
/// `EmbeddedQuote` wording is deliberately absent: an un-doubled quote leaves
/// the field boundaries themselves in doubt, so no re-quote can be proven
/// lossless for it.
const RULE_5_NOT_ENCLOSED: &str = "Row has field(s) not enclosed in double quotes.";

/// Walk the findings + the parsed file and emit one [`Fix`] per fixable
/// finding. Pure read — never mutates `parsed` or `found` (the oracle
/// stays intact). Findings whose fix would be ambiguous/unsafe (Rule 1
/// non-ASCII, any rule not listed) are simply skipped.
///
/// `dict` must be the dictionary `found` was checked against: the Rule 16
/// trim reads KEY identity from it (merged with the file's own DICT) to
/// refuse a rewrite that would collapse two rows onto one KEY tuple.
pub fn compute_fixes(parsed: &ParsedFile, found: &Findings, dict: Dictionary<'_>) -> Fixes {
    compute_fixes_directed(parsed, found, dict, DateMismatchMode::Values)
}

/// [`compute_fixes`], settling a `DT` column that disagrees with its UNIT the
/// way `on_date_mismatch` says (#1241). [`DateMismatchMode::Values`] is
/// [`compute_fixes`] exactly. [`DateMismatchMode::Unit`] offers no rewrite of
/// any date value and, for each column whose every value shares one form, a
/// risky [`FixKind::RewriteDatetimeUnit`] instead.
pub fn compute_fixes_directed(
    parsed: &ParsedFile,
    found: &Findings,
    dict: Dictionary<'_>,
    on_date_mismatch: DateMismatchMode,
) -> Fixes {
    // Raw-line text by 1-based number, so a finding → its on-line span is
    // O(1). `field_span` runs over this raw text (quotes + tag intact).
    let line_text: HashMap<u32, &str> = parsed
        .raw_lines
        .iter()
        .map(|rl| (rl.number, parsed.line_text(rl)))
        .collect();

    let mut fixes: Fixes = Vec::new();

    // -- Rule 2a: one whole-file CRLF normalisation if ANY line missed it
    //    (an LF-only line, or an unterminated final line). The per-line
    //    findings collapse to a single byte-level fix.
    if found.contains_key(RULE_2A) && parsed.raw_lines.iter().any(|rl| !rl.had_crlf) {
        fixes.push(Fix {
            kind: FixKind::NormalizeCrlf,
            label: "Normalise all line endings to CRLF (Rule 2a)".to_string(),
            rule: RULE_2A.to_string(),
            line: None,
            risk: FixRisk::Safe,
            edits: Vec::new(),
        });
    }

    // -- Rule 1: BOM only. The non-ASCII >255 arm is unfixable; we tell
    //    the two apart by the flag, not by parsing the desc.
    if parsed.has_bom && found.contains_key(RULE_1) {
        fixes.push(Fix {
            kind: FixKind::StripBom,
            label: "Strip the UTF-8 byte-order mark (Rule 1)".to_string(),
            rule: RULE_1.to_string(),
            line: None,
            risk: FixRisk::Safe,
            edits: Vec::new(),
        });
    }

    // -- Rule 6: delete each embedded CR/LF (the finding carries its span).
    //    Rule 6 bans both CR and LF within a row, and the quote-aware splitter
    //    now keeps an embedded LF in the field too (#422) — so delete exactly
    //    the char that's there (`expected` must match on apply, else the LF
    //    left after stripping a CR of a `\r\n` pair would never converge). The
    //    per-char fix iterates: `\r\n` strips over two passes (well within the
    //    bounded-fixpoint budget).
    if let Some(items) = found.get(RULE_6) {
        for f in items {
            let (Some(line), Some((s, e))) = (f.line, f.location.char_span) else {
                continue;
            };
            let Some(ch) = line_text
                .get(&line)
                .and_then(|t| t.chars().nth(s as usize))
                .filter(|c| *c == '\r' || *c == '\n')
            else {
                continue; // span doesn't point at a CR/LF (stale) → skip
            };
            fixes.push(Fix {
                kind: FixKind::StripEmbeddedCr,
                label: format!("Delete embedded CR/LF on line {line} (Rule 6)"),
                rule: RULE_6.to_string(),
                line: Some(line),
                risk: FixRisk::Safe,
                edits: vec![SpanEdit {
                    line,
                    start: s,
                    end: e,
                    replacement: String::new(),
                    expected: ch.to_string(),
                }],
            });
        }
    }

    // -- Rule 7: rename the LATER duplicate heading. The finding carries
    //    the duplicate name (Target::Heading + heading) but no field
    //    index, so we re-derive the offending field from the HEADING row.
    if let Some(items) = found.get(RULE_7) {
        for f in items {
            if f.location.target != Target::Heading {
                continue; // the order-facet findings (Rule 7_2) aren't fixable here
            }
            let (Some(line), Some(dup)) = (f.line, f.location.heading.as_deref()) else {
                continue;
            };
            // Find the group whose HEADING row is on this line, to know the
            // sibling names (for an X_1-taken collision) + the field index.
            let Some(group) = parsed
                .groups
                .values()
                .find(|g| g.heading_line == Some(line))
            else {
                continue;
            };
            // The LATER occurrence is the second match of `dup`.
            let mut seen = 0usize;
            let Some(ci) = group.headings.iter().position(|h| {
                if h == dup {
                    seen += 1;
                    seen == 2
                } else {
                    false
                }
            }) else {
                continue;
            };
            // Pick X_1, or X_2 … if a sibling already owns the lower index.
            let mut suffix = 1u32;
            let new_name = loop {
                let cand = format!("{dup}_{suffix}");
                if !group.headings.iter().any(|h| h == &cand) {
                    break cand;
                }
                suffix += 1;
            };
            let Some(raw) = line_text.get(&line) else {
                continue;
            };
            // `ci` is a heading's column index within one AGS4 group — bounded
            // by that group's heading count (dictionary-bounded, a few dozen
            // at most), nowhere near u32::MAX.
            #[allow(clippy::cast_possible_truncation)]
            let Some((s, e)) = field_span(raw, ci as u32) else {
                continue;
            };
            fixes.push(Fix {
                kind: FixKind::RenameDuplicateHeading,
                label: format!(
                    "Rename duplicate heading {dup}→{new_name} \
                     (may surface a Rule 9 unknown-heading finding)"
                ),
                rule: RULE_7.to_string(),
                line: Some(line),
                // Risky: the rename can introduce a fresh Rule 9 finding (the
                // renamed heading isn't in the dictionary), so it's opt-in,
                // not part of fix-all-safe.
                risk: FixRisk::Risky,
                edits: vec![SpanEdit {
                    line,
                    start: s,
                    end: e,
                    replacement: new_name,
                    expected: dup.to_string(),
                }],
            });
        }
    }

    // -- Rule 11a / 11b: insert the spec-default delimiter / concatenator
    //    into the TRAN DATA row's TRAN_DLIM / TRAN_RCON cell. The findings
    //    are line-only (whole-row), so re-derive the exact cell span from
    //    the ParsedFile, matching how rule_11 itself locates the column.
    if (found.contains_key(RULE_11A) || found.contains_key(RULE_11B))
        && let Some(tran) = parsed.groups.get("TRAN")
        && let Some(data) = tran.rows.first()
    {
        let raw = line_text.get(&data.line).copied();
        let mut insert = |col: &str, repl: &str, rule: &str, kind: FixKind, label: &str| {
            let (Some(ci), Some(raw)) = (tran.headings.iter().position(|h| h == col), raw) else {
                return;
            };
            // Only propose when the cell is actually empty (the
            // finding fired). field_span gives the inner span — for
            // an empty `""` field that's a zero-width point just
            // inside the quotes, exactly where the value belongs.
            let cur = tran.value_at(data, ci).unwrap_or("");
            if !cur.is_empty() {
                return;
            }
            // `ci` is TRAN_DLIM/TRAN_RCON's column index within the
            // TRAN group — bounded by TRAN's heading count
            // (dictionary-bounded), nowhere near u32::MAX.
            #[allow(clippy::cast_possible_truncation)]
            let Some((s, e)) = field_span(raw, ci as u32) else {
                return;
            };
            fixes.push(Fix {
                kind,
                label: label.to_string(),
                rule: rule.to_string(),
                line: Some(data.line),
                risk: FixRisk::Safe,
                edits: vec![SpanEdit {
                    line: data.line,
                    start: s,
                    end: e,
                    replacement: repl.to_string(),
                    expected: String::new(), // empty cell
                }],
            });
        };
        if found.contains_key(RULE_11A) {
            insert(
                "TRAN_DLIM",
                DEFAULT_DLIM,
                RULE_11A,
                FixKind::InsertTranDlim,
                "Insert the default record-link delimiter \"|\" into TRAN_DLIM (Rule 11a)",
            );
        }
        if found.contains_key(RULE_11B) {
            insert(
                "TRAN_RCON",
                DEFAULT_RCON,
                RULE_11B,
                FixKind::InsertTranRcon,
                "Insert the default record-link concatenator \"+\" into TRAN_RCON (Rule 11b)",
            );
        }
    }

    // -- Rule 16 (concatenator): declare the default TRAN_DLIM / TRAN_RCON
    //    for a file that lacks a column and whose Rule 16 finding the default
    //    split would clear (O-64). A file with both columns gets the safe
    //    fills above instead, since Rule 11a/11b report an empty one there.
    if found.contains_key(RULE_16)
        && let Some(fix) = tran_defaults_fix(parsed, dict, &line_text)
    {
        fixes.push(fix);
    }

    // -- Rule 8: reformat a numeric cell to its declared precision, only
    //    when the cell parses as f64 (never touch a non-numeric defect).
    if let Some(items) = found.get(RULE_8) {
        for f in items {
            if f.location.target != Target::Cell {
                continue;
            }
            let (Some(line), Some(ci)) = (f.line, f.location.field_index) else {
                continue;
            };
            let Some(group) = parsed.groups.get(&f.group) else {
                continue;
            };
            let ty = group.types.get(ci as usize).map_or("", String::as_str);
            let raw = match line_text.get(&line) {
                Some(r) => *r,
                None => continue,
            };
            let Some((s, e)) = field_span(raw, ci) else {
                continue;
            };
            // The current cell value, sliced from the raw line so the
            // expected-guard matches exactly what's on disk.
            let cur: String = raw
                .chars()
                .skip(s as usize)
                .take((e - s) as usize)
                .collect();

            // A numeric cell that parses as f64 gets a SAFE reprecision. A DT
            // cell is not repaired from its own finding: dates are judged by
            // the column, below.
            let Some(reformat) = numeric_reformat(ty) else {
                continue; // DT/ID/T/U/YN/DMS/X/… have no per-cell reformat
            };
            let Ok(v) = cur.trim().parse::<f64>() else {
                continue; // not numeric → unsafe to reformat, skip
            };
            let new_val = reformat(v);
            if new_val == cur {
                continue; // already correct (cheap guard)
            }
            fixes.push(Fix {
                kind: FixKind::ReformatNumeric,
                label: format!("Reformat {cur:?} → {new_val:?} to match TYPE {ty} (Rule 8)"),
                rule: RULE_8.to_string(),
                line: Some(line),
                risk: FixRisk::Safe,
                edits: vec![SpanEdit {
                    line,
                    start: s,
                    end: e,
                    replacement: new_val,
                    expected: cur,
                }],
            });
        }
    }

    // -- Rule 8 (dates): settle each DT column that disagrees with its UNIT,
    //    judged whole. The columns come from the reading the Rule 8 note uses
    //    (`rules::date_columns`), whose odd values are exactly the ones Rule 8
    //    reported, so the repair touches nothing the rule did not flag.
    if found.contains_key(RULE_8) {
        let columns = date_columns(parsed);
        match on_date_mismatch {
            DateMismatchMode::Values => {
                for col in &columns {
                    date_value_fixes(col, &line_text, &mut fixes);
                }
            }
            DateMismatchMode::Unit => date_unit_fixes(parsed, &columns, &line_text, &mut fixes),
        }
    }

    // -- Rule 1 (non-ASCII): RISKY transliterate→ASCII. The non-ASCII arm of
    //    Rule 1 was previously left unfixed — there's no *safe* rewrite for an
    //    arbitrary >127 character without guessing intent. The risk field lets
    //    us offer it opt-in instead of withholding it: `ascii_fold` (deunicode)
    //    picks a sensible ASCII equivalent for every non-ASCII char (µ→"u",
    //    °→"deg", ß→"ss", accents→base) and folds the un-representable — incl.
    //    the U+FFFD corruption marker — to "?". Each substitution is its own
    //    expected-guarded SpanEdit, so a stale line simply no-ops.
    if let Some(items) = found.get(RULE_1) {
        for f in items {
            let Some(line) = f.line else { continue };
            let Some(raw) = line_text.get(&line) else {
                continue;
            };
            // `i` is a char offset within ONE AGS4 line — bounded by that
            // line's length, which cannot realistically reach u32::MAX
            // chars for real geotechnical data.
            #[allow(clippy::cast_possible_truncation)]
            let edits: Vec<SpanEdit> = raw
                .chars()
                .enumerate()
                .filter_map(|(i, c)| {
                    ascii_fold(c).map(|repl| SpanEdit {
                        line,
                        start: i as u32,
                        end: i as u32 + 1,
                        // A fold that yields `"` (e.g. a curly double-quote →
                        // straight quote) sits INSIDE a quoted AGS field, where a
                        // bare `"` reads as an early field terminator — truncating
                        // the cell and dropping everything after it. AGS4 escapes a
                        // literal quote by doubling it, so double any `"` produced.
                        replacement: repl.replace('"', "\"\""),
                        expected: c.to_string(),
                    })
                })
                .collect();
            if edits.is_empty() {
                continue; // line has no non-ASCII char → nothing to fold
            }
            let n = edits.len();
            fixes.push(Fix {
                kind: FixKind::NormalizeTypography,
                label: format!(
                    "Replace {n} non-ASCII character{} with ASCII on line {line} (Rule 1)",
                    if n == 1 { "" } else { "s" }
                ),
                rule: RULE_1.to_string(),
                line: Some(line),
                risk: FixRisk::Risky,
                edits,
            });
        }
    }

    // -- Rule 4: pad a DATA row that has FEWER fields than its HEADING row
    //    with empty fields so it conforms. SAFE — it only appends empty cells
    //    (existing data untouched, no value invented). A row with TOO MANY
    //    fields is left alone (dropping data would be lossy), as are short
    //    UNIT/TYPE/GROUP rows (their fix is structural, not a blank cell).
    if let Some(items) = found.get(RULE_4) {
        for f in items {
            let Some(line) = f.line else { continue };
            let Some(group) = parsed.groups.get(&f.group) else {
                continue;
            };
            let Some(row) = group.rows.iter().find(|r| r.line == line) else {
                continue; // not a DATA row (UNIT/TYPE/GROUP arity) → skip
            };
            let want = group.headings.len();
            let have = row.n_values();
            if have >= want {
                continue; // exact, or too many — padding doesn't apply
            }
            let Some(raw) = line_text.get(&line) else {
                continue;
            };
            // A malformed row (unterminated quote, or stray chars between a
            // closing quote and the next comma) makes `have` unreliable: the
            // tokenizer SKIPS the dropped content, so the count is short for a
            // reason padding won't fix — appending blanks would paper over lost
            // data. Don't offer the safe pad for those; the Rule 4/7 finding
            // still flags the row for manual repair.
            if !row_is_clean(raw) {
                continue;
            }
            // Append at the end of the line body (CR already stripped in
            // raw_lines), as an empty-slice replacement guarded by "".
            // A char count of ONE AGS4 line — bounded well under u32::MAX.
            #[allow(clippy::cast_possible_truncation)]
            let end = raw.chars().count() as u32;
            let missing = want - have;
            // A trailing comma already opens the slot for one empty field that
            // `split_ags_line` doesn't count — so the FIRST appended cell must
            // omit its leading comma, else `"DATA","BH01",` over-pads to
            // `"DATA","BH01",,""` (one field too many).
            let replacement = if raw.ends_with(',') {
                let mut s = String::from("\"\"");
                s.push_str(&",\"\"".repeat(missing - 1));
                s
            } else {
                ",\"\"".repeat(missing)
            };
            fixes.push(Fix {
                kind: FixKind::PadShortRow,
                label: format!(
                    "Pad DATA row on line {line} with {missing} empty field{} to match the {want}-column HEADING (Rule 4)",
                    if missing == 1 { "" } else { "s" }
                ),
                rule: RULE_4.to_string(),
                line: Some(line),
                risk: FixRisk::Safe,
                edits: vec![SpanEdit {
                    line,
                    start: end,
                    end,
                    replacement,
                    expected: String::new(),
                }],
            });
        }
    }

    // -- Rule 5: re-quote a DATA row whose fields are not enclosed in double
    //    quotes — ONLY when the repair is provably lossless (#778). The
    //    ambiguity Rule 5 was excluded for lives entirely in the OVERFLOWING
    //    row (more fields than the group declares headings — #776's
    //    discriminator: nobody can say which split belongs to which heading);
    //    a row that binds without excess re-quotes to exactly the values the
    //    tolerant read already holds. Declined, and still flagged for manual
    //    repair: overflowing rows, the EmbeddedQuote deviation (the field
    //    boundaries themselves are in doubt), non-DATA rows (an unquoted
    //    HEADING row *defines* the width there is to check against),
    //    malformed rows the tokenizer tolerated by dropping content
    //    (`row_is_clean`), and a SHORT row ending in a comma (its re-quote
    //    cannot compose with Rule 4's pad edit on the same line).
    if let Some(items) = found.get(RULE_5) {
        for f in items {
            let Some(line) = f.line else { continue };
            if f.desc != RULE_5_NOT_ENCLOSED {
                continue; // EmbeddedQuote territory — never provably lossless
            }
            let Some(raw) = line_text.get(&line) else {
                continue;
            };
            let raw: &str = raw;
            // Locate the DATA row by line: Rule 5 findings carry no group
            // (line_format runs per-line), and only a bound DATA row has a
            // declared width to check the no-overflow condition against.
            let Some((group, row)) = parsed
                .groups
                .values()
                .find_map(|g| g.rows.iter().find(|r| r.line == line).map(|r| (g, r)))
            else {
                continue; // HEADING/UNIT/TYPE/GROUP row, or a row outside any group
            };
            if row.n_values() > group.headings.len() {
                continue; // overflow — the one genuinely ambiguous case
            }
            if !row_is_clean(raw) {
                continue; // the tokenizer dropped content — re-quoting bakes the loss in
            }
            if raw.ends_with(',') && row.n_values() < group.headings.len() {
                // Rule 4's pad edit for this same line assumes the trailing
                // comma survives; our whole-line replacement consumes it, so
                // the two edits would corrupt when composed. Rare enough to
                // decline rather than special-case.
                continue;
            }
            let fields = split_ags_line(raw);
            if fields.is_empty() {
                continue;
            }
            // Build the fully-quoted line and PROVE losslessness: the
            // re-quoted line must tokenize back to the identical field list.
            // This turns every case-analysis above into a checked invariant —
            // a row this equality cannot hold for is declined, not guessed at.
            let requoted = fields
                .iter()
                .map(|v| format!("\"{}\"", v.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(",");
            if split_ags_line(&requoted) != fields {
                continue;
            }
            if requoted == raw {
                continue; // already canonical — nothing to rewrite
            }
            // A char count of ONE AGS4 line — bounded well under u32::MAX.
            #[allow(clippy::cast_possible_truncation)]
            let end = raw.chars().count() as u32;
            let n = fields.len();
            fixes.push(Fix {
                kind: FixKind::QuoteUnquotedRow,
                label: format!(
                    "Enclose the {n} field{} of the DATA row on line {line} in double quotes (Rule 5)",
                    if n == 1 { "" } else { "s" }
                ),
                rule: RULE_5.to_string(),
                line: Some(line),
                risk: FixRisk::Safe,
                edits: vec![SpanEdit {
                    line,
                    start: 0,
                    end,
                    replacement: requoted,
                    expected: raw.to_string(),
                }],
            });
        }
    }

    // -- Rule 10a: remove a DATA row that repeats an earlier row of its group
    //    in every field. The copy carries nothing the first row does not, so
    //    dropping it cannot change what the file says. Candidates are the rows
    //    Rule 10a itself flagged for sharing a KEY tuple — rows equal in every
    //    field are necessarily among them — so the repair touches nothing the
    //    rule did not report. Equality is over the PARSED values, all of them
    //    and exactly: quoting is not content, a trailing space is, and a short
    //    row is not a copy of a full one. Rows that share a KEY but differ
    //    anywhere are left alone — which to keep is a judgement. So is a row
    //    the tokenizer had to repair (`row_is_clean`): its parsed values no
    //    longer say everything its line does.
    if let Some(items) = found.get(RULE_10A) {
        // A sorted list rather than a set: the lines arrive in row order, and
        // a second set type is code the browser engine downloads.
        let mut flagged: Vec<(&str, u32)> = items
            .iter()
            .filter(|f| f.location.target == Target::Cell)
            .filter_map(|f| f.line.map(|l| (f.group.as_str(), l)))
            .collect();
        flagged.sort_unstable();
        flagged.dedup();
        let mut at = 0;
        while at < flagged.len() {
            let code = flagged[at].0;
            let n = flagged[at..].partition_point(|(c, _)| *c == code);
            let lines = &flagged[at..at + n];
            at += n;
            let Some(group) = parsed.groups.get(code) else {
                continue;
            };
            // Every field of a row → the line of its first occurrence.
            let mut first_seen: HashMap<Vec<&str>, u32> = HashMap::new();
            for row in &group.rows {
                if lines.binary_search(&(code, row.line)).is_err() {
                    continue;
                }
                let Some(raw) = line_text.get(&row.line).copied() else {
                    continue;
                };
                if !row_is_clean(raw) {
                    continue;
                }
                let values: Vec<&str> = (0..row.n_values())
                    .filter_map(|ci| group.value_at(row, ci))
                    .collect();
                let first = *first_seen.entry(values).or_insert(row.line);
                if first == row.line {
                    continue; // the first occurrence stays
                }
                // A char count of ONE AGS4 line — bounded well under u32::MAX.
                #[allow(clippy::cast_possible_truncation)]
                let end = raw.chars().count() as u32;
                fixes.push(Fix {
                    kind: FixKind::RemoveDuplicateRow,
                    label: format!("Remove DATA row identical to line {first} (Rule 10a)"),
                    rule: RULE_10A.to_string(),
                    line: Some(row.line),
                    risk: FixRisk::Safe,
                    edits: vec![SpanEdit {
                        line: row.line,
                        start: 0,
                        end,
                        replacement: String::new(),
                        expected: raw.to_string(),
                    }],
                });
            }
        }
    }

    // -- Rule 16: trim padding off a PA value. Rule 16's findings carry no
    //    line or cell, so the cells are re-derived from the parsed file with
    //    the rule's own lookup — the repair can then only touch what the rule
    //    flags. One fix per (heading, value), carrying an edit for EVERY cell
    //    under that heading that holds the value, in every group and whatever
    //    its declared TYPE: a padded KEY value is repeated down the parent/child
    //    chain, and rewriting only some copies would trade Rule 16 for Rule 10c.
    //    A rewrite that would make two rows of any group share a KEY tuple they
    //    did not share before is withheld whole (`trims_merge_keys`): the padding
    //    is then the only thing telling those rows apart, and a safe fix must
    //    not trade a Rule 16 finding for a Rule 10a one. Those cells keep their
    //    Rule 16 error and padding FYI; the rest of the file is still fixed.
    if found.contains_key(RULE_16)
        && let Some(lookup) = AbbrLookup::of(parsed)
    {
        let mut repairs: BTreeMap<(&str, &str), String> = BTreeMap::new();
        for code in &parsed.group_order {
            let g = &parsed.groups[code];
            for (ci, ty) in g.types.iter().enumerate() {
                if ty.trim() != "PA" {
                    continue;
                }
                let Some(hd) = g.headings.get(ci) else {
                    continue;
                };
                for row in &g.rows {
                    let Some(v) = g.value_at(row, ci) else {
                        continue;
                    };
                    if repairs.contains_key(&(hd.as_str(), v)) {
                        continue;
                    }
                    if let Some(r) = lookup.trim_repair(hd, v) {
                        repairs.insert((hd.as_str(), v), r);
                    }
                }
            }
        }
        // Greedy, in (heading, value) order: each candidate is judged with
        // the ones already accepted applied, so two trims that are harmless
        // alone but collide together cannot both get through.
        let eff = EffectiveDict::build(parsed, dict);
        let mut accepted: BTreeMap<(&str, &str), String> = BTreeMap::new();
        for (key, repaired) in repairs {
            accepted.insert(key, repaired);
            if trims_merge_keys(parsed, &eff, &accepted) {
                accepted.remove(&key);
            }
        }
        for ((hd, v), repaired) in accepted {
            let mut edits = Vec::new();
            for code in &parsed.group_order {
                let g = &parsed.groups[code];
                let Some(ci) = g.headings.iter().position(|h| h == hd) else {
                    continue;
                };
                for row in &g.rows {
                    if g.value_at(row, ci) != Some(v) {
                        continue;
                    }
                    let Some(raw) = line_text.get(&row.line) else {
                        continue;
                    };
                    // `ci` is a heading's column index within one AGS4
                    // group — dictionary-bounded, nowhere near u32::MAX.
                    #[allow(clippy::cast_possible_truncation)]
                    let Some((s, e)) = field_span(raw, ci as u32) else {
                        continue;
                    };
                    // The on-disk slice, not `v`: a quote inside a quoted
                    // field is doubled there, and the guard compares bytes.
                    let expected: String = raw
                        .chars()
                        .skip(s as usize)
                        .take((e - s) as usize)
                        .collect();
                    edits.push(SpanEdit {
                        line: row.line,
                        start: s,
                        end: e,
                        replacement: repaired.replace('"', "\"\""),
                        expected,
                    });
                }
            }
            let Some(line) = edits.first().map(|ed| ed.line) else {
                continue;
            };
            let n = edits.len();
            fixes.push(Fix {
                kind: FixKind::TrimAbbreviation,
                label: format!(
                    "Trim the whitespace around abbreviation {v:?} → {repaired:?} under {hd} \
                         ({n} cell{}, Rule 16)",
                    if n == 1 { "" } else { "s" }
                ),
                rule: RULE_16.to_string(),
                line: Some(line),
                risk: FixRisk::Safe,
                edits,
            });
        }
    }

    fixes
}

/// The risky O-64 repair: give `TRAN` the default `TRAN_DLIM` and `TRAN_RCON`
/// when it lacks one of the columns and some `PA` value fails Rule 16 only
/// because nothing splits it (`AbbrLookup::default_split`). An absent column
/// is added at its dictionary position, on the HEADING, UNIT and TYPE rows and
/// every DATA row; a present one that is empty gets the default, since Rule
/// 11 stays silent while either column is absent and so no fill above covers
/// it. One fix for both, because the owner's ruling adds them together.
///
/// Risky: it asserts how the producer meant the file to be read, and a
/// declared delimiter also lets Rule 11c start checking record links. `None`
/// with no `TRAN` group (Rule 14) or DATA row, or when any `TRAN` line is not
/// one a field can be added to cleanly: quoted throughout, and as wide as its
/// HEADING row (Rule 4 owns a short or long row).
fn tran_defaults_fix(
    parsed: &ParsedFile,
    dict: Dictionary<'_>,
    line_text: &HashMap<u32, &str>,
) -> Option<Fix> {
    use std::fmt::Write as _;
    let tran = parsed.groups.get("TRAN")?;
    tran.rows.first()?;
    let lookup = AbbrLookup::of(parsed)?;
    let (hd, v) = first_default_split(parsed, &lookup)?;

    let present = |h: &str| tran.headings.iter().position(|x| x == h);
    let mut missing: Vec<(&str, &str)> = Vec::new();
    let mut edits = Vec::new();
    let mut declared = String::new();
    for (h, default) in [("TRAN_DLIM", DEFAULT_DLIM), ("TRAN_RCON", DEFAULT_RCON)] {
        let named = if let Some(ci) = present(h) {
            // A present column left empty takes its default in every DATA row.
            let before = edits.len();
            for row in &tran.rows {
                if tran.value_at(row, ci).unwrap_or("").is_empty() {
                    edits.push(cell_edit(line_text, row.line, ci, default)?);
                }
            }
            edits.len() > before
        } else {
            missing.push((h, default));
            true
        };
        if named {
            if !declared.is_empty() {
                declared.push_str(" and ");
            }
            let _ = write!(declared, "{h} {default:?}");
        }
    }
    let first = missing.first()?.0;

    // The absent ones go where the dictionary orders them: before the first
    // present heading it ranks after them, else at the end. A heading it does
    // not know ranks last, as Rule 9 places user-defined ones. Both absent
    // share one spot, since nothing ranks between the two.
    let eff = EffectiveDict::build(parsed, dict);
    let order = eff.headings("TRAN");
    let rank = |h: &str| order.iter().position(|o| *o == h).unwrap_or(usize::MAX);
    let width = tran.headings.len();
    let at = tran
        .headings
        .iter()
        .position(|h| rank(h) > rank(first))
        .unwrap_or(width);
    // HEADING, UNIT and TYPE rows (0, 1, 2), then every DATA row (3).
    let lines = [tran.heading_line, tran.unit_line, tran.type_line]
        .into_iter()
        .enumerate()
        .chain(tran.rows.iter().map(|r| (3, Some(r.line))));
    for (row_kind, line) in lines {
        let Some(line) = line else { continue };
        let mut fields = String::new();
        for &(h, default) in &missing {
            let meta = eff.heading("TRAN", h);
            let cell = match row_kind {
                0 => h,
                1 => meta.map_or("", |m| m.unit),
                2 => meta.map_or("X", |m| m.ags_type),
                _ => default,
            };
            let _ = write!(fields, ",\"{cell}\"");
        }
        edits.push(insert_fields(
            line_text.get(&line)?,
            line,
            width,
            at,
            &fields,
        )?);
    }

    Some(Fix {
        kind: FixKind::InsertTranRcon,
        label: format!(
            "Declare {declared} in TRAN, the defaults, so {v:?} under {hd} splits into codes \
             ABBR defines (Rule 16)"
        ),
        rule: RULE_16.to_string(),
        line: tran.heading_line,
        risk: FixRisk::Risky,
        edits,
    })
}

/// The first `PA` value, in file order, that the default concatenator would
/// rescue (`AbbrLookup::default_split`), with its heading.
fn first_default_split<'p>(
    parsed: &'p ParsedFile,
    lookup: &AbbrLookup<'_>,
) -> Option<(&'p str, &'p str)> {
    for code in &parsed.group_order {
        let g = &parsed.groups[code];
        for (ci, ty) in g.types.iter().enumerate() {
            let Some(hd) = g.headings.get(ci).filter(|_| ty.trim() == "PA") else {
                continue;
            };
            for row in &g.rows {
                if let Some(v) = g.value_at(row, ci)
                    && lookup.default_split(hd, v).is_some()
                {
                    return Some((hd, v));
                }
            }
        }
    }
    None
}

/// The edit adding `fields` (`,"a","b"`, each new field after a comma) before
/// field `at` of the `width`-field line `raw`, or after its last field when
/// `at == width`. `None` unless the line is cleanly quoted and exactly `width`
/// fields wide, so the new fields cannot land inside or beside a malformed one.
fn insert_fields(raw: &str, line: u32, width: usize, at: usize, fields: &str) -> Option<SpanEdit> {
    // Widths are one AGS4 group's heading count, nowhere near u32::MAX.
    #[allow(clippy::cast_possible_truncation)]
    let field = |i: usize| field_span(raw, i as u32);
    if width == 0 || !row_is_clean(raw) || field(width).is_some() {
        return None;
    }
    let (_, last) = field(width - 1)?;
    let quote_at = |i: u32| raw.chars().nth(i as usize) == Some('"');
    let (pos, text) = if at < width {
        // Before the opening quote of field `at`, the leading comma moved
        // to the end.
        let open = field(at)?.0.checked_sub(1)?;
        (
            quote_at(open).then_some(open)?,
            format!("{},", &fields[1..]),
        )
    } else {
        // After the closing quote of the last field, which ends the line.
        let ends = quote_at(last) && raw.chars().count() == last as usize + 1;
        (ends.then_some(last + 1)?, fields.to_string())
    };
    Some(SpanEdit {
        line,
        start: pos,
        end: pos,
        replacement: text,
        expected: String::new(),
    })
}

/// Whether applying `trims` — `(heading, value) → repaired` — would merge two
/// rows of some group onto one KEY tuple that were distinct before. KEY
/// identity is the effective dictionary's, as Rule 10a reads it, and a group
/// missing one of its KEY headings is skipped because Rule 10a cannot judge
/// its tuples either. Rows that already shared a tuple are not counted: a
/// merge shows as the number of distinct tuples going down, and a duplicate
/// the file already had leaves that number where it was.
fn trims_merge_keys(
    parsed: &ParsedFile,
    eff: &EffectiveDict<'_>,
    trims: &BTreeMap<(&str, &str), String>,
) -> bool {
    use std::collections::HashSet;
    for code in &parsed.group_order {
        let g = &parsed.groups[code];
        let keys = eff.key_fields(code);
        if keys.is_empty() {
            continue;
        }
        let Some(idx) = keys
            .iter()
            .map(|k| g.headings.iter().position(|h| h == k))
            .collect::<Option<Vec<usize>>>()
        else {
            continue;
        };
        if !idx
            .iter()
            .any(|&ci| trims.keys().any(|(hd, _)| g.headings[ci] == *hd))
        {
            continue; // no KEY column of this group is being rewritten
        }
        let mut before: HashSet<Vec<&str>> = HashSet::new();
        let mut after: HashSet<Vec<&str>> = HashSet::new();
        for row in &g.rows {
            let cells: Vec<&str> = idx
                .iter()
                .map(|&ci| g.value_at(row, ci).unwrap_or(""))
                .collect();
            let moved: Vec<&str> = idx
                .iter()
                .zip(&cells)
                .map(|(&ci, &v)| {
                    trims
                        .get(&(g.headings[ci].as_str(), v))
                        .map_or(v, String::as_str)
                })
                .collect();
            before.insert(cells);
            after.insert(moved);
        }
        if after.len() < before.len() {
            return true;
        }
    }
    false
}

/// An ABBR code rewrite a caller asks `fix` for (#1024): the same two
/// instructions `merge` takes, with the same meaning — `recode` names a
/// rewrite outright, and [`CodeCaseMode::Standard`] settles a case-variant
/// set on the edition's spelling when exactly one standard code matches it.
/// `recode` applies first. The default asks for nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeRewrite {
    pub recode: Recode,
    pub on_code_case: CodeCaseMode,
}

impl CodeRewrite {
    /// Whether anything is asked for — the default and a `keep` with no
    /// recode are both nothing, and leave `fix` exactly as it was.
    #[must_use]
    pub fn is_requested(&self) -> bool {
        !self.recode.is_empty() || self.on_code_case == CodeCaseMode::Standard
    }
}

/// A set of codes under one heading `fix` was asked to rewrite to `target`
/// but left as written, because the rewrite would have given two rows of
/// `group` the same `key`. Merge refuses such a rewrite outright; `fix`
/// repairs what it can and reports this instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedRewrite {
    pub heading: String,
    /// Every spelling of the set, each left as written.
    pub codes: Vec<String>,
    pub target: String,
    pub group: String,
    pub key: Vec<String>,
}

/// What [`compute_recode_fix`] decided: the one fix carrying every rewrite
/// that is safe to make (none when nothing is left to rewrite), and the sets
/// it left alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecodeFix {
    pub fix: Option<Fix>,
    pub skipped: Vec<SkippedRewrite>,
}

/// Plan the ABBR code rewrite `rewrite` asks for over `parsed`, as one
/// [`FixKind::RecodeAbbreviation`] fix.
///
/// The plan is the shared `laterite_ags4_reference::recode` one — the ABBR
/// rows and every `PA` cell under a rewritten heading, part by part on
/// `TRAN_RCON` — so `fix` and `merge` settle a code by one rule. Where they
/// differ is a KEY collision: a set whose rewrite would make two rows share a
/// KEY they did not share is dropped from the mapping whole, every spelling
/// left as written, and the plan made again until none collides.
///
/// # Errors
///
/// The [`RecodeError`] naming the first `recode` entry `parsed` cannot honour.
pub fn compute_recode_fix(
    parsed: &ParsedFile,
    dict: Dictionary<'_>,
    rewrite: &CodeRewrite,
) -> Result<RecodeFix, RecodeError> {
    let files = std::slice::from_ref(parsed);
    let resolved = resolve_mapping(files, &dict, &rewrite.recode, rewrite.on_code_case)?.mapping;
    let mut skipped: Vec<SkippedRewrite> = Vec::new();
    // The mapping is rebuilt from `resolved` each pass, leaving out every set
    // skipped so far, rather than edited in place: removing from a `BTreeMap`
    // pulls in rebalancing code the browser engine would otherwise not carry.
    let mut mapping = without_skipped(&resolved, &skipped);
    let (edits, dropped) = loop {
        let Rewrite {
            edits,
            dropped,
            collisions,
        } = plan_rewrite(files, &dict, &mapping);
        let Some(c) = collisions.into_iter().next() else {
            break (edits, dropped);
        };
        let before = skipped.len();
        for (heading, from) in &c.codes {
            let Some(target) = mapping.get(heading).and_then(|m| m.get(from)) else {
                continue;
            };
            if skipped
                .iter()
                .any(|s| s.heading == *heading && s.target == *target)
            {
                continue;
            }
            let codes = mapping[heading]
                .iter()
                .filter(|(_, t)| *t == target)
                .map(|(f, _)| f.clone())
                .collect();
            skipped.push(SkippedRewrite {
                heading: heading.clone(),
                codes,
                target: target.clone(),
                group: c.group.clone(),
                key: c.key.clone(),
            });
        }
        // Every collision names the entries that caused it, so each pass
        // skips at least one set; were one ever to name none, rewriting
        // nothing is the only plan left that cannot lose a row.
        mapping = if skipped.len() == before {
            Mapping::new()
        } else {
            without_skipped(&resolved, &skipped)
        };
    };

    let line_text: HashMap<u32, &str> = parsed
        .raw_lines
        .iter()
        .map(|rl| (rl.number, parsed.line_text(rl)))
        .collect();
    let mut spans: Vec<SpanEdit> = Vec::new();
    let mut cells = 0usize;
    for e in &edits {
        let Some(row) = parsed.groups.get(&e.group).and_then(|g| g.rows.get(e.row)) else {
            continue;
        };
        let Some(&raw) = line_text.get(&row.line) else {
            continue;
        };
        // `col` indexes one AGS4 group's headings — nowhere near u32::MAX.
        #[allow(clippy::cast_possible_truncation)]
        let Some((s, end)) = field_span(raw, e.col as u32) else {
            continue;
        };
        let expected: String = raw
            .chars()
            .skip(s as usize)
            .take((end - s) as usize)
            .collect();
        spans.push(SpanEdit {
            line: row.line,
            start: s,
            end,
            replacement: e.value.replace('"', "\"\""),
            expected,
        });
        cells += usize::from(e.group != "ABBR");
    }
    for d in &dropped {
        let Some(row) = parsed.groups.get(&d.group).and_then(|g| g.rows.get(d.row)) else {
            continue;
        };
        let Some(&body) = line_text.get(&row.line) else {
            continue;
        };
        // A line is a few hundred characters, not u32::MAX.
        #[allow(clippy::cast_possible_truncation)]
        let end = body.chars().count() as u32;
        spans.push(SpanEdit {
            line: row.line,
            start: 0,
            end,
            replacement: String::new(),
            expected: body.to_string(),
        });
    }
    let Some(line) = spans.iter().map(|e| e.line).min() else {
        return Ok(RecodeFix { fix: None, skipped });
    };
    let mut named = String::new();
    let mut n = 0usize;
    for (h, m) in &mapping {
        for (f, t) in m {
            if n > 0 {
                named.push_str("; ");
            }
            n += 1;
            // Writing into a String cannot fail.
            let _ = std::fmt::Write::write_fmt(&mut named, format_args!("{f:?} → {t:?} under {h}"));
        }
    }
    let removed = dropped.len();
    let fix = Fix {
        kind: FixKind::RecodeAbbreviation,
        label: format!(
            "Rewrite ABBR code{} as asked: {named} ({cells} cell{}, {removed} ABBR row{} removed, \
             Rule 16)",
            if n == 1 { "" } else { "s" },
            if cells == 1 { "" } else { "s" },
            if removed == 1 { "" } else { "s" },
        ),
        rule: RULE_16.to_string(),
        line: Some(line),
        risk: FixRisk::Safe,
        edits: spans,
    };
    Ok(RecodeFix {
        fix: Some(fix),
        skipped,
    })
}

/// `resolved` less every set in `skipped` — each a heading and the target its
/// codes were mapped to, so a skipped set leaves whole.
fn without_skipped(resolved: &Mapping, skipped: &[SkippedRewrite]) -> Mapping {
    let mut out = Mapping::new();
    for (h, m) in resolved {
        for (f, t) in m {
            if !skipped.iter().any(|s| s.heading == *h && s.target == *t) {
                out.entry(h.clone())
                    .or_default()
                    .insert(f.clone(), t.clone());
            }
        }
    }
    out
}

/// Walk a raw DATA line the way [`crate::parse::split_ags_line`] does,
/// reporting whether the tokenizer would have to TOLERATE a malformation —
/// an unterminated quote, or stray characters between a closing quote and the
/// next comma. When it does, the dropped content means the parsed field count
/// understates the row, so blindly padding to the heading width would mask the
/// loss; the caller withholds the safe pad for such rows.
fn row_is_clean(line: &str) -> bool {
    let mut chars = line.chars().peekable();
    loop {
        match chars.peek() {
            None => return true,
            Some('"') => {
                chars.next(); // opening quote
                let mut terminated = false;
                loop {
                    match chars.next() {
                        None => break, // ran off the end inside the quote
                        Some('"') => {
                            if chars.peek() == Some(&'"') {
                                chars.next(); // escaped ""
                            } else {
                                terminated = true;
                                break; // closing quote
                            }
                        }
                        Some(_) => {}
                    }
                }
                if !terminated {
                    return false; // unterminated quote
                }
                match chars.peek() {
                    Some(',') => {
                        chars.next();
                    }
                    None => return true,
                    Some(_) => return false, // stray chars after a closing quote
                }
            }
            Some(_) => {
                // Unquoted field — read to the next comma.
                while let Some(&c) = chars.peek() {
                    if c == ',' {
                        break;
                    }
                    chars.next();
                }
                if chars.peek() == Some(&',') {
                    chars.next();
                } else {
                    return true;
                }
            }
        }
    }
}

/// Fold one character to ASCII for the Rule-1 [`FixKind::NormalizeTypography`]
/// fix. `None` for characters already ASCII (nothing to do). Otherwise
/// `deunicode` picks a sensible ASCII equivalent for a *real* character —
/// `µ`→"u", `°`→"deg", `±`→"+-", `ß`→"ss", `Ø`→"O", accents→base letter, even
/// CJK→romanised — with no corpus-biased hand map to keep current. A character
/// with no ASCII form folds to "?", including the `U+FFFD` replacement marker
/// that stands for *already-lost* data (deunicode maps `U+FFFD`→"?" itself). So
/// the file can be folded Rule-1-clean while leaving a visible breadcrumb
/// wherever a value was corrupted upstream. A bare combining mark folds to ""
/// (dropped), which is correct — its base letter is handled on its own.
///
/// The result is guaranteed line-break-free: `deunicode` maps the Unicode
/// line/paragraph separators (U+2028 / U+2029, and NEL U+0085) to `"\n"`, but
/// this fold is spliced INTO a single AGS record where a raw newline would split
/// the line — so any `\r`/`\n` it would produce is folded to a space instead
/// (they are whitespace separators). The produced-`"` case is escaped at the
/// `SpanEdit`; between them the fold can never break a record's structure.
fn ascii_fold(c: char) -> Option<&'static str> {
    if c.is_ascii() {
        return None;
    }
    let r = deunicode::deunicode_char(c).unwrap_or("?");
    if r.contains('\n') || r.contains('\r') {
        return Some(" ");
    }
    Some(r)
}

/// Build the right numeric-reformat closure for a declared TYPE code, or
/// `None` for non-numeric / non-reformattable types. Mirrors the
/// `classify` precision parsing in `typed_values` (SCI before SF before
/// DP so `1SCI` isn't read as a bare digit code).
fn numeric_reformat(code: &str) -> Option<Box<dyn Fn(f64) -> String>> {
    let c = code.trim();
    for (suffix, build) in [
        ("SCI", 0u8), // 0 = sci
        ("SF", 1),    // 1 = sf
        ("DP", 2),    // 2 = dp
    ] {
        if let Some(prefix) = c.strip_suffix(suffix)
            && !prefix.is_empty()
            && prefix.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = prefix.parse::<usize>()
        {
            return Some(match build {
                0 => Box::new(move |v| format_nsci(v, n)),
                1 => Box::new(move |v| format_nsf(v, n)),
                _ => Box::new(move |v| format_ndp(v, n)),
            });
        }
    }
    None
}

/// Which way a `DT` column that disagrees with its declared UNIT is settled
/// (#1241).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DateMismatchMode {
    /// Rewrite the values to follow the UNIT. The default: the declaration is
    /// the reference.
    #[default]
    Values,
    /// Rewrite the UNIT to declare the values as they stand, for a column
    /// whose every value shares one form. A risky repair, offered instead of
    /// any rewrite of the values.
    Unit,
}

impl DateMismatchMode {
    /// The wire name — the exact token every surface accepts and reports.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            DateMismatchMode::Values => "values",
            DateMismatchMode::Unit => "unit",
        }
    }

    /// Every accepted token, default first. The single source for the CLI's
    /// value enum, the `.pyi` `Literal` and the TS union.
    pub const ALL: [DateMismatchMode; 2] = [DateMismatchMode::Values, DateMismatchMode::Unit];

    /// Why this mode cannot run with the risky tier at `include_risky`, when
    /// it cannot. [`DateMismatchMode::Unit`] offers only risky fixes, so
    /// asking for it with that tier off asks for nothing. A one-shot surface
    /// refuses that, in these words, rather than hand back an untouched file.
    #[must_use]
    pub fn refusal(self, include_risky: bool) -> Option<&'static str> {
        (self == DateMismatchMode::Unit && !include_risky).then_some(
            "on_date_mismatch \"unit\" changes a UNIT to match its values, which is a risky \
             fix: ask for the risky fixes as well",
        )
    }
}

impl std::str::FromStr for DateMismatchMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        DateMismatchMode::ALL
            .into_iter()
            .find(|m| m.as_str() == s.trim().to_ascii_lowercase())
            .ok_or_else(|| {
                let allowed: Vec<&str> = DateMismatchMode::ALL.iter().map(|m| m.as_str()).collect();
                format!(
                    "unknown on_date_mismatch {s:?}; expected one of {}",
                    allowed.join(", ")
                )
            })
    }
}

/// The edit that replaces the cell at column `ci` of `line`, guarded by what
/// the cell holds on disk (a quote inside a quoted field is doubled there).
fn cell_edit(
    line_text: &HashMap<u32, &str>,
    line: u32,
    ci: usize,
    replacement: &str,
) -> Option<SpanEdit> {
    let raw = line_text.get(&line)?;
    // `ci` is a heading's column index within one AGS4 group —
    // dictionary-bounded, nowhere near u32::MAX.
    #[allow(clippy::cast_possible_truncation)]
    let (start, end) = field_span(raw, ci as u32)?;
    let expected: String = raw
        .chars()
        .skip(start as usize)
        .take((end - start) as usize)
        .collect();
    Some(SpanEdit {
        line,
        start,
        end,
        replacement: replacement.to_string(),
        expected,
    })
}

/// The values-follow-the-UNIT repairs for one `DT` column.
///
/// A column whose every value shares one other form is rewritten by ONE fix,
/// all or nothing: safe when each value reads with certainty, risky when day
/// and month had to be guessed for any of them, and not offered at all when
/// some value cannot be written in the declared format without loss. Any other
/// column gets nothing safe: each odd value that reads as a date is its own
/// risky fix, and one value never vouches for another. The exception is a
/// column that looks month-first: it is rewritten by one risky fix when no
/// value in it could be day-first, and otherwise gets nothing at all.
fn date_value_fixes(col: &DateColumn<'_>, line_text: &HashMap<u32, &str>, fixes: &mut Fixes) {
    let unit = col.unit;
    let edit_for = |o: &crate::rules::date_columns::OddDate<'_>| match &o.reading {
        Reading::Other {
            rewritten: Some(new),
            ..
        } => cell_edit(line_text, o.line, col.ci, new),
        _ => None,
    };
    match col.shape {
        Shape::Uniform { form, certain } => {
            if !col.rewritable() {
                return;
            }
            let Some(edits) = col.odd.iter().map(edit_for).collect::<Option<Vec<_>>>() else {
                return; // a cell could not be located: all or nothing
            };
            let n = edits.len();
            fixes.push(Fix {
                kind: FixKind::CanonicalizeDatetime,
                label: format!(
                    "Rewrite the {n} date{} in {}.{} from {} to {unit}{} (Rule 8)",
                    if n == 1 { "" } else { "s" },
                    col.code,
                    col.heading,
                    form.name,
                    if certain {
                        ""
                    } else {
                        ", reading each day-first"
                    },
                ),
                rule: RULE_8.to_string(),
                line: edits.first().map(|e| e.line),
                risk: if certain {
                    FixRisk::Safe
                } else {
                    FixRisk::Risky
                },
                edits,
            });
        }
        // A column read month-first is never safe: only a risky fix reads it
        // so, and only when no value in it could be day-first (#1342).
        Shape::MonthFirst { form, .. } => {
            let Some(news) = col.month_first_rewrites() else {
                return;
            };
            let Some(edits) = col
                .odd
                .iter()
                .zip(&news)
                .map(|(o, new)| cell_edit(line_text, o.line, col.ci, new))
                .collect::<Option<Vec<_>>>()
            else {
                return; // a cell could not be located: all or nothing
            };
            let n = edits.len();
            fixes.push(Fix {
                kind: FixKind::CanonicalizeDatetime,
                label: format!(
                    "Rewrite the {n} date{} in {}.{} from {} to {unit}, reading each month-first \
                     (Rule 8)",
                    if n == 1 { "" } else { "s" },
                    col.code,
                    col.heading,
                    form.name,
                ),
                rule: RULE_8.to_string(),
                line: edits.first().map(|e| e.line),
                risk: FixRisk::Risky,
                edits,
            });
        }
        Shape::Mixed => {
            for o in &col.odd {
                let Some(edit) = edit_for(o) else {
                    continue;
                };
                fixes.push(Fix {
                    kind: FixKind::CanonicalizeDatetime,
                    label: format!(
                        "Rewrite date {:?} → {:?} to match UNIT {unit:?} (Rule 8)",
                        edit.expected, edit.replacement
                    ),
                    rule: RULE_8.to_string(),
                    line: Some(o.line),
                    risk: FixRisk::Risky,
                    edits: vec![edit],
                });
            }
        }
    }
}

/// The UNIT-follows-the-values repairs ([`DateMismatchMode::Unit`]): for each
/// column whose every value shares one form a UNIT can declare, one risky fix
/// rewriting the UNIT cell. Nothing for any other column.
///
/// Rule 15 wants every unit in use listed in the `UNIT` group, so a fix whose
/// new unit is not listed there also carries the row that lists it; trading a
/// Rule 8 finding for a Rule 15 one would be no repair. The old unit's row is
/// left alone: another column may still use it, and removing is not this fix's
/// to decide. A file with no `UNIT` group, or one with no `UNIT_UNIT` column,
/// has nowhere to list it, and Rule 15 or Rule 10a already says so.
fn date_unit_fixes(
    parsed: &ParsedFile,
    columns: &[DateColumn<'_>],
    line_text: &HashMap<u32, &str>,
    fixes: &mut Fixes,
) {
    let unit_group = parsed.groups.get("UNIT");
    let unit_col = unit_group.and_then(|g| g.headings.iter().position(|h| h == "UNIT_UNIT"));
    for col in columns {
        let (Some(to), Some(unit_line)) = (col.unit_of_values(), col.group.unit_line) else {
            continue;
        };
        let Some(cell) = cell_edit(line_text, unit_line, col.ci, to) else {
            continue;
        };
        let mut edits = vec![cell];
        let mut listed = "";
        if let (Some(g), Some(uc)) = (unit_group, unit_col)
            && !g.rows.iter().any(|r| g.value_at(r, uc) == Some(to))
        {
            let Some(row) = unit_row_edit(g, uc, to, line_text) else {
                continue; // nowhere safe to add the row: offer nothing
            };
            edits.push(row);
            listed = ", and list it in the UNIT group";
        }
        let n = col.odd.len();
        fixes.push(Fix {
            kind: FixKind::RewriteDatetimeUnit,
            label: format!(
                "Change the UNIT of {}.{} from {:?} to {to:?} to match its {n} value{}{listed} \
                 (Rule 8)",
                col.code,
                col.heading,
                col.unit,
                if n == 1 { "" } else { "s" },
            ),
            rule: RULE_8.to_string(),
            line: Some(unit_line),
            risk: FixRisk::Risky,
            edits,
        });
    }
}

/// The edit adding a row for `unit` to the `UNIT` group `g`, after its last
/// line. `None` when that line is not one a row can safely follow: short of
/// its HEADING (Rule 4's pad edit lands on the same spot) or malformed.
fn unit_row_edit(
    g: &crate::parse::ParsedGroup,
    unit_col: usize,
    unit: &str,
    line_text: &HashMap<u32, &str>,
) -> Option<SpanEdit> {
    let width = g.headings.len();
    let anchor = match g.rows.last() {
        Some(row) if row.n_values() == width => row.line,
        None if g.types.len() == width => g.type_line?,
        _ => return None,
    };
    let raw = line_text.get(&anchor)?;
    if !row_is_clean(raw) {
        return None;
    }
    let mut row = String::from("\r\n\"DATA\"");
    for (ci, hd) in g.headings.iter().enumerate() {
        row.push_str(",\"");
        if ci == unit_col {
            row.push_str(unit);
        } else if hd == "UNIT_DESC" {
            row.push_str(&date_unit_description(unit));
        }
        row.push('"');
    }
    // A char count of ONE AGS4 line — bounded well under u32::MAX.
    #[allow(clippy::cast_possible_truncation)]
    let end = raw.chars().count() as u32;
    Some(SpanEdit {
        line: anchor,
        start: end,
        end,
        replacement: row,
        expected: String::new(),
    })
}

/// A plain description for a date unit's `UNIT` row, spelled from its fields
/// in order (`dd/mm/yyyy` → "Day month year"), so the row the fix adds does
/// not arrive with an empty description.
fn date_unit_description(unit: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    let mut seen_hh = false;
    let mut prev = '\0';
    for c in unit.chars() {
        if c != prev {
            match c {
                'y' => words.push("year"),
                'm' if seen_hh => words.push("minutes"),
                'm' => words.push("month"),
                'd' => words.push("day"),
                'h' => {
                    seen_hh = true;
                    words.push("hours");
                }
                's' => words.push("seconds"),
                _ => {}
            }
        }
        prev = c;
    }
    let mut out = words.join(" ");
    if let Some(first) = out.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    out
}

/// Apply the user-selected `fixes` to `text`, returning the new text.
///
/// Order matters and is deliberate:
///  1. In-line [`SpanEdit`]s run FIRST, grouped by line and applied
///     **right-to-left** (descending `start`) so an earlier edit can't
///     shift a later edit's offsets.
///  2. Each edit is guarded: if the live `[start, end)` slice ≠ its
///     `expected`, the edit is SKIPPED (a stale/overlapping fix never
///     corrupts content). Overlapping edits on one line therefore resolve
///     to "first wins, the rest no-op" — a re-run recomputes the deferred
///     ones against the now-current text.
///  3. Byte-level kinds run LAST: strip the BOM (drop a leading U+FEFF),
///     then normalise every line ending to CRLF.
///
/// Char slicing is code-point correct throughout (`chars()` collected to a
/// `Vec<char>`), so a multibyte line (`°`, `±`) can never be split.
#[must_use]
pub fn apply_fixes(text: &str, has_bom: bool, selected: &[Fix]) -> String {
    // Group in-line edits by line.
    let mut by_line: HashMap<u32, Vec<&SpanEdit>> = HashMap::new();
    // A plain list, sorted by line once every fix is read: a group that holds
    // each of its rows twice asks for as many removals as it has rows, and a
    // second map type is code the browser engine downloads.
    let mut removals: Vec<&SpanEdit> = Vec::new();
    let mut strip_bom = false;
    let mut normalize_crlf = false;
    for fix in selected {
        match fix.kind {
            FixKind::StripBom => strip_bom = true,
            FixKind::NormalizeCrlf => normalize_crlf = true,
            FixKind::RecodeAbbreviation | FixKind::RemoveDuplicateRow => {
                for ed in &fix.edits {
                    if fix.removes_line(ed) {
                        removals.push(ed);
                    } else {
                        by_line.entry(ed.line).or_default().push(ed);
                    }
                }
            }
            // Two columns moved to one new unit each carry the row that lists
            // it, so either can be applied alone; applied together the row
            // must still be added once.
            FixKind::RewriteDatetimeUnit => {
                for ed in &fix.edits {
                    let queued = by_line.entry(ed.line).or_default();
                    if !queued.contains(&ed) {
                        queued.push(ed);
                    }
                }
            }
            _ => {
                for ed in &fix.edits {
                    by_line.entry(ed.line).or_default().push(ed);
                }
            }
        }
    }
    removals.sort_by_key(|ed| ed.line);

    // Rebuild the text line-by-line so each edit's char offsets stay local to
    // its own line (offsets are per-line, as field_span yields). Re-split AND
    // re-number with the SAME quote-aware line model the parser used
    // (`parse::numbered_line_spans`), so a fix's line number lands on the same
    // line here even for `\r`/lone-`\n`-terminated files (#422) and after a
    // quoted field spanning a newline, where the physical line is not the
    // record's position (#1052). Each line's ORIGINAL terminator is re-emitted
    // verbatim, so a well-formed file round-trips byte-for-byte; the
    // terminator is never inside `body`, so a CR strip only ever touches
    // embedded content.
    let mut result = String::with_capacity(text.len());
    let src = text.as_bytes();
    for (number, span) in crate::parse::numbered_line_spans(src) {
        // Every terminator/delimiter is ASCII, so `start..body_end` is a valid
        // char boundary of `text`.
        let body = &text[span.start..span.body_end];

        // A removal still answers to its `expected` guard: a line that no
        // longer reads as planned is kept, never deleted on a stale plan.
        let from = removals.partition_point(|ed| ed.line < number);
        if removals[from..]
            .iter()
            .take_while(|ed| ed.line == number)
            .any(|ed| ed.expected == body)
        {
            continue;
        }

        let edited = match by_line.get(&number) {
            None => body.to_string(),
            Some(edits) => {
                let mut chars: Vec<char> = body.chars().collect();
                // Right-to-left so earlier edits don't shift later offsets.
                let mut sorted: Vec<&&SpanEdit> = edits.iter().collect();
                sorted.sort_by_key(|e| std::cmp::Reverse(e.start));
                // Overlap guard: track the lowest already-edited start; an
                // edit overlapping a prior (higher-start) one is deferred.
                let mut min_applied = u32::MAX;
                for ed in sorted {
                    let (s, e) = (ed.start as usize, ed.end as usize);
                    if ed.end > min_applied {
                        continue; // overlaps a later edit already applied → defer
                    }
                    if e > chars.len() || s > e {
                        continue; // out of range → skip defensively
                    }
                    let live: String = chars[s..e].iter().collect();
                    if live != ed.expected {
                        continue; // stale span → skip (don't corrupt)
                    }
                    let repl: Vec<char> = ed.replacement.chars().collect();
                    chars.splice(s..e, repl);
                    min_applied = ed.start;
                }
                chars.into_iter().collect()
            }
        };
        result.push_str(&edited);
        result.push_str(span.term.as_str());
    }

    // Byte-level fixes last. NOTE on the BOM: callers (the wasm layer)
    // hand us text already decoded via `encoding_rs`, which transparently
    // *strips* a leading BOM — so `text` here normally has none. `has_bom`
    // records that the original input carried one. If the user did NOT
    // select the StripBom fix we must re-prepend it so "keep the BOM" is
    // honoured; selecting StripBom (or never having one) leaves it off.
    if has_bom && !strip_bom && !result.starts_with('\u{feff}') {
        result.insert(0, '\u{feff}');
    }
    if strip_bom {
        result = result
            .strip_prefix('\u{feff}')
            .unwrap_or(&result)
            .to_string();
    }
    if normalize_crlf {
        // Split on any of CRLF / CR / LF, rejoin with CRLF, and guarantee a
        // single trailing CRLF (the unterminated-final-line Rule 2a case).
        let normalized = result
            .split("\r\n")
            .flat_map(|s| s.split(['\r', '\n']))
            .collect::<Vec<_>>()
            .join("\r\n");
        // `split` above leaves a trailing "" for an already-terminated file
        // → the join already ends in "\r\n" then ""? No: a trailing "\r\n"
        // produces a final empty segment, so join yields "...\r\n" + "" =
        // "...\r\n". An unterminated file has no final empty segment, so we
        // add one CRLF. Normalise both to exactly one trailing CRLF.
        result = format!("{}\r\n", normalized.trim_end_matches("\r\n"));
    }
    result
}

/// The outcome of [`fix_document`]: the repaired `fixed` bytes (always valid
/// UTF-8 — a UTF-8 source with nothing to fix is returned verbatim, a non-UTF-8
/// source is transcoded even when nothing else changed), the `residual`
/// findings that remain *after* the fixes, the `applied` fixes, and the edition
/// the residual was validated against.
pub struct FixOutcome {
    pub fixed: Vec<u8>,
    pub residual: Findings,
    pub applied: Fixes,
    pub dict_version: crate::DictVersion,
    pub resolution: crate::DictResolution,
    /// The requested code rewrites left undone because they would have given
    /// two rows one KEY ([`fix_document_recoding`]); empty when none were
    /// requested.
    pub skipped: Vec<SkippedRewrite>,
    /// How many *risky* fixes (after any `only`/`exclude` selection) were withheld
    /// because `include_risky` was false — i.e. how many more `risky=true` would
    /// apply. `0` when `include_risky` is true. A discoverability signal so a
    /// caller can surface "N more fixable with risky" rather than leaving the user
    /// to guess that an opt-in tier exists.
    pub risky_available: usize,
}

/// Headless one-shot repair of a delivered AGS4 document's bytes — the single
/// orchestration shared by the PyO3 `fix()` verb and the `lat fix` CLI
/// (and the natural home for any future surface). Parses, runs the rules,
/// [`compute_fixes`], applies the **safe** set (plus the intent-guessing
/// **risky** set when `include_risky`), then re-validates the result so
/// [`FixOutcome::residual`] is what could *not* be mechanically fixed.
///
/// The applier re-emits UTF-8 (BOM-sniffed via `opts.encoding`), so repairing a
/// non-UTF-8 / BOM'd / CRLF-broken file also normalises those. The output is
/// always valid UTF-8: when no fix is applicable a UTF-8 source is returned
/// verbatim (byte-for-byte idempotent), but a non-UTF-8 source is still
/// transcoded to UTF-8 — otherwise the "output is always UTF-8" promise would
/// leak raw source bytes, and re-reading them as UTF-8 would diverge from how
/// the source was read. A byte `opts.encoding` does not decode is refused as
/// [`ValidatorError::NotAgs4`](crate::ValidatorError::NotAgs4), never written
/// out as U+FFFD (#1382).
pub fn fix_document(
    raw: &[u8],
    opts: &crate::CheckOptions,
    include_risky: bool,
) -> Result<FixOutcome, crate::ValidatorError> {
    fix_document_selective(raw, opts, include_risky, None, &[])
}

/// Like [`fix_document`] but restricts which rules' fixes are applied: `only`
/// (when `Some`) keeps just those rule labels, then `exclude` drops any of them.
/// Labels are the short forms (`"8"`, `"2a"`) used by [`FIXABLE_RULE_LABELS`],
/// matched against each fix's `rule` with the `"AGS Format Rule "` prefix
/// stripped. The risk gate still applies first, so a rule whose only fix is
/// risky still needs `include_risky` to apply even when named in `only`.
pub fn fix_document_selective(
    raw: &[u8],
    opts: &crate::CheckOptions,
    include_risky: bool,
    only: Option<&[String]>,
    exclude: &[String],
) -> Result<FixOutcome, crate::ValidatorError> {
    fix_document_recoding(
        raw,
        opts,
        include_risky,
        only,
        exclude,
        &CodeRewrite::default(),
    )
    .map_err(|e| match e {
        FixError::Validator(v) => v,
        // No rewrite was requested, so there was no recode to refuse.
        FixError::Recode(r) => crate::ValidatorError::NotAgs4(r.to_string()),
    })
}

/// Why [`fix_document_recoding`] refused: the document itself, or a
/// requested rewrite the document cannot honour.
#[derive(Debug)]
pub enum FixError {
    Validator(crate::ValidatorError),
    /// A `recode` entry naming a heading the file does not type `PA`, a code
    /// it does not use, or an empty target — the caller's argument, refused
    /// by name rather than ignored.
    Recode(RecodeError),
}

impl std::fmt::Display for FixError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FixError::Validator(e) => e.fmt(f),
            FixError::Recode(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for FixError {}

impl From<crate::ValidatorError> for FixError {
    fn from(e: crate::ValidatorError) -> Self {
        FixError::Validator(e)
    }
}

/// [`fix_document_selective`], also applying the ABBR code rewrite the caller
/// asked for (#1024) — see [`CodeRewrite`] and [`compute_recode_fix`].
///
/// The rewrite is an explicit instruction, so it applies without
/// `include_risky`; it is a rule `"16"` fix, so `only` / `exclude` select it
/// like any other. A caller that asks for a rewrite while excluding rule 16
/// has contradicted itself, and the surfaces refuse that before calling here.
///
/// # Errors
///
/// [`FixError::Validator`] as [`fix_document_selective`]; [`FixError::Recode`]
/// for a `recode` entry the document cannot honour.
pub fn fix_document_recoding(
    raw: &[u8],
    opts: &crate::CheckOptions,
    include_risky: bool,
    only: Option<&[String]>,
    exclude: &[String],
    rewrite: &CodeRewrite,
) -> Result<FixOutcome, FixError> {
    fix_document_directed(
        raw,
        opts,
        include_risky,
        only,
        exclude,
        rewrite,
        DateMismatchMode::Values,
    )
}

/// [`fix_document_recoding`], settling a `DT` column that disagrees with its
/// UNIT the way `on_date_mismatch` says (#1241) — see
/// [`compute_fixes_directed`].
///
/// [`DateMismatchMode::Unit`] is a risky repair like any other: without
/// `include_risky` it is withheld and counted in
/// [`FixOutcome::risky_available`]. It is a rule `"8"` fix for `only` /
/// `exclude`.
///
/// # Errors
///
/// As [`fix_document_recoding`].
pub fn fix_document_directed(
    raw: &[u8],
    opts: &crate::CheckOptions,
    include_risky: bool,
    only: Option<&[String]>,
    exclude: &[String],
    rewrite: &CodeRewrite,
    on_date_mismatch: DateMismatchMode,
) -> Result<FixOutcome, FixError> {
    let has_bom = raw.starts_with(&[0xEF, 0xBB, 0xBF]);
    // Lossless, as a read is: a fix writes the text back out, so a byte the
    // encoding does not decode would come out as U+FFFD, a character the file
    // never held. It is refused as not AGS4 instead, unless the caller names
    // an encoding that decodes it (#1382). `validate` keeps its lossy decode
    // (O-32).
    let pf = laterite_ags4_parse::parse_bytes_lossless(raw, opts.encoding)
        .map_err(crate::ValidatorError::from)?;
    let delta = opts
        .custom_dict
        .as_ref()
        .map(|custom| {
            custom
                .build_delta()
                .map_err(|e| crate::ValidatorError::BadDict {
                    path: std::path::PathBuf::from(&custom.name),
                    reason: e.to_string(),
                })
        })
        .transpose()?;
    let (found, dict, dv, res) = judge(&pf, opts, delta.as_ref())?;

    let mut selected = compute_fixes_directed(&pf, &found, dict, on_date_mismatch);
    let mut skipped = Vec::new();
    if rewrite.is_requested() {
        let planned = compute_recode_fix(&pf, dict, rewrite).map_err(FixError::Recode)?;
        selected.extend(planned.fix);
        skipped = planned.skipped;
    }
    // Per-rule selection applies to the full computed set first (short label).
    if only.is_some() || !exclude.is_empty() {
        selected.retain(|f| {
            let short = f.rule.trim_start_matches("AGS Format Rule ");
            only.is_none_or(|o| o.iter().any(|r| r == short)) && !exclude.iter().any(|r| r == short)
        });
    }
    // Risky fixes (within the selection) withheld for lack of `include_risky` —
    // surfaced on the outcome so a caller learns `risky=true` would repair more.
    let risky_available = if include_risky {
        0
    } else {
        selected.iter().filter(|f| f.risk == FixRisk::Risky).count()
    };
    if !include_risky {
        selected.retain(|f| f.risk == FixRisk::Safe);
    }
    if selected.is_empty() {
        // Even with nothing to fix the output must honor the "always UTF-8"
        // contract. An *already-valid* UTF-8 source is returned verbatim (a no-op
        // fix stays byte-for-byte idempotent — the common case). Everything else
        // is transcoded: returning its raw bytes would leak a non-UTF-8 stream and,
        // once re-read as UTF-8, make `read(enc).fix().validate()` disagree with
        // `read(enc).validate()`. Decode the way the parser did
        // (`decode_without_bom_handling`, BOM stripped) so the emitted bytes
        // re-parse to the same findings. Bytes the encoding does not decode
        // never get here: the parse above refused them.
        let fixed = if std::ptr::eq(opts.encoding, encoding_rs::UTF_8)
            && std::str::from_utf8(raw).is_ok()
        {
            raw.to_vec()
        } else {
            let body = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
            opts.encoding
                .decode_without_bom_handling(body)
                .0
                .into_owned()
                .into_bytes()
        };
        return Ok(FixOutcome {
            fixed,
            residual: found,
            applied: Vec::new(),
            dict_version: dv,
            resolution: res,
            risky_available,
            skipped,
        });
    }

    let (decoded, _, _) = opts.encoding.decode(raw);
    let fixed = apply_fixes(&decoded, has_bom, &selected).into_bytes();

    // Residual findings on the fixed (UTF-8, BOM-stripped) output.
    let pf2 = crate::parse::parse_bytes(&fixed, encoding_rs::UTF_8)?;
    let (residual, _, dv2, res2) = judge(&pf2, opts, delta.as_ref())?;

    Ok(FixOutcome {
        fixed,
        residual,
        applied: selected,
        dict_version: dv2,
        resolution: res2,
        risky_available,
        skipped,
    })
}

/// Run the rules over `pf` against the dictionary `opts` names, uncapped
/// whatever `opts` asks, since `compute_fixes` reads every finding.
///
/// A custom dictionary judges the file as it does in
/// [`crate::check_parsed_with_dict`], override findings included (#1306). Its
/// KEYs decide which rows are duplicates, so a fix judged against the bundled
/// edition instead answers a different report from the one that prompted it.
/// Without one, the bundled edition validation picks, 4.0.4 guard (O-42) and
/// its FYI included, by the same function (#1416).
fn judge<'a>(
    pf: &ParsedFile,
    opts: &crate::CheckOptions,
    delta: Option<&'a laterite_ags4_reference::overlay::OwnedDelta>,
) -> Result<
    (
        Findings,
        Dictionary<'a>,
        crate::DictVersion,
        crate::DictResolution,
    ),
    crate::ValidatorError,
> {
    let mut found = crate::findings::Collector::new(None);
    let (dict, dv, res, upgraded_from_4_0_3) =
        if let (Some(custom), Some(delta)) = (&opts.custom_dict, delta) {
            (
                Dictionary::layered(delta),
                custom.base_version,
                custom.resolution,
                None,
            )
        } else {
            let (dv, res, upgraded) = crate::bundled_edition(opts.dict_version, pf)?;
            (Dictionary::bundled(dv), dv, res, upgraded)
        };
    crate::rules::run_all(pf, &dict, opts, &mut found);
    if let (Some(custom), Some(delta)) = (&opts.custom_dict, delta) {
        crate::emit_override_findings(custom, delta, opts, &mut found);
    }
    crate::note_4_0_4_upgrade(upgraded_from_4_0_3, &mut found);
    Ok((found.finish().findings, dict, dv, res))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CheckOptions;
    use crate::dict::{Dictionary, FALLBACK};
    use crate::findings::Findings;
    use crate::parse::parse_str;
    use crate::rules;

    /// Run the full engine on `src` (FYI on) and return (parsed, findings).
    fn check(src: &str) -> (ParsedFile, Findings) {
        let parsed = parse_str(src).expect("fixture parses");
        let dict = Dictionary::bundled(FALLBACK);
        let opts = CheckOptions {
            include_fyi: true,
            ..Default::default()
        };
        let mut found = crate::findings::Collector::new(None);
        rules::run_all(&parsed, &dict, &opts, &mut found);
        (parsed, found.finish().findings)
    }

    /// The fix path judges a file against the edition validation names, 4.0.4
    /// guard (O-42) included: a file declaring 4.0.3 that uses `SAMP_RECL`, a
    /// heading new in 4.0.4, is fixed against 4.0.4, as the browser's
    /// `compute_fixes` already fixed it. Resolved without the guard, the fix
    /// path said 4.0.3 and kept a Rule 9 finding validation does not raise
    /// (#1416).
    #[test]
    fn the_fix_path_resolves_the_edition_validation_does() {
        let src = "\"GROUP\",\"TRAN\"\r\n\
             \"HEADING\",\"TRAN_ISNO\",\"TRAN_DATE\",\"TRAN_PROD\",\"TRAN_STAT\",\"TRAN_AGS\",\"TRAN_RECV\"\r\n\
             \"UNIT\",\"\",\"yyyy-mm-dd\",\"\",\"\",\"\",\"\"\r\n\
             \"TYPE\",\"X\",\"DT\",\"X\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"1\",\"2026-01-01\",\"P\",\"Draft\",\"4.0.3\",\"R\"\r\n\
             \"GROUP\",\"SAMP\"\r\n\
             \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\",\"SAMP_RECL\"\r\n\
             \"UNIT\",\"\",\"m\",\"\",\"\",\"\",\"\"\r\n\
             \"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\",\"X\"\r\n\
             \"DATA\",\"BH1\",\"0.50\",\"1\",\"B\",\"S1\",\"x\"\r\n";
        let opts = CheckOptions {
            include_fyi: true,
            ..Default::default()
        };
        let (validated, dv, res) = crate::check_parsed_with_dict(
            &parse_str(src).unwrap(),
            &opts,
            &crate::WorldScope::None,
        )
        .unwrap();
        assert_eq!(dv, crate::DictVersion::V4_0_4);

        let out = fix_document(src.as_bytes(), &opts, false).unwrap();
        assert_eq!((out.dict_version, out.resolution), (dv, res));
        let rule9 = |f: &Findings| f.get("AGS Format Rule 9").map_or(0, Vec::len);
        assert_eq!(rule9(&out.residual), rule9(&validated.findings));
        assert!(
            out.residual
                .values()
                .flatten()
                .any(|f| f.desc.contains("TRAN_AGS declares 4.0.3")),
            "the fix path's residual carries the upgrade FYI validation does"
        );
    }

    /// `as_str` and the serde spelling must be ONE spelling: the wasm surface
    /// serialises the enum, py/node call the method, and this is what makes
    /// a rename impossible to half-do. The arrays must list every variant —
    /// a variant added to the enum already fails `as_str`'s exhaustive match,
    /// which lands the author in the same file as this list.
    #[test]
    fn as_str_agrees_with_the_serde_spelling() {
        use FixKind::*;
        for k in [
            NormalizeCrlf,
            StripBom,
            StripEmbeddedCr,
            RenameDuplicateHeading,
            InsertTranDlim,
            InsertTranRcon,
            ReformatNumeric,
            CanonicalizeDatetime,
            NormalizeTypography,
            PadShortRow,
            QuoteUnquotedRow,
            TrimAbbreviation,
            RecodeAbbreviation,
            RemoveDuplicateRow,
            RewriteDatetimeUnit,
        ] {
            let wire = serde_json::to_value(k).expect("serialises");
            assert_eq!(wire.as_str(), Some(k.as_str()), "{k:?}");
        }
        for r in [FixRisk::Safe, FixRisk::Risky] {
            let wire = serde_json::to_value(r).expect("serialises");
            assert_eq!(wire.as_str(), Some(r.as_str()), "{r:?}");
        }
    }

    fn kinds(fixes: &Fixes) -> Vec<FixKind> {
        fixes.iter().map(|f| f.kind).collect()
    }

    // A minimal compliant header so the parser accepts the fixture.
    const HEAD: &str = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
                        \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n";

    #[test]
    fn rule_2a_lf_only_yields_one_crlf_fix_and_applies() {
        // An LF-only HEADING line (line 2) is the Rule 2a miss.
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert_eq!(kinds(&fixes), vec![FixKind::NormalizeCrlf]);
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(!out.contains('\n') || out.contains("\r\n"));
        // Every \n is now preceded by \r.
        assert!(out.bytes().zip(out.bytes().skip(1)).all(|(_, _)| true));
        for (i, b) in out.bytes().enumerate() {
            if b == b'\n' {
                assert_eq!(out.as_bytes()[i - 1], b'\r', "LF at {i} not preceded by CR");
            }
        }
        assert!(out.ends_with("\r\n"));
    }

    #[test]
    fn rule_2a_missing_trailing_newline_gets_one() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\""; // no trailing nl
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert_eq!(kinds(&fixes), vec![FixKind::NormalizeCrlf]);
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(out.ends_with("\"DATA\",\"P1\"\r\n"));
    }

    #[test]
    fn rule_6_embedded_cr_is_stripped() {
        let src = format!("{HEAD}\"DATA\",\"a\rb\"\r\n");
        let (parsed, found) = check(&src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(kinds(&fixes).contains(&FixKind::StripEmbeddedCr));
        let out = apply_fixes(&src, parsed.has_bom, &fixes);
        // The embedded CR (between a and b) is gone; the terminator stays.
        assert!(!out.contains("\"a\rb\""));
        assert!(out.contains("\"ab\""), "got: {out:?}");
    }

    #[test]
    fn rule_7_renames_later_duplicate_to_x_1() {
        // LOCA with a duplicated LOCA_ID heading.
        let src = "\"GROUP\",\"LOCA\"\r\n\
                   \"HEADING\",\"LOCA_ID\",\"LOCA_ID\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"ID\"\r\n\
                   \"DATA\",\"BH1\",\"BH1\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let f = fixes
            .iter()
            .find(|f| f.kind == FixKind::RenameDuplicateHeading)
            .expect("rename fix");
        assert_eq!(f.edits[0].replacement, "LOCA_ID_1");
        assert_eq!(f.edits[0].expected, "LOCA_ID");
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(out.contains("\"LOCA_ID\",\"LOCA_ID_1\""), "got: {out:?}");
    }

    #[test]
    fn rule_7_skips_to_x_2_when_x_1_taken() {
        let src = "\"GROUP\",\"LOCA\"\r\n\
                   \"HEADING\",\"LOCA_ID\",\"LOCA_ID\",\"LOCA_ID_1\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"ID\",\"ID\"\r\n\
                   \"DATA\",\"BH1\",\"BH1\",\"x\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let f = fixes
            .iter()
            .find(|f| f.kind == FixKind::RenameDuplicateHeading)
            .expect("rename fix");
        assert_eq!(f.edits[0].replacement, "LOCA_ID_2");
    }

    #[test]
    fn rule_11a_inserts_default_delimiter() {
        // TRAN with empty TRAN_DLIM, populated TRAN_RCON (isolate 11a).
        let src = "\"GROUP\",\"TRAN\"\r\n\
                   \"HEADING\",\"TRAN_DLIM\",\"TRAN_RCON\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n\
                   \"DATA\",\"\",\"+\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let f = fixes
            .iter()
            .find(|f| f.kind == FixKind::InsertTranDlim)
            .expect("11a fix");
        assert_eq!(f.edits[0].replacement, "|");
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(out.contains("\"DATA\",\"|\",\"+\""), "got: {out:?}");
    }

    #[test]
    fn rule_11b_inserts_default_concatenator() {
        let src = "\"GROUP\",\"TRAN\"\r\n\
                   \"HEADING\",\"TRAN_DLIM\",\"TRAN_RCON\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n\
                   \"DATA\",\"|\",\"\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let f = fixes
            .iter()
            .find(|f| f.kind == FixKind::InsertTranRcon)
            .expect("11b fix");
        assert_eq!(f.edits[0].replacement, "+");
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(out.contains("\"DATA\",\"|\",\"+\""), "got: {out:?}");
    }

    #[test]
    fn rule_8_reformats_ndp_nsci_nsf() {
        // Three numeric cells each mis-formatted for their declared TYPE.
        // 2DP: "1.5" → "1.50"; 1SCI: "150" → "1.5e2"; 3SF: "1234" → "1230".
        let src = "\"GROUP\",\"MOND\"\r\n\
                   \"HEADING\",\"MOND_A\",\"MOND_B\",\"MOND_C\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"2DP\",\"1SCI\",\"3SF\"\r\n\
                   \"DATA\",\"1.5\",\"150\",\"1234\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let repls: Vec<&str> = fixes
            .iter()
            .filter(|f| f.kind == FixKind::ReformatNumeric)
            .map(|f| f.edits[0].replacement.as_str())
            .collect();
        assert!(repls.contains(&"1.50"), "nDP: {repls:?}");
        assert!(repls.contains(&"1.5e2"), "nSCI: {repls:?}");
        assert!(repls.contains(&"1230"), "nSF: {repls:?}");
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(out.contains("\"1.50\""), "got: {out:?}");
        assert!(out.contains("\"1.5e2\""), "got: {out:?}");
        assert!(out.contains("\"1230\""), "got: {out:?}");
    }

    #[test]
    fn rule_8_reformat_leaves_nothing_for_rule_8_to_find() {
        // A fix Rule 8 then rejects is no fix. The two shapes that did this:
        // 2SF values whose rounding carries into the next power of ten
        // (#1204) and 0SCI, where the point went missing (#1206).
        let src = "\"GROUP\",\"MOND\"\r\n\
                   \"HEADING\",\"MOND_A\",\"MOND_B\",\"MOND_C\",\"MOND_D\",\"MOND_E\"\r\n\
                   \"UNIT\",\"\",\"\",\"\",\"\",\"\"\r\n\
                   \"TYPE\",\"2SF\",\"2SF\",\"2SF\",\"2SF\",\"0SCI\"\r\n\
                   \"DATA\",\"9.96\",\"-9.96\",\"0.0999\",\"99.96\",\"50\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(
            out.contains("\"DATA\",\"10\",\"-10\",\"0.10\",\"100\",\"5.e1\""),
            "got: {out:?}"
        );
        let (_, after) = check(&out);
        assert!(
            !after.contains_key(RULE_8),
            "Rule 8 still fires: {:?}",
            after.get(RULE_8)
        );
    }

    #[test]
    fn rule_8_never_touches_non_numeric_cell() {
        // A non-numeric value under a numeric TYPE: Rule 8 flags it, but
        // it must NOT yield a ReformatNumeric fix (no safe rewrite).
        let src = "\"GROUP\",\"MOND\"\r\n\
                   \"HEADING\",\"MOND_A\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"2DP\"\r\n\
                   \"DATA\",\"abc\"\r\n";
        let (parsed, found) = check(src);
        assert!(found.contains_key(RULE_8), "Rule 8 should flag 'abc'");
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(!kinds(&fixes).contains(&FixKind::ReformatNumeric));
    }

    #[test]
    fn apply_is_right_to_left_and_expected_guarded() {
        // Two edits on one line; the right one must apply without
        // disturbing the left one's offsets.
        let line = "\"DATA\",\"AA\",\"BB\"\r\n";
        let src = format!(
            "\"GROUP\",\"X\"\r\n\"HEADING\",\"P\",\"Q\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n{line}"
        );
        let parsed = parse_str(&src).unwrap();
        // Hand-built fixes: edit field 0 (AA→aa) and field 1 (BB→bb) on
        // line 5. field_span on the raw line gives the inner spans.
        let raw = parsed.line_text(&parsed.raw_lines[4]);
        let (s0, e0) = field_span(raw, 0).unwrap();
        let (s1, e1) = field_span(raw, 1).unwrap();
        let fixes = vec![
            Fix {
                kind: FixKind::ReformatNumeric,
                label: String::new(),
                rule: RULE_8.to_string(),
                line: Some(5),
                risk: FixRisk::Safe,
                edits: vec![SpanEdit {
                    line: 5,
                    start: s0,
                    end: e0,
                    replacement: "aa".to_string(),
                    expected: "AA".to_string(),
                }],
            },
            Fix {
                kind: FixKind::ReformatNumeric,
                label: String::new(),
                rule: RULE_8.to_string(),
                line: Some(5),
                risk: FixRisk::Safe,
                edits: vec![SpanEdit {
                    line: 5,
                    start: s1,
                    end: e1,
                    replacement: "bb".to_string(),
                    expected: "BB".to_string(),
                }],
            },
        ];
        let out = apply_fixes(&src, false, &fixes);
        assert!(out.contains("\"DATA\",\"aa\",\"bb\""), "got: {out:?}");

        // A stale expected → the edit is skipped, content untouched.
        let stale = vec![Fix {
            kind: FixKind::ReformatNumeric,
            label: String::new(),
            rule: RULE_8.to_string(),
            line: Some(5),
            risk: FixRisk::Safe,
            edits: vec![SpanEdit {
                line: 5,
                start: s0,
                end: e0,
                replacement: "zz".to_string(),
                expected: "WRONG".to_string(),
            }],
        }];
        let out2 = apply_fixes(&src, false, &stale);
        assert!(
            out2.contains("\"DATA\",\"AA\",\"BB\""),
            "stale not skipped: {out2:?}"
        );
    }

    #[test]
    fn strip_bom_drops_it_and_keep_bom_re_prepends() {
        // The wasm layer decodes away the BOM, so `text` has none; has_bom
        // records it existed. StripBom selected → output is BOM-free.
        let src = "\"GROUP\",\"PROJ\"\r\n\"DATA\",\"P1\"\r\n";
        let strip = vec![Fix {
            kind: FixKind::StripBom,
            label: String::new(),
            rule: RULE_1.to_string(),
            line: None,
            risk: FixRisk::Safe,
            edits: Vec::new(),
        }];
        let out = apply_fixes(src, true, &strip);
        assert!(!out.starts_with('\u{feff}'), "BOM should be stripped");

        // No StripBom selected but the original had a BOM → re-prepended,
        // so "keep the BOM" is honoured and the apply is non-destructive.
        let out2 = apply_fixes(src, true, &[]);
        assert!(out2.starts_with('\u{feff}'), "BOM should be preserved");
    }

    #[test]
    fn apply_overlap_defers_second_edit() {
        // Two edits overlapping the same span: first (by descending start)
        // applies, the overlapping one is deferred (a re-run handles it).
        let src = "\"GROUP\",\"X\"\r\n\"HEADING\",\"P\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"HELLO\"\r\n";
        let parsed = parse_str(src).unwrap();
        let raw = parsed.line_text(&parsed.raw_lines[4]);
        let (s, e) = field_span(raw, 0).unwrap(); // "HELLO"
        // Edit A: [s, e) HELLO→hi. Edit B: [s, s+2) HE→XX overlaps A.
        let fixes = vec![Fix {
            kind: FixKind::ReformatNumeric,
            label: String::new(),
            rule: RULE_8.to_string(),
            line: Some(5),
            risk: FixRisk::Safe,
            edits: vec![
                SpanEdit {
                    line: 5,
                    start: s,
                    end: e,
                    replacement: "hi".to_string(),
                    expected: "HELLO".to_string(),
                },
                SpanEdit {
                    line: 5,
                    start: s,
                    end: s + 2,
                    replacement: "XX".to_string(),
                    expected: "HE".to_string(),
                },
            ],
        }];
        let out = apply_fixes(src, false, &fixes);
        // The full-span edit wins; the overlapping one was deferred.
        assert!(out.contains("\"hi\""), "got: {out:?}");
    }

    #[test]
    fn compute_does_not_mutate_findings_and_oracle_intact() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n";
        let (parsed, found) = check(src);
        let before = found.clone();
        let _ = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert_eq!(found, before, "compute_fixes must not mutate findings");
        // The line-only finding shape is still the historical minimal JSON.
        let mut f = Findings::new();
        crate::findings::add(&mut f, "AGS Format Rule 8", Some(5), "LOCA", "boom");
        assert_eq!(
            serde_json::to_string(&f["AGS Format Rule 8"][0]).unwrap(),
            r#"{"line":5,"group":"LOCA","desc":"boom"}"#
        );
    }

    #[test]
    fn nonascii_fold_is_risky_and_transliterates() {
        // A right single quote (U+2019) + em-dash (U+2014) in a DATA cell trip
        // Rule 1. The non-ASCII arm is a RISKY transliterate→ASCII fix
        // (previously withheld entirely).
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                   \"DATA\",\"P1\",\"O\u{2019}Brien em\u{2014}dash\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let fix = fixes
            .iter()
            .find(|f| f.kind == FixKind::NormalizeTypography)
            .expect("a non-ASCII fold fix");
        assert_eq!(fix.risk, FixRisk::Risky, "transliteration is opt-in only");
        assert_eq!(fix.edits.len(), 2, "the ’ and the — are both folded");
        let out = apply_fixes(src, parsed.has_bom, std::slice::from_ref(fix));
        // deunicode: ’→"'", em-dash→"--".
        assert!(out.contains("\"O'Brien em--dash\""), "got: {out:?}");
        // It must never be in the safe set fix-all-safe applies.
        assert!(
            fixes
                .iter()
                .filter(|f| f.kind == FixKind::NormalizeTypography)
                .all(|f| f.risk == FixRisk::Risky),
            "the non-ASCII fold must always be risky"
        );
    }

    #[test]
    fn ascii_fold_output_is_ascii_and_line_break_free_over_all_chars() {
        // Exhaustive: every scalar the fold maps must yield pure ASCII with no
        // line break. A fold to `\r`/`\n` would split a record; the `"`/`,`
        // producers are separately escaped at the SpanEdit (the quote test below
        // + the property suite's cell-preservation invariant cover that).
        for cp in 0u32..=0x0010_FFFF {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            if let Some(r) = ascii_fold(c) {
                assert!(r.is_ascii(), "fold of U+{cp:04X} is not ASCII: {r:?}");
                assert!(
                    !r.contains('\r') && !r.contains('\n'),
                    "fold of U+{cp:04X} contains a line break: {r:?}"
                );
            }
        }
    }

    #[test]
    fn nonascii_fold_escapes_produced_double_quote() {
        // A curly DOUBLE quote (U+201C/U+201D) folds to a straight `"`. Since the
        // fold rewrites the raw line in place, and the character sits inside a
        // quoted AGS field, that `"` must be DOUBLED (`""`) or the tokenizer reads
        // it as an early field terminator and TRUNCATES the cell (dropping every
        // character after it). Regression for that data-loss bug.
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                   \"DATA\",\"P1\",\"say \u{201C}hi\u{201D} now\"\r\n";
        let (parsed, found) = check(src);
        let fix = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK))
            .into_iter()
            .find(|f| f.kind == FixKind::NormalizeTypography)
            .expect("a non-ASCII fold fix");
        let out = apply_fixes(src, parsed.has_bom, &[fix]);
        // The produced straight quotes are AGS-escaped (doubled) in the raw text.
        assert!(
            out.contains("\"say \"\"hi\"\" now\""),
            "quote not escaped (cell would truncate): {out:?}"
        );
        // And the field round-trips with no data loss — the trailing " now" is
        // still there (it vanished before the escape fix).
        let (reparsed, _) = check(&out);
        let proj = reparsed.groups.get("PROJ").expect("PROJ group");
        let row = proj
            .rows
            .iter()
            .find(|r| proj.value_at(r, 0) == Some("P1"))
            .expect("the P1 DATA row");
        assert_eq!(
            proj.value_at(row, 1),
            Some("say \"hi\" now"),
            "cell truncated / mis-escaped"
        );
    }

    #[test]
    fn nonascii_fold_handles_symbols_accents_and_corruption() {
        // The real-world case: a micro sign, a degree sign, a German ß, an
        // accented name, and a U+FFFD replacement char (mojibake — already-lost
        // data). deunicode transliterates the real characters and folds the
        // un-representable U+FFFD to "?", so the cell becomes Rule-1 clean.
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                   \"DATA\",\"P1\",\"12\u{00B5}S 30\u{00B0}C Gro\u{00DF} caf\u{00E9} x\u{FFFD}y\"\r\n";
        let (parsed, found) = check(src);
        let fix = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK))
            .into_iter()
            .find(|f| f.kind == FixKind::NormalizeTypography)
            .expect("a non-ASCII fold fix");
        let out = apply_fixes(src, parsed.has_bom, &[fix]);
        assert!(
            out.contains("\"12uS 30degC Gross cafe x?y\""),
            "got: {out:?}"
        );
        // Nothing non-ASCII must survive the fold — the whole point.
        assert!(out.is_ascii(), "folded output must be pure ASCII: {out:?}");
    }

    #[test]
    fn rename_duplicate_heading_is_risky() {
        // Rule 7 duplicate-heading rename can surface a fresh Rule 9 finding,
        // so it's classified risky (excluded from fix-all-safe).
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_ID\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"ID\"\r\n\"DATA\",\"P1\",\"P2\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let rn = fixes
            .iter()
            .find(|f| f.kind == FixKind::RenameDuplicateHeading)
            .expect("a rename-duplicate-heading fix");
        assert_eq!(rn.risk, FixRisk::Risky);
    }

    #[test]
    fn safe_fixes_stay_safe() {
        // The byte-level + numeric fixes remain Safe so fix-all-safe keeps
        // working unchanged.
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            fixes
                .iter()
                .filter(|f| f.kind == FixKind::NormalizeCrlf)
                .all(|f| f.risk == FixRisk::Safe),
            "CRLF normalisation stays safe"
        );
    }

    #[test]
    fn pad_short_row_appends_empty_fields() {
        // A DATA row with one value under a 2-column HEADING (Rule 4 too-few)
        // is padded with one empty field; existing data is untouched.
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\"\r\n\
                   \"UNIT\",\"\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\"\r\n\"DATA\",\"BH01\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let pad = fixes
            .iter()
            .find(|f| f.kind == FixKind::PadShortRow)
            .expect("a pad-short-row fix");
        assert_eq!(pad.risk, FixRisk::Safe);
        let out = apply_fixes(src, parsed.has_bom, std::slice::from_ref(pad));
        assert!(out.contains("\"DATA\",\"BH01\",\"\""), "got: {out:?}");
    }

    #[test]
    fn a_fix_after_a_field_spanning_a_newline_lands_on_its_own_row() {
        // PROJ's DATA row spans lines 5-6, so LOCA's short row is line 12 but
        // the 11th record. The fix carries the parser's physical line and
        // apply_fixes must number the same way, or the pad lands nowhere
        // (#1052).
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                   \"DATA\",\"P1\",\"two\r\nlines\"\r\n\r\n\
                   \"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\"\r\n\
                   \"UNIT\",\"\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\"\r\n\"DATA\",\"BH01\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let pad = fixes
            .iter()
            .find(|f| f.kind == FixKind::PadShortRow)
            .expect("a pad-short-row fix");
        assert_eq!(pad.edits[0].line, 12);
        let out = apply_fixes(src, parsed.has_bom, std::slice::from_ref(pad));
        assert_eq!(
            out,
            src.replace("\"DATA\",\"BH01\"", "\"DATA\",\"BH01\",\"\""),
            "only LOCA's row changes; the spanning row is untouched"
        );
    }

    #[test]
    fn pad_short_row_skips_a_too_long_row() {
        // A row with MORE fields than the HEADING is not padded (dropping data
        // would be lossy) — no PadShortRow fix.
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"BH01\",\"extra\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            !fixes.iter().any(|f| f.kind == FixKind::PadShortRow),
            "a too-long row must not be padded"
        );
    }

    #[test]
    fn pad_short_row_does_not_overshoot_a_trailing_comma() {
        // `"DATA","BH01",` ends on a delimiter: split_ags_line counts ONE
        // value, but the trailing comma already opens the second field's slot.
        // The pad must reach exactly 2 fields (→ ...,"") — not three (...,,"").
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\"\r\n\
                   \"UNIT\",\"\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\"\r\n\"DATA\",\"BH01\",\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let pad = fixes
            .iter()
            .find(|f| f.kind == FixKind::PadShortRow)
            .expect("a pad-short-row fix");
        let out = apply_fixes(src, parsed.has_bom, std::slice::from_ref(pad));
        assert!(out.contains("\"DATA\",\"BH01\",\"\""), "got: {out:?}");
        assert!(!out.contains(",,"), "over-padded a trailing comma: {out:?}");
        // The padded row now re-parses to exactly the 2 heading columns.
        let reparsed = parse_str(&out).expect("padded output parses");
        let row = &reparsed.groups["LOCA"].rows[0];
        assert_eq!(row.n_values(), 2, "padded row should have 2 values");
    }

    #[test]
    fn pad_short_row_withholds_on_a_malformed_quote() {
        // A stray quote (`"a"b"`) makes the tokenizer SKIP `b`; the row counts
        // short for a reason padding won't fix. Withhold the safe pad rather
        // than paper over the dropped data.
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\"\r\n\
                   \"UNIT\",\"\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\"\r\n\"DATA\",\"a\"b\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            !fixes.iter().any(|f| f.kind == FixKind::PadShortRow),
            "a malformed-quote row must not be auto-padded"
        );
    }

    #[test]
    fn row_is_clean_distinguishes_malformed_rows() {
        assert!(row_is_clean("\"DATA\",\"BH01\""));
        assert!(row_is_clean("\"DATA\",\"BH01\",")); // trailing comma is clean
        assert!(row_is_clean("\"DATA\",\"a\",\"b\""));
        assert!(row_is_clean("DATA,unquoted,fields"));
        assert!(!row_is_clean("\"DATA\",\"a\"b\"")); // stray after closing quote
        assert!(!row_is_clean("\"DATA\",\"BH01")); // unterminated quote
        // An unquoted field must still be scanned to its comma and the REST of
        // the row validated — a malformed tail after it is not clean.
        assert!(!row_is_clean("AB,\"CD")); // unquoted field, then an unterminated quote
    }

    /// PROJ, then LOCA with a `DT` column under `unit` holding `values`, then
    /// a UNIT group listing `listed`. Invented hole IDs and dates throughout.
    fn dated(unit: &str, values: &[&str], listed: &[&str]) -> String {
        use std::fmt::Write;
        let mut s = String::from(HEAD);
        // Writing into a String cannot fail.
        let _ = write!(
            s,
            "\r\n\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_STAR\"\r\n\
             \"UNIT\",\"\",\"{unit}\"\r\n\"TYPE\",\"ID\",\"DT\"\r\n"
        );
        for (i, v) in values.iter().enumerate() {
            let _ = write!(s, "\"DATA\",\"ZH{i:03}\",\"{v}\"\r\n");
        }
        s.push_str(
            "\r\n\"GROUP\",\"UNIT\"\r\n\"HEADING\",\"UNIT_UNIT\",\"UNIT_DESC\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n",
        );
        for u in listed {
            let _ = write!(s, "\"DATA\",\"{u}\",\"listed\"\r\n");
        }
        s
    }

    /// `fix_document_directed` over `src`, FYI off as every surface runs it.
    fn fixed(src: &str, risky: bool, mode: DateMismatchMode) -> (String, FixOutcome) {
        let out = fix_document_directed(
            src.as_bytes(),
            &CheckOptions::default(),
            risky,
            None,
            &[],
            &CodeRewrite::default(),
            mode,
        )
        .expect("fix runs");
        (String::from_utf8(out.fixed.clone()).expect("UTF-8"), out)
    }

    fn rule_count(found: &Findings, rule: &str) -> usize {
        found.get(rule).map_or(0, Vec::len)
    }

    #[test]
    fn iso_values_under_a_day_first_unit_are_rewritten_by_plain_fix() {
        // The issue's file: the UNIT says dd/mm/yyyy, the value is ISO. A
        // year-first value reads one way only, so this is safe.
        let src = dated("dd/mm/yyyy", &["2009-02-18"], &["dd/mm/yyyy"]);
        let (parsed, found) = check(&src);
        assert_eq!(rule_count(&found, RULE_8), 1);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let dt: Vec<&Fix> = fixes
            .iter()
            .filter(|f| f.kind == FixKind::CanonicalizeDatetime)
            .collect();
        assert_eq!(dt.len(), 1);
        assert_eq!(dt[0].risk, FixRisk::Safe);
        assert_eq!(
            dt[0].label,
            "Rewrite the 1 date in LOCA.LOCA_STAR from yyyy-mm-dd to dd/mm/yyyy (Rule 8)"
        );

        let (text, out) = fixed(&src, false, DateMismatchMode::Values);
        assert!(text.contains("\"DATA\",\"ZH000\",\"18/02/2009\""), "{text}");
        assert_eq!(rule_count(&out.residual, RULE_8), 0, "Rule 8 clears");
    }

    #[test]
    fn a_whole_column_of_certain_day_first_dates_is_one_safe_fix() {
        let values = ["18/02/2009", "", "25/12/2010", "13/01/2011"];
        let src = dated("yyyy-mm-dd", &values, &["yyyy-mm-dd"]);
        let (parsed, found) = check(&src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let dt: Vec<&Fix> = fixes
            .iter()
            .filter(|f| f.kind == FixKind::CanonicalizeDatetime)
            .collect();
        assert_eq!(dt.len(), 1, "one fix for the column, not one per value");
        assert_eq!(dt[0].risk, FixRisk::Safe);
        assert_eq!(dt[0].edits.len(), 3, "the blank is not judged or edited");
        assert_eq!(
            dt[0].label,
            "Rewrite the 3 dates in LOCA.LOCA_STAR from dd/mm/yyyy to yyyy-mm-dd (Rule 8)"
        );

        let (text, out) = fixed(&src, false, DateMismatchMode::Values);
        for iso in ["2009-02-18", "2010-12-25", "2011-01-13"] {
            assert!(text.contains(iso), "{iso} missing: {text}");
        }
        assert_eq!(out.applied.len(), 1);
        assert_eq!(rule_count(&out.residual, RULE_8), 0);
    }

    #[test]
    fn a_lone_odd_date_among_good_ones_is_left_by_plain_fix_and_converted_under_risky() {
        // Forty values follow the UNIT and one is day-first, its day above 12:
        // certain on its own, but the column is mixed, so nothing safe.
        let mut values: Vec<String> = (0..40)
            .map(|i| format!("2009-03-{:02}", i % 28 + 1))
            .collect();
        values.insert(17, "18/02/2009".to_string());
        let values: Vec<&str> = values.iter().map(String::as_str).collect();
        let src = dated("yyyy-mm-dd", &values, &["yyyy-mm-dd"]);

        let (text, out) = fixed(&src, false, DateMismatchMode::Values);
        assert_eq!(text, src, "plain fix changes nothing");
        assert!(out.applied.is_empty());
        assert_eq!(out.risky_available, 1);

        let (text, out) = fixed(&src, true, DateMismatchMode::Values);
        assert_eq!(out.applied.len(), 1);
        assert_eq!(out.applied[0].risk, FixRisk::Risky);
        assert_eq!(
            out.applied[0].label,
            "Rewrite date \"18/02/2009\" → \"2009-02-18\" to match UNIT \"yyyy-mm-dd\" (Rule 8)"
        );
        assert_eq!(text, src.replace("18/02/2009", "2009-02-18"));
        assert_eq!(rule_count(&out.residual, RULE_8), 0);
    }

    #[test]
    fn a_uniform_column_with_no_day_above_12_is_risky_only() {
        let src = dated("yyyy-mm-dd", &["05/06/2009", "01/02/2010"], &["yyyy-mm-dd"]);
        let (text, out) = fixed(&src, false, DateMismatchMode::Values);
        assert_eq!(text, src, "nothing under plain fix");
        assert_eq!(out.risky_available, 1, "one fix for the column");

        let (text, out) = fixed(&src, true, DateMismatchMode::Values);
        assert_eq!(out.applied.len(), 1);
        assert_eq!(out.applied[0].risk, FixRisk::Risky);
        assert_eq!(
            out.applied[0].label,
            "Rewrite the 2 dates in LOCA.LOCA_STAR from dd/mm/yyyy to yyyy-mm-dd, reading each \
             day-first (Rule 8)"
        );
        assert!(
            text.contains("2009-06-05") && text.contains("2010-02-01"),
            "{text}"
        );
    }

    #[test]
    fn one_value_that_needs_a_guess_makes_the_whole_column_risky() {
        // The in-between column: one day above 12, one not. The certain value
        // is not used as evidence for the other.
        let src = dated("yyyy-mm-dd", &["18/02/2009", "01/02/2010"], &["yyyy-mm-dd"]);
        let (text, out) = fixed(&src, false, DateMismatchMode::Values);
        assert_eq!(text, src);
        assert_eq!(out.risky_available, 1);
        let (text, out) = fixed(&src, true, DateMismatchMode::Values);
        assert_eq!(out.applied.len(), 1);
        assert!(
            text.contains("2009-02-18") && text.contains("2010-02-01"),
            "{text}"
        );
    }

    #[test]
    fn a_value_that_is_no_real_date_is_never_changed() {
        // Alone, beside good values, and inside an otherwise uniform column:
        // 2009-18-02 has no month 18 in any reading.
        for values in [
            &["2009-18-02"][..],
            &["2009-02-18", "2009-18-02"],
            &["18/02/2009", "2009-18-02", "25/12/2010"],
        ] {
            let src = dated("yyyy-mm-dd", values, &["yyyy-mm-dd"]);
            for risky in [false, true] {
                for mode in DateMismatchMode::ALL {
                    let (text, _) = fixed(&src, risky, mode);
                    assert!(
                        text.contains("\"2009-18-02\""),
                        "{values:?} risky={risky} {mode:?}: {text}"
                    );
                }
            }
        }
        // It also stops its column being rewritten whole: plain fix leaves the
        // readable neighbours, and risky converts each on its own.
        let src = dated(
            "yyyy-mm-dd",
            &["18/02/2009", "2009-18-02", "25/12/2010"],
            &["yyyy-mm-dd"],
        );
        let (text, out) = fixed(&src, false, DateMismatchMode::Values);
        assert_eq!(text, src);
        assert_eq!(out.risky_available, 2);
        let (_, out) = fixed(&src, true, DateMismatchMode::Values);
        assert_eq!(out.applied.len(), 2);
        assert_eq!(rule_count(&out.residual, RULE_8), 1);
    }

    #[test]
    fn a_month_first_column_is_rewritten_by_one_risky_fix_and_left_by_plain_fix() {
        // #1342: every second number is above 12, so no value can be day-first.
        let values = ["02/18/2009", "", "03/25/2009", "12/13/2010"];
        let src = dated("yyyy-mm-dd", &values, &["yyyy-mm-dd"]);
        let (_, found) = check(&src);
        assert_eq!(
            rule_count(&found, RULE_8),
            3,
            "one error per value, as before"
        );

        let (text, out) = fixed(&src, false, DateMismatchMode::Values);
        assert_eq!(text, src, "plain fix changes nothing");
        assert!(out.applied.is_empty());
        assert_eq!(out.risky_available, 1, "one fix for the column");

        let (text, out) = fixed(&src, true, DateMismatchMode::Values);
        assert_eq!(out.applied.len(), 1);
        assert_eq!(out.applied[0].risk, FixRisk::Risky);
        assert_eq!(
            out.applied[0].edits.len(),
            3,
            "the blank is not judged or edited"
        );
        assert_eq!(
            out.applied[0].label,
            "Rewrite the 3 dates in LOCA.LOCA_STAR from mm/dd/yyyy to yyyy-mm-dd, reading each \
             month-first (Rule 8)"
        );
        for iso in ["2009-02-18", "2009-03-25", "2010-12-13"] {
            assert!(text.contains(iso), "{iso} missing: {text}");
        }
        assert_eq!(rule_count(&out.residual, RULE_8), 0);

        // Towards whatever the UNIT declares.
        let src = dated("dd/mm/yyyy", &["02/18/2009"], &["dd/mm/yyyy"]);
        let (text, _) = fixed(&src, true, DateMismatchMode::Values);
        assert!(text.contains("\"18/02/2009\""), "{text}");

        // No UNIT is offered to declare the values month-first.
        let src = dated("yyyy-mm-dd", &["02/18/2009", "03/25/2009"], &["yyyy-mm-dd"]);
        let (text, out) = fixed(&src, true, DateMismatchMode::Unit);
        assert_eq!(text, src);
        assert!(out.applied.is_empty());
    }

    #[test]
    fn a_column_that_is_only_partly_month_first_is_left_whole_at_both_tiers() {
        for values in [
            // One value whose second number is 12 or less could be day-first,
            // and is not converted day-first on its own either.
            &["02/18/2009", "03/25/2009", "03/05/2009"][..],
            // Some values follow the UNIT.
            &["2009-03-01", "02/18/2009"],
            // Two month-first forms.
            &["02/18/2009", "03-25-2009"],
            // A time under a date-only UNIT would be lost.
            &["02/18/2009 13:45", "03/25/2009 08:00"],
        ] {
            let src = dated("yyyy-mm-dd", values, &["yyyy-mm-dd"]);
            for risky in [false, true] {
                let (text, out) = fixed(&src, risky, DateMismatchMode::Values);
                assert_eq!(text, src, "{values:?} risky={risky}");
                assert!(out.applied.is_empty(), "{values:?} risky={risky}");
                assert_eq!(out.risky_available, 0, "{values:?}");
            }
        }
    }

    #[test]
    fn a_rewrite_that_would_drop_a_time_is_not_offered() {
        let src = dated("yyyy-mm-dd", &["18/02/2009 13:45"], &["yyyy-mm-dd"]);
        let (text, out) = fixed(&src, true, DateMismatchMode::Values);
        assert_eq!(text, src);
        assert!(out.applied.is_empty());
    }

    #[test]
    fn the_unit_direction_rewrites_the_unit_cell_and_lists_the_new_unit() {
        let src = dated(
            "yyyy-mm-dd",
            &["18/02/2009", "05/06/2010"],
            &["yyyy-mm-dd", "m"],
        );
        // It is a risky repair: withheld, and counted, without risky.
        let (text, out) = fixed(&src, false, DateMismatchMode::Unit);
        assert_eq!(text, src);
        assert_eq!(out.risky_available, 1);

        let (text, out) = fixed(&src, true, DateMismatchMode::Unit);
        assert_eq!(kinds(&out.applied), vec![FixKind::RewriteDatetimeUnit]);
        assert_eq!(out.applied[0].risk, FixRisk::Risky);
        assert_eq!(
            out.applied[0].label,
            "Change the UNIT of LOCA.LOCA_STAR from \"yyyy-mm-dd\" to \"dd/mm/yyyy\" to match \
             its 2 values, and list it in the UNIT group (Rule 8)"
        );
        // The UNIT cell moved, the values did not, and the UNIT group gained
        // one row after its last. The old unit's row is still there.
        let want = src
            .replace(
                "\"UNIT\",\"\",\"yyyy-mm-dd\"",
                "\"UNIT\",\"\",\"dd/mm/yyyy\"",
            )
            .replace(
                "\"DATA\",\"m\",\"listed\"\r\n",
                "\"DATA\",\"m\",\"listed\"\r\n\"DATA\",\"dd/mm/yyyy\",\"Day month year\"\r\n",
            );
        assert_eq!(text, want);
        assert_eq!(rule_count(&out.residual, RULE_8), 0);
        assert_eq!(rule_count(&out.residual, "AGS Format Rule 15"), 0);
        // And the result is at rest.
        let (again, out) = fixed(&text, true, DateMismatchMode::Unit);
        assert_eq!(again, text);
        assert!(out.applied.is_empty());
    }

    #[test]
    fn the_unit_direction_adds_no_row_for_a_unit_already_listed() {
        let src = dated("yyyy-mm-dd", &["18/02/2009"], &["yyyy-mm-dd", "dd/mm/yyyy"]);
        let (text, out) = fixed(&src, true, DateMismatchMode::Unit);
        assert_eq!(out.applied[0].edits.len(), 1);
        assert_eq!(
            text,
            src.replace(
                "\"UNIT\",\"\",\"yyyy-mm-dd\"",
                "\"UNIT\",\"\",\"dd/mm/yyyy\""
            )
        );
        assert_eq!(rule_count(&out.residual, "AGS Format Rule 15"), 0);
    }

    #[test]
    fn two_columns_moved_to_one_new_unit_list_it_once() {
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_STAR\",\"LOCA_ENDD\"\r\n\
                   \"UNIT\",\"\",\"yyyy-mm-dd\",\"yyyy-mm-dd\"\r\n\"TYPE\",\"ID\",\"DT\",\"DT\"\r\n\
                   \"DATA\",\"ZH001\",\"18/02/2009\",\"19/02/2009\"\r\n\r\n\
                   \"GROUP\",\"UNIT\"\r\n\"HEADING\",\"UNIT_UNIT\",\"UNIT_DESC\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n";
        let (text, out) = fixed(src, true, DateMismatchMode::Unit);
        assert_eq!(
            kinds(&out.applied),
            vec![FixKind::RewriteDatetimeUnit, FixKind::RewriteDatetimeUnit]
        );
        // No DATA row to follow, so the row goes after the TYPE row.
        assert_eq!(text.matches("\"DATA\",\"dd/mm/yyyy\"").count(), 1, "{text}");
        assert!(
            text.ends_with(
                "\"TYPE\",\"X\",\"X\"\r\n\"DATA\",\"dd/mm/yyyy\",\"Day month year\"\r\n"
            ),
            "{text}"
        );
        assert_eq!(rule_count(&out.residual, RULE_8), 0);
    }

    #[test]
    fn the_unit_direction_offers_nothing_on_a_mixed_column() {
        let src = dated("yyyy-mm-dd", &["2009-02-17", "18/02/2009"], &["yyyy-mm-dd"]);
        let (parsed, found) = check(&src);
        let fixes = compute_fixes_directed(
            &parsed,
            &found,
            Dictionary::bundled(FALLBACK),
            DateMismatchMode::Unit,
        );
        assert!(fixes.is_empty(), "{fixes:?}");
        let (text, out) = fixed(&src, true, DateMismatchMode::Unit);
        assert_eq!(text, src);
        assert!(out.applied.is_empty());
        assert_eq!(out.risky_available, 0);
    }

    #[test]
    fn the_unit_direction_offers_nothing_where_no_unit_declares_the_values() {
        // A spelled month, and values short of their zero padding.
        for v in ["1-Feb-2020", "8/2/2009"] {
            let src = dated("yyyy-mm-dd", &[v], &["yyyy-mm-dd"]);
            let (text, out) = fixed(&src, true, DateMismatchMode::Unit);
            assert_eq!(text, src, "{v}");
            assert!(out.applied.is_empty(), "{v}");
        }
    }

    #[test]
    fn the_unit_direction_declines_when_the_unit_group_cannot_take_a_row() {
        // The UNIT group's last row is short of its HEADING: Rule 4's pad
        // lands where the new row would, so the unit fix stands back.
        let src = dated("yyyy-mm-dd", &["18/02/2009"], &["yyyy-mm-dd"]).replace(
            "\"DATA\",\"yyyy-mm-dd\",\"listed\"\r\n",
            "\"DATA\",\"yyyy-mm-dd\"\r\n",
        );
        let (parsed, found) = check(&src);
        let fixes = compute_fixes_directed(
            &parsed,
            &found,
            Dictionary::bundled(FALLBACK),
            DateMismatchMode::Unit,
        );
        assert!(
            !kinds(&fixes).contains(&FixKind::RewriteDatetimeUnit),
            "{fixes:?}"
        );
    }

    #[test]
    fn a_file_with_no_unit_group_still_gets_its_unit_cell_rewritten() {
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_STAR\"\r\n\
                   \"UNIT\",\"\",\"yyyy-mm-dd\"\r\n\"TYPE\",\"ID\",\"DT\"\r\n\
                   \"DATA\",\"ZH001\",\"18/02/2009\"\r\n";
        let (text, out) = fixed(src, true, DateMismatchMode::Unit);
        assert_eq!(text, src.replace("yyyy-mm-dd", "dd/mm/yyyy"));
        assert_eq!(out.applied[0].edits.len(), 1);
    }

    #[test]
    fn date_mismatch_mode_round_trips_its_tokens() {
        for m in DateMismatchMode::ALL {
            assert_eq!(m.as_str().parse::<DateMismatchMode>(), Ok(m));
        }
        assert_eq!(DateMismatchMode::default(), DateMismatchMode::Values);
        // Only the unit direction with the risky tier off is refused.
        assert!(DateMismatchMode::Unit.refusal(false).is_some());
        assert!(DateMismatchMode::Unit.refusal(true).is_none());
        assert!(DateMismatchMode::Values.refusal(false).is_none());
        assert_eq!(
            " Unit ".parse::<DateMismatchMode>(),
            Ok(DateMismatchMode::Unit)
        );
        assert_eq!(
            "flip".parse::<DateMismatchMode>(),
            Err("unknown on_date_mismatch \"flip\"; expected one of values, unit".to_string())
        );
    }

    #[test]
    fn a_date_unit_row_is_described_from_its_fields() {
        assert_eq!(date_unit_description("dd/mm/yyyy"), "Day month year");
        assert_eq!(
            date_unit_description("yyyy-mm-ddThh:mm:ss"),
            "Year month day hours minutes seconds"
        );
    }

    #[test]
    fn datetime_fix_unambiguous_is_safe_and_applies_iso() {
        // day 18 > 12 forces dd/mm (mm can't be 18) → UNAMBIGUOUS → Safe, so
        // fix-all-safe now canonicalises it BY DEFAULT (the core new behaviour).
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
                   \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\
                   \"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_DATE\"\r\n\
                   \"UNIT\",\"yyyy-mm-dd\"\r\n\"TYPE\",\"DT\"\r\n\"DATA\",\"18/08/2020\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let dt = fixes
            .iter()
            .find(|f| f.kind == FixKind::CanonicalizeDatetime)
            .expect("a datetime canonicalisation fix");
        assert_eq!(
            dt.risk,
            FixRisk::Safe,
            "day 18 > 12 → unambiguous dd/mm → safe by default"
        );
        assert_eq!(dt.edits.len(), 1);
        assert_eq!(dt.edits[0].replacement, "2020-08-18");
        assert_eq!(dt.edits[0].expected, "18/08/2020");

        // Pins the behaviour change: the safe canonicalisation lands in the
        // DEFAULT (include_risky = false) fix tier.
        let out = fix_document(src.as_bytes(), &CheckOptions::default(), false).expect("fix");
        assert!(
            !out.applied.is_empty(),
            "safe datetime fix applied by default"
        );
        assert!(
            String::from_utf8_lossy(&out.fixed).contains("2020-08-18"),
            "default fix canonicalises the unambiguous date"
        );
    }

    #[test]
    fn datetime_fix_ambiguous_stays_risky() {
        // 01/02/2020: both ≤ 12 and day != month → genuinely mm/dd-ambiguous →
        // Risky (opt-in), withheld from fix-all-safe.
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
                   \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\
                   \"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_DATE\"\r\n\
                   \"UNIT\",\"yyyy-mm-dd\"\r\n\"TYPE\",\"DT\"\r\n\"DATA\",\"01/02/2020\"\r\n";
        let (parsed, found) = check(src);
        let dt = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK))
            .into_iter()
            .find(|f| f.kind == FixKind::CanonicalizeDatetime)
            .expect("a datetime canonicalisation fix");
        assert_eq!(dt.risk, FixRisk::Risky, "01/02 is a genuine dd/mm guess");
        assert_eq!(dt.edits[0].replacement, "2020-02-01");
        assert_eq!(dt.edits[0].expected, "01/02/2020");
    }

    #[test]
    fn fix_document_noop_returns_original_bytes_verbatim() {
        // Nothing fixable in HEAD, and it is UTF-8 → fix_document returns the
        // input untouched (a no-op stays byte-for-byte idempotent). The non-UTF-8
        // no-op case still transcodes — see the test below.
        let raw = HEAD.as_bytes();
        let out = fix_document(raw, &CheckOptions::default(), false).expect("fixes");
        assert!(out.applied.is_empty());
        assert_eq!(
            out.fixed, raw,
            "a no-op fix on a UTF-8 source returns it byte-for-byte"
        );
    }

    #[test]
    fn fix_document_noop_transcodes_non_utf8_to_utf8() {
        // The no-op path must STILL honor "output is always UTF-8": a clean
        // windows-1252 source (nothing fixable — the é is FYI-only, no safe fix)
        // is transcoded to UTF-8, not passed through as raw non-UTF-8 bytes.
        // Regression for `read(enc).fix().validate()` diverging from
        // `read(enc).validate()`, and for the output silently being invalid UTF-8.
        let utf8 = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                    \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                    \"DATA\",\"P1\",\"Caf\u{00E9}\"\r\n";
        let raw = encoding_rs::WINDOWS_1252.encode(utf8).0.into_owned();
        assert!(
            std::str::from_utf8(&raw).is_err(),
            "the source is genuinely cp1252 (é = 0xE9, not valid UTF-8)"
        );
        let opts = CheckOptions {
            encoding: encoding_rs::WINDOWS_1252,
            ..CheckOptions::default()
        };
        let out = fix_document(&raw, &opts, false).expect("fixes");
        assert!(out.applied.is_empty(), "expected a no-op (é is FYI-only)");
        let s = std::str::from_utf8(&out.fixed).expect("no-op output must be valid UTF-8");
        assert!(
            s.contains("Caf\u{00E9}"),
            "decoded content preserved: {s:?}"
        );
        assert_ne!(
            out.fixed, raw,
            "a non-UTF-8 source must be transcoded, not returned verbatim"
        );
    }

    #[test]
    fn a_byte_the_encoding_does_not_decode_is_refused_not_replaced() {
        // A fix writes its text back out, so a byte UTF-8 does not decode would
        // come out as U+FFFD, a character the file never held. It is refused as
        // not AGS4, as a read refuses it, and read as cp1252 once that is named
        // (#1382). Built at runtime (a lone 0x80) so clippy cannot const-fold it.
        let mut raw = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                        \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                        \"DATA\",\"P1\",\"a"
            .to_vec();
        raw.push(0x80);
        raw.extend_from_slice(b"b\"\r\n");
        assert!(
            std::str::from_utf8(&raw).is_err(),
            "0x80 is not valid UTF-8"
        );
        let Err(e) = fix_document(&raw, &CheckOptions::default(), false) else {
            panic!("a byte UTF-8 does not decode must be refused");
        };
        assert_eq!((e.kind(), e.exit_code()), ("not_ags4", 4), "{e}");
        let cp1252 = CheckOptions {
            encoding: encoding_rs::WINDOWS_1252,
            ..CheckOptions::default()
        };
        let out = fix_document(&raw, &cp1252, false).expect("cp1252 decodes 0x80");
        let s = std::str::from_utf8(&out.fixed).expect("output is UTF-8");
        assert!(s.contains("a\u{20AC}b") && !s.contains('\u{FFFD}'), "{s:?}");
    }

    #[test]
    fn fix_document_repairs_lf_only_and_clears_rule_2a() {
        // First line ends LF-only → Rule 2a → NormalizeCrlf; the residual must no
        // longer carry Rule 2a once applied.
        let raw = HEAD.replacen("\r\n", "\n", 1);
        let out = fix_document(raw.as_bytes(), &CheckOptions::default(), false).expect("fixes");
        assert_eq!(kinds(&out.applied), vec![FixKind::NormalizeCrlf]);
        assert!(out.fixed.windows(2).any(|w| w == b"\r\n"), "output is CRLF");
        assert!(
            !out.residual.contains_key("AGS Format Rule 2a"),
            "the CRLF finding is resolved in the residual"
        );
    }

    #[test]
    fn fix_document_selective_filters_by_rule() {
        // LF-only line 1 → Rule 2a (NormalizeCrlf) is the one safe fix here.
        let raw = HEAD.replacen("\r\n", "\n", 1);
        let opts = CheckOptions::default();
        // `exclude` the rule → nothing applied, bytes returned verbatim.
        let excl = fix_document_selective(raw.as_bytes(), &opts, false, None, &["2a".to_string()])
            .expect("fixes");
        assert!(excl.applied.is_empty());
        assert_eq!(
            excl.fixed,
            raw.as_bytes(),
            "an excluded fix leaves the bytes untouched"
        );
        // `only` a *different* rule → the 2a fix is withheld too.
        let other =
            fix_document_selective(raw.as_bytes(), &opts, false, Some(&["8".to_string()]), &[])
                .expect("fixes");
        assert!(other.applied.is_empty());
        // `only` the matching rule → it applies.
        let matched =
            fix_document_selective(raw.as_bytes(), &opts, false, Some(&["2a".to_string()]), &[])
                .expect("fixes");
        assert_eq!(kinds(&matched.applied), vec![FixKind::NormalizeCrlf]);
    }

    #[test]
    fn fixable_labels_match_rule_consts() {
        // FIXABLE_RULE_LABELS (the catalogue's single source for `fixable`) must
        // be exactly the rule labels the fix engine attaches — keep it in
        // lock-step with the RULE_* consts compute_fixes uses.
        let from_consts: std::collections::BTreeSet<String> = [
            RULE_1, RULE_2A, RULE_4, RULE_5, RULE_6, RULE_7, RULE_8, RULE_10A, RULE_11A, RULE_11B,
            RULE_16,
        ]
        .iter()
        .map(|l| l.trim_start_matches("AGS Format Rule ").to_string())
        .collect();
        let exported: std::collections::BTreeSet<String> = FIXABLE_RULE_LABELS
            .iter()
            .map(std::string::ToString::to_string)
            .collect();
        assert_eq!(exported, from_consts);
    }

    /// SAMP keyed on a `PA` `SAMP_TYPE`, repeated in a TRIG child, with ABBR
    /// defining `B` and `D` and `TRAN_RCON` `+`. `a`/`b` are the two samples'
    /// `SAMP_TYPE` cells; the child repeats them verbatim.
    fn padded_key_file(a: &str, b: &str) -> String {
        format!(
            "\"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_RCON\"\r\n\
             \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"+\"\r\n\r\n\
             \"GROUP\",\"SAMP\"\r\n\"HEADING\",\"SAMP_ID\",\"SAMP_TYPE\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
             \"DATA\",\"S1\",{a:?}\r\n\"DATA\",\"S2\",{b:?}\r\n\r\n\
             \"GROUP\",\"TRIG\"\r\n\"HEADING\",\"SAMP_ID\",\"SAMP_TYPE\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
             \"DATA\",\"S1\",{a:?}\r\n\"DATA\",\"S2\",{b:?}\r\n\r\n\
             \"GROUP\",\"ABBR\"\r\n\
             \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"SAMP_TYPE\",\"B\",\"Bulk\"\r\n\
             \"DATA\",\"SAMP_TYPE\",\"D\",\"Disturbed\"\r\n"
        )
    }

    #[test]
    fn rule_16_trims_every_copy_of_a_padded_value() {
        let src = padded_key_file(" D", "B + D");
        let (parsed, found) = check(&src);
        assert!(found.contains_key(RULE_16));
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let trims: Vec<&Fix> = fixes
            .iter()
            .filter(|f| f.kind == FixKind::TrimAbbreviation)
            .collect();
        // One fix per (heading, value), each covering the parent AND the child
        // copy, so a selection can never split a KEY chain.
        assert_eq!(trims.len(), 2, "{trims:?}");
        for f in &trims {
            assert_eq!(f.edits.len(), 2, "both groups' copies: {f:?}");
            assert_eq!(f.risk, FixRisk::Safe);
            assert_eq!(f.rule, RULE_16);
        }
        let out = apply_fixes(&src, parsed.has_bom, &fixes);
        assert_eq!(out.matches("\"S1\",\"D\"").count(), 2, "got: {out:?}");
        assert_eq!(out.matches("\"S2\",\"B+D\"").count(), 2, "got: {out:?}");
        let (_, after) = check(&out);
        assert!(!after.contains_key(RULE_16), "{after:?}");
    }

    #[test]
    fn rule_16_leaves_a_cell_with_a_truly_undefined_part_whole() {
        // " D" alone would be rescued; "X" never is, so the cell is not touched.
        let src = padded_key_file(" D+ X", "B");
        let (parsed, found) = check(&src);
        assert!(found.contains_key(RULE_16));
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            !kinds(&fixes).contains(&FixKind::TrimAbbreviation),
            "{fixes:?}"
        );
    }

    #[test]
    fn rule_16_never_rewrites_a_cell_that_passes() {
        // "B" passes; " D" is the only padded value, so nothing else moves.
        let src = padded_key_file(" D", "B");
        let (parsed, found) = check(&src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let trims: Vec<&Fix> = fixes
            .iter()
            .filter(|f| f.kind == FixKind::TrimAbbreviation)
            .collect();
        assert_eq!(trims.len(), 1);
        assert!(trims[0].edits.iter().all(|e| e.expected == " D"));
    }

    /// SAMP carrying its whole dictionary KEY tuple, two rows that differ in
    /// `SAMP_ID` by `id2` and in `SAMP_TYPE` by `a` / `b`.
    fn keyed_samp_file(a: &str, b: &str, id2: &str) -> String {
        format!(
            "\"GROUP\",\"SAMP\"\r\n\
             \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\"\r\n\
             \"UNIT\",\"\",\"m\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\"\r\n\
             \"DATA\",\"BH1\",\"1.00\",\"1\",{a:?},\"S1\"\r\n\
             \"DATA\",\"BH1\",\"1.00\",\"1\",{b:?},{id2:?}\r\n\r\n\
             \"GROUP\",\"ABBR\"\r\n\
             \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"SAMP_TYPE\",\"D\",\"Disturbed\"\r\n"
        )
    }

    #[test]
    fn rule_16_withholds_a_trim_that_would_merge_two_keys() {
        // The rows differ ONLY by the padding: trimming " D" would give them
        // one KEY tuple, so the cell must stay as it is.
        let src = keyed_samp_file(" D", "D", "S1");
        let (parsed, found) = check(&src);
        assert!(found.contains_key(RULE_16));
        assert!(!found.contains_key(RULE_10A), "the fixture starts unique");
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            !kinds(&fixes).contains(&FixKind::TrimAbbreviation),
            "{fixes:?}"
        );
        let out = fix_document(src.as_bytes(), &CheckOptions::default(), true).expect("fixes");
        assert!(String::from_utf8_lossy(&out.fixed).contains("\" D\",\"S1\""));
        assert!(!out.residual.contains_key(RULE_10A), "{:?}", out.residual);
        assert!(out.residual.contains_key(RULE_16));
    }

    #[test]
    fn rule_16_trims_a_keyed_value_when_the_keys_stay_distinct() {
        // Same shape, but SAMP_ID tells the rows apart: the trim is safe.
        let src = keyed_samp_file(" D", "D", "S2");
        let out = fix_document(src.as_bytes(), &CheckOptions::default(), false).expect("fixes");
        assert!(kinds(&out.applied).contains(&FixKind::TrimAbbreviation));
        assert!(!out.residual.contains_key(RULE_16), "{:?}", out.residual);
        assert!(!out.residual.contains_key(RULE_10A), "{:?}", out.residual);
    }

    #[test]
    fn rule_16_trim_is_in_the_safe_tier() {
        // Applied by a plain run, and never counted as withheld-risky.
        let src = padded_key_file(" D", "B + D");
        let out = fix_document(src.as_bytes(), &CheckOptions::default(), false).expect("fixes");
        assert_eq!(
            kinds(&out.applied)
                .iter()
                .filter(|k| **k == FixKind::TrimAbbreviation)
                .count(),
            2
        );
        assert_eq!(out.risky_available, 0);
        assert!(!out.residual.contains_key(RULE_16), "{:?}", out.residual);
    }

    /// #1009's repro, reduced: SAMP keyed on `SAMP_TYPE` (`samp`), a TRIG
    /// child per sample carrying `conds` in `TRIG_COND`, and ABBR declaring
    /// every code in `abbr` under its heading. `TRAN_RCON` is `+`; 4.1.1.
    fn code_case_file(abbr: &[(&str, &str)], samp: (&str, &str), conds: (&str, &str)) -> String {
        use std::fmt::Write as _;
        let mut s = String::from(
            "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
             \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\
             \"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_AGS\",\"TRAN_RCON\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n\"DATA\",\"4.1.1\",\"+\"\r\n\r\n\
             \"GROUP\",\"ABBR\"\r\n\"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n",
        );
        for (h, c) in abbr {
            write!(s, "\"DATA\",{h:?},{c:?},\"d\"\r\n").expect("String write");
        }
        let key = "\"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\"";
        let units = "\"UNIT\",\"\",\"m\",\"\",\"\",\"\"";
        let types = "\"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\"";
        write!(
            s,
            "\r\n\"GROUP\",\"SAMP\"\r\n{key}\r\n{units}\r\n{types}\r\n\
             \"DATA\",\"BH1\",\"1.00\",\"1\",{:?},\"S1\"\r\n\
             \"DATA\",\"BH1\",\"1.00\",\"1\",{:?},\"S1\"\r\n\r\n\
             \"GROUP\",\"TRIG\"\r\n{key},\"SPEC_REF\",\"TRIG_COND\"\r\n{units},\"\",\"\"\r\n\
             {types},\"X\",\"PA\"\r\n\
             \"DATA\",\"BH1\",\"1.00\",\"1\",{:?},\"S1\",\"1\",{:?}\r\n\
             \"DATA\",\"BH1\",\"1.00\",\"1\",{:?},\"S1\",\"1\",{:?}\r\n",
            samp.0, samp.1, samp.0, conds.0, samp.1, conds.1
        )
        .expect("String write");
        s
    }

    /// Whether Rule 10a reports two rows sharing a KEY (rather than a KEY
    /// heading missing, which the reduced fixtures above do on purpose).
    fn duplicate_keys(found: &Findings) -> bool {
        found
            .get(RULE_10A)
            .is_some_and(|v| v.iter().any(|f| !f.desc.contains("not present")))
    }

    fn recode(h: &str, from: &str, to: &str) -> CodeRewrite {
        let mut r = CodeRewrite::default();
        r.recode
            .entry(h.into())
            .or_default()
            .insert(from.into(), to.into());
        r
    }

    fn standard() -> CodeRewrite {
        CodeRewrite {
            on_code_case: CodeCaseMode::Standard,
            ..CodeRewrite::default()
        }
    }

    fn fix_with(src: &str, rewrite: &CodeRewrite) -> FixOutcome {
        fix_document_recoding(
            src.as_bytes(),
            &CheckOptions::default(),
            false,
            None,
            &[],
            rewrite,
        )
        .expect("fixes")
    }

    /// The repro: both spellings declared, one TRIG row using each.
    fn repro() -> String {
        code_case_file(
            &[
                ("SAMP_TYPE", "U"),
                ("SAMP_TYPE", "D"),
                ("TRIG_COND", "Undisturbed"),
                ("TRIG_COND", "UNDISTURBED"),
            ],
            ("U", "D"),
            ("Undisturbed", "UNDISTURBED"),
        )
    }

    #[test]
    fn recode_collapses_abbr_and_rewrites_every_cell() {
        let out = fix_with(&repro(), &recode("TRIG_COND", "Undisturbed", "UNDISTURBED"));
        let text = String::from_utf8(out.fixed).expect("utf-8");
        assert!(!text.contains("\"Undisturbed\""), "{text}");
        assert_eq!(
            text.matches("\"TRIG_COND\",\"UNDISTURBED\"").count(),
            1,
            "{text}"
        );
        assert_eq!(text.matches(",\"UNDISTURBED\"\r\n").count(), 2, "{text}");
        // The fixture is no complete delivery; what matters is that the rewrite
        // leaves no undefined code and no duplicated KEY behind it.
        assert!(!out.residual.contains_key(RULE_16), "{:?}", out.residual);
        assert!(!duplicate_keys(&out.residual), "{:?}", out.residual);
        assert!(out.skipped.is_empty());
        let recoded: Vec<&Fix> = out
            .applied
            .iter()
            .filter(|f| f.kind == FixKind::RecodeAbbreviation)
            .collect();
        assert_eq!(recoded.len(), 1);
        assert_eq!(recoded[0].rule, RULE_16);
        assert_eq!(
            recoded[0].risk,
            FixRisk::Safe,
            "an instruction, not a guess"
        );
    }

    #[test]
    fn standard_gives_the_same_bytes_as_the_named_recode() {
        let named = fix_with(&repro(), &recode("TRIG_COND", "Undisturbed", "UNDISTURBED"));
        assert_eq!(fix_with(&repro(), &standard()).fixed, named.fixed);
    }

    #[test]
    fn standard_leaves_a_set_with_two_standard_matches() {
        let src = code_case_file(
            &[
                ("SAMP_TYPE", "U"),
                ("SAMP_TYPE", "D"),
                ("TRIG_COND", "UNDISTURBED"),
                ("PTST_TYPE", "CONSTANT HEAD"),
                ("PTST_TYPE", "Constant Head"),
            ],
            ("U", "D"),
            ("UNDISTURBED", "UNDISTURBED"),
        );
        let out = fix_with(&src, &standard());
        assert_eq!(out.fixed, src.as_bytes(), "nothing was rewritten");
        assert!(out.applied.is_empty());
    }

    #[test]
    fn a_rewrite_merging_two_keyed_rows_is_skipped_and_the_rest_fixed() {
        // SAMP rows differ only in SAMP_TYPE "U" / "u": settling that set would
        // give them one KEY. TRIG_COND's set is independent and still settles.
        let src = code_case_file(
            &[
                ("SAMP_TYPE", "U"),
                ("SAMP_TYPE", "u"),
                ("TRIG_COND", "Undisturbed"),
                ("TRIG_COND", "UNDISTURBED"),
            ],
            ("U", "u"),
            ("Undisturbed", "UNDISTURBED"),
        );
        let out = fix_with(&src, &standard());
        let text = String::from_utf8(out.fixed).expect("utf-8");
        assert!(text.contains("\"SAMP_TYPE\",\"u\""), "{text}");
        assert!(!text.contains("\"Undisturbed\""), "{text}");
        assert_eq!(
            out.skipped,
            vec![SkippedRewrite {
                heading: "SAMP_TYPE".into(),
                codes: vec!["u".into()],
                target: "U".into(),
                group: "SAMP".into(),
                key: vec![
                    "BH1".into(),
                    "1.00".into(),
                    "1".into(),
                    "U".into(),
                    "S1".into()
                ],
            }]
        );
        assert!(!duplicate_keys(&out.residual), "{:?}", out.residual);
        // A recode naming the same set is skipped the same way, not raised.
        let out = fix_with(&src, &recode("SAMP_TYPE", "u", "U"));
        assert_eq!(out.skipped.len(), 1);
        assert!(out.applied.is_empty());
    }

    /// #1332: two SAMP rows whose only differences are `u`/`U` and `1.5`/`1.50`
    /// under `2DP`. Settling the case leaves one number written two ways, and
    /// the Rule 8 reformat in the same pass writes it one way, so the two rows
    /// would leave `fix` with one KEY. The guard compares the number by value
    /// and skips the set.
    #[test]
    fn a_rewrite_leaving_one_number_key_written_two_ways_is_skipped() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
                   \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\
                   \"GROUP\",\"ABBR\"\r\n\"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
                   \"DATA\",\"SAMP_TYPE\",\"U\",\"d\"\r\n\"DATA\",\"SAMP_TYPE\",\"u\",\"d\"\r\n\r\n\
                   \"GROUP\",\"SAMP\"\r\n\
                   \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\"\r\n\
                   \"UNIT\",\"\",\"m\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\"\r\n\
                   \"DATA\",\"BH1\",\"1.5\",\"1\",\"u\",\"S1\"\r\n\
                   \"DATA\",\"BH1\",\"1.50\",\"1\",\"U\",\"S1\"\r\n";
        for rewrite in [standard(), recode("SAMP_TYPE", "u", "U")] {
            let out = fix_with(src, &rewrite);
            assert!(!duplicate_keys(&out.residual), "{:?}", out.residual);
            assert_eq!(out.skipped.len(), 1, "{:?}", out.skipped);
            assert_eq!(
                (
                    out.skipped[0].heading.as_str(),
                    out.skipped[0].group.as_str()
                ),
                ("SAMP_TYPE", "SAMP")
            );
            let text = String::from_utf8(out.fixed).expect("utf-8");
            assert!(text.contains("\"1\",\"u\",\"S1\""), "{text}");
            assert!(
                out.applied
                    .iter()
                    .all(|f| f.kind != FixKind::RecodeAbbreviation)
            );
        }
    }

    #[test]
    fn a_recode_the_file_cannot_honour_is_refused_by_name() {
        let e = fix_document_recoding(
            repro().as_bytes(),
            &CheckOptions::default(),
            false,
            None,
            &[],
            &recode("SAMP_REF", "1", "2"),
        )
        .err()
        .expect("refused");
        assert!(matches!(e, FixError::Recode(_)), "{e}");
        assert!(e.to_string().contains("SAMP_REF"), "{e}");
    }

    #[test]
    fn excluding_rule_16_leaves_the_recode_out() {
        let out = fix_document_recoding(
            repro().as_bytes(),
            &CheckOptions::default(),
            false,
            None,
            &["16".to_string()],
            &standard(),
        )
        .expect("fixes");
        assert!(out.applied.is_empty());
    }

    #[test]
    fn a_line_removal_answers_to_its_expected_guard() {
        let text = "A\r\nB\r\nC\r\n";
        let removal = |expected: &str| Fix {
            kind: FixKind::RecodeAbbreviation,
            label: String::new(),
            rule: RULE_16.into(),
            line: Some(2),
            risk: FixRisk::Safe,
            edits: vec![SpanEdit {
                line: 2,
                start: 0,
                end: 1,
                replacement: String::new(),
                expected: expected.into(),
            }],
        };
        assert_eq!(apply_fixes(text, false, &[removal("B")]), "A\r\nC\r\n");
        assert_eq!(
            apply_fixes(text, false, &[removal("X")]),
            text,
            "stale: kept"
        );
        // Only the two row-dropping kinds remove lines; any other empties it.
        let mut other = removal("B");
        other.kind = FixKind::TrimAbbreviation;
        assert_eq!(apply_fixes(text, false, &[other]), "A\r\n\r\nC\r\n");
        let mut dup = removal("B");
        dup.kind = FixKind::RemoveDuplicateRow;
        assert_eq!(apply_fixes(text, false, &[dup]), "A\r\nC\r\n");
        // Removals arrive in fix order, not line order, and two fixes may name
        // one line: each line is still judged against every removal for it.
        let at = |line: u32, expected: &str| {
            let mut f = removal(expected);
            f.kind = FixKind::RemoveDuplicateRow;
            f.edits[0].line = line;
            f
        };
        assert_eq!(
            apply_fixes(text, false, &[at(3, "C"), at(1, "X"), at(1, "A")]),
            "B\r\n"
        );
    }

    #[test]
    fn rule_8_fix_labels_name_their_operation() {
        // The label wording follows the fix KIND (a date rewrite vs a numeric
        // reformat). Pin BOTH: a day-first DT column beside a mis-formatted
        // numeric.
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
                   \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\
                   \"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_DATE\"\r\n\
                   \"UNIT\",\"yyyy-mm-dd\"\r\n\"TYPE\",\"DT\"\r\n\"DATA\",\"18/08/2020\"\r\n\r\n\
                   \"GROUP\",\"MOND\"\r\n\"HEADING\",\"MOND_A\"\r\n\"UNIT\",\"\"\r\n\
                   \"TYPE\",\"2DP\"\r\n\"DATA\",\"1.5\"\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let dt = fixes
            .iter()
            .find(|f| f.kind == FixKind::CanonicalizeDatetime)
            .expect("DT canonicalisation fix");
        assert!(
            dt.label.starts_with("Rewrite the 1 date in TRAN.TRAN_DATE"),
            "DT label: {:?}",
            dt.label
        );
        let num = fixes
            .iter()
            .find(|f| f.kind == FixKind::ReformatNumeric)
            .expect("numeric reformat fix");
        assert!(
            num.label.contains("Reformat"),
            "numeric label: {:?}",
            num.label
        );
    }

    #[test]
    fn apply_skips_an_out_of_range_edit_without_panicking() {
        // A hand-built edit whose `end` runs past the line length must be
        // dropped by the bounds guard (`e > len || s > e`), not indexed. If the
        // guard's OR degrades to AND, `chars[s..e]` panics on this input — so a
        // clean return IS the assertion.
        let src = "\"GROUP\",\"X\"\r\n\"HEADING\",\"P\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"AA\"\r\n";
        let parsed = parse_str(src).unwrap();
        let fixes = vec![Fix {
            kind: FixKind::ReformatNumeric,
            label: String::new(),
            rule: RULE_8.to_string(),
            line: Some(5),
            risk: FixRisk::Safe,
            edits: vec![SpanEdit {
                line: 5,
                start: 0,
                end: 9999, // past the line's char count
                replacement: "zz".to_string(),
                expected: "AA".to_string(),
            }],
        }];
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(
            out.contains("\"DATA\",\"AA\""),
            "unchanged line expected: {out:?}"
        );
    }

    #[test]
    fn risky_fixes_are_counted_and_withheld_without_include_risky() {
        // One ambiguous-DT cell (a RISKY ISO canonicalisation) beside two
        // mis-formatted numerics (SAFE). Without include_risky the safe pair
        // applies and the risky one is withheld — pins the risk COUNT (1, not
        // the 2 safe ones) and the `if !include_risky` retain.
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
                   \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\
                   \"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_DATE\"\r\n\
                   \"UNIT\",\"yyyy-mm-dd\"\r\n\"TYPE\",\"DT\"\r\n\"DATA\",\"01/02/2020\"\r\n\r\n\
                   \"GROUP\",\"MOND\"\r\n\"HEADING\",\"MOND_A\",\"MOND_B\"\r\n\"UNIT\",\"\",\"\"\r\n\
                   \"TYPE\",\"2DP\",\"2DP\"\r\n\"DATA\",\"1.5\",\"2.5\"\r\n";
        let opts = CheckOptions {
            include_fyi: true,
            ..Default::default()
        };
        let out = fix_document_selective(src.as_bytes(), &opts, false, None, &[]).expect("runs");
        assert_eq!(
            out.risky_available,
            1,
            "risky count: {:?}",
            kinds(&out.applied)
        );
        assert!(
            !kinds(&out.applied).contains(&FixKind::CanonicalizeDatetime),
            "risky DT fix must be withheld: {:?}",
            kinds(&out.applied)
        );
        assert_eq!(
            kinds(&out.applied)
                .iter()
                .filter(|k| **k == FixKind::ReformatNumeric)
                .count(),
            2,
            "both safe numeric reformats apply: {:?}",
            kinds(&out.applied)
        );
    }

    #[test]
    fn rule_2a_all_lf_file_still_yields_one_crlf_fix() {
        // EVERY line is LF-only. The NormalizeCrlf fix keys off
        // `any(!had_crlf)`; the mixed-file sibling leaves some lines CRLF, so
        // only an all-LF file makes that negation load-bearing (drop the `!`
        // and `any(had_crlf)` is false here → the fix vanishes).
        let src = "\"GROUP\",\"PROJ\"\n\"HEADING\",\"PROJ_ID\"\n\
                   \"UNIT\",\"\"\n\"TYPE\",\"ID\"\n\"DATA\",\"P1\"\n";
        let (parsed, found) = check(src);
        assert!(found.contains_key(RULE_2A), "all-LF should trip Rule 2a");
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            kinds(&fixes).contains(&FixKind::NormalizeCrlf),
            "all-LF file must still yield a CRLF-normalise fix: {:?}",
            kinds(&fixes)
        );
    }

    #[test]
    fn rule_6_embedded_lf_is_stripped() {
        // #422: the quote-aware splitter keeps an embedded LF inside a quoted
        // field. Rule 6 must flag+fix it — exercising the '\n' arm of the CR/LF
        // strip filter that the embedded-CR sibling test never lands on.
        let src = format!("{HEAD}\"DATA\",\"a\nb\"\r\n");
        let (parsed, found) = check(&src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            kinds(&fixes).contains(&FixKind::StripEmbeddedCr),
            "embedded LF should yield a strip fix: {:?}",
            kinds(&fixes)
        );
        let out = apply_fixes(&src, parsed.has_bom, &fixes);
        assert!(
            !out.contains("\"a\nb\""),
            "embedded LF not stripped: {out:?}"
        );
    }

    /// #778's safe case: an unquoted DATA row that binds without excess
    /// re-quotes losslessly — whitespace preserved verbatim, and the applied
    /// file carries no Rule 5 finding any more.
    #[test]
    fn rule_5_requotes_an_exact_width_unquoted_data_row() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                   DATA,P1,  padded  \r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let quote: Vec<&Fix> = fixes
            .iter()
            .filter(|f| f.kind == FixKind::QuoteUnquotedRow)
            .collect();
        assert_eq!(quote.len(), 1, "exactly one re-quote fix: {fixes:?}");
        assert_eq!(quote[0].risk, FixRisk::Safe);
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(
            out.contains("\"DATA\",\"P1\",\"  padded  \""),
            "padding must survive verbatim: {out:?}"
        );
        let (_, after) = check(&out);
        assert!(
            !after.contains_key("AGS Format Rule 5"),
            "the applied file still fails Rule 5: {after:?}"
        );
    }

    /// The overflowing row — MORE fields than the group declares — is the one
    /// genuinely ambiguous case (#776), and stays declined.
    #[test]
    fn rule_5_declines_an_overflowing_row() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                   DATA,P1,Acme, Bloggs and Co\r\n";
        let (parsed, found) = check(src);
        assert!(found.contains_key(RULE_5), "fixture must trip Rule 5");
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            !kinds(&fixes).contains(&FixKind::QuoteUnquotedRow),
            "an overflowing row must not be re-quoted: {fixes:?}"
        );
    }

    /// The `EmbeddedQuote` deviation leaves the field boundaries themselves in
    /// doubt — never re-quoted, whatever the field count works out to.
    #[test]
    fn rule_5_declines_the_embedded_quote_deviation() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                   \"DATA\",\"P1\",\"ACME \"Gas Works\" Redevelopment\"\r\n";
        let (parsed, found) = check(src);
        assert!(found.contains_key(RULE_5), "fixture must trip Rule 5");
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(
            !kinds(&fixes).contains(&FixKind::QuoteUnquotedRow),
            "an embedded-quote row must not be re-quoted: {fixes:?}"
        );
    }

    /// A SHORT unquoted row (no trailing comma) draws BOTH the re-quote and
    /// Rule 4's pad; the two edits compose under `apply_fixes`' right-to-left
    /// ordering into one fully-quoted, fully-padded row.
    #[test]
    fn rule_5_composes_with_the_rule_4_pad_on_a_short_row() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\",\"PROJ_LOC\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\",\"X\"\r\n\
                   DATA,P1\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let ks = kinds(&fixes);
        assert!(
            ks.contains(&FixKind::QuoteUnquotedRow),
            "re-quote offered: {fixes:?}"
        );
        assert!(ks.contains(&FixKind::PadShortRow), "pad offered: {fixes:?}");
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(
            out.contains("\"DATA\",\"P1\",\"\",\"\""),
            "quoted AND padded in one pass: {out:?}"
        );
        let (_, after) = check(&out);
        assert!(!after.contains_key("AGS Format Rule 5"), "{after:?}");
        assert!(!after.contains_key("AGS Format Rule 4"), "{after:?}");
    }

    /// The one composition this engine cannot make safe: a short row ENDING in
    /// a comma. Rule 4's pad assumes that comma survives; the whole-line
    /// re-quote consumes it. The re-quote is withheld, the pad still offered.
    #[test]
    fn rule_5_declines_a_short_row_with_a_trailing_comma() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\",\"PROJ_LOC\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\",\"X\"\r\n\
                   DATA,P1,\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let ks = kinds(&fixes);
        assert!(
            !ks.contains(&FixKind::QuoteUnquotedRow),
            "trailing-comma short row must decline the re-quote: {fixes:?}"
        );
    }

    /// A lone quote INSIDE an unquoted field is preserved by doubling — the
    /// round-trip invariant proves the value survives exactly.
    #[test]
    fn rule_5_doubles_a_mid_field_quote_when_requoting() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
                   DATA,P1,5\" pipe\r\n";
        let (parsed, found) = check(src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        if !kinds(&fixes).contains(&FixKind::QuoteUnquotedRow) {
            // The tokenizer may classify this line as quote-mangled rather
            // than unquoted; either way nothing lossy may be offered, and
            // that refusal is this test's acceptable second answer.
            return;
        }
        let out = apply_fixes(src, parsed.has_bom, &fixes);
        assert!(
            out.contains("\"5\"\" pipe\""),
            "the mid-field quote must be doubled: {out:?}"
        );
    }

    /// LOCA with the given DATA lines, each written out in full (tag and
    /// quoting included) so a test controls exactly what is on disk. The first
    /// DATA line is line 5.
    fn loca_file(data: &[&str]) -> String {
        let mut s = String::from(
            "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\",\"LOCA_REM\"\r\n\
             \"UNIT\",\"\",\"m\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"X\"\r\n",
        );
        for d in data {
            s.push_str(d);
            s.push_str("\r\n");
        }
        s
    }

    const BH1: &str = "\"DATA\",\"BH1\",\"10.00\",\"clay\"";

    fn row_removals(fixes: &Fixes) -> Vec<&Fix> {
        fixes
            .iter()
            .filter(|f| f.kind == FixKind::RemoveDuplicateRow)
            .collect()
    }

    #[test]
    fn rule_10a_removes_a_row_identical_to_an_earlier_one() {
        // The issue's file: plain `fix` drops the second copy, and with it
        // both findings the copy caused.
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\"\r\n\
                   \"UNIT\",\"\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\"\r\n\
                   \"DATA\",\"BH1\",\"10.00\"\r\n\"DATA\",\"BH1\",\"10.00\"\r\n";
        let (_, before) = check(src);
        assert!(duplicate_keys(&before));
        assert!(before.contains_key(RULE_8));
        let out = fix_document(src.as_bytes(), &CheckOptions::default(), false).expect("fixes");
        let removed = row_removals(&out.applied);
        assert_eq!(removed.len(), 1, "{:?}", out.applied);
        assert_eq!(
            removed[0].label,
            "Remove DATA row identical to line 5 (Rule 10a)"
        );
        assert_eq!(removed[0].rule, RULE_10A);
        assert_eq!(removed[0].line, Some(6), "anchored on the row it removes");
        assert_eq!(removed[0].risk, FixRisk::Safe);
        assert_eq!(
            String::from_utf8_lossy(&out.fixed),
            src.replacen("\"DATA\",\"BH1\",\"10.00\"\r\n", "", 1)
        );
        assert!(!out.residual.contains_key(RULE_10A), "{:?}", out.residual);
        assert!(!out.residual.contains_key(RULE_8), "{:?}", out.residual);
    }

    #[test]
    fn rule_10a_three_identical_rows_leave_the_first() {
        // A different row sits between the copies: each extra copy is its own
        // fix, and each names the FIRST occurrence, not the copy before it.
        let other = "\"DATA\",\"BH2\",\"5.00\",\"sand\"";
        let src = loca_file(&[BH1, BH1, other, BH1]);
        let (parsed, found) = check(&src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        let removed = row_removals(&fixes);
        assert_eq!(
            removed.iter().map(|f| f.line).collect::<Vec<_>>(),
            vec![Some(6), Some(8)]
        );
        for f in &removed {
            assert_eq!(f.label, "Remove DATA row identical to line 5 (Rule 10a)");
        }
        let out = apply_fixes(&src, parsed.has_bom, &fixes);
        assert_eq!(out, loca_file(&[BH1, other]));
        let (_, after) = check(&out);
        assert!(!after.contains_key(RULE_10A), "{after:?}");
    }

    #[test]
    fn rule_10a_leaves_rows_that_share_a_key_but_differ_elsewhere() {
        // Which of the two to keep is a judgement; neither is touched.
        let src = loca_file(&[BH1, "\"DATA\",\"BH1\",\"10.00\",\"sand\""]);
        let (parsed, found) = check(&src);
        assert!(duplicate_keys(&found));
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(row_removals(&fixes).is_empty(), "{fixes:?}");
        let out = fix_document(src.as_bytes(), &CheckOptions::default(), true).expect("fixes");
        assert_eq!(String::from_utf8_lossy(&out.fixed), src);
        assert!(duplicate_keys(&out.residual));
    }

    #[test]
    fn rule_10a_treats_a_trailing_space_as_a_difference() {
        // In a non-KEY field the rows still collide on KEY, so Rule 10a fires
        // and only the comparison stands between the row and its removal. In
        // the KEY field the padding makes them two records to begin with.
        for padded in [
            "\"DATA\",\"BH1\",\"10.00\",\"clay \"",
            "\"DATA\",\"BH1 \",\"10.00\",\"clay\"",
        ] {
            let src = loca_file(&[BH1, padded]);
            let (parsed, found) = check(&src);
            let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
            assert!(row_removals(&fixes).is_empty(), "{padded}: {fixes:?}");
        }
    }

    #[test]
    fn rule_10a_compares_values_not_quoting() {
        // The copy is unquoted, so Rule 5 offers to re-quote the very line
        // this fix removes. The removal wins: nothing is left to re-quote.
        let src = loca_file(&[BH1, "DATA,BH1,10.00,clay"]);
        let out = fix_document(src.as_bytes(), &CheckOptions::default(), false).expect("fixes");
        assert_eq!(row_removals(&out.applied).len(), 1, "{:?}", out.applied);
        assert_eq!(String::from_utf8_lossy(&out.fixed), loca_file(&[BH1]));
    }

    #[test]
    fn rule_10a_leaves_a_copy_whose_row_the_tokenizer_had_to_repair() {
        // Stray text after a closing quote is dropped by the tolerant read, so
        // the parsed values match while the lines do not say the same thing.
        let src = loca_file(&[BH1, "\"DATA\",\"BH1\",\"10.00\",\"clay\"x"]);
        let (parsed, found) = check(&src);
        assert!(duplicate_keys(&found));
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(row_removals(&fixes).is_empty(), "{fixes:?}");
    }

    #[test]
    fn rule_10a_rows_of_different_width_are_not_identical() {
        // A short row reads as its values plus nothing; that is not a copy of
        // a full row whose last field happens to be empty.
        let src = loca_file(&[
            "\"DATA\",\"BH1\",\"10.00\",\"\"",
            "\"DATA\",\"BH1\",\"10.00\"",
        ]);
        let (parsed, found) = check(&src);
        assert!(duplicate_keys(&found));
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(row_removals(&fixes).is_empty(), "{fixes:?}");
    }

    #[test]
    fn rule_10a_only_matches_within_one_group() {
        // The same values under the same headings in another group are a
        // different record, and no finding links the two.
        let mut src = loca_file(&[BH1]);
        src.push_str(
            "\r\n\"GROUP\",\"HDPH\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\",\"LOCA_REM\"\r\n\
             \"UNIT\",\"\",\"m\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"X\"\r\n",
        );
        src.push_str(BH1);
        src.push_str("\r\n");
        let (parsed, found) = check(&src);
        let fixes = compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK));
        assert!(row_removals(&fixes).is_empty(), "{fixes:?}");
    }

    #[test]
    fn rule_10a_fix_is_selected_by_its_rule_label() {
        let src = loca_file(&[BH1, BH1]);
        let opts = CheckOptions::default();
        let run = |only: Option<&[String]>, exclude: &[String]| {
            fix_document_selective(src.as_bytes(), &opts, false, only, exclude).expect("fixes")
        };
        let ten_a = ["10a".to_string()];
        let only = run(Some(&ten_a), &[]);
        assert_eq!(kinds(&only.applied), vec![FixKind::RemoveDuplicateRow]);
        assert_eq!(String::from_utf8_lossy(&only.fixed), loca_file(&[BH1]));
        let excluded = run(None, &ten_a);
        assert!(row_removals(&excluded.applied).is_empty());
        assert_eq!(String::from_utf8_lossy(&excluded.fixed), src);
        let other = run(Some(&["8".to_string()]), &[]);
        assert!(row_removals(&other.applied).is_empty());
    }

    /// The #1243 file: ABBR defines `LOCA_TYPE` codes `CP` and `RC`, and LOCA
    /// holds `value`. `tran` is the TRAN group's HEADING, TYPE and DATA cells
    /// (UNIT all blank); `None` leaves the group out.
    fn concat_file(tran: Option<Tran>, value: &str) -> String {
        let row = |tag: &str, cells: &[&str]| {
            let quoted: Vec<String> = cells.iter().map(|c| format!(",\"{c}\"")).collect();
            format!("\"{tag}\"{}\r\n", quoted.concat())
        };
        let mut s = String::from(HEAD);
        if let Some((h, t, d)) = tran {
            s.push_str("\r\n\"GROUP\",\"TRAN\"\r\n");
            s.push_str(&row("HEADING", h));
            s.push_str(&row("UNIT", &vec![""; h.len()]));
            s.push_str(&row("TYPE", t));
            s.push_str(&row("DATA", d));
        }
        s.push_str(
            "\r\n\"GROUP\",\"ABBR\"\r\n\"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"LOCA_TYPE\",\"CP\",\"Cable percussion\"\r\n\
             \"DATA\",\"LOCA_TYPE\",\"RC\",\"Rotary cored\"\r\n\
             \r\n\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_TYPE\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n",
        );
        s.push_str(&row("DATA", &["BH1", value]));
        s
    }

    type Tran = (
        &'static [&'static str],
        &'static [&'static str],
        &'static [&'static str],
    );

    /// The O-64 repair among `src`'s fixes: the concatenator kind under Rule 16.
    fn concat_fixes(src: &str) -> Vec<Fix> {
        let (parsed, found) = check(src);
        compute_fixes(&parsed, &found, Dictionary::bundled(FALLBACK))
            .into_iter()
            .filter(|f| f.kind == FixKind::InsertTranRcon && f.rule == RULE_16)
            .collect()
    }

    const NO_COLUMNS: Tran = (
        &["TRAN_ISNO", "TRAN_AGS", "TRAN_REM"],
        &["X", "X", "X"],
        &["1", "4.1", "none"],
    );

    #[test]
    fn a_default_split_adds_both_tran_columns_under_risky_only() {
        let src = concat_file(Some(NO_COLUMNS), "CP+RC");
        let (plain, out) = fixed(&src, false, DateMismatchMode::Values);
        assert_eq!(plain, src, "the default tier adds no column");
        assert_eq!(out.risky_available, 1);
        assert_eq!(rule_count(&out.residual, RULE_16), 1);

        let (repaired, out) = fixed(&src, true, DateMismatchMode::Values);
        assert_eq!(out.applied.len(), 1, "{:?}", out.applied);
        let fix = &out.applied[0];
        assert_eq!(
            (fix.kind, fix.risk),
            (FixKind::InsertTranRcon, FixRisk::Risky)
        );
        assert_eq!(
            fix.label,
            "Declare TRAN_DLIM \"|\" and TRAN_RCON \"+\" in TRAN, the defaults, so \"CP+RC\" \
             under LOCA_TYPE splits into codes ABBR defines (Rule 16)"
        );
        // Dictionary order: after TRAN_AGS, before TRAN_REM.
        for line in [
            "\"HEADING\",\"TRAN_ISNO\",\"TRAN_AGS\",\"TRAN_DLIM\",\"TRAN_RCON\",\"TRAN_REM\"\r\n",
            "\"UNIT\",\"\",\"\",\"\",\"\",\"\"\r\n",
            "\"TYPE\",\"X\",\"X\",\"X\",\"X\",\"X\"\r\n",
            "\"DATA\",\"1\",\"4.1\",\"|\",\"+\",\"none\"\r\n",
        ] {
            assert!(repaired.contains(line), "{line:?} not in {repaired:?}");
        }
        for rule in [RULE_16, RULE_11A, RULE_11B, RULE_4, RULE_7] {
            assert_eq!(
                rule_count(&out.residual, rule),
                0,
                "{rule}: {:?}",
                out.residual
            );
        }
    }

    #[test]
    fn no_tran_group_gets_no_concatenator_fix() {
        assert!(concat_fixes(&concat_file(None, "CP+RC")).is_empty());
    }

    #[test]
    fn a_value_the_split_does_not_rescue_gets_no_concatenator_fix() {
        for v in ["CP+XX", "CPRC", "CP + RC"] {
            assert!(
                concat_fixes(&concat_file(Some(NO_COLUMNS), v)).is_empty(),
                "{v:?}"
            );
        }
    }

    #[test]
    fn a_present_delimiter_is_kept_and_only_the_concatenator_added() {
        let tran: Tran = (&["TRAN_ISNO", "TRAN_DLIM"], &["X", "X"], &["1", ";"]);
        let src = concat_file(Some(tran), "CP+RC");
        let (repaired, out) = fixed(&src, true, DateMismatchMode::Values);
        assert!(
            out.applied[0]
                .label
                .starts_with("Declare TRAN_RCON \"+\" in TRAN")
        );
        assert!(
            repaired.contains("\"HEADING\",\"TRAN_ISNO\",\"TRAN_DLIM\",\"TRAN_RCON\"\r\n"),
            "{repaired:?}"
        );
        assert!(
            repaired.contains("\"DATA\",\"1\",\";\",\"+\"\r\n"),
            "{repaired:?}"
        );
        assert_eq!(rule_count(&out.residual, RULE_16), 0);
    }

    #[test]
    fn an_empty_concatenator_beside_an_absent_delimiter_is_filled_too() {
        // Rule 11 is silent while TRAN_DLIM is absent, so no safe fill covers
        // the empty TRAN_RCON: this fix declares both.
        let tran: Tran = (&["TRAN_ISNO", "TRAN_RCON"], &["X", "X"], &["1", ""]);
        let src = concat_file(Some(tran), "CP+RC");
        let fixes = concat_fixes(&src);
        assert_eq!(fixes.len(), 1);
        assert!(
            fixes[0]
                .label
                .starts_with("Declare TRAN_DLIM \"|\" and TRAN_RCON \"+\"")
        );
        let (repaired, out) = fixed(&src, true, DateMismatchMode::Values);
        assert!(
            repaired.contains("\"HEADING\",\"TRAN_ISNO\",\"TRAN_DLIM\",\"TRAN_RCON\"\r\n"),
            "{repaired:?}"
        );
        assert!(
            repaired.contains("\"DATA\",\"1\",\"|\",\"+\"\r\n"),
            "{repaired:?}"
        );
        assert_eq!(rule_count(&out.residual, RULE_16), 0);
    }

    #[test]
    fn both_columns_present_leave_the_empty_one_to_the_safe_fill() {
        let tran: Tran = (
            &["TRAN_ISNO", "TRAN_DLIM", "TRAN_RCON"],
            &["X", "X", "X"],
            &["1", "|", ""],
        );
        let src = concat_file(Some(tran), "CP+RC");
        assert!(concat_fixes(&src).is_empty());
        let (repaired, out) = fixed(&src, false, DateMismatchMode::Values);
        assert_eq!(out.applied.len(), 1);
        assert_eq!(
            (out.applied[0].rule.as_str(), out.applied[0].risk),
            (RULE_11B, FixRisk::Safe)
        );
        assert!(repaired.contains("\"DATA\",\"1\",\"|\",\"+\"\r\n"));
        assert_eq!(rule_count(&out.residual, RULE_16), 0);
    }

    #[test]
    fn a_tran_row_short_of_its_heading_gets_no_concatenator_fix() {
        let src = concat_file(Some(NO_COLUMNS), "CP+RC")
            .replace("\"DATA\",\"1\",\"4.1\",\"none\"", "\"DATA\",\"1\",\"4.1\"");
        assert!(concat_fixes(&src).is_empty());
    }
}
