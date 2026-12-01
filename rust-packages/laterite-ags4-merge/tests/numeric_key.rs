//! A KEY in a number-typed column is matched by value (#1317).
//!
//! Non-KEY cells were already compared as values, so `12.5` restated as
//! `12.50` is not a revision; a KEY was compared as text, so `1.5` under
//! `1DP` and `1.50` under `2DP` were two records, and `promote` then padded
//! them into two identical rows. Now the KEY matches by its exact value when
//! every input declares the column a number type, the matched rows go
//! through the ordinary comparison, and the later input's written form of
//! the KEY survives, as every other cell's does.

use std::fmt::Write as _;

use laterite_ags4_merge::{
    CodeCaseMode, MergeError, MergeOpts, MergeResult, Recode, TypeClashMode, merge_parsed,
};
use laterite_ags4_parse::{ParsedFile, parse_str};

/// One delivery: one SAMP group keyed on `LOCA_ID`, `SAMP_TOP`, `SAMP_REF`,
/// `SAMP_TYPE`, `SAMP_ID`, with `SAMP_REM` as the one non-KEY cell.
/// `top_type` is the TYPE declared for `SAMP_TOP`; each row is
/// `(SAMP_TOP, SAMP_REM)`.
fn delivery(top_type: &str, rows: &[(&str, &str)]) -> ParsedFile {
    let mut s = String::from(
        "\"GROUP\",\"PROJ\"\n\"HEADING\",\"PROJ_ID\"\n\"UNIT\",\"\"\n\"TYPE\",\"ID\"\n\"DATA\",\"P1\"\n\n\
         \"GROUP\",\"SAMP\"\n\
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

fn merge(files: &[ParsedFile], on_type_clash: TypeClashMode) -> MergeResult {
    let opts = MergeOpts {
        on_type_clash,
        ..MergeOpts::default()
    };
    merge_parsed(files, &opts).unwrap()
}

/// Every SAMP row as written: `(SAMP_TOP, SAMP_REM)`.
fn samp(res: &MergeResult) -> Vec<(String, String)> {
    let p = parse_str(std::str::from_utf8(&res.bytes).unwrap()).unwrap();
    let g = &p.groups["SAMP"];
    let col = |h: &str| g.headings.iter().position(|x| x == h).unwrap();
    let (top, rem) = (col("SAMP_TOP"), col("SAMP_REM"));
    g.rows
        .iter()
        .map(|r| {
            let at = |i| g.value_at(r, i).unwrap_or_default().to_string();
            (at(top), at(rem))
        })
        .collect()
}

fn rows(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect()
}

/// The issue's case. `1DP` against `2DP` is a TYPE clash, so it needs a
/// settling `on_type_clash`; `widen` writes every value as given and
/// `promote` pads, and under both the two rows are one record.
#[test]
fn the_same_number_written_two_ways_is_one_record_with_no_revision() {
    let files = [
        delivery("1DP", &[("1.5", "same")]),
        delivery("2DP", &[("1.50", "same")]),
    ];
    for mode in [TypeClashMode::Widen, TypeClashMode::Promote] {
        let res = merge(&files, mode);
        assert_eq!(samp(&res), rows(&[("1.50", "same")]), "{mode:?}");
        assert!(res.revisions.is_empty(), "{mode:?}: {:?}", res.revisions);
    }
}

#[test]
fn a_differing_field_on_the_matched_record_is_one_revision() {
    let files = [
        delivery("1DP", &[("1.5", "old")]),
        delivery("2DP", &[("1.50", "new")]),
    ];
    let res = merge(&files, TypeClashMode::Widen);
    assert_eq!(samp(&res), rows(&[("1.50", "new")]));
    assert_eq!(res.revisions.len(), 1, "{:?}", res.revisions);
    let r = &res.revisions[0];
    assert_eq!(r.changed, ["SAMP_REM"], "the KEY itself is not a change");
    assert_eq!(r.winner_file, 1);
    assert_eq!(r.key, ["BH1", "1.50", "1", "B", "S1"], "the winner's form");
}

/// Last wins, as for every other cell: argument order decides which written
/// form of the KEY is kept, and no value is rewritten to make it.
#[test]
fn the_later_inputs_written_form_of_the_key_survives() {
    let files = [
        delivery("2DP", &[("1.50", "same")]),
        delivery("1DP", &[("1.5", "same")]),
    ];
    let res = merge(&files, TypeClashMode::Widen);
    assert_eq!(samp(&res), rows(&[("1.5", "same")]));
    assert!(res.revisions.is_empty(), "{:?}", res.revisions);

    // One TYPE on both sides is no clash, so the default mode reaches it too.
    let files = [
        delivery("2DP", &[("1.5", "same")]),
        delivery("2DP", &[("1.50", "same")]),
    ];
    let res = merge(&files, TypeClashMode::Error);
    assert_eq!(samp(&res), rows(&[("1.50", "same")]));
}

/// A KEY any input types as text, or leaves untyped, is matched exactly:
/// that producer did not say its KEYs are numbers.
#[test]
fn a_text_key_stays_an_exact_match() {
    for (a, b, mode) in [
        ("X", "X", TypeClashMode::Error),
        ("ID", "ID", TypeClashMode::Error),
        ("2DP", "X", TypeClashMode::Widen),
        ("2DP", "", TypeClashMode::Error),
    ] {
        let files = [
            delivery(a, &[("1.5", "same")]),
            delivery(b, &[("1.50", "same")]),
        ];
        let res = merge(&files, mode);
        assert_eq!(
            samp(&res),
            rows(&[("1.5", "same"), ("1.50", "same")]),
            "{a:?} + {b:?}"
        );
    }
}

/// A value that is not a number keeps its text identity inside a numeric
/// column: equal text still matches, different text never does.
#[test]
fn a_value_that_is_not_a_number_stays_an_exact_match() {
    let files = [
        delivery("2DP", &[("1.5x", "a"), ("n/a", "old")]),
        delivery("2DP", &[("1.50x", "b"), ("n/a", "new")]),
    ];
    let res = merge(&files, TypeClashMode::Error);
    assert_eq!(
        samp(&res),
        rows(&[("1.5x", "a"), ("n/a", "new"), ("1.50x", "b")])
    );
    assert_eq!(res.revisions.len(), 1, "{:?}", res.revisions);
    assert_eq!(res.revisions[0].key[1], "n/a");
}

/// Two different numbers are two records, however close: the match is exact,
/// never through a float.
#[test]
fn different_numbers_stay_two_records() {
    let files = [
        delivery("U", &[("0.1", "a")]),
        delivery("U", &[("0.10000000000000000001", "b")]),
    ];
    let res = merge(&files, TypeClashMode::Error);
    assert_eq!(samp(&res).len(), 2);
}

/// A code rewrite that leaves a number KEY written two ways as the only
/// difference would fold two records into one, so it is refused like any
/// other rewrite that gives two rows one KEY (#1332). The guard used to
/// compare the KEY as text and let reconciliation fold them silently.
#[test]
fn a_code_rewrite_folding_two_records_by_value_is_a_key_collision() {
    let with_type = |top: &str, samp_type: &str| {
        let s = format!(
            "\"GROUP\",\"PROJ\"\n\"HEADING\",\"PROJ_ID\"\n\"UNIT\",\"\"\n\"TYPE\",\"ID\"\n\
             \"DATA\",\"P1\"\n\n\"GROUP\",\"ABBR\"\n\
             \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\n\
             \"UNIT\",\"\",\"\",\"\"\n\"TYPE\",\"X\",\"X\",\"X\"\n\
             \"DATA\",\"SAMP_TYPE\",\"{samp_type}\",\"d\"\n\n\
             \"GROUP\",\"SAMP\"\n\
             \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\"\n\
             \"UNIT\",\"\",\"m\",\"\",\"\",\"\"\n\"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\"\n\
             \"DATA\",\"BH1\",\"{top}\",\"1\",\"{samp_type}\",\"S1\"\n"
        );
        parse_str(&s).unwrap()
    };
    let files = [with_type("1.5", "u"), with_type("1.50", "U")];
    let mut recode = Recode::new();
    recode
        .entry("SAMP_TYPE".to_string())
        .or_default()
        .insert("u".to_string(), "U".to_string());
    for (on_code_case, recode) in [
        (CodeCaseMode::Standard, Recode::new()),
        (CodeCaseMode::Keep, recode),
    ] {
        let opts = MergeOpts {
            on_code_case,
            recode,
            ..MergeOpts::default()
        };
        match merge_parsed(&files, &opts) {
            Err(MergeError::KeyCollision { group, rows, .. }) => {
                assert_eq!(group, "SAMP");
                let tops: Vec<&str> = rows.iter().map(|(_, k)| k[1].as_str()).collect();
                assert_eq!(tops, ["1.5", "1.50"], "{on_code_case:?}");
            }
            Err(e) => panic!("{on_code_case:?}: expected a key collision, got {e}"),
            Ok(res) => panic!(
                "{on_code_case:?}: expected a key collision, merged\n{}",
                String::from_utf8_lossy(&res.bytes)
            ),
        }
    }
}

/// Inside one input the rule is the same: `1.5` and `1.50` are one KEY, so
/// the second is a duplicate KEY, warned, and the later row wins, as an
/// exact repeat of a KEY already did.
#[test]
fn one_input_restating_a_number_two_ways_is_a_duplicate_key() {
    let files = [delivery("2DP", &[("1.5", "first"), ("1.50", "second")])];
    let res = merge(&files, TypeClashMode::Error);
    assert_eq!(samp(&res), rows(&[("1.50", "second")]));
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == "duplicate_key_in_file"),
        "{:?}",
        res.warnings
    );
}
