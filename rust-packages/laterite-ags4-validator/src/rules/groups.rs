//! Mandatory- and definition-group rules: AGS4.1/4.2 Rules 12, 13,
//! 14, 15, 16 (+16a), 17, 18 (+18a).
//!
//! CLEAN-ROOM. Implemented from the AGS4 spec (`reports/AGS 4_1.pdf` &
//! `reports/AGS 4_2.pdf` §4.1.1). python-ags4 (LGPL-3.0) was read only
//! to learn *which* checks it performs and *how* it interprets the
//! prose (facts about the AGS standard, not copyrightable). No code,
//! structure, or wording was copied.
//!
//! Spec text (verbatim, AGS 4.2 §4.1.1, pp.156–157 — AGS 4.1 identical):
//!
//! * **Rule 12** — "Data does not have to be included against each
//!   HEADING unless REQUIRED (Rule 10b). The data FIELD can be null; a
//!   null entry is defined as \"\" (two quotes together)." → wholly
//!   subsumed by Rule 10b (V7); python-ags4's `rule_12` is a no-op and
//!   so is ours. No finding originates here. (O-15)
//! * **Rule 13** — "Each data file shall contain the PROJ GROUP which
//!   shall contain only one data row and, as a minimum, shall contain
//!   data under the headings defined as REQUIRED (Rule 10b)."
//! * **Rule 14** — "Each data file shall contain the TRAN GROUP which
//!   shall contain only one data row …" (REQUIRED-fill → Rule 10b/V7).
//! * **Rule 15** — "Each data file shall contain the UNIT GROUP to
//!   list all units used within the data file. Every unit of
//!   measurement entered in the UNIT row of a GROUP or data entered in
//!   a FIELD where the field TYPE is defined as \"PU\" … shall be
//!   listed and defined in the UNIT GROUP."
//! * **Rule 16** — "Each data file shall contain the ABBR GROUP when
//!   abbreviations have been included in the data file. The
//!   abbreviations listed in the ABBR GROUP shall include definitions
//!   for all abbreviations entered in a FIELD where the data TYPE is
//!   defined as \"PA\" …"
//! * **Rule 16a** — multi-abbreviation FIELDs are split on the
//!   concatenator declared in `TRAN_RCON`; each part must be defined
//!   separately in ABBR. The spec names `+` as the default when
//!   `TRAN_RCON` is absent and this module does NOT apply it — an
//!   undeclared concatenator leaves the field unsplit and checked
//!   whole. Deliberate, recorded as O-54; python-ags4 does the same.
//! * **Rule 17** — "Each data file shall contain the TYPE GROUP to
//!   define the field TYPEs used within the data file. Every data type
//!   entered in the TYPE row of a GROUP shall be listed and defined in
//!   the TYPE GROUP."
//! * **Rule 18** — "Each data file shall contain the DICT GROUP where
//!   non-standard GROUP and HEADING names have been included …" →
//!   follow-on to Rule 9 (V4): if a non-standard heading exists but no
//!   DICT group, flag it. (O-17)
//! * **Rule 18a** — DICT order defines heading append/Record-Link
//!   order → already enforced by V4's effective-dict ordering (Rule 7)
//!   and V7's Rule 11; nothing extra here. (O-18)
//!
//! Note: Rules 13/14 also fire on a zero-DATA-row PROJ/TRAN, which
//! Rule 2 (V2) reports too — an intentional double-report kept for
//! python-ags4 finding-count parity (O-16). The "REQUIRED fields
//! filled" half of Rules 13/14 is Rule 10b's job (V7).

use std::collections::{BTreeMap, BTreeSet};

use crate::CheckOptions;
use crate::dict::Dictionary;
use crate::findings::{Location, Severity, Sink, add, add_at};
use crate::parse::{ParsedFile, ParsedGroup};
use laterite_ags4_reference::closeness::{MAX_SUGGESTIONS, nearest};

const RULE_13: &str = "AGS Format Rule 13";
const RULE_14: &str = "AGS Format Rule 14";
const RULE_15: &str = "AGS Format Rule 15";
pub(crate) const RULE_16: &str = "AGS Format Rule 16";
const RULE_17: &str = "AGS Format Rule 17";
const RULE_18: &str = "AGS Format Rule 18";
// Top-level FYI bucket (no "Related to Rule N" suffix) — python-ags4
// uses this for the unrecognised-TRAN_AGS hint, distinct from
// "FYI (Related to Rule 1)" / "FYI (Related to Rule 16)".
const FYI: &str = "FYI";
const RULE_16_FYI: &str = "FYI (Related to Rule 16)";
// WARNING-tier label for Rule 18 structural defects (#200). A separate label
// (NOT "AGS Format Rule 18") so the compat severity classifier — which keys off
// the rule-label substring — never miscounts it as an error, and the error-tier
// Rule 18 bucket stays byte-stable. Mirrors the "FYI (Related to Rule N)" scheme.
const RULE_18_WARN: &str = "Warning (Related to Rule 18)";
// WARNING-tier label for an unrecognised TRAN_AGS edition string (#203). laterite
// is deliberately STRICTER than python-ags4 here: an unrecognised edition means we
// fall back to a default dictionary (4.1.1) and may validate against the WRONG
// schema, which warrants a WARNING the user sees by default — not a buried FYI
// (OBSERVATIONS O-44). `compat` still mirrors python-ags4's FYI tier (see `check`).
// Same "Warning (...)" scheme as RULE_18_WARN so the compat severity classifier
// never miscounts it as an error.
const RULE_14_WARN: &str = "Warning (Related to Rule 14)";
// WARNING-tier label for a case-only ABBR code collision in a file judged
// against 4.2 or later (O-58). Same "Warning (...)" scheme as RULE_18_WARN, so
// the compat severity classifier never counts it as an error and the error-tier
// Rule 16 bucket is untouched.
const RULE_16_WARN: &str = "Warning (Related to Rule 16)";
// FYI-tier label for a DICT row that redeclares a standard group or heading
// (O-60). Its own label, NOT "AGS Format Rule 18", so the compat severity
// classifier counts it as an FYI and the error-tier Rule 18 bucket stays
// byte-stable — the RULE_16_FYI scheme. The WARNING tier of the same check
// reuses RULE_18_WARN.
const RULE_18_FYI: &str = "FYI (Related to Rule 18)";

const KNOWN_TRAN_AGS: &[&str] = &["4.0", "4.0.3", "4.0.4", "4.1", "4.1.1", "4.2"];

/// The record-link delimiter and concatenator the spec names as defaults
/// (Rules 11a, 11b and 16a; O-54). The engine never applies either while
/// judging a file. They are what the fixes write into `TRAN`, and what the
/// O-64 hint tries a value against.
pub(crate) const DEFAULT_DLIM: &str = "|";
pub(crate) const DEFAULT_RCON: &str = "+";

pub fn check(parsed: &ParsedFile, dict: &Dictionary, opts: &CheckOptions, found: &mut impl Sink) {
    single_row_group(parsed, "PROJ", RULE_13, found);
    single_row_group(parsed, "TRAN", RULE_14, found);
    rule_15(parsed, found);
    rule_16(parsed, dict, opts.include_fyi, found);
    rule_17(parsed, found);
    rule_18(parsed, found);
    // Both tiers decided in one walk, so a row is reported once at the tier
    // the flags allow (O-60).
    rule_18_redeclaration(parsed, dict, opts, found);
    if opts.include_warnings {
        rule_18_structure(parsed, found);
        // Native (warnings-on) view: an unrecognised TRAN_AGS is a WARNING — the
        // schema-fallback risk should be visible by default (O-44).
        tran_ags_unrecognised(parsed, found, RULE_14_WARN, Severity::Warning);
        if abbr_list_is_case_insensitive(dict.version()) {
            rule_16_case_collision(parsed, found, RULE_16_WARN, Severity::Warning);
        }
    }
    if opts.include_fyi {
        // FYI-only mode (i.e. `compat`, which runs include_fyi without
        // include_warnings) mirrors python-ags4: it emits the same finding at the
        // FYI tier. Guarded so a caller asking for BOTH tiers sees it once (as the
        // stricter WARNING above), never duplicated.
        if !opts.include_warnings {
            tran_ags_unrecognised(parsed, found, FYI, Severity::Fyi);
        }
        rule_16_fyi(parsed, dict, found);
        rule_16_fyi_nonstandard_abbr(parsed, dict, found);
        // Under 4.2+ with warnings on, the collision is the WARNING above
        // instead, never both. With warnings off (compat's mode) it falls back
        // to this FYI, as the TRAN_AGS finding does, so raising the 4.2 tier
        // never makes the finding vanish. The fallback keeps the #1009 wording
        // word for word, which is what compat has always reported.
        if !opts.include_warnings || !abbr_list_is_case_insensitive(dict.version()) {
            rule_16_case_collision(parsed, found, RULE_16_FYI, Severity::Fyi);
        }
    }
}

/// Whether the edition the file was judged against states that its ABBR list
/// is not case sensitive. 4.2 is the first that does (§3.3, §6.2); 4.1 and
/// 4.0.x say nothing about ABBR case. That statement is what lifts a case-only
/// collision from an importer hazard to an inconsistency the spec itself names,
/// so it decides the O-58 tier. Compared by position in `DictVersion::ALL`
/// (oldest to newest) so a later 4.2.x edition counts without an edit here.
fn abbr_list_is_case_insensitive(edition: crate::dict::DictVersion) -> bool {
    use crate::dict::DictVersion;
    let pos = |v: DictVersion| DictVersion::ALL.iter().position(|e| *e == v);
    pos(edition) >= pos(DictVersion::V4_2)
}

/// FYI emit: for each abbreviation defined in the file's ABBR group,
/// compare its `ABBR_DESC` against the bundled standard ABBR table
/// for the active edition. Emits one finding per mismatch:
/// `'HDNG: Description of abbreviation "CODE" is "X" but it should
/// be "Y" according to the standard abbreviations list.'`
/// Mirrors python-ags4 `check.fyi_16_1`.
fn rule_16_fyi(parsed: &ParsedFile, dict: &Dictionary, found: &mut impl Sink) {
    let Some(abbr) = parsed.groups.get("ABBR") else {
        return;
    };
    let (Some(hi), Some(ci), Some(di)) = (
        col(abbr, "ABBR_HDNG"),
        col(abbr, "ABBR_CODE"),
        col(abbr, "ABBR_DESC"),
    ) else {
        return; // malformed ABBR — main Rule 16 / Rule 9 report it
    };
    for row in &abbr.rows {
        let hdng = abbr.value_at(row, hi).unwrap_or("");
        let code = abbr.value_at(row, ci).unwrap_or("");
        let file_desc = abbr.value_at(row, di).unwrap_or("");
        if hdng.is_empty() || code.is_empty() {
            continue;
        }
        let Some(std_desc) = dict.abbr_desc(hdng, code) else {
            continue; // not in the standard ABBR — main Rule 16 covers
            // "abbreviation used but not defined anywhere".
        };
        // Case-insensitive comparison — python-ags4's `fyi_16_1` does
        // `str.lower().eq(...)`, so e.g. "Other Field" vs the standard
        // "Other field" is not flagged (the casing varies in real
        // dictionaries and tooling round-trips). Matching that here so
        // the FYI doesn't fire noise on legitimate variation.
        if std_desc.eq_ignore_ascii_case(file_desc) {
            continue;
        }
        add_at(
            found,
            RULE_16_FYI,
            Some(row.line),
            "ABBR",
            format!(
                "{hdng}: Description of abbreviation {code:?} is \
                 {file_desc:?} but it should be {std_desc:?} \
                 according to the standard abbreviations list."
            ),
            Location::default(),
            Severity::Fyi,
        );
    }
}

