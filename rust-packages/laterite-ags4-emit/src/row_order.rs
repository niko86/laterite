//! The order a group's DATA rows are written in (#1008).
//!
//! AGS4 requires no row order, so this is about the reader, not validity:
//! a merge writes rows in arrival order, which interleaves the locations and
//! samples of several deliveries, and a person reading or diffing the file
//! has to re-sort it. The engine already knows each group's KEY headings and
//! their declared TYPEs, which is everything a correct sort needs and what a
//! caller would otherwise have to rebuild.
//!
//! The comparator is written here rather than borrowed from a crate because
//! its rules are AGS rules: which TYPEs compare as numbers, that a numeric
//! value compares exactly (never through `f64`, whose rounding can tie two
//! distinct values), and where a blank or unparsable key goes. The first two
//! live in `laterite-ags4-types`, so diff shares them without depending on
//! this crate (#1331).

use std::cmp::Ordering;

use laterite_ags4_types::ExactDecimal as Decimal;

use laterite_ags4_reference::keychain::key_heading_names_in;
use laterite_ags4_reference::union::registry;
use laterite_ags4_validator::dict::Dictionary;
use laterite_ags4_validator::effective_dict::{DictRow, FileDict};

/// The order each group's DATA rows are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowOrder {
    /// The order the rows were given in (for a merge, first-seen order across
    /// the inputs). The default: the output is byte-identical to a build that
    /// never heard of this option, because some producers rely on their own.
    #[default]
    Input,
    /// Sorted ascending by the group's KEY headings — inherited parent keys
    /// first, then its own, in dictionary order (the row identity merge and
    /// diff already use). A key declared `nDP`, `nSF`, `nSCI` or `U` on the
    /// group's TYPE line compares by exact decimal value; any other compares
    /// in natural order (`BH2` before `BH10`). Blank keys sort last, the sort
    /// is stable, and the metadata groups (TRAN, TYPE, UNIT, ABBR, DICT) and
    /// groups without KEY headings are left in input order.
    Key,
}

impl RowOrder {
    /// The wire name — the exact token every surface accepts and reports.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            RowOrder::Input => "input",
            RowOrder::Key => "key",
        }
    }

    /// Every accepted token, default first — the one list the CLI's value
    /// enum, the `.pyi` `Literal` and the TS unions derive from or are pinned
    /// to, as [`crate::DictRows::ALL`] is for `dict_rows`.
    pub const ALL: [RowOrder; 2] = [RowOrder::Input, RowOrder::Key];
}

impl std::str::FromStr for RowOrder {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        RowOrder::ALL
            .into_iter()
            .find(|m| m.as_str() == s.trim().to_ascii_lowercase())
            .ok_or_else(|| {
                let allowed: Vec<&str> = RowOrder::ALL.iter().map(|m| m.as_str()).collect();
                format!(
                    "unknown row_order {s:?}; expected one of {}",
                    allowed.join(", ")
                )
            })
    }
}

/// Groups whose rows are catalogues or records of the file itself rather than
/// data: their order carries no reading benefit, and DICT's order is the Rule
/// 18a order Rule 7 appends user headings by, so moving it could add a finding.
const UNSORTED: [&str; 5] = ["TRAN", "TYPE", "UNIT", "ABBR", "DICT"];

/// The DICT rows known so far, kept owned so the effective dictionary of a
/// group the standard registry does not know can be read when that group
/// arrives — for its keys here, and for its UNIT/TYPE fill in the emit stream
/// (#1205); a standard group reads them only for a heading its standard
/// definition lacks. The one-call doors hold every group, so they read the
/// DICT ahead ([`DictSeen::looked_ahead`]) — merge writes its groups
/// alphabetically, which puts DICT after any user group coded before it. A
/// session door sees no group in advance, so there only a DICT pushed BEFORE
/// such a group can key it or fill it.
#[derive(Default)]
pub(crate) struct DictSeen {
    rows: Vec<[String; 8]>,
    /// Set once a door has recorded every DICT up front, so the DICT's own
    /// push does not record its rows a second time.
    pub(crate) looked_ahead: bool,
}

