//! A KEY both files type as a number is paired by value (#1331).
//!
//! Merge matches such a KEY by its exact value (#1317); diff compared its
//! text, so `1.5` under `1DP` and `1.50` under `2DP` were a removal and an
//! addition where merge found one record. Now diff pairs them by merge's rule
//! and compares the pair cell by cell, the KEY cell included, as any other.

use std::fmt::Write as _;

use laterite_ags4_diff::{GroupDelta, RevisionDelta, diff_parsed};
use laterite_ags4_parse::{ParsedFile, parse_str};
use laterite_ags4_reference::dict::{DictVersion, Dictionary};

/// One delivery: one SAMP group keyed on `LOCA_ID`, `SAMP_TOP`, `SAMP_REF`,
/// `SAMP_TYPE`, `SAMP_ID`, with `SAMP_REM` as the one non-KEY cell.
/// `top_type` is the TYPE declared for `SAMP_TOP`; each row is
/// `(SAMP_TOP, SAMP_REM)`.
fn delivery(top_type: &str, rows: &[(&str, &str)]) -> ParsedFile {
    let mut s = String::from(
        "\"GROUP\",\"SAMP\"\n\
         \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\",\"SAMP_REM\"\n\
         \"UNIT\",\"\",\"m\",\"\",\"\",\"\",\"\"\n",
    );
    writeln!(
        s,
        "\"TYPE\",\"ID\",\"{top_type}\",\"X\",\"PA\",\"ID\",\"X\""
    )
    .unwrap();
    for (top, rem) in rows {
        writeln!(s, "\"DATA\",\"BH1\",\"{top}\",\"1\",\"B\",\"S1\",\"{rem}\"").unwrap();
    }
    parse_str(&s).unwrap()
}

fn diff(a: &ParsedFile, b: &ParsedFile) -> RevisionDelta {
    diff_parsed(a, b, &Dictionary::bundled(DictVersion::V4_1_1), None)
}

/// SAMP's `(added, removed, changed)`; all zero when SAMP is not reported.
fn counts(d: &RevisionDelta) -> (usize, usize, usize) {
    samp(d).map_or((0, 0, 0), |g| (g.added, g.removed, g.changed))
}

fn samp(d: &RevisionDelta) -> Option<&GroupDelta> {
    d.groups.iter().find(|g| g.code == "SAMP")
}

/// The issue's pair: one sample restated at a second precision is one row,
/// and with nothing else changed, no change at all. Under `nDP` the KEY cell
/// compares by value, as a non-KEY cell does, so the respelling is not one.
#[test]
fn the_same_number_written_two_ways_is_one_row_and_no_change() {
    let a = delivery("1DP", &[("1.5", "same")]);
    let b = delivery("2DP", &[("1.50", "same")]);
    assert_eq!(counts(&diff(&a, &b)), (0, 0, 0));
    assert_eq!(counts(&diff(&b, &a)), (0, 0, 0), "either way round");
}

/// A differing field on the paired row is one changed row naming that field
/// alone, labelled with the baseline's KEY as every changed row is.
#[test]
fn a_differing_field_on_the_paired_row_is_one_changed_row() {
    let a = delivery("1DP", &[("1.5", "old")]);
    let b = delivery("2DP", &[("1.50", "new")]);
    let d = diff(&a, &b);
    assert_eq!(counts(&d), (0, 0, 1));
    let g = samp(&d).unwrap();
    assert!(g.keyed);
    let row = &g.rows[0];
    assert_eq!(row.kind, "changed");
    assert_eq!(row.key, ["BH1", "1.5", "1", "B", "S1"]);
    let cells: Vec<&str> = row.cells.iter().map(|c| c.heading.as_str()).collect();
    assert_eq!(cells, ["SAMP_REM"], "the KEY's respelling is not a change");
}

/// `U` pairs by value too, but diff compares a `U` cell as text wherever it
/// is, so the respelled KEY is reported on the paired row as a changed cell,
/// exactly as a `U` cell outside the KEY would be.
#[test]
fn under_u_the_respelled_key_is_a_changed_cell_on_one_row() {
    let a = delivery("U", &[("1.5", "same")]);
    let b = delivery("U", &[("1.50", "same")]);
    let d = diff(&a, &b);
    assert_eq!(counts(&d), (0, 0, 1));
    let cell = &samp(&d).unwrap().rows[0].cells[0];
    assert_eq!(cell.heading, "SAMP_TOP");
    assert_eq!(
        (cell.a.as_deref(), cell.b.as_deref()),
        (Some("1.5"), Some("1.50"))
    );
}

/// A KEY either file types as text, or leaves untyped, is matched exactly:
/// that producer did not say its KEYs are numbers.
#[test]
fn a_text_key_stays_an_exact_match() {
    for (ta, tb) in [
        ("X", "X"),
        ("ID", "ID"),
        ("2DP", "X"),
        ("X", "2DP"),
        ("2DP", ""),
    ] {
        let a = delivery(ta, &[("1.5", "same")]);
        let b = delivery(tb, &[("1.50", "same")]);
        assert_eq!(counts(&diff(&a, &b)), (1, 1, 0), "{ta:?} / {tb:?}");
    }
}

/// A value that is not a number keeps its text identity inside a numeric
/// column: equal text still pairs, different text never does.
#[test]
fn a_value_that_is_not_a_number_stays_an_exact_match() {
    let a = delivery("2DP", &[("1.5x", "a"), ("n/a", "old")]);
    let b = delivery("2DP", &[("1.50x", "a"), ("n/a", "new")]);
    let d = diff(&a, &b);
    assert_eq!(counts(&d), (1, 1, 1));
    let changed: Vec<_> = samp(&d)
        .unwrap()
        .rows
        .iter()
        .filter(|r| r.kind == "changed")
        .collect();
    assert_eq!(changed[0].key[1], "n/a");
}

/// Two different numbers are two rows, however close: the match is exact,
/// never through a float.
#[test]
fn different_numbers_stay_two_rows() {
    let a = delivery("U", &[("0.1", "a")]);
    let b = delivery("U", &[("0.10000000000000000001", "a")]);
    assert_eq!(counts(&diff(&a, &b)), (1, 1, 0));
}