/// FYI emit: an abbreviation the file SELF-DECLARES in its ABBR group that is
/// not a recognised standard abbreviation for its heading. The file is
/// spec-legal — Rule 16 only requires a `PA` value be defined in ABBR, which it
/// is — but a non-standard or mistyped code (e.g. `"Borng"` for `"Boring"`)
/// doesn't interoperate with tooling that expects the standard picklist, so we
/// surface it as an FYI (the owner's deliberate choice over a WARNING, since the
/// file breaks no rule). Bounded to headings that HAVE a bundled standard
/// picklist; a genuinely custom / DICT-defined `PA` heading has no standard set
/// to judge against and is skipped, keeping the FYI quiet on bespoke schemas.
///
/// This is a laterite-originated check — python-ags4 has no equivalent (its
/// `fyi_16_1` only flags description drift on an *otherwise-standard* code; its
/// Warnings section is unimplemented). See OBSERVATIONS O-43. Complementary to
/// [`rule_16_fyi`]: that fires when a standard code's description differs; this
/// fires when the code itself isn't standard (the case `rule_16_fyi` skips).
fn rule_16_fyi_nonstandard_abbr(parsed: &ParsedFile, dict: &Dictionary, found: &mut impl Sink) {
    let Some(abbr) = parsed.groups.get("ABBR") else {
        return;
    };
    let (Some(hi), Some(ci)) = (col(abbr, "ABBR_HDNG"), col(abbr, "ABBR_CODE")) else {
        return; // malformed ABBR — main Rule 16 / Rule 9 report it
    };
    for row in &abbr.rows {
        let hdng = abbr.value_at(row, hi).unwrap_or("");
        let code = abbr.value_at(row, ci).unwrap_or("");
        if hdng.is_empty() || code.is_empty() {
            continue;
        }
        // Only a heading with a bundled standard picklist can have a
        // "non-standard" judgement; a custom / DICT-defined PA heading has no
        // standard set to compare against, so skip it (bounds the FYI).
        if dict.abbr_codes(hdng).is_empty() {
            continue;
        }
        // `abbr_desc` resolves Some(desc) iff the code IS in the standard
        // picklist; None means the file declared a non-standard code.
        if dict.abbr_desc(hdng, code).is_some() {
            continue;
        }
        // A non-standard code is often a standard one in the wrong case, with
        // stray separators, or mistyped, so name the nearest standard codes
        // (O-43; the closeness levels are `laterite_ags4_reference::closeness`,
        // whose first is #1009's case-insensitive lookup). Appended, never
        // reworded: a code with nothing close keeps the exact message it
        // always had. A hint only — nothing is rewritten on its strength.
        let ending = match or_list(&dict.abbr_codes_near(hdng, code)) {
            Some(m) => format!("; did you mean {m}?"),
            None => ".".to_string(),
        };
        add_at(
            found,
            RULE_16_FYI,
            Some(row.line),
            "ABBR",
            format!(
                "{hdng}: abbreviation {code:?} is declared in the ABBR group but is \
                 not a recognised standard abbreviation for {hdng}{ending}"
            ),
            Location::default(),
            Severity::Fyi,
        );
    }
}

/// `"A"`, `"A" or "B"`, `"A", "B" or "C"`; `None` for no codes.
fn or_list(codes: &[&str]) -> Option<String> {
    quoted_list(codes, "or")
}

/// [`or_list`] joined by `conj` in place of "or".
fn quoted_list(codes: &[&str], conj: &str) -> Option<String> {
    let quoted: Vec<String> = codes.iter().map(|c| format!("{c:?}")).collect();
    let (last, rest) = quoted.split_last()?;
    Some(if rest.is_empty() {
        last.clone()
    } else {
        format!("{} {conj} {last}", rest.join(", "))
    })
}

/// Two or more of the file's own ABBR rows under one `ABBR_HDNG` whose codes
/// are equal ignoring case but differ as written (`"Undisturbed"` and
/// `"UNDISTURBED"`). Rule 16 looks codes up exactly, so each row defines its
/// own spelling and no rule fires; but an importer that keys ABBR
/// case-insensitively sees a duplicate key and rejects the file. One finding
/// per heading and folded code, on the line of its first row, naming every
/// spelling in file order.
///
/// The tier is the caller's, chosen by edition in `check`: a WARNING from
/// 4.2, whose spec makes ABBR codes case-insensitive and asks for
/// consistent use, and an FYI before it, where the spec is silent and only the
/// importer risk remains. The WARNING message says which edition makes it one.
/// A 4.2 file checked with warnings off but FYIs on still gets the FYI.
///
/// Fires whatever the codes' standard status, even when every spelling is
/// standard: the standard list carries case-only pairs of its own, and the
/// importer risk is the same. Only the file's ABBR rows are compared; the
/// standard list is never checked against itself. laterite-originated, see
/// OBSERVATIONS O-58.
fn rule_16_case_collision(
    parsed: &ParsedFile,
    found: &mut impl Sink,
    label: &'static str,
    severity: Severity,
) {
    let Some(abbr) = parsed.groups.get("ABBR") else {
        return;
    };
    let (Some(hi), Some(ci)) = (col(abbr, "ABBR_HDNG"), col(abbr, "ABBR_CODE")) else {
        return; // malformed ABBR — main Rule 16 / Rule 9 report it
    };
    // Grouped by (heading, folded code), but emitted in the order each group
    // first appears so the findings follow the file.
    let mut order: Vec<(&str, String)> = Vec::new();
    let mut spellings: BTreeMap<(&str, String), (u32, Vec<&str>)> = BTreeMap::new();
    for row in &abbr.rows {
        let hdng = abbr.value_at(row, hi).unwrap_or("");
        let code = abbr.value_at(row, ci).unwrap_or("");
        if hdng.is_empty() || code.is_empty() {
            continue;
        }
        let key = (hdng, code.to_lowercase());
        let entry = spellings.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            (row.line, Vec::new())
        });
        // An exact repeat is one spelling, not a case collision.
        if !entry.1.contains(&code) {
            entry.1.push(code);
        }
    }
    for key in order {
        let (line, codes) = &spellings[&key];
        let quoted: Vec<String> = codes.iter().map(|c| format!("{c:?}")).collect();
        let Some((last, rest)) = quoted.split_last().filter(|(_, rest)| !rest.is_empty()) else {
            continue; // one spelling: nothing collides
        };
        let mut desc = format!(
            "{}: codes {} and {last} differ only by letter case; some importers \
             treat them as the same code.",
            key.0,
            rest.join(", ")
        );
        if severity == Severity::Warning {
            desc.push_str(" AGS 4.2 treats ABBR codes as case-insensitive.");
        }
        add_at(
            found,
            label,
            Some(*line),
            "ABBR",
            desc,
            Location::default(),
            severity,
        );
    }
}

/// `TRAN_AGS` value present but not a recognised AGS4 edition — laterite then falls
/// back to a default dictionary and may validate against the wrong schema. Not a
/// Rule 14 error (`TRAN_AGS` being *present* is what Rule 14 requires; *recognised*
/// isn't a rule). Emitted at the caller's chosen tier: a WARNING for the native
/// (warnings-on) view, or python-ags4's FYI tier for `compat` — see `check`.
fn tran_ags_unrecognised(
    parsed: &ParsedFile,
    found: &mut impl Sink,
    label: &'static str,
    severity: Severity,
) {
    let Some(tran) = parsed.groups.get("TRAN") else {
        return;
    };
    let Some(ci) = tran.headings.iter().position(|h| h == "TRAN_AGS") else {
        return;
    };
    let Some(v) = tran.rows.first().and_then(|r| tran.value_at(r, ci)) else {
        return;
    };
    let t = v.trim();
    if t.is_empty() || KNOWN_TRAN_AGS.contains(&t) {
        return;
    }
    add_at(
        found,
        label,
        None,
        "TRAN",
        format!(
            "TRAN_AGS is not a recognized AGS4 version: {t:?}. The \
             standard editions are 4.0.3 / 4.0.4 / 4.1 / 4.1.1 / 4.2."
        ),
        Location::default(),
        severity,
    );
}

/// Index of a heading within a group's HEADING row, by name.
fn col(g: &ParsedGroup, name: &str) -> Option<usize> {
    g.headings.iter().position(|h| h == name)
}

/// Distinct non-empty DATA values of one column.
fn column_values(g: &ParsedGroup, ci: usize) -> BTreeSet<&str> {
    g.rows
        .iter()
        .filter_map(|r| g.value_at(r, ci))
        .filter(|v| !v.is_empty())
        .collect()
}

/// Rules 13/14 — PROJ/TRAN must exist with exactly one DATA row.
fn single_row_group(parsed: &ParsedFile, code: &str, rule: &str, found: &mut impl Sink) {
    let Some(g) = parsed.groups.get(code) else {
        add(found, rule, None, code, format!("{code} group not found."));
        return;
    };
    match g.rows.len() {
        0 => add(
            found,
            rule,
            Some(g.group_line),
            code,
            format!("The {code} group must contain at least one DATA row."),
        ),
        1 => {}
        _ => {
            // First row is allowed; every subsequent one is the defect.
            for row in &g.rows[1..] {
                add(
                    found,
                    rule,
                    Some(row.line),
                    code,
                    format!("The {code} group must contain only one DATA row."),
                );
            }
        }
    }
}

/// Rule 15 — every unit used (UNIT rows + `PU`-typed DATA) must be
/// defined in the UNIT group's `UNIT_UNIT` column.
fn rule_15(parsed: &ParsedFile, found: &mut impl Sink) {
    let Some(unit_g) = parsed.groups.get("UNIT") else {
        add(found, RULE_15, None, "UNIT", "UNIT group not found.");
        return;
    };

    // First-seen location per used unit (for a helpful message).
    let mut used: BTreeMap<String, String> = BTreeMap::new();
    let note = |u: &str, loc: String, m: &mut BTreeMap<String, String>| {
        if !u.is_empty() && u != "UNIT" {
            m.entry(u.to_string()).or_insert(loc);
        }
    };

    for code in &parsed.group_order {
        let g = &parsed.groups[code];
        for u in &g.units {
            note(u, format!("the UNIT row of {code}"), &mut used);
        }
        for (ci, ty) in g.types.iter().enumerate() {
            if ty.trim() == "PU" {
                let hd = g.headings.get(ci).map_or("?", String::as_str);
                for v in column_values(g, ci) {
                    note(v, format!("column {hd} of {code}"), &mut used);
                }
            }
        }
    }

    let defined: BTreeSet<&str> = match col(unit_g, "UNIT_UNIT") {
        Some(ci) => column_values(unit_g, ci),
        None => BTreeSet::new(), // missing UNIT_UNIT → Rule 10a/4 reports it
    };

    for (unit, loc) in &used {
        if !defined.contains(unit.as_str()) {
            add(
                found,
                RULE_15,
                None,
                "UNIT",
                format!("Unit {unit:?} (first used in {loc}) is not defined in the UNIT group."),
            );
        }
    }
}

/// Rule 16's lookup, shared with the fix engine so the trim repair can only
/// ever rewrite what this rule would flag, judged by the same split and the
/// same `(ABBR_HDNG, ABBR_CODE)` pairs — two copies of either could disagree
/// about which cells are padded.
pub(crate) struct AbbrLookup<'a> {
    /// `(ABBR_HDNG, ABBR_CODE)` pairs the file defines.
    defined: BTreeSet<(&'a str, &'a str)>,
    /// `TRAN_RCON` (Rule 16a). `None` when absent or empty — then a value is
    /// never split (O-54).
    concat: Option<&'a str>,
}

impl<'a> AbbrLookup<'a> {
    /// `None` when the file has no ABBR group, or one without the two key
    /// headings — Rule 16 itself, or Rule 10a/4, reports those.
    pub(crate) fn of(parsed: &'a ParsedFile) -> Option<Self> {
        let abbr = parsed.groups.get("ABBR")?;
        let (hi, ci) = (col(abbr, "ABBR_HDNG")?, col(abbr, "ABBR_CODE")?);
        let defined = abbr
            .rows
            .iter()
            .filter_map(|r| Some((abbr.value_at(r, hi)?, abbr.value_at(r, ci)?)))
            .collect();
        let concat = parsed
            .groups
            .get("TRAN")
            .and_then(|t| col(t, "TRAN_RCON").map(|ci| (t, ci)))
            .and_then(|(t, ci)| t.rows.first().and_then(|r| t.value_at(r, ci)))
            .filter(|s| !s.is_empty());
        Some(Self { defined, concat })
    }