impl DictSeen {
    pub(crate) fn record(&mut self, headings: &[String], rows: &[Vec<String>]) {
        let col = |name: &str| headings.iter().position(|h| h == name);
        let cols = [
            col("DICT_TYPE"),
            col("DICT_GRP"),
            col("DICT_HDNG"),
            col("DICT_STAT"),
            col("DICT_DTYP"),
            col("DICT_UNIT"),
            col("DICT_PGRP"),
            col("DICT_DESC"),
        ];
        for row in rows {
            self.rows.push(cols.map(|c| {
                c.and_then(|i| row.get(i))
                    .map_or_else(String::new, |v| v.trim().to_string())
            }));
        }
    }

    pub(crate) fn file_dict(&self) -> FileDict {
        FileDict::from_rows(self.rows.iter().map(|r| DictRow {
            dict_type: &r[0],
            group: &r[1],
            heading: &r[2],
            status: &r[3],
            ags_type: &r[4],
            unit: &r[5],
            parent: &r[6],
            desc: &r[7],
        }))
    }
}

/// The names of `code`'s KEY headings, parent keys first: the dictionary's
/// (`key_heading_names_in` — the registry's for a standard group, a custom
/// dictionary's where it has a say; a file's DICT never re-keys either, as
/// with row identity), otherwise the file's own declarations with its
/// declared parent's first.
fn key_names(code: &str, seen: &DictSeen, dict: &Dictionary) -> Vec<String> {
    let reg = registry();
    let known = |group: &str| reg.get(group).is_some() || dict.group(group).is_some();
    if known(code) {
        return key_heading_names_in(dict, code);
    }
    if seen.rows.is_empty() {
        return Vec::new();
    }
    let fd = seen.file_dict();
    let declared = |group: &str| -> Vec<String> {
        if known(group) {
            key_heading_names_in(dict, group)
        } else {
            fd.key_headings(group).map(|h| h.heading.clone()).collect()
        }
    };
    let mut names: Vec<String> = fd
        .parent(code)
        .filter(|p| !p.is_empty() && *p != "-" && *p != code)
        .map(&declared)
        .unwrap_or_default();
    for own in declared(code) {
        if !names.contains(&own) {
            names.push(own);
        }
    }
    names
}