    /// The parts Rule 16 looks up for one value.
    pub(crate) fn parts<'v>(&self, v: &'v str) -> Vec<&'v str> {
        match self.concat {
            Some(sep) => v.split(sep).collect(),
            None => vec![v],
        }
    }

    /// The codes the file defines under `hd`, in sorted order.
    pub(crate) fn codes_under<'s>(&'s self, hd: &'s str) -> impl Iterator<Item = &'a str> + 's {
        self.defined
            .iter()
            .filter(move |(h, _)| *h == hd)
            .map(|(_, c)| *c)
    }

    /// Whether the file defines `code` under `hd`.
    pub(crate) fn declares(&self, hd: &str, code: &str) -> bool {
        self.defined.contains(&(hd, code))
    }

    /// The codes the file defines under `hd` that equal `p` once letter case
    /// is ignored, in sorted order. Empty for a part that passes as written.
    pub(crate) fn case_matches(&self, hd: &str, p: &str) -> Vec<&'a str> {
        if !self.fails(hd, p) {
            return Vec::new();
        }
        let folded = p.to_lowercase();
        self.codes_under(hd)
            .filter(|c| c.to_lowercase() == folded)
            .collect()
    }

    /// Whether `p` breaches Rule 16 under `hd`. An empty part is not an
    /// abbreviation (`"A++B"`), so it is never one.
    pub(crate) fn fails(&self, hd: &str, p: &str) -> bool {
        !p.is_empty() && !self.defined.contains(&(hd, p))
    }

    /// The defined code a failing part becomes once its surrounding whitespace
    /// is trimmed, or `None` when trimming does not rescue it. An all-whitespace
    /// part trims to nothing, and nothing is not a code, so it stays `None`:
    /// the plain Rule 16 finding is then the whole story.
    pub(crate) fn trimmed_match<'p>(&self, hd: &str, p: &'p str) -> Option<&'p str> {
        let t = p.trim();
        (self.fails(hd, p) && !t.is_empty() && self.defined.contains(&(hd, t))).then_some(t)
    }

    /// The parts `v` would split into on the default concatenator, when the
    /// file declares none and that split alone would make `v` pass under `hd`
    /// (O-64). "Would pass" is Rule 16's own test applied to each part: every
    /// part is a code ABBR defines under `hd`, or empty (`"A++B"`), which the
    /// rule never counts as an abbreviation. At least one part must be a
    /// code, so `"+"` alone is not rescued. `None` whenever the file declares
    /// a concatenator, `v` passes as it stands, or any part stays undefined.
    pub(crate) fn default_split<'v>(&self, hd: &str, v: &'v str) -> Option<Vec<&'v str>> {
        if self.concat.is_some() || !self.fails(hd, v) || !v.contains(DEFAULT_RCON) {
            return None;
        }
        let parts: Vec<&str> = v.split(DEFAULT_RCON).filter(|p| !p.is_empty()).collect();
        (!parts.is_empty() && parts.iter().all(|p| !self.fails(hd, p))).then_some(parts)
    }

    /// The repaired value for a cell whose every failing part is rescued by
    /// trimming, or `None` when the cell passes or any failing part stays
    /// undefined. Only the failing parts are trimmed: a part that passes as it
    /// stands is already the code the file defines, and trimming it could turn
    /// it into one that isn't.
    pub(crate) fn trim_repair(&self, hd: &str, v: &str) -> Option<String> {
        let parts = self.parts(v);
        let mut any_failing = false;
        let mut repaired = Vec::with_capacity(parts.len());
        for p in parts {
            if self.fails(hd, p) {
                any_failing = true;
                repaired.push(self.trimmed_match(hd, p)?);
            } else {
                repaired.push(p);
            }
        }
        any_failing.then(|| repaired.join(self.concat.unwrap_or("")))
    }
}

/// Rule 16/16a — every abbreviation in a `PA`-typed FIELD (split on the
/// `TRAN_RCON` concatenator) must be defined in ABBR for that heading.
///
/// With `include_fyi`, a value the file declares no concatenator for, and
/// which would pass split on the default one, gets a `FYI (Related to Rule
/// 16)` naming its parts (O-64). A failing part that only its surrounding
/// whitespace keeps from matching a defined code gets one saying so (O-57).
/// Any other failing part gets one naming the codes close to
/// it, when there are any (O-61): the file's own ABBR codes for that heading
/// first, then the edition's standard ones. Each is a separate finding rather
/// than more words on the error, so the error reads the same in every mode.
///
/// The one exception is a 4.2+ file whose failing part matches a declared code
/// apart from letter case (#1033). The lookup stays exact, because
/// python-ags4 rejects the variant with a Rule 16 error and a clean verdict
/// here would pass a file its importers refuse; but 4.2 says the ABBR list is
/// not case-sensitive, so the error itself says why it still fires. It is a
/// trailing sentence after the plain message, which compat's rewrite drops.
fn rule_16(parsed: &ParsedFile, dict: &Dictionary, include_fyi: bool, found: &mut impl Sink) {
    // Does the file use any PA column at all?
    let has_pa = parsed
        .group_order
        .iter()
        .any(|c| parsed.groups[c].types.iter().any(|t| t.trim() == "PA"));
    if !has_pa {
        return; // ABBR not required
    }

    if !parsed.groups.contains_key("ABBR") {
        add(found, RULE_16, None, "ABBR", "ABBR group not found.");
        return;
    }
    let Some(lookup) = AbbrLookup::of(parsed) else {
        return; // malformed ABBR — Rule 10a/4 reports it
    };
    let case_hint = abbr_list_is_case_insensitive(dict.version());
    // Only the O-64 FYI's wording reads this: an absent column and an empty
    // one both leave the file without a concatenator.
    let rcon_heading = parsed
        .groups
        .get("TRAN")
        .is_some_and(|t| col(t, "TRAN_RCON").is_some());

    for code in &parsed.group_order {
        let g = &parsed.groups[code];
        for (ci, ty) in g.types.iter().enumerate() {
            if ty.trim() != "PA" {
                continue;
            }
            let hd = g.headings.get(ci).map_or("", String::as_str);
            for v in column_values(g, ci) {
                for p in lookup.parts(v) {
                    if !lookup.fails(hd, p) {
                        continue;
                    }
                    let mut desc =
                        format!("Abbreviation {p:?} under {hd} is not defined in the ABBR group.");
                    if case_hint {
                        push_case_hint(&mut desc, &lookup.case_matches(hd, p));
                    }
                    add(found, RULE_16, None, code, desc);
                    if !include_fyi {
                        continue;
                    }
                    let desc = if let Some(named) = lookup
                        .default_split(hd, p)
                        .and_then(|parts| quoted_list(&parts, "and"))
                    {
                        format!(
                            "{p:?} under {hd} would be defined as {named} if TRAN_RCON declared \
                             the default concatenator {DEFAULT_RCON:?}; {}, so the value is \
                             checked whole.",
                            if rcon_heading {
                                "TRAN_RCON is empty"
                            } else {
                                "the file has no TRAN_RCON column"
                            }
                        )
                    } else if let Some(t) = lookup.trimmed_match(hd, p) {
                        format!(
                            "{hd}: abbreviation {p:?} is not defined in the ABBR group, \
                             but {t:?} is; they differ only by surrounding whitespace."
                        )
                    } else if let Some(m) = suggestions(&lookup, dict, hd, p) {
                        // The padding FYI above already names the fix, so this
                        // one is only for a value it does not cover.
                        format!("{p:?} under {hd} is not defined; did you mean {m}?")
                    } else {
                        continue;
                    };
                    add_at(
                        found,
                        RULE_16_FYI,
                        None,
                        code,
                        desc,
                        Location::default(),
                        Severity::Fyi,
                    );
                }
            }
        }
    }
}

/// Appends the 4.2 letter-case sentence to a Rule 16 error whose part matches
/// `declared` apart from case; a no-op when nothing matches. The finding stays
/// an error: this explains it, it does not excuse it (#1033). compat's
/// `_RULE_16_RE` recognises the sentence by its opening words, so a reworded
/// opening must change that regex too.
fn push_case_hint(desc: &mut String, declared: &[&str]) {
    use std::fmt::Write as _;
    let quoted: Vec<String> = declared.iter().map(|c| format!("{c:?}")).collect();
    let Some((last, rest)) = quoted.split_last() else {
        return;
    };
    let named = if rest.is_empty() {
        last.clone()
    } else {
        format!("{} or {last}", rest.join(", "))
    };
    write!(
        desc,
        " Apart from letter case it matches the declared code {named}: AGS 4.2 \
         reads the ABBR list without regard to case, but python-ags4 still \
         rejects this spelling. fix and merge can rewrite it with recode, or \
         with on_code_case where the standard list settles the spelling."
    )
    .expect("String write");
}

/// The codes close to an undefined part `p` under `hd`, as the "did you mean"
/// list of the O-61 FYI: the file's own ABBR codes for the heading first, then
/// the edition's standard ones it does not declare, at most
/// [`MAX_SUGGESTIONS`] in all, each saying where it comes from. `None` when
/// nothing is close. Suggestions only — `fix` never acts on them.
#[inline(never)]
fn suggestions(lookup: &AbbrLookup, dict: &Dictionary, hd: &str, p: &str) -> Option<String> {
    let own: Vec<&str> = lookup.codes_under(hd).collect();
    let mut named: Vec<String> = Vec::new();
    for c in nearest(p, &own) {
        named.push(format!("{c:?} (declared in ABBR)"));
    }
    for c in dict.abbr_codes_near(hd, p) {
        if named.len() < MAX_SUGGESTIONS && !lookup.declares(hd, c) {
            named.push(format!("{c:?} (standard abbreviation)"));
        }
    }
    let (last, rest) = named.split_last()?;
    Some(if rest.is_empty() {
        last.clone()
    } else {
        format!("{} or {last}", rest.join(", "))
    })
}

/// Rule 17 — every TYPE code used in any group's TYPE row must be
/// defined in the TYPE group's `TYPE_TYPE` column.
fn rule_17(parsed: &ParsedFile, found: &mut impl Sink) {
    let Some(type_g) = parsed.groups.get("TYPE") else {
        add(found, RULE_17, None, "TYPE", "TYPE group not found.");
        return;
    };

    let defined: BTreeSet<&str> = match col(type_g, "TYPE_TYPE") {
        Some(ci) => column_values(type_g, ci),
        None => BTreeSet::new(),
    };

    let mut used: BTreeSet<&str> = BTreeSet::new();
    for code in &parsed.group_order {
        for t in &parsed.groups[code].types {
            let t = t.trim();
            // Skip "" (not a data type) and the "TYPE" descriptor — a
            // deliberate refinement; python-ags4 only excludes "TYPE"
            // (O-19), but an empty cell is never a real data type. The blank
            // cell is its own error, raised by structure.rs (O-65).
            if !t.is_empty() && t != "TYPE" {
                used.insert(t);
            }
        }
    }

    for t in &used {
        if !defined.contains(t) {
            add(
                found,
                RULE_17,
                None,
                "TYPE",
                format!("Data type {t:?} is not defined in the TYPE group."),
            );
        }
    }
}

/// Rule 18 — a non-standard heading with no DICT group to define it.
/// Follow-on to Rule 9 (V4): `dictionary::check` runs first in
/// `run_all`, so the presence of a Rule 9 finding *is* "the file uses
/// a non-standard heading" (python-ags4 wires this the same way, by
/// inspecting `rule_9`'s output).
fn rule_18(parsed: &ParsedFile, found: &mut impl Sink) {
    let non_standard = found.fired("AGS Format Rule 9");
    if non_standard && !parsed.groups.contains_key("DICT") {
        add(
            found,
            RULE_18,
            None,
            "DICT",
            "DICT group not found, but the file uses non-standard headings \
             (see Rule 9) that must be defined in a DICT group."
                .to_string(),
        );
    }
}

/// WARNING emit (#200, O-44): structural defects in the file's OWN DICT group.
/// The engine only *consumes* DICT to extend the effective dictionary (Rules
/// 7/9) — a malformed DICT silently degrades every downstream check, so the
/// clearest defects are surfaced as opt-in WARNINGs. Bounded first cut: a
/// missing required DICT column (`DICT_TYPE` / `DICT_GRP` / `DICT_HDNG`), a row
/// with a blank `DICT_GRP`, and a `HEADING`-type row with a blank `DICT_HDNG`.
/// Softer "REQUIRED where HEADING/GROUP" cells (`DICT_STAT` / `DICT_UNIT` /
/// `DICT_PGRP`) are deliberately deferred to avoid false positives.
///
/// WARNING, not Error: python-ags4 does NO DICT structural validation, so an
/// error here would break the parity baseline; opt-in (`include_warnings`)
/// leaves the default verdict and the compat path untouched. The label is
/// [`RULE_18_WARN`] (not `"AGS Format Rule 18"`) so the compat severity
/// classifier never miscounts it as an error. Clean-room — laterite-originated.
fn rule_18_structure(parsed: &ParsedFile, found: &mut impl Sink) {
    let Some(dictg) = parsed.groups.get("DICT") else {
        return; // a missing DICT is the error-tier `rule_18`'s job, not this.
    };
    let idx = |n: &str| dictg.headings.iter().position(|h| h == n);
    let (ti, gi, hi) = (idx("DICT_TYPE"), idx("DICT_GRP"), idx("DICT_HDNG"));

    // (1) Missing required columns — without these the DICT can't be interpreted.
    let head_line = dictg.heading_line.unwrap_or(dictg.group_line);
    for (name, present) in [
        ("DICT_TYPE", ti.is_some()),
        ("DICT_GRP", gi.is_some()),
        ("DICT_HDNG", hi.is_some()),
    ] {
        if !present {
            add_at(
                found,
                RULE_18_WARN,
                Some(head_line),
                "DICT",
                format!(
                    "DICT group is missing the required {name} column; its \
                     non-standard definitions can't be validated."
                ),
                Location::default(),
                Severity::Warning,
            );
        }
    }
    // Need DICT_GRP to attribute rows; the missing-column warning already fired.
    let Some(gi) = gi else { return };

    // (2) Per-row defects.
    for row in &dictg.rows {
        let grp = dictg.value_at(row, gi).unwrap_or("");
        if grp.is_empty() {
            add_at(
                found,
                RULE_18_WARN,
                Some(row.line),
                "DICT",
                "DICT row has a blank DICT_GRP — every DICT definition must name \
                 the group it belongs to."
                    .to_string(),
                Location::default(),
                Severity::Warning,
            );
            continue;
        }
        // A HEADING-type row must name the heading it defines (a GROUP-type row
        // legitimately has a blank DICT_HDNG, so branch on DICT_TYPE first).
        let dtype = ti.and_then(|ti| dictg.value_at(row, ti)).unwrap_or("");
        let hdng = hi.and_then(|hi| dictg.value_at(row, hi)).unwrap_or("");
        if dtype.eq_ignore_ascii_case("HEADING") && hdng.is_empty() {
            add_at(
                found,
                RULE_18_WARN,
                Some(row.line),
                "DICT",
                format!("DICT row defines a HEADING for group {grp:?} but DICT_HDNG is blank."),
                Location::default(),
                Severity::Warning,
            );
        }
    }
}

/// A DICT row that redeclares a group or heading the resolved edition's
/// standard dictionary already defines (O-60, #1011).
///
/// The effective dictionary reads the standard entry first, so such a row
/// changes nothing laterite checks, and no rule forbids it. It still misleads
/// whoever reads DICT literally: several exporters write a row for every
/// heading they emit, and after a merge the union restates the dictionary
/// dozens of times, some rows with a status, type or unit the standard does
/// not give. So each such row is named, one finding per row:
///
/// * a WARNING when the row would make a literal reader get row identity
///   wrong — it drops KEY from a heading the standard keys, or gives a
///   standard group a different `DICT_PGRP`. The #321 test, and the split the
///   `--dict` overlay already makes (`emit_override_findings`);
/// * an FYI otherwise, listing each field that differs from the standard.
///
/// With warnings off but FYIs on (compat's mode) a WARNING row falls back to
/// the FYI, as the O-58 and `TRAN_AGS` findings do, so raising the tier never
/// makes a finding vanish. Judged against the BUNDLED edition, not `dict`,
/// for the reason `declared_type_fyi` gives: a heading only an overlay or the
/// file's DICT defines has no standard definition to restate. A field is
/// compared only when its DICT column exists; a row with a blank `DICT_GRP`
/// or `DICT_HDNG` is `rule_18_structure`'s, not this.
fn rule_18_redeclaration(
    parsed: &ParsedFile,
    dict: &Dictionary,
    opts: &CheckOptions,
    found: &mut impl Sink,
) {
    if !opts.include_warnings && !opts.include_fyi {
        return; // nothing this emits is error-tier
    }
    let Some(dictg) = parsed.groups.get("DICT") else {
        return;
    };
    let Some(gi) = col(dictg, "DICT_GRP") else {
        return; // rule_18_structure reports the missing column
    };
    let [ti, hi, si, yi, ui, pi, di] = [
        "DICT_TYPE",
        "DICT_HDNG",
        "DICT_STAT",
        "DICT_DTYP",
        "DICT_UNIT",
        "DICT_PGRP",
        "DICT_DESC",
    ]
    .map(|name| col(dictg, name));
    let edition = dict.version();
    let standard = Dictionary::bundled(edition);

    for row in &dictg.rows {
        // `None` when the column is absent: the row says nothing about that
        // field, so there is nothing to compare.
        let get = |i: Option<usize>| i.map(|i| dictg.value_at(row, i).unwrap_or("").trim());
        let grp = get(Some(gi)).unwrap_or("");
        if grp.is_empty() {
            continue;
        }
        let is_group_row = get(ti).is_some_and(|t| t.eq_ignore_ascii_case("GROUP"));
        let mut diffs: Vec<String> = Vec::new();
        // A description differing only by case is the same text, as Rule 16's
        // description FYI already reads it; codes and units are compared exactly.
        let mut differ = |field: &str, theirs: Option<&str>, std: &str| {
            if let Some(v) = theirs {
                let same = if field == "DICT_DESC" {
                    v.eq_ignore_ascii_case(std.trim())
                } else {
                    v == std.trim()
                };
                if !same {
                    diffs.push(format!("{field} {v:?} vs standard {:?}", std.trim()));
                }
            }
        };
        let (subject, warning) = if is_group_row {
            let Some(sg) = standard.group(grp) else {
                continue; // a user-defined group: exactly what DICT is for
            };
            // The file side's conventional "-" means parentless, as the
            // effective dictionary reads it.
            let parent = get(pi).map(|p| if p == "-" { "" } else { p });
            let reparented = parent.is_some_and(|p| p != sg.parent);
            differ("DICT_PGRP", parent, sg.parent);
            differ("DICT_DESC", get(di), sg.desc);
            (
                format!("group {grp}, a standard group"),
                reparented.then_some(
                    "it gives the group a different parent, so a reader that takes DICT \
                     literally gets the group hierarchy wrong",
                ),
            )
        } else {
            let hdng = get(hi).unwrap_or("");
            if hdng.is_empty() {
                continue;
            }
            let Some(sh) = standard.heading(grp, hdng) else {
                continue; // a user-defined heading
            };
            let stat = get(si);
            let drops_key =
                stat.is_some_and(|s| status_has(sh.status, "KEY") && !status_has(s, "KEY"));
            if stat.is_some_and(|s| !same_status(s, sh.status)) {
                differ("DICT_STAT", stat, sh.status);
            }
            differ("DICT_DTYP", get(yi), sh.ags_type);
            differ("DICT_UNIT", get(ui), sh.unit);
            differ("DICT_DESC", get(di), sh.desc);
            (
                format!("{grp}.{hdng}, a standard heading"),
                drops_key.then_some(
                    "it drops KEY, so a reader that takes DICT literally gets the row key \
                     wrong",
                ),
            )
        };
        let listed = if diffs.is_empty() {
            String::new()
        } else {
            format!(" ({})", diffs.join(", "))
        };
        let base = format!("DICT declares {subject} in {}{listed}", edition.as_str());
        let (label, severity, desc) = match warning {
            Some(why) if opts.include_warnings => (
                RULE_18_WARN,
                Severity::Warning,
                format!("{base}; {why}. The standard definition applies."),
            ),
            _ if opts.include_fyi => (
                RULE_18_FYI,
                Severity::Fyi,
                format!("{base}; the standard definition applies."),
            ),
            _ => continue,
        };
        add_at(
            found,
            label,
            Some(row.line),
            "DICT",
            desc,
            Location::default(),
            severity,
        );
    }
}

/// `DICT_STAT` membership, case-insensitive, so `KEY+REQUIRED` and `key`
/// both hold KEY — the reading the effective dictionary gives a file status.
pub(crate) fn status_has(status: &str, want: &str) -> bool {
    status.to_ascii_uppercase().contains(want)
}