/// Sort `rows` in place by the group's KEY headings under [`RowOrder::Key`].
/// `types` is the group's TYPE line as it will be written. A group whose rows
/// are not all as wide as its HEADING row is left alone: its cells cannot be
/// matched to their headings, and a reorder would only guess.
pub(crate) fn sort_by_keys(
    code: &str,
    headings: &[String],
    types: &[String],
    rows: &mut Vec<Vec<String>>,
    seen: &DictSeen,
    dict: &Dictionary,
) {
    if rows.len() < 2 || UNSORTED.contains(&code) {
        return;
    }
    let width = headings.len();
    if rows.iter().any(|r| r.len() != width) {
        return;
    }
    let keys: Vec<(usize, bool)> = key_names(code, seen, dict)
        .iter()
        .filter_map(|k| headings.iter().position(|h| h == k))
        .map(|i| (i, types.get(i).is_some_and(|t| is_numeric_key_type(t))))
        .collect();
    if keys.is_empty() {
        return;
    }
    // Each numeric cell is parsed once, not once per comparison.
    let parsed: Vec<Vec<Option<Decimal>>> = keys
        .iter()
        .map(|&(col, numeric)| {
            if numeric {
                rows.iter().map(|r| Decimal::parse(&r[col])).collect()
            } else {
                Vec::new()
            }
        })
        .collect();
    let mut order: Vec<usize> = (0..rows.len()).collect();
    // `sort_by` is stable: rows that tie on every key keep their input order.
    order.sort_by(|&a, &b| {
        for (k, &(col, numeric)) in keys.iter().enumerate() {
            let (va, vb) = (rows[a][col].as_str(), rows[b][col].as_str());
            let o = if numeric {
                cmp_numeric(va, vb, parsed[k][a].as_ref(), parsed[k][b].as_ref())
            } else {
                cmp_text(va, vb)
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    });
    if order.iter().enumerate().all(|(to, &from)| to == from) {
        return; // already sorted — no row moves
    }
    let mut old: Vec<Option<Vec<String>>> = std::mem::take(rows).into_iter().map(Some).collect();
    *rows = order
        .into_iter()
        .map(|i| old[i].take().expect("each row index appears once"))
        .collect();
}

/// Whether a KEY declared `t` compares by number: `nDP`, `nSF`, `nSCI` (any
/// precision) and `U`. Public because merge matches rows by the same rule
/// (#1317): a sort that ties two KEYs and a merge that keeps them as two rows
/// would disagree about what one record is. The rule itself is
/// [`laterite_ags4_types::is_numeric_key_type`], which diff also asks (#1331).
#[must_use]
pub fn is_numeric_key_type(t: &str) -> bool {
    laterite_ags4_types::is_numeric_key_type(t)
}

/// A numeric KEY cell's exact value, as text that is equal for two cells
/// exactly when [`RowOrder::Key`] ties them (`1.5`, `1.50`, `15E-1`). `None`
/// for a cell that does not parse as a number, which the sort, and merge,
/// treat as text. Never through an `f64`, whose rounding can tie two distinct
/// values: two KEYs that are different numbers must stay two records. The
/// value itself is [`laterite_ags4_types::numeric_key_value`], which diff
/// also matches by (#1331).
#[must_use]
pub fn numeric_key_value(raw: &str) -> Option<String> {
    laterite_ags4_types::numeric_key_value(raw)
}

fn is_blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// A numeric key: parsed values by exact value, then the unparsable ones in
/// natural order, then blanks. Equal values (`1.0`, `1.00`) tie, so the next
/// key decides.
fn cmp_numeric(a: &str, b: &str, da: Option<&Decimal>, db: Option<&Decimal>) -> Ordering {
    match (is_blank(a), is_blank(b)) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    match (da, db) {
        (Some(x), Some(y)) => x.cmp(y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => natural_cmp(a, b),
    }
}

/// Any other key: natural order, blanks last.
fn cmp_text(a: &str, b: &str) -> Ordering {
    match (is_blank(a), is_blank(b)) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => natural_cmp(a, b),
    }
}

/// Natural order: digit runs compare as whole numbers (`BH2` < `BH10`,
/// `BUILD 16` < `BUILD 183`), other runs case-insensitively, a digit run
/// before a text run at the same position. A tie on all of that (`BH02` and
/// `BH2`, `bh1` and `BH1`) falls to the raw strings, so the order is total
/// and never depends on the input's.
fn natural_cmp(left: &str, right: &str) -> Ordering {
    let (mut lruns, mut rruns) = (Runs(left), Runs(right));
    loop {
        match (lruns.next(), rruns.next()) {
            (None, None) => return left.cmp(right),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(lrun), Some(rrun)) => {
                let order = cmp_run(lrun, rrun);
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

fn cmp_run(x: &str, y: &str) -> Ordering {
    let digits = |s: &str| s.as_bytes()[0].is_ascii_digit();
    match (digits(x), digits(y)) {
        (true, true) => {
            // Exact for a run of any length: no integer type to overflow.
            let (x, y) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => x
            .chars()
            .flat_map(char::to_lowercase)
            .cmp(y.chars().flat_map(char::to_lowercase)),
    }
}

/// Alternating runs of ASCII digits and of everything else. Splitting on an
/// ASCII byte always lands on a char boundary, so the runs are valid `&str`s.
struct Runs<'a>(&'a str);

impl<'a> Iterator for Runs<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let bytes = self.0.as_bytes();
        let first = *bytes.first()?;
        let digit = first.is_ascii_digit();
        let end = bytes
            .iter()
            .position(|b| b.is_ascii_digit() != digit)
            .unwrap_or(bytes.len());
        let (run, rest) = self.0.split_at(end);
        self.0 = rest;
        Some(run)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(mut v: Vec<&str>) -> Vec<&str> {
        v.sort_by(|a, b| cmp_text(a, b));
        v
    }

    fn dec(s: &str) -> Decimal {
        Decimal::parse(s).unwrap_or_else(|| panic!("{s:?} should parse"))
    }

    #[test]
    fn digit_runs_compare_as_numbers() {
        assert_eq!(sorted(vec!["BH10", "BH2", "BH1"]), ["BH1", "BH2", "BH10"]);
        assert_eq!(
            sorted(vec!["BUILD 183", "BUILD 2", "BUILD 16"]),
            ["BUILD 2", "BUILD 16", "BUILD 183"]
        );
        // A run longer than any integer type still compares exactly.
        assert_eq!(
            natural_cmp("X99999999999999999999999", "X100000000000000000000000"),
            Ordering::Less
        );
    }

    #[test]
    fn text_runs_ignore_case_and_a_full_tie_falls_to_the_raw_strings() {
        assert_eq!(sorted(vec!["bh2", "BH1", "Bh3"]), ["BH1", "bh2", "Bh3"]);
        // Equal ignoring case: the raw bytes decide, so the order is total.
        assert_eq!(natural_cmp("BH1", "bh1"), Ordering::Less);
        assert_eq!(natural_cmp("bh1", "BH1"), Ordering::Greater);
        // Equal as numbers: the raw bytes decide again.
        assert_eq!(natural_cmp("BH02", "BH2"), Ordering::Less);
        assert_eq!(natural_cmp("BH2", "BH02"), Ordering::Greater);
        assert_eq!(natural_cmp("BH2", "BH2"), Ordering::Equal);
    }

    #[test]
    fn blank_sorts_last() {
        // Blanks tie with each other, so the stable sort keeps their order.
        assert_eq!(sorted(vec![" ", "B", "", "A"]), ["A", "B", " ", ""]);
        let parsed = |s: &str| Decimal::parse(s);
        let mut v = vec!["", "x", "2.00", "1.00"];
        v.sort_by(|a, b| cmp_numeric(a, b, parsed(a).as_ref(), parsed(b).as_ref()));
        assert_eq!(v, ["1.00", "2.00", "x", ""]);
    }

    // The exact comparison itself (`decimals_compare_exactly`) is tested where
    // it lives, in `laterite-ags4-types`.

    #[test]
    fn numeric_key_value_is_equal_exactly_where_the_sort_ties() {
        let v = |s: &str| numeric_key_value(s);
        for (a, b) in [
            ("1.5", "1.50"),
            ("15E-1", " 1.5 "),
            ("-0.0", "0"),
            ("+2", "2.000"),
        ] {
            assert_eq!(v(a), v(b), "{a:?} / {b:?}");
            assert_eq!(dec(a).cmp(&dec(b)), Ordering::Equal);
        }
        for (a, b) in [
            ("1.5", "-1.5"),
            ("0.1", "0.10000000000000000001"),
            ("15", "1.5"),
        ] {
            assert_ne!(v(a), v(b), "{a:?} / {b:?}");
            assert_ne!(dec(a).cmp(&dec(b)), Ordering::Equal);
        }
        assert_eq!(v("BH1"), None);
        assert_eq!(v(""), None);
    }

    #[test]
    fn numeric_types_are_recognised() {
        for t in ["2DP", "0DP", "3SF", "2SCI", "U", " 1DP "] {
            assert!(is_numeric_key_type(t), "{t}");
        }
        for t in [
            "X", "ID", "PA", "DT", "T", "RL", "DP", "MC", "XN", "YN", "SCI",
        ] {
            assert!(!is_numeric_key_type(t), "{t}");
        }
    }

    #[test]
    fn row_order_tokens_round_trip_and_unknown_is_refused() {
        for m in RowOrder::ALL {
            assert_eq!(m.as_str().parse::<RowOrder>(), Ok(m));
        }
        assert_eq!(RowOrder::default(), RowOrder::Input);
        let msg = "sorted".parse::<RowOrder>().unwrap_err();
        assert!(msg.contains("input, key"), "{msg}");
    }
}