/// Two statuses say the same thing when they name the same KEY / REQUIRED /
/// OTHER parts, whatever the case, spacing or order of the `+` parts.
fn same_status(a: &str, b: &str) -> bool {
    let parts = |s: &str| -> BTreeSet<String> {
        s.split('+')
            .map(|p| p.trim().to_ascii_uppercase())
            .filter(|p| !p.is_empty())
            .collect()
    };
    parts(a) == parts(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::DictVersion;
    use crate::findings::Findings;
    use crate::parse::parse_str;

    fn run(src: &str) -> Findings {
        let pf = parse_str(src).expect("fixture parses");
        let mut f = Findings::new();
        check(
            &pf,
            &Dictionary::bundled(DictVersion::V4_1),
            &CheckOptions::default(),
            &mut f,
        );
        f
    }

    /// FYI-enabled runner — the FYI emitters (`rule_16_fyi`, and the
    /// `tran_ags_unrecognised` FYI tier when warnings are off) only run under
    /// `include_fyi`.
    fn run_fyi(src: &str) -> Findings {
        let pf = parse_str(src).expect("fixture parses");
        let mut f = Findings::new();
        check(
            &pf,
            &Dictionary::bundled(DictVersion::V4_2),
            &CheckOptions {
                include_fyi: true,
                ..Default::default()
            },
            &mut f,
        );
        f
    }

    /// WARNING-enabled runner — `rule_18_structure` only runs under
    /// `include_warnings`.
    fn run_warn(src: &str) -> Findings {
        let pf = parse_str(src).expect("fixture parses");
        let mut f = Findings::new();
        check(
            &pf,
            &Dictionary::bundled(DictVersion::V4_2),
            &CheckOptions {
                include_warnings: true,
                ..Default::default()
            },
            &mut f,
        );
        f
    }

    // A PROJ + DICT scaffold; `dict_rows` is the DICT group's HEADING + DATA
    // body (so each test supplies just the DICT shape under test).
    fn dict_fixture(dict_block: &str) -> String {
        format!(
            "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
             \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\
             \"GROUP\",\"DICT\"\r\n{dict_block}"
        )
    }

    #[test]
    fn rule_18_structure_flags_blank_dict_hdng_on_heading_row() {
        // A HEADING-type row that names no heading.
        let src = dict_fixture(
            "\"HEADING\",\"DICT_TYPE\",\"DICT_GRP\",\"DICT_HDNG\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"HEADING\",\"LOCA\",\"\"\r\n",
        );
        let w = run_warn(&src)
            .get(RULE_18_WARN)
            .cloned()
            .expect("a Rule 18 warning");
        assert!(
            w.iter().any(|x| x.desc.contains("DICT_HDNG is blank")),
            "{w:?}"
        );
    }

    #[test]
    fn rule_18_structure_flags_blank_dict_grp() {
        let src = dict_fixture(
            "\"HEADING\",\"DICT_TYPE\",\"DICT_GRP\",\"DICT_HDNG\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"HEADING\",\"\",\"LOCA_XX\"\r\n",
        );
        let w = run_warn(&src)
            .get(RULE_18_WARN)
            .cloned()
            .expect("a Rule 18 warning");
        assert!(w.iter().any(|x| x.desc.contains("blank DICT_GRP")), "{w:?}");
    }

    #[test]
    fn rule_18_structure_flags_missing_required_column() {
        // No DICT_TYPE column at all.
        let src = dict_fixture(
            "\"HEADING\",\"DICT_GRP\",\"DICT_HDNG\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n\
             \"DATA\",\"LOCA\",\"LOCA_XX\"\r\n",
        );
        let w = run_warn(&src)
            .get(RULE_18_WARN)
            .cloned()
            .expect("a Rule 18 warning");
        assert!(
            w.iter()
                .any(|x| x.desc.contains("missing the required DICT_TYPE")),
            "{w:?}"
        );
    }

    #[test]
    fn rule_18_structure_silent_for_group_row_blank_hdng() {
        // A GROUP-type row legitimately carries a blank DICT_HDNG — must NOT warn.
        let src = dict_fixture(
            "\"HEADING\",\"DICT_TYPE\",\"DICT_GRP\",\"DICT_HDNG\",\"DICT_PGRP\"\r\n\
             \"UNIT\",\"\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"GROUP\",\"LOCX\",\"\",\"PROJ\"\r\n",
        );
        let f = run_warn(&src);
        assert!(
            f.get(RULE_18_WARN)
                .is_none_or(|w| !w.iter().any(|x| x.desc.contains("DICT_HDNG is blank"))),
            "a GROUP row must not be flagged for a blank DICT_HDNG: {:?}",
            f.get(RULE_18_WARN)
        );
    }

    #[test]
    fn rule_18_structure_off_by_default() {
        let src = dict_fixture(
            "\"HEADING\",\"DICT_TYPE\",\"DICT_GRP\",\"DICT_HDNG\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"HEADING\",\"LOCA\",\"\"\r\n",
        );
        assert!(!run(&src).contains_key(RULE_18_WARN));
    }

    #[test]
    fn rule_18_structure_clean_dict_no_warning() {
        // A well-formed DICT (one HEADING row, one GROUP row) → no warning.
        let src = dict_fixture(
            "\"HEADING\",\"DICT_TYPE\",\"DICT_GRP\",\"DICT_HDNG\",\"DICT_PGRP\"\r\n\
             \"UNIT\",\"\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"GROUP\",\"LOCX\",\"\",\"PROJ\"\r\n\
             \"DATA\",\"HEADING\",\"LOCX\",\"LOCX_ID\",\"\"\r\n",
        );
        assert!(!run_warn(&src).contains_key(RULE_18_WARN));
    }

    #[test]
    fn rule_13_14_flag_missing_proj_and_tran() {
        // A lone LOCA group — no PROJ, no TRAN.
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"BH1\"\r\n";
        let f = run(src);
        assert!(f.get(RULE_13).is_some_and(|v| v[0].group == "PROJ"));
        assert!(f.get(RULE_14).is_some_and(|v| v[0].group == "TRAN"));
    }

    #[test]
    fn rule_13_flags_extra_proj_data_rows() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\
                   \"DATA\",\"P1\"\r\n\"DATA\",\"P2\"\r\n";
        let f = run(src);
        let r13 = f.get(RULE_13).expect("Rule 13");
        // Only the *second* DATA row (line 6) is the defect.
        assert!(r13.iter().any(|x| x.line == Some(6)), "{r13:?}");
        assert!(!r13.iter().any(|x| x.line == Some(5)), "{r13:?}");
    }

    #[test]
    fn rule_15_flags_undefined_unit() {
        // LOCA_FDEP declared in 'm', but UNIT group only defines 'mm'.
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\"\r\n\
                   \"UNIT\",\"\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\"\r\n\
                   \"DATA\",\"BH1\",\"1.00\"\r\n\r\n\
                   \"GROUP\",\"UNIT\"\r\n\"HEADING\",\"UNIT_UNIT\",\"UNIT_DESC\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n\
                   \"DATA\",\"mm\",\"millimetres\"\r\n";
        let f = run(src);
        let r15 = f.get(RULE_15).expect("Rule 15");
        assert!(r15.iter().any(|x| x.desc.contains("\"m\"")), "{r15:?}");
    }

    #[test]
    fn rule_16_flags_undefined_abbreviation_and_missing_abbr() {
        // PA column with value "XX" and no ABBR group.
        let no_abbr = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_TYPE\"\r\n\
                       \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
                       \"DATA\",\"BH1\",\"XX\"\r\n";
        assert!(
            run(no_abbr)
                .get(RULE_16)
                .is_some_and(|v| v[0].group == "ABBR")
        );

        // ABBR present but doesn't define "XX" for LOCA_TYPE.
        let bad = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_TYPE\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
                   \"DATA\",\"BH1\",\"XX\"\r\n\r\n\
                   \"GROUP\",\"ABBR\"\r\n\
                   \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
                   \"DATA\",\"LOCA_TYPE\",\"TP\",\"Trial pit\"\r\n";
        let f = run(bad);
        let r16 = f.get(RULE_16).expect("Rule 16");
        assert!(r16.iter().any(|x| x.desc.contains("\"XX\"")), "{r16:?}");
    }

    // A PROJ + ABBR scaffold; `{hdng}`/`{code}` is the one ABBR declaration
    // under test. (Other rules fire too — the tests only inspect RULE_16_FYI.)
    fn abbr_fixture(hdng: &str, code: &str) -> String {
        format!(
            "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
             \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\
             \"GROUP\",\"ABBR\"\r\n\
             \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",{hdng:?},{code:?},\"Self-declared\"\r\n"
        )
    }

    #[test]
    fn rule_16_fyi_flags_declared_nonstandard_abbr() {
        // SAMP_TYPE has a bundled standard picklist; "ZZ" is not in it but is
        // self-declared in ABBR (so the error Rule 16 stays silent) → one FYI.
        let f = run_fyi(&abbr_fixture("SAMP_TYPE", "ZZ"));
        let fyi = f
            .get(RULE_16_FYI)
            .expect("an FYI (Related to Rule 16) bucket");
        assert!(
            fyi.iter().any(|x| {
                x.desc.contains("\"ZZ\"") && x.desc.contains("not a recognised standard")
            }),
            "{fyi:?}"
        );
        // It is an FYI, never an error Rule 16 (the code IS in the file's ABBR).
        assert!(!run_fyi(&abbr_fixture("SAMP_TYPE", "ZZ")).contains_key(RULE_16));
    }

    #[test]
    fn rule_16_fyi_silent_for_standard_abbr() {
        // "U" IS a standard SAMP_TYPE code → no non-standard FYI fires.
        let f = run_fyi(&abbr_fixture("SAMP_TYPE", "U"));
        let no_nonstd = f.get(RULE_16_FYI).is_none_or(|v| {
            !v.iter()
                .any(|x| x.desc.contains("not a recognised standard"))
        });
        assert!(no_nonstd, "U is standard — must not be flagged");
    }

    #[test]
    fn rule_16_fyi_nonstandard_off_without_include_fyi() {
        // Default opts (include_fyi = false) → the FYI never fires.
        let f = run(&abbr_fixture("SAMP_TYPE", "ZZ"));
        assert!(!f.contains_key(RULE_16_FYI));
    }

    /// `abbr_fixture` with one ABBR row per `(heading, code)`.
    fn abbr_rows_fixture(rows: &[(&str, &str)]) -> String {
        use std::fmt::Write as _;
        let mut s = abbr_fixture(rows[0].0, rows[0].1);
        for (h, c) in &rows[1..] {
            write!(s, "\"DATA\",{h:?},{c:?},\"Self-declared\"\r\n").expect("String write");
        }
        s
    }

    /// The Rule 16 FYIs for `src` under 4.1.1, the edition whose standard
    /// carries the `PTST_TYPE` "CONSTANT HEAD" / "Constant Head" pair. The
    /// description-drift FYI is left out: the fixture's placeholder
    /// description trips it on every standard code, and it is not under test.
    fn rule_16_fyis(src: &str) -> Vec<String> {
        let pf = parse_str(src).expect("fixture parses");
        let mut f = Findings::new();
        check(
            &pf,
            &Dictionary::bundled(DictVersion::V4_1_1),
            &CheckOptions {
                include_fyi: true,
                ..Default::default()
            },
            &mut f,
        );
        f.get(RULE_16_FYI)
            .map(|v| {
                v.iter()
                    .map(|x| x.desc.clone())
                    .filter(|d| !d.contains("Description of abbreviation"))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn nonstandard_fyi(hdng: &str, code: &str, ending: &str) -> String {
        format!(
            "{hdng}: abbreviation {code:?} is declared in the ABBR group but is \
             not a recognised standard abbreviation for {hdng}{ending}"
        )
    }

    #[test]
    fn rule_16_fyi_nonstandard_names_the_standard_case_variant() {
        assert_eq!(
            rule_16_fyis(&abbr_fixture("TRIG_COND", "Undisturbed")),
            vec![nonstandard_fyi(
                "TRIG_COND",
                "Undisturbed",
                "; did you mean \"UNDISTURBED\"?"
            )]
        );
    }

    #[test]
    fn rule_16_fyi_nonstandard_lists_every_standard_case_variant() {
        assert_eq!(
            rule_16_fyis(&abbr_fixture("PTST_TYPE", "constant head")),
            vec![nonstandard_fyi(
                "PTST_TYPE",
                "constant head",
                "; did you mean \"CONSTANT HEAD\" or \"Constant Head\"?"
            )]
        );
    }

    #[test]
    fn rule_16_fyi_nonstandard_without_a_case_variant_is_unchanged() {
        assert_eq!(
            rule_16_fyis(&abbr_fixture("SAMP_TYPE", "ZZ")),
            vec![nonstandard_fyi("SAMP_TYPE", "ZZ", ".")]
        );
    }

    #[test]
    fn or_list_joins_with_commas_and_a_final_or() {
        assert_eq!(or_list(&[]), None);
        assert_eq!(or_list(&["A"]).as_deref(), Some("\"A\""));
        assert_eq!(
            or_list(&["A", "B", "C"]).as_deref(),
            Some("\"A\", \"B\" or \"C\"")
        );
    }

    #[test]
    fn rule_16_fyi_case_collision_names_every_spelling() {
        let fyis = rule_16_fyis(&abbr_rows_fixture(&[
            ("TRIG_COND", "Undisturbed"),
            ("TRIG_COND", "UNDISTURBED"),
        ]));
        assert!(
            fyis.contains(
                &"TRIG_COND: codes \"Undisturbed\" and \"UNDISTURBED\" differ only by \
                  letter case; some importers treat them as the same code."
                    .to_string()
            ),
            "{fyis:?}"
        );
        // The non-standard spelling still gets its O-43 FYI, with the hint.
        assert!(fyis.contains(&nonstandard_fyi(
            "TRIG_COND",
            "Undisturbed",
            "; did you mean \"UNDISTURBED\"?"
        )));
        assert_eq!(fyis.len(), 2, "{fyis:?}");
    }

    #[test]
    fn rule_16_fyi_case_collision_fires_when_both_spellings_are_standard() {
        assert_eq!(
            rule_16_fyis(&abbr_rows_fixture(&[
                ("PTST_TYPE", "CONSTANT HEAD"),
                ("PTST_TYPE", "Constant Head"),
            ])),
            vec![
                "PTST_TYPE: codes \"CONSTANT HEAD\" and \"Constant Head\" differ only \
                 by letter case; some importers treat them as the same code."
                    .to_string()
            ]
        );
    }

    #[test]
    fn rule_16_fyi_case_collision_scope() {
        // Three spellings → one finding listing all three; an exact repeat is
        // one spelling; the same code under another heading does not collide.
        assert_eq!(
            rule_16_fyis(&abbr_rows_fixture(&[
                ("XXXX_TYPE", "ab"),
                ("XXXX_TYPE", "AB"),
                ("XXXX_TYPE", "ab"),
                ("XXXX_TYPE", "Ab"),
                ("YYYY_TYPE", "AB"),
                ("YYYY_TYPE", "cd"),
                ("YYYY_TYPE", "cd"),
            ])),
            vec![
                "XXXX_TYPE: codes \"ab\", \"AB\" and \"Ab\" differ only by letter case; \
                 some importers treat them as the same code."
                    .to_string()
            ]
        );
        // FYI-only: off by default.
        let off = run(&abbr_rows_fixture(&[
            ("TRIG_COND", "Undisturbed"),
            ("TRIG_COND", "UNDISTURBED"),
        ]));
        assert!(!off.contains_key(RULE_16_FYI));
    }

    /// Every finding the case-collision check could own, as `(label, desc)`,
    /// for the `TRIG_COND` "Undisturbed" / "UNDISTURBED" pair judged against
    /// `edition` with the given tiers on.
    fn case_collisions(edition: DictVersion, warnings: bool, fyi: bool) -> Vec<(String, String)> {
        let pf = parse_str(&abbr_rows_fixture(&[
            ("TRIG_COND", "Undisturbed"),
            ("TRIG_COND", "UNDISTURBED"),
        ]))
        .expect("fixture parses");
        let mut f = Findings::new();
        check(
            &pf,
            &Dictionary::bundled(edition),
            &CheckOptions {
                include_warnings: warnings,
                include_fyi: fyi,
                ..Default::default()
            },
            &mut f,
        );
        f.iter()
            .flat_map(|(label, v)| v.iter().map(move |x| (label.clone(), x.desc.clone())))
            .filter(|(_, d)| d.contains("differ only by letter case"))
            .collect()
    }

    #[test]
    fn rule_16_case_collision_is_a_warning_under_4_2() {
        let warning = vec![(
            RULE_16_WARN.to_string(),
            "TRIG_COND: codes \"Undisturbed\" and \"UNDISTURBED\" differ only by \
             letter case; some importers treat them as the same code. AGS 4.2 \
             treats ABBR codes as case-insensitive."
                .to_string(),
        )];
        // Warning, with or without FYIs, and never the FYI beside it.
        assert_eq!(case_collisions(DictVersion::V4_2, true, false), warning);
        assert_eq!(case_collisions(DictVersion::V4_2, true, true), warning);
        // Warnings off, FYIs on (compat's mode): exactly the #1009 FYI, so
        // raising the tier never makes the finding vanish.
        assert_eq!(
            case_collisions(DictVersion::V4_2, false, true),
            vec![(
                RULE_16_FYI.to_string(),
                "TRIG_COND: codes \"Undisturbed\" and \"UNDISTURBED\" differ only by \
                 letter case; some importers treat them as the same code."
                    .to_string(),
            )]
        );
        assert!(case_collisions(DictVersion::V4_2, false, false).is_empty());
    }

    #[test]
    fn rule_16_case_collision_stays_an_fyi_before_4_2() {
        let fyi = vec![(
            RULE_16_FYI.to_string(),
            "TRIG_COND: codes \"Undisturbed\" and \"UNDISTURBED\" differ only by \
             letter case; some importers treat them as the same code."
                .to_string(),
        )];
        for edition in [
            DictVersion::V4_0_3,
            DictVersion::V4_0_4,
            DictVersion::V4_1,
            DictVersion::V4_1_1,
        ] {
            assert_eq!(case_collisions(edition, true, true), fyi, "{edition:?}");
            assert_eq!(case_collisions(edition, false, true), fyi, "{edition:?}");
            assert!(
                case_collisions(edition, true, false).is_empty(),
                "{edition:?}"
            );
        }
    }

    #[test]
    fn abbr_list_is_case_insensitive_from_4_2() {
        // Exhaustive over the bundled editions, so a new one is classified by
        // its position rather than missed.
        for &v in DictVersion::ALL {
            assert_eq!(
                abbr_list_is_case_insensitive(v),
                v.as_str() >= "4.2",
                "{v:?}"
            );
        }
    }

    #[test]
    fn rule_16_fyi_skips_heading_without_standard_picklist() {
        // A heading with no bundled standard picklist can't be judged
        // non-standard — bespoke / DICT-defined PA headings stay quiet.
        let f = run_fyi(&abbr_fixture("XXXX_TYPE", "ZZ"));
        let none = f
            .get(RULE_16_FYI)
            .is_none_or(|v| !v.iter().any(|x| x.desc.contains("XXXX_TYPE")));
        assert!(none, "a picklist-less heading must not be flagged");
    }

    #[test]
    fn rule_17_flags_undefined_type_and_missing_type_group() {
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\"\r\n\
                   \"UNIT\",\"\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\"\r\n\
                   \"DATA\",\"BH1\",\"1.00\"\r\n";
        // No TYPE group at all.
        let f = run(src);
        assert!(
            f.get(RULE_17)
                .is_some_and(|v| v[0].desc.contains("not found"))
        );
    }

    #[test]
    fn rule_18_follows_rule_9() {
        // Simulate Rule 9 having fired, no DICT group.
        let pf = parse_str(
            "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\"\r\n\
             \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"BH1\"\r\n",
        )
        .unwrap();
        let mut f = Findings::new();
        add(
            &mut f,
            "AGS Format Rule 9",
            Some(2),
            "LOCA",
            "X not in dict.",
        );
        check(
            &pf,
            &Dictionary::bundled(DictVersion::V4_1),
            &CheckOptions::default(),
            &mut f,
        );
        assert!(
            f.contains_key(RULE_18),
            "Rule 18 should follow Rule 9: {f:?}"
        );
    }

    #[test]
    fn rule_18_silent_without_rule_9() {
        let pf = parse_str(
            "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\"\r\n\
             \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"BH1\"\r\n",
        )
        .unwrap();
        let mut f = Findings::new();
        check(
            &pf,
            &Dictionary::bundled(DictVersion::V4_1),
            &CheckOptions::default(),
            &mut f,
        );
        assert!(!f.contains_key(RULE_18), "no Rule 9 → no Rule 18: {f:?}");
    }

    #[test]
    fn rule_13_flags_zero_data_row_proj() {
        // PROJ present with HEADING/UNIT/TYPE but no DATA row → the
        // `0 => …"at least one DATA row"` arm of single_row_group.
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n";
        let f = run(src);
        let r13 = f.get(RULE_13).expect("Rule 13");
        assert!(
            r13.iter().any(|x| x.desc.contains("at least one DATA row")),
            "{r13:?}"
        );
    }

    /// A single-row group with EXACTLY one DATA row is correct — the `1 => {}`
    /// arm of `single_row_group` must not flag it.
    #[test]
    fn single_row_group_accepts_exactly_one_row() {
        let src = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n";
        assert!(!run(src).contains_key(RULE_13), "one row is valid");
    }

    /// Rule 17: a data type USED by a group but absent from the TYPE group is
    /// flagged; the "TYPE" descriptor and empty type cells are never data types.
    #[test]
    fn rule_17_flags_a_used_type_absent_from_the_type_group() {
        let src = "\"GROUP\",\"TYPE\"\r\n\"HEADING\",\"TYPE_TYPE\",\"TYPE_DESC\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n\
                   \"DATA\",\"ID\",\"id\"\r\n\"DATA\",\"X\",\"text\"\r\n\r\n\
                   \"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\",\"LOCA_REM\"\r\n\
                   \"UNIT\",\"\",\"m\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"\"\r\n\
                   \"DATA\",\"BH1\",\"1.00\",\"note\"\r\n";
        let f = run(src);
        let r17 = f.get(RULE_17).expect("rule 17");
        assert!(r17.iter().any(|x| x.desc.contains("2DP")), "{r17:?}"); // undefined
        assert!(
            !r17.iter()
                .any(|x| x.desc.contains("\"TYPE\"") || x.desc.contains("Data type \"\"")),
            "the TYPE descriptor / empty cells are not data types: {r17:?}"
        );
    }

    /// An ABBR row with a picklist heading but an EMPTY code is skipped, not
    /// flagged as non-standard (the empty-field guard).
    #[test]
    fn empty_abbr_code_produces_no_fyi() {
        let f = run_fyi(&abbr_fixture("SAMP_TYPE", ""));
        assert!(
            !f.contains_key(RULE_16_FYI),
            "empty code must not fire an FYI: {f:?}"
        );
    }

    #[test]
    fn rule_15_flags_unit_used_in_pu_typed_column() {
        // A `PU`-typed DATA cell carries a unit *value* ("kPa") that must
        // be defined in UNIT — the PU branch of rule_15 (distinct from
        // the UNIT-row source). UNIT defines only "mm".
        let src = "\"GROUP\",\"LOCA\"\r\n\
                   \"HEADING\",\"LOCA_ID\",\"LOCA_UNIT\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PU\"\r\n\
                   \"DATA\",\"BH1\",\"kPa\"\r\n\r\n\
                   \"GROUP\",\"UNIT\"\r\n\"HEADING\",\"UNIT_UNIT\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"mm\"\r\n";
        let f = run(src);
        let r15 = f.get(RULE_15).expect("Rule 15");
        assert!(
            r15.iter()
                .any(|x| x.desc.contains("\"kPa\"") && x.desc.contains("column LOCA_UNIT")),
            "PU-typed unit value must be checked: {r15:?}"
        );
    }

    #[test]
    fn rule_16_splits_on_tran_rcon_concatenator() {
        // A PA cell "TP+CP" with TRAN_RCON "+" splits into TP, CP; CP is
        // undefined in ABBR → the concat-split branch (rule 16a).
        let src = "\"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_RCON\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"+\"\r\n\r\n\
                   \"GROUP\",\"SAMP\"\r\n\"HEADING\",\"SAMP_ID\",\"SAMP_TYPE\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
                   \"DATA\",\"S1\",\"TP+CP\"\r\n\r\n\
                   \"GROUP\",\"ABBR\"\r\n\
                   \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
                   \"DATA\",\"SAMP_TYPE\",\"TP\",\"Trial pit\"\r\n";
        let f = run(src);
        let r16 = f.get(RULE_16).expect("Rule 16");
        // TP is defined, CP is not → only CP flagged (proves the split).
        assert!(
            r16.iter().any(|x| x.desc.contains("\"CP\"")),
            "undefined split-part CP must flag: {r16:?}"
        );
        assert!(
            !r16.iter().any(|x| x.desc.contains("\"TP\"")),
            "defined split-part TP must not flag: {r16:?}"
        );
    }

    /// A `SAMP_TYPE` `PA` cell holding `value`, with ABBR defining `B` and `D`
    /// under `SAMP_TYPE`, and a `TRAN_RCON` of `rcon` when given (absent otherwise).
    fn padded_fixture(rcon: Option<&str>, value: &str) -> String {
        let tran = rcon.map_or(String::new(), |r| {
            format!(
                "\"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_RCON\"\r\n\
                 \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",{r:?}\r\n\r\n"
            )
        });
        format!(
            "{tran}\"GROUP\",\"SAMP\"\r\n\"HEADING\",\"SAMP_ID\",\"SAMP_TYPE\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
             \"DATA\",\"S1\",{value:?}\r\n\r\n\
             \"GROUP\",\"ABBR\"\r\n\
             \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"SAMP_TYPE\",\"B\",\"Bulk\"\r\n\
             \"DATA\",\"SAMP_TYPE\",\"D\",\"Disturbed\"\r\n"
        )
    }

    /// The padding FYIs only — the bucket is shared with O-43's and the
    /// description-drift FYI, which these fixtures may also raise.
    fn padding_fyis(f: &Findings) -> Vec<String> {
        f.get(RULE_16_FYI)
            .map(|v| {
                v.iter()
                    .filter(|x| x.desc.contains("surrounding whitespace"))
                    .map(|x| x.desc.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn rule_16_fyi_names_the_trimmed_code_for_a_padded_value() {
        let f = run_fyi(&padded_fixture(None, " D"));
        let r16: Vec<&str> = f[RULE_16].iter().map(|x| x.desc.as_str()).collect();
        assert_eq!(
            r16,
            vec!["Abbreviation \" D\" under SAMP_TYPE is not defined in the ABBR group."],
            "the error must stay word-for-word: compat's regex is anchored on it"
        );
        let fyi = padding_fyis(&f);
        assert_eq!(fyi.len(), 1, "{fyi:?}");
        assert!(
            fyi[0].contains("SAMP_TYPE") && fyi[0].contains("\" D\"") && fyi[0].contains("\"D\""),
            "the FYI names the heading, the padded value and the defined code: {fyi:?}"
        );
        assert!(
            f[RULE_16_FYI].iter().all(|x| x.severity == Severity::Fyi),
            "an FYI never changes validity"
        );
    }

    #[test]
    fn rule_16_padding_fyi_off_without_include_fyi() {
        let quiet = run(&padded_fixture(None, " D"));
        assert!(padding_fyis(&quiet).is_empty());
        // And the error bucket is the same whether or not FYIs are asked for.
        let loud = run_fyi(&padded_fixture(None, " D"));
        let descs =
            |f: &Findings| -> Vec<String> { f[RULE_16].iter().map(|x| x.desc.clone()).collect() };
        assert_eq!(descs(&quiet), descs(&loud));
    }

    #[test]
    fn rule_16_padding_fyi_per_concatenated_part() {
        let fyi = padding_fyis(&run_fyi(&padded_fixture(Some("+"), "B + D")));
        assert_eq!(fyi.len(), 2, "one per padded part: {fyi:?}");
        assert!(
            fyi.iter()
                .any(|d| d.contains("\"B \"") && d.contains("\"B\""))
        );
        assert!(
            fyi.iter()
                .any(|d| d.contains("\" D\"") && d.contains("\"D\""))
        );
    }

    #[test]
    fn rule_16_padding_fyi_silent_when_trimming_does_not_rescue() {
        // Trimmed but still undefined: the plain error is the whole story.
        let f = run_fyi(&padded_fixture(None, " X"));
        assert!(f.contains_key(RULE_16));
        assert!(padding_fyis(&f).is_empty());
        // All-whitespace trims to nothing, and nothing is not a code.
        let f = run_fyi(&padded_fixture(Some("+"), "B+ "));
        assert!(f.contains_key(RULE_16));
        assert!(padding_fyis(&f).is_empty());
    }

    #[test]
    fn rule_16_padding_fyi_trims_the_whole_value_without_tran_rcon() {
        // No TRAN_RCON → no split (O-54): " D" trims whole to a defined code,
        // "B + D" trims whole to "B + D", which nothing defines.
        assert_eq!(
            padding_fyis(&run_fyi(&padded_fixture(None, " D "))).len(),
            1
        );
        assert!(padding_fyis(&run_fyi(&padded_fixture(None, "B + D"))).is_empty());
    }

    /// A `TRIG_COND` `PA` cell holding `value`, with ABBR declaring each of
    /// `declared` under `TRIG_COND`.
    fn trig_cond_fixture(declared: &[&str], value: &str) -> String {
        use std::fmt::Write as _;
        let mut s = format!(
            "\"GROUP\",\"TRIG\"\r\n\"HEADING\",\"SPEC_REF\",\"TRIG_COND\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"PA\"\r\n\
             \"DATA\",\"1\",{value:?}\r\n\r\n\
             \"GROUP\",\"ABBR\"\r\n\
             \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n"
        );
        for c in declared {
            write!(s, "\"DATA\",\"TRIG_COND\",{c:?},\"d\"\r\n").expect("String write");
        }
        s
    }

    /// The O-61 suggestion FYIs only.
    fn suggestion_fyis(f: &Findings) -> Vec<String> {
        f.get(RULE_16_FYI)
            .map(|v| {
                v.iter()
                    .filter(|x| {
                        x.desc.contains("did you mean") && x.desc.contains("is not defined")
                    })
                    .map(|x| x.desc.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn rule_16_fyi_suggests_a_declared_code_for_an_undefined_value() {
        let f = run_fyi(&trig_cond_fixture(&["UNDISTURBED"], "UNDISTRUBED"));
        let r16: Vec<&str> = f[RULE_16].iter().map(|x| x.desc.as_str()).collect();
        assert_eq!(
            r16,
            vec!["Abbreviation \"UNDISTRUBED\" under TRIG_COND is not defined in the ABBR group."],
            "the error must stay word-for-word: compat's regex is anchored on it"
        );
        assert_eq!(
            suggestion_fyis(&f),
            vec![
                "\"UNDISTRUBED\" under TRIG_COND is not defined; did you mean \
                 \"UNDISTURBED\" (declared in ABBR)?"
            ]
        );
        assert!(f[RULE_16_FYI].iter().all(|x| x.severity == Severity::Fyi));
    }

    #[test]
    fn rule_16_fyi_suggests_declared_codes_before_standard_ones() {
        // Declared: a level-2 match. Standard and undeclared: a level-3 one,
        // which would rank first on closeness alone if it were not standard.
        let f = run_fyi(&trig_cond_fixture(&["UN-DISTURBED"], "UNDISTRUBED"));
        assert_eq!(
            suggestion_fyis(&f),
            vec![
                "\"UNDISTRUBED\" under TRIG_COND is not defined; did you mean \
                 \"UN-DISTURBED\" (declared in ABBR) or \"UNDISTURBED\" (standard \
                 abbreviation)?"
            ]
        );
    }

    #[test]
    fn rule_16_fyi_no_suggestion_when_padding_covers_it_or_nothing_is_close() {
        // #1012's padding FYI already names the fix for " D".
        let f = run_fyi(&padded_fixture(None, " D"));
        assert_eq!(padding_fyis(&f).len(), 1);
        assert!(suggestion_fyis(&f).is_empty(), "{:?}", f[RULE_16_FYI]);
        // One-letter codes are never suggested for each other.
        assert!(suggestion_fyis(&run_fyi(&padded_fixture(None, "U"))).is_empty());
        // And none without FYIs asked for.
        assert!(
            suggestion_fyis(&run(&trig_cond_fixture(&["UNDISTURBED"], "UNDISTRUBED"))).is_empty()
        );
    }

    /// The Rule 16 errors, as `(line, group, desc, severity)`, for a `LOCA_TYPE`
    /// cell holding `value` with ABBR declaring each of `declared`, judged
    /// against `edition` with every tier on.
    fn loca_type_errors(
        edition: DictVersion,
        declared: &[&str],
        value: &str,
    ) -> Vec<(Option<u32>, String, String, Severity)> {
        use std::fmt::Write as _;
        let mut s = format!(
            "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_TYPE\"\r\n\
             \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
             \"DATA\",\"BH1\",{value:?}\r\n\r\n\
             \"GROUP\",\"ABBR\"\r\n\
             \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n"
        );
        for c in declared {
            write!(s, "\"DATA\",\"LOCA_TYPE\",{c:?},\"d\"\r\n").expect("String write");
        }
        let pf = parse_str(&s).expect("fixture parses");
        let mut f = Findings::new();
        check(
            &pf,
            &Dictionary::bundled(edition),
            &CheckOptions {
                include_warnings: true,
                include_fyi: true,
                ..Default::default()
            },
            &mut f,
        );
        f.get(RULE_16)
            .map(|v| {
                v.iter()
                    .map(|x| (x.line, x.group.clone(), x.desc.clone(), x.severity))
                    .collect()
            })
            .unwrap_or_default()
    }

    const CP_PLAIN: &str = "Abbreviation \"cp\" under LOCA_TYPE is not defined in the ABBR group.";

    #[test]
    fn rule_16_case_only_mismatch_under_4_2_names_the_declared_code() {
        let errs = loca_type_errors(DictVersion::V4_2, &["CP"], "cp");
        assert_eq!(errs.len(), 1, "still exactly one Rule 16 error: {errs:?}");
        let (line, group, desc, severity) = &errs[0];
        // The structural tuple is the plain finding's, untouched.
        assert_eq!(
            (*line, group.as_str(), *severity),
            (None, "LOCA", Severity::Error)
        );
        assert!(
            desc.starts_with(CP_PLAIN),
            "the plain message leads, so compat can still read it: {desc}"
        );
        for needle in ["\"CP\"", "4.2", "python-ags4", "on_code_case", "recode"] {
            assert!(desc.contains(needle), "missing {needle:?}: {desc}");
        }
    }

    #[test]
    fn rule_16_case_hint_names_every_declared_spelling() {
        let errs = loca_type_errors(DictVersion::V4_2, &["CP", "Cp"], "cp");
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(
            errs[0].2.contains("\"CP\"") && errs[0].2.contains("\"Cp\""),
            "{errs:?}"
        );
    }

    #[test]
    fn rule_16_case_hint_absent_for_an_unrelated_code_under_4_2() {
        let errs = loca_type_errors(DictVersion::V4_2, &["CP"], "zz");
        let descs: Vec<&str> = errs.iter().map(|e| e.2.as_str()).collect();
        assert_eq!(
            descs,
            vec!["Abbreviation \"zz\" under LOCA_TYPE is not defined in the ABBR group."]
        );
    }

    #[test]
    fn rule_16_case_hint_absent_before_4_2() {
        // 4.0.x and 4.1 say nothing about ABBR case, so the message is the
        // plain one there.
        for edition in [DictVersion::V4_0_4, DictVersion::V4_1] {
            let errs = loca_type_errors(edition, &["CP"], "cp");
            let descs: Vec<&str> = errs.iter().map(|e| e.2.as_str()).collect();
            assert_eq!(descs, vec![CP_PLAIN], "{edition:?}");
        }
    }

    #[test]
    fn rule_16_fyi_nonstandard_hint_reaches_separators_and_typos() {
        for code in ["Un-disturbed", "UNDISTRUBED"] {
            assert_eq!(
                rule_16_fyis(&abbr_fixture("TRIG_COND", code)),
                vec![nonstandard_fyi(
                    "TRIG_COND",
                    code,
                    "; did you mean \"UNDISTURBED\"?"
                )]
            );
        }
    }

    #[test]
    fn trim_repair_only_when_every_failing_part_is_rescued() {
        let src = padded_fixture(Some("+"), "B");
        let pf = parse_str(&src).expect("fixture parses");
        let l = AbbrLookup::of(&pf).expect("ABBR present");
        assert_eq!(l.trim_repair("SAMP_TYPE", " D").as_deref(), Some("D"));
        assert_eq!(l.trim_repair("SAMP_TYPE", "B + D").as_deref(), Some("B+D"));
        // One rescuable part and one undefined one: the cell stays whole.
        assert_eq!(l.trim_repair("SAMP_TYPE", " D+ X"), None);
        // A cell that passes is never rewritten.
        assert_eq!(l.trim_repair("SAMP_TYPE", "B+D"), None);
        // The heading matters: D is defined under SAMP_TYPE only.
        assert_eq!(l.trim_repair("LOCA_TYPE", " D"), None);
    }

    #[test]
    fn rule_16_silent_when_no_pa_column() {
        // No PA-typed column anywhere → ABBR not required, rule_16 early
        // return (the `!has_pa` guard).
        let src = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"BH1\"\r\n";
        assert!(!run(src).contains_key(RULE_16));
    }

    #[test]
    fn tran_ags_unrecognised_is_warning_natively_and_fyi_in_compat() {
        // TRAN_AGS = "9.9" — present (so Rule 14 is satisfied) but not a known
        // edition. Native (warnings-on) view → a WARNING (RULE_14_WARN, visible by
        // default); FYI-only view (compat, mirroring python-ags4) → the top-level
        // FYI; errors-only default → silent on both (#203 / O-44).
        let src = "\"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_AGS\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"9.9\"\r\n";
        let w = run_warn(src);
        let warn = w.get(RULE_14_WARN).expect("Rule 14 WARNING");
        assert!(
            warn.iter()
                .any(|x| x.group == "TRAN" && x.desc.contains("9.9")),
            "{warn:?}"
        );
        // The warnings view must NOT also emit the FYI (seen once, as the warning).
        assert!(!w.contains_key(FYI), "{w:?}");
        // FYI-only (compat) → python-ags4's FYI tier, NOT the warning.
        let f = run_fyi(src);
        let fyi = f.get(FYI).expect("top-level FYI");
        assert!(
            fyi.iter()
                .any(|x| x.group == "TRAN" && x.desc.contains("9.9")),
            "{fyi:?}"
        );
        assert!(!f.contains_key(RULE_14_WARN), "{f:?}");
        // Errors-only default → silent on both tiers.
        let d = run(src);
        assert!(!d.contains_key(FYI) && !d.contains_key(RULE_14_WARN));
    }

    #[test]
    fn tran_ags_recognised_edition_is_silent_on_every_tier() {
        // A recognised edition string ("4.2") is NOT flagged on any tier — the
        // `KNOWN_TRAN_AGS.contains` early return.
        let src = "\"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_AGS\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"4.2\"\r\n";
        assert!(!run_fyi(src).contains_key(FYI));
        assert!(!run_warn(src).contains_key(RULE_14_WARN));
    }

    #[test]
    fn rule_16_fyi_flags_nonstandard_abbr_description() {
        // ABBR defines ARTW_TYPE/DRY with a description that differs from
        // the bundled-4.2 standard ("Dry test") → rule_16_fyi emits one
        // mismatch finding. A PA column is present so the main Rule 16
        // path also runs; ARTW_TYPE/DRY *is* defined so main Rule 16 is
        // silent on it, leaving the FYI as the only signal.
        let src = "\"GROUP\",\"FROM\"\r\n\"HEADING\",\"FROM_ID\",\"ARTW_TYPE\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
                   \"DATA\",\"X1\",\"DRY\"\r\n\r\n\
                   \"GROUP\",\"ABBR\"\r\n\
                   \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
                   \"DATA\",\"ARTW_TYPE\",\"DRY\",\"Totally wrong wording\"\r\n";
        let f = run_fyi(src);
        let fyi = f.get(RULE_16_FYI).expect("Rule 16 FYI");
        assert!(
            fyi.iter()
                .any(|x| x.group == "ABBR" && x.desc.contains("DRY")),
            "{fyi:?}"
        );
    }

    #[test]
    fn rule_16_fyi_silent_when_description_matches_case_insensitively() {
        // Same (HDNG, CODE) but description equal to the standard up to
        // case → the `eq_ignore_ascii_case` continue; no FYI.
        let src = "\"GROUP\",\"FROM\"\r\n\"HEADING\",\"FROM_ID\",\"ARTW_TYPE\"\r\n\
                   \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\
                   \"DATA\",\"X1\",\"DRY\"\r\n\r\n\
                   \"GROUP\",\"ABBR\"\r\n\
                   \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
                   \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
                   \"DATA\",\"ARTW_TYPE\",\"DRY\",\"DRY TEST\"\r\n";
        assert!(!run_fyi(src).contains_key(RULE_16_FYI));
    }

    /// A DICT group of full-width rows: (TYPE, GRP, HDNG, STAT, DTYP, DESC,
    /// UNIT, PGRP), behind the PROJ scaffold.
    fn redeclaring(rows: &[[&str; 8]]) -> String {
        let mut block = String::from(
            "\"HEADING\",\"DICT_TYPE\",\"DICT_GRP\",\"DICT_HDNG\",\"DICT_STAT\",\
             \"DICT_DTYP\",\"DICT_DESC\",\"DICT_UNIT\",\"DICT_PGRP\"\r\n\
             \"UNIT\",\"\",\"\",\"\",\"\",\"\",\"\",\"\",\"\"\r\n\
             \"TYPE\",\"PA\",\"X\",\"X\",\"PA\",\"PA\",\"X\",\"PU\",\"X\"\r\n",
        );
        for r in rows {
            let cells: Vec<String> = r.iter().map(|c| format!("\"{c}\"")).collect();
            block.push_str("\"DATA\",");
            block.push_str(&cells.join(","));
            block.push_str("\r\n");
        }
        dict_fixture(&block)
    }

    /// The redeclaration findings, `(label, desc)`, for one edition and tier
    /// pair.
    fn redeclared(src: &str, edition: DictVersion, warn: bool, fyi: bool) -> Vec<(String, String)> {
        let pf = parse_str(src).expect("fixture parses");
        let mut f = Findings::new();
        check(
            &pf,
            &Dictionary::bundled(edition),
            &CheckOptions {
                include_warnings: warn,
                include_fyi: fyi,
                ..Default::default()
            },
            &mut f,
        );
        [RULE_18_FYI, RULE_18_WARN]
            .iter()
            .flat_map(|label| {
                f.get(*label)
                    .into_iter()
                    .flatten()
                    .filter(|x| x.desc.starts_with("DICT declares"))
                    .map(|x| ((*label).to_string(), x.desc.clone()))
            })
            .collect()
    }

    #[test]
    fn rule_18_redeclared_standard_heading_is_an_fyi_listing_each_difference() {
        let src = redeclaring(&[[
            "HEADING",
            "LNMC",
            "LNMC_MC",
            "OTHER",
            "2DP",
            "Water/moisture content",
            "kg",
            "",
        ]]);
        assert_eq!(
            redeclared(&src, DictVersion::V4_1_1, true, true),
            vec![(
                RULE_18_FYI.to_string(),
                "DICT declares LNMC.LNMC_MC, a standard heading in 4.1.1 (DICT_DTYP \"2DP\" \
                 vs standard \"X\", DICT_UNIT \"kg\" vs standard \"%\"); the standard \
                 definition applies."
                    .to_string()
            )]
        );
        // FYI-tier only: warnings alone never show it.
        assert!(redeclared(&src, DictVersion::V4_1_1, true, false).is_empty());
    }

    #[test]
    fn rule_18_redeclaration_agreeing_with_the_standard_is_still_named() {
        // Case and `+` order in DICT_STAT, and case in DICT_DESC, are not
        // differences; the row still restates the dictionary.
        let src = redeclaring(&[[
            "HEADING",
            "SAMP",
            "SAMP_ID",
            "key",
            "ID",
            "SAMPLE UNIQUE IDENTIFIER",
            "",
            "",
        ]]);
        let got = redeclared(&src, DictVersion::V4_1_1, true, true);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, RULE_18_FYI);
        assert_eq!(
            got[0].1,
            "DICT declares SAMP.SAMP_ID, a standard heading in 4.1.1; the standard \
             definition applies."
        );
    }

    #[test]
    fn rule_18_dropping_a_standard_key_is_a_warning_and_not_an_fyi() {
        let src = redeclaring(&[[
            "HEADING",
            "SAMP",
            "SAMP_TOP",
            "OTHER",
            "2DP",
            "Depth to TOP of sample",
            "m",
            "",
        ]]);
        let both = redeclared(&src, DictVersion::V4_1_1, true, true);
        assert_eq!(both.len(), 1, "one finding per row: {both:?}");
        assert_eq!(both[0].0, RULE_18_WARN);
        assert!(
            both[0]
                .1
                .contains("DICT_STAT \"OTHER\" vs standard \"KEY\"")
                && both[0].1.contains("drops KEY")
                && both[0].1.ends_with("The standard definition applies."),
            "{both:?}"
        );
        // Warnings alone still show it; FYIs alone (compat's mode) fall back
        // to the FYI rather than losing it; neither tier shows nothing.
        assert_eq!(redeclared(&src, DictVersion::V4_1_1, true, false), both);
        let fyi_only = redeclared(&src, DictVersion::V4_1_1, false, true);
        assert_eq!(fyi_only.len(), 1);
        assert_eq!(fyi_only[0].0, RULE_18_FYI);
        assert!(!fyi_only[0].1.contains("drops KEY"), "{fyi_only:?}");
        assert!(redeclared(&src, DictVersion::V4_1_1, false, false).is_empty());
    }

    #[test]
    fn rule_18_reparenting_a_standard_group_is_a_warning() {
        let src = redeclaring(&[
            [
                "GROUP",
                "SAMP",
                "",
                "",
                "",
                "Sample Information",
                "",
                "PROJ",
            ],
            // "-" is the conventional parentless spelling, so PROJ is not
            // re-parented — but it is still a redeclaration.
            ["GROUP", "PROJ", "", "", "", "Project Information", "", "-"],
        ]);
        let got = redeclared(&src, DictVersion::V4_1_1, true, true);
        assert_eq!(got.len(), 2, "{got:?}");
        let samp = got.iter().find(|(_, d)| d.contains("group SAMP")).unwrap();
        assert_eq!(samp.0, RULE_18_WARN);
        assert!(
            samp.1.contains("DICT_PGRP \"PROJ\" vs standard \"LOCA\"")
                && samp.1.contains("different parent"),
            "{samp:?}"
        );
        let proj = got.iter().find(|(_, d)| d.contains("group PROJ")).unwrap();
        assert_eq!(proj.0, RULE_18_FYI);
        assert_eq!(
            proj.1,
            "DICT declares group PROJ, a standard group in 4.1.1; the standard definition \
             applies."
        );
    }

    #[test]
    fn rule_18_user_defined_rows_are_never_named() {
        let src = redeclaring(&[
            ["GROUP", "ZZZZ", "", "", "", "User group", "", "PROJ"],
            ["HEADING", "ZZZZ", "ZZZZ_ID", "KEY", "ID", "Ident", "", ""],
            // A user heading on a standard group.
            [
                "HEADING",
                "LNMC",
                "LNMC_XTRA",
                "OTHER",
                "X",
                "Extra",
                "",
                "",
            ],
        ]);
        assert!(redeclared(&src, DictVersion::V4_1_1, true, true).is_empty());
    }

    #[test]
    fn rule_18_redeclaration_is_judged_against_the_resolved_edition() {
        // LNMC_DEV is standard from 4.1; under 4.0.4 the same row declares a
        // user-defined heading.
        let src = redeclaring(&[[
            "HEADING",
            "LNMC",
            "LNMC_DEV",
            "OTHER",
            "X",
            "Deviation from the specified procedure",
            "",
            "",
        ]]);
        let v41 = redeclared(&src, DictVersion::V4_1, true, true);
        assert_eq!(v41.len(), 1, "{v41:?}");
        assert!(v41[0].1.contains("standard heading in 4.1"), "{v41:?}");
        assert!(redeclared(&src, DictVersion::V4_0_4, true, true).is_empty());
    }

    #[test]
    fn same_status_ignores_case_spacing_and_part_order() {
        assert!(same_status("KEY+REQUIRED", "required + key"));
        assert!(!same_status("KEY", "KEY+REQUIRED"));
        assert!(!same_status("", "OTHER"));
    }

    /// The O-64 FYIs only: the bucket is shared with the other Rule 16 FYIs.
    fn concatenator_fyis(f: &Findings) -> Vec<String> {
        f.get(RULE_16_FYI)
            .map(|v| {
                v.iter()
                    .filter(|x| x.desc.contains("default concatenator"))
                    .map(|x| x.desc.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// [`padded_fixture`] whose `TRAN` declares `TRAN_ISNO` and no
    /// `TRAN_RCON` column: the state the hint exists for.
    fn no_rcon_column(value: &str) -> String {
        let tran = "\"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_ISNO\"\r\n\
                    \"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"1\"\r\n\r\n";
        format!("{tran}{}", padded_fixture(None, value))
    }

    #[test]
    fn rule_16_fyi_names_the_parts_a_default_split_would_define() {
        let f = run_fyi(&no_rcon_column("B+D"));
        let r16: Vec<&str> = f[RULE_16].iter().map(|x| x.desc.as_str()).collect();
        assert_eq!(
            r16,
            vec!["Abbreviation \"B+D\" under SAMP_TYPE is not defined in the ABBR group."],
            "the verdict and its wording stay as they are (O-54, O-57)"
        );
        assert_eq!(
            concatenator_fyis(&f),
            vec![
                "\"B+D\" under SAMP_TYPE would be defined as \"B\" and \"D\" if TRAN_RCON \
                 declared the default concatenator \"+\"; the file has no TRAN_RCON column, \
                 so the value is checked whole."
            ]
        );
    }

    #[test]
    fn rule_16_concatenator_fyi_says_when_tran_rcon_is_empty() {
        let f = run_fyi(&padded_fixture(Some(""), "B+D+B"));
        assert_eq!(
            concatenator_fyis(&f),
            vec![
                "\"B+D+B\" under SAMP_TYPE would be defined as \"B\", \"D\" and \"B\" if \
                 TRAN_RCON declared the default concatenator \"+\"; TRAN_RCON is empty, so the \
                 value is checked whole."
            ]
        );
    }

    #[test]
    fn rule_16_concatenator_fyi_fires_without_a_tran_group() {
        // Rule 14 reports the missing group; the hint still explains Rule 16.
        let f = run_fyi(&padded_fixture(None, "B+D"));
        assert_eq!(concatenator_fyis(&f).len(), 1, "{f:?}");
    }

    #[test]
    fn rule_16_concatenator_fyi_stays_quiet_unless_every_part_is_defined() {
        // A part ABBR lacks, a value with no "+", and a value that is all
        // concatenator: none would pass split on "+".
        for v in ["B+X", "BD", "+", " B+D"] {
            let f = run_fyi(&no_rcon_column(v));
            assert!(concatenator_fyis(&f).is_empty(), "{v:?}: {f:?}");
        }
        // An empty part is no abbreviation to Rule 16, as with a declared one.
        assert_eq!(
            concatenator_fyis(&run_fyi(&no_rcon_column("B++D"))).len(),
            1
        );
    }

    #[test]
    fn rule_16_concatenator_fyi_stays_quiet_when_a_concatenator_is_declared() {
        // TRAN_RCON "/" is declared: "B+D" is one undefined code, and the
        // default is not the file's to have.
        let f = run_fyi(&padded_fixture(Some("/"), "B+D"));
        assert!(f.contains_key(RULE_16));
        assert!(concatenator_fyis(&f).is_empty(), "{f:?}");
        assert!(!run_fyi(&padded_fixture(Some("+"), "B+D")).contains_key(RULE_16));
    }

    #[test]
    fn rule_16_concatenator_fyi_is_off_without_include_fyi() {
        let f = run(&no_rcon_column("B+D"));
        assert!(f.contains_key(RULE_16));
        assert!(!f.contains_key(RULE_16_FYI), "{f:?}");
    }
}
