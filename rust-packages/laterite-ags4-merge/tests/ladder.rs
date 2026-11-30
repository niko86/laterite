//! The `on_type_clash` ladder (#1276): five values, each trying harder to keep a
//! column a number, and none falling through to another.
//!
//! One test per cell of the decision table, in table order, then the rules the
//! table cannot show (every unsettled column named at once, the `TYPE` row a
//! widen to `U` needs, how `round` counts and what it refuses).
//!
//! As in `promote.rs`, a merge that is expected to produce a valid file is
//! emitted under [`EmitMode::Strict`], which refuses to write anything breaking an
//! error-severity rule — so bytes coming back at all is the validity proof.

use laterite_ags4_emit::EmitMode;
use laterite_ags4_merge::{MergeError, MergeOpts, MergeResult, TypeClashMode, merge_parsed};
use laterite_ags4_parse::{ParsedFile, parse_str};

/// A complete, spec-valid file with one LOCA group. `cols` are the headings
/// after `LOCA_ID` as `(heading, unit, type)`; each row is `LOCA_ID` then one
/// value per column. The `TYPE` group declares exactly the codes this file uses,
/// as a compliant producer would — so it has a `U` row only when a column is `U`.
fn doc(cols: &[(&str, &str, &str)], rows: &[&[&str]]) -> ParsedFile {
    let q = |cells: Vec<String>| {
        cells
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut lines: Vec<String> = vec![
        r#""GROUP","PROJ""#.into(),
        r#""HEADING","PROJ_ID","PROJ_NAME""#.into(),
        r#""UNIT","","""#.into(),
        r#""TYPE","ID","X""#.into(),
        r#""DATA","P1","Ladder fixture""#.into(),
        String::new(),
        r#""GROUP","TRAN""#.into(),
        r#""HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON""#.into(),
        r#""UNIT","","yyyy-mm-dd","","","","","","""#.into(),
        r#""TYPE","X","DT","X","X","X","X","X","X""#.into(),
        r#""DATA","1","2020-08-18","Producer","Draft","4.1","Recipient","|","+""#.into(),
        String::new(),
        r#""GROUP","UNIT""#.into(),
        r#""HEADING","UNIT_UNIT","UNIT_DESC""#.into(),
        r#""UNIT","","""#.into(),
        r#""TYPE","X","X""#.into(),
        r#""DATA","yyyy-mm-dd","year month day""#.into(),
        r#""DATA","m","metres""#.into(),
        String::new(),
        r#""GROUP","TYPE""#.into(),
        r#""HEADING","TYPE_TYPE","TYPE_DESC""#.into(),
        r#""UNIT","","""#.into(),
        r#""TYPE","X","X""#.into(),
        r#""DATA","ID","Unique identifier""#.into(),
        r#""DATA","X","Text""#.into(),
        r#""DATA","DT","Date and time""#.into(),
    ];
    let mut declared = vec!["ID", "X", "DT"];
    for (_, _, ty) in cols {
        if !declared.contains(ty) {
            declared.push(ty);
            lines.push(format!(r#""DATA","{ty}","A type""#));
        }
    }
    lines.push(String::new());
    lines.push(r#""GROUP","LOCA""#.into());
    let head = |tag: &str, pick: fn(&(&str, &str, &str)) -> String, first: &str| {
        let mut v = vec![tag.to_string(), first.to_string()];
        v.extend(cols.iter().map(pick));
        q(v)
    };
    lines.push(head("HEADING", |c| c.0.to_string(), "LOCA_ID"));
    lines.push(head("UNIT", |c| c.1.to_string(), ""));
    lines.push(head("TYPE", |c| c.2.to_string(), "ID"));
    for r in rows {
        let mut v = vec!["DATA".to_string()];
        v.extend(r.iter().map(ToString::to_string));
        lines.push(q(v));
    }
    lines.push(String::new());
    parse_str(&lines.join("\r\n")).unwrap()
}

/// One `LOCA_GL` column declared `ty`, one row.
fn gl(ty: &str, id: &str, value: &str) -> ParsedFile {
    doc(&[("LOCA_GL", "m", ty)], &[&[id, value]])
}

fn merge_as(
    files: &[ParsedFile],
    mode: TypeClashMode,
    emit: EmitMode,
) -> Result<MergeResult, MergeError> {
    merge_parsed(
        files,
        &MergeOpts {
            on_type_clash: mode,
            emit_mode: emit,
            ..Default::default()
        },
    )
}

/// Strict: `Ok` means "and the merged file is valid AGS4".
fn merge(files: &[ParsedFile], mode: TypeClashMode) -> Result<MergeResult, MergeError> {
    merge_as(files, mode, EmitMode::Strict)
}

fn reparse(r: &MergeResult) -> ParsedFile {
    parse_str(std::str::from_utf8(&r.bytes).expect("UTF-8")).unwrap()
}

/// The merged `LOCA.<heading>`: its declared TYPE and each row's value, in order.
fn column(r: &MergeResult, heading: &str) -> (String, Vec<String>) {
    let f = reparse(r);
    let g = &f.groups["LOCA"];
    let ci = g.headings.iter().position(|h| h == heading).unwrap();
    let values = g
        .rows
        .iter()
        .map(|row| g.value_at(row, ci).unwrap().to_string())
        .collect();
    (g.types[ci].clone(), values)
}

/// The kinds of the warnings raised for `LOCA_GL`, in order.
fn kinds(r: &MergeResult) -> Vec<&'static str> {
    r.warnings
        .iter()
        .filter(|w| w.heading.as_deref() == Some("LOCA_GL"))
        .map(|w| w.kind)
        .collect()
}

fn unsettled(err: &MergeError) -> Vec<String> {
    match err {
        MergeError::TypeUnsettled { columns, .. } => columns
            .iter()
            .map(|c| format!("{}.{}", c.group, c.heading))
            .collect(),
        other => panic!("expected TypeUnsettled, got {other:?}"),
    }
}

/// Every clash in the table, as two files. The values are valid for the TYPE
/// their own file declares.
fn clashes() -> Vec<(&'static str, [ParsedFile; 2])> {
    let pair = |b_ty, b_val| [gl("2DP", "BH01", "12.50"), gl(b_ty, "BH02", b_val)];
    vec![
        ("2DP + 1DP", pair("1DP", "8.5")),
        ("2DP + 3SF", pair("3SF", "8.50")),
        ("2DP + 2SCI", pair("2SCI", "8.5E+00")),
        ("2DP + U", pair("U", "8.5")),
        ("2DP + X, numbers", pair("X", "8.5")),
        ("2DP + X, text", pair("X", "about 9")),
        ("2DP + DT", pair("DT", "2024-01-15")),
        ("2DP + ID", pair("ID", "REF7")),
        ("2DP + PA", pair("PA", "CP")),
    ]
}

// ---------------------------------------------------------------------------
// Column `error`: stops on every row of the table.
// ---------------------------------------------------------------------------

#[test]
fn error_stops_on_every_clash_and_is_the_default() {
    assert_eq!(MergeOpts::default().on_type_clash, TypeClashMode::Error);
    for (label, files) in clashes() {
        let err = merge(&files, TypeClashMode::Error).expect_err(label);
        assert!(
            matches!(err, MergeError::TypeConflict { .. }),
            "{label}: {err:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Row `2DP` + `1DP`.
// ---------------------------------------------------------------------------

#[test]
fn two_dp_and_one_dp_promote_to_two_dp_with_zeros_added() {
    let r = merge(&clashes()[0].1, TypeClashMode::Promote).expect("valid");
    assert_eq!(
        column(&r, "LOCA_GL"),
        ("2DP".into(), vec!["12.50".into(), "8.50".into()])
    );
    assert_eq!(kinds(&r), ["type_promoted"]);
}

#[test]
fn two_dp_and_one_dp_coerce_to_two_dp_as_a_promotion() {
    let r = merge(&clashes()[0].1, TypeClashMode::Coerce).expect("valid");
    assert_eq!(
        column(&r, "LOCA_GL"),
        ("2DP".into(), vec!["12.50".into(), "8.50".into()])
    );
    // No `X` column joined, so this is exactly what `promote` reports.
    assert_eq!(kinds(&r), ["type_promoted"]);
}

/// The acceptance case for `widen` to `U`: every value byte for byte, a `U` row
/// added to a `TYPE` group that had none, and a file Strict emit accepts — which
/// it would not with a TYPE code the `TYPE` group does not declare (Rule 17).
#[test]
fn two_dp_and_one_dp_widen_to_u_rewriting_nothing() {
    let files = &clashes()[0].1;
    for f in files {
        let ty = &f.groups["TYPE"];
        assert!(
            !ty.rows.iter().any(|r| ty.value_at(r, 0) == Some("U")),
            "the fixture must not already declare U"
        );
    }
    let r = merge(files, TypeClashMode::Widen).expect("valid: no Rule 17 finding");
    assert_eq!(
        column(&r, "LOCA_GL"),
        ("U".into(), vec!["12.50".into(), "8.5".into()]),
        "not padded, not text"
    );
    assert_eq!(kinds(&r), ["type_widened_to_u"]);
    let out = reparse(&r);
    let ty = &out.groups["TYPE"];
    let u_rows = ty
        .rows
        .iter()
        .filter(|row| ty.value_at(row, 0) == Some("U"))
        .count();
    assert_eq!(u_rows, 1, "exactly one U row was added");
}

#[test]
fn two_dp_and_one_dp_round_to_one_dp() {
    let r = merge(
        &[
            doc(
                &[("LOCA_GL", "m", "2DP")],
                &[&["BH01", "12.55"], &["BH02", "-12.55"], &["BH03", "12.50"]],
            ),
            gl("1DP", "BH04", "8.5"),
        ],
        TypeClashMode::Round,
    )
    .expect("valid");
    assert_eq!(
        column(&r, "LOCA_GL"),
        (
            "1DP".into(),
            vec!["12.6".into(), "-12.6".into(), "12.5".into(), "8.5".into()]
        ),
        "half away from zero, in both directions"
    );
    assert_eq!(kinds(&r), ["type_rounded"]);
    let w = &r
        .warnings
        .iter()
        .find(|w| w.kind == "type_rounded")
        .unwrap();
    assert!(w.message.contains("LOCA.LOCA_GL"), "{}", w.message);
    // 12.55 and -12.55 lost a digit; 12.50 only dropped a zero.
    assert!(
        w.message.contains("2 value(s) lost a non-zero digit"),
        "{}",
        w.message
    );
}

// ---------------------------------------------------------------------------
// The rows where `promote`, `coerce` and `round` stop.
// ---------------------------------------------------------------------------

#[test]
fn promote_stops_on_everything_but_an_all_ndp_clash() {
    for (label, files) in clashes().into_iter().skip(1) {
        let err = merge(&files, TypeClashMode::Promote).expect_err(label);
        assert_eq!(unsettled(&err), ["LOCA.LOCA_GL"], "{label}");
    }
}

#[test]
fn coerce_stops_where_no_x_column_is_there_to_join() {
    for (label, files) in clashes() {
        if matches!(label, "2DP + 1DP" | "2DP + X, numbers" | "2DP + X, text") {
            continue;
        }
        let err = merge(&files, TypeClashMode::Coerce).expect_err(label);
        assert_eq!(unsettled(&err), ["LOCA.LOCA_GL"], "{label}");
    }
}

#[test]
fn round_refuses_everything_but_an_all_ndp_clash() {
    for (label, files) in clashes().into_iter().skip(1) {
        let err = merge(&files, TypeClashMode::Round).expect_err(label);
        assert_eq!(unsettled(&err), ["LOCA.LOCA_GL"], "{label}");
        assert!(
            err.to_string()
                .contains("round applies only when every type is nDP"),
            "{label}: {err}"
        );
    }
}

// ---------------------------------------------------------------------------
// Column `widen`: always finishes, and only as far up as it must.
// ---------------------------------------------------------------------------

#[test]
fn widen_reaches_u_when_every_type_is_a_number_type() {
    for (label, b_ty, b_val) in [
        ("2DP + 3SF", "3SF", "8.50"),
        ("2DP + 2SCI", "2SCI", "8.5E+00"),
        ("2DP + U", "U", "8.5"),
    ] {
        let r = merge(
            &[gl("2DP", "BH01", "12.50"), gl(b_ty, "BH02", b_val)],
            TypeClashMode::Widen,
        )
        .unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(
            column(&r, "LOCA_GL"),
            ("U".into(), vec!["12.50".into(), b_val.into()]),
            "{label}"
        );
        assert_eq!(kinds(&r), ["type_widened_to_u"], "{label}");
        let out = reparse(&r);
        let ty = &out.groups["TYPE"];
        let u_rows = ty
            .rows
            .iter()
            .filter(|row| ty.value_at(row, 0) == Some("U"))
            .count();
        assert_eq!(
            u_rows, 1,
            "{label}: a U row an input declared is not doubled"
        );
    }
}

#[test]
fn widen_reaches_x_when_any_type_is_not_a_number_type() {
    for (label, b_ty, b_val, kind) in [
        ("2DP + X, numbers", "X", "8.5", "type_absorbed_by_x"),
        ("2DP + X, text", "X", "about 9", "type_absorbed_by_x"),
        ("2DP + DT", "DT", "2024-01-15", "type_widened"),
        ("2DP + ID", "ID", "REF7", "type_widened"),
        ("2DP + PA", "PA", "CP", "type_widened"),
        // Rule 8 holds neither to a numeric form, so neither is a number type.
        ("2DP + XN", "XN", "8.5", "type_widened"),
        ("2DP + MC", "MC", "8.5", "type_widened"),
    ] {
        let r = merge(
            &[gl("2DP", "BH01", "12.50"), gl(b_ty, "BH02", b_val)],
            TypeClashMode::Widen,
        )
        .unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(
            column(&r, "LOCA_GL"),
            ("X".into(), vec!["12.50".into(), b_val.into()]),
            "{label}"
        );
        assert_eq!(kinds(&r), [kind], "{label}");
    }
}

// ---------------------------------------------------------------------------
// Column `coerce`: an `X` column joins the typed one.
// ---------------------------------------------------------------------------

#[test]
fn coerce_joins_a_numeric_x_column_to_two_dp() {
    let r = merge(
        &[gl("2DP", "BH01", "12.50"), gl("X", "BH02", "8.5")],
        TypeClashMode::Coerce,
    )
    .expect("every value is a number, so the merged file is valid");
    assert_eq!(
        column(&r, "LOCA_GL"),
        ("2DP".into(), vec!["12.50".into(), "8.50".into()])
    );
    assert_eq!(kinds(&r), ["type_coerced"]);
}

/// The issue's own example. The text value is kept as written, named in ONE
/// warning for the column with its count, and left for Rule 8 to report: Strict
/// emit refuses the file on exactly that rule, Report writes it.
#[test]
fn coerce_keeps_real_text_as_written_and_warns_once() {
    let files = [
        gl("2DP", "BH01", "12.50"),
        doc(
            &[("LOCA_GL", "m", "X")],
            &[&["BH02", "8.5"], &["BH03", "about 9"]],
        ),
    ];
    let r = merge_as(&files, TypeClashMode::Coerce, EmitMode::Report).expect("report emits");
    assert_eq!(
        column(&r, "LOCA_GL"),
        (
            "2DP".into(),
            vec!["12.50".into(), "8.50".into(), "about 9".into()]
        )
    );
    assert_eq!(kinds(&r), ["type_coerced", "coerce_value_kept_verbatim"]);
    let w = r
        .warnings
        .iter()
        .find(|w| w.kind == "coerce_value_kept_verbatim")
        .unwrap();
    assert!(
        w.message.starts_with("1 value(s) in LOCA.LOCA_GL"),
        "{}",
        w.message
    );

    // Exactly one finding on the merged file. That it is Rule 8's is pinned
    // where a validator is in reach (`packages/laterite/tests/test_merge.py`).
    let err = merge(&files, TypeClashMode::Coerce).expect_err("Strict refuses the one error");
    assert!(err.to_string().contains("(1 finding(s))"), "{err}");
}

/// A number with more places than the target cannot be padded, and coerce never
/// rounds — so it takes the same path as text.
#[test]
fn coerce_keeps_a_number_with_too_many_places_as_written() {
    let r = merge_as(
        &[gl("2DP", "BH01", "12.50"), gl("X", "BH02", "8.555")],
        TypeClashMode::Coerce,
        EmitMode::Report,
    )
    .expect("report emits");
    assert_eq!(
        column(&r, "LOCA_GL"),
        ("2DP".into(), vec!["12.50".into(), "8.555".into()])
    );
    assert_eq!(kinds(&r), ["type_coerced", "coerce_value_kept_verbatim"]);
}

#[test]
fn coerce_targets_what_promote_gives_the_typed_files() {
    let x = || gl("X", "BH03", "7");
    let r = merge(
        &[gl("2DP", "BH01", "12.50"), gl("1DP", "BH02", "8.5"), x()],
        TypeClashMode::Coerce,
    )
    .expect("valid");
    assert_eq!(
        column(&r, "LOCA_GL"),
        (
            "2DP".into(),
            vec!["12.50".into(), "8.50".into(), "7.00".into()]
        )
    );

    // Typed files promote cannot join leave nothing for the X column to join.
    let err = merge(
        &[gl("2DP", "BH01", "12.50"), gl("3SF", "BH02", "8.50"), x()],
        TypeClashMode::Coerce,
    )
    .expect_err("2DP + 3SF has no join");
    assert_eq!(unsettled(&err), ["LOCA.LOCA_GL"]);
}

/// Not a row of the issue's table: the typed side is `U`. The column becomes
/// `U`, which holds any finite number as written, so nothing is rewritten.
#[test]
fn coerce_joins_an_x_column_to_u_rewriting_nothing() {
    let r = merge_as(
        &[
            gl("U", "BH01", "12.5"),
            doc(
                &[("LOCA_GL", "m", "X")],
                &[&["BH02", "8.50"], &["BH03", "about 9"], &["BH04", "inf"]],
            ),
        ],
        TypeClashMode::Coerce,
        EmitMode::Report,
    )
    .expect("report emits");
    assert_eq!(
        column(&r, "LOCA_GL"),
        (
            "U".into(),
            vec!["12.5".into(), "8.50".into(), "about 9".into(), "inf".into()]
        )
    );
    assert_eq!(kinds(&r), ["type_coerced", "coerce_value_kept_verbatim"]);
    let w = r.warnings.last().unwrap();
    assert!(w.message.starts_with("2 value(s)"), "{}", w.message);
}

// ---------------------------------------------------------------------------
// One error names every unsettled column.
// ---------------------------------------------------------------------------

#[test]
fn promote_and_coerce_name_every_unsettled_column_in_one_error() {
    let two = |a: &str, b: &str, id: &str| {
        doc(
            &[("LOCA_GL", "m", a), ("LOCA_NATE", "m", b)],
            &[&[id, "1.00", "2.00"]],
        )
    };
    for mode in [TypeClashMode::Promote, TypeClashMode::Coerce] {
        let err = merge(&[two("2DP", "2DP", "BH01"), two("3SF", "U", "BH02")], mode)
            .expect_err("two columns with no join");
        assert_eq!(
            unsettled(&err),
            ["LOCA.LOCA_GL", "LOCA.LOCA_NATE"],
            "{mode:?}: the first unsettled column must not hide the second"
        );
        let msg = err.to_string();
        for needle in [
            "LOCA.LOCA_GL",
            "LOCA.LOCA_NATE",
            "2 column(s)",
            mode.as_str(),
        ] {
            assert!(msg.contains(needle), "{mode:?} {needle}: {msg}");
        }
    }
}

// ---------------------------------------------------------------------------
// `round`.
// ---------------------------------------------------------------------------

/// The value that separates text arithmetic from a float: `2.675` is stored as
/// a binary fraction just below itself, and a float rounds it to `2.67`.
#[test]
fn round_works_on_the_decimal_text_never_through_a_float() {
    let r = merge(
        &[
            doc(
                &[("LOCA_GL", "m", "3DP")],
                &[
                    &["BH01", "2.675"],
                    &["BH02", "9.995"],
                    &["BH03", "-0.004"],
                    &["BH04", "12345678901234567.125"],
                ],
            ),
            gl("2DP", "BH05", "1.00"),
        ],
        TypeClashMode::Round,
    )
    .expect("valid");
    assert_eq!(
        column(&r, "LOCA_GL").1,
        ["2.68", "10.00", "0.00", "12345678901234567.13", "1.00"],
        "half away from zero; a carry grows the number; zero has no sign; no digit \
         past 2^53 is disturbed"
    );
}

/// A cell from a file that already declared the target precision is not this
/// clash's to touch, even where it is invalid there; a cell that is not a
/// decimal at all is kept and reported.
#[test]
fn round_leaves_the_coarse_file_alone_and_keeps_what_it_cannot_parse() {
    let r = merge_as(
        &[
            doc(
                &[("LOCA_GL", "m", "2DP")],
                &[&["BH01", "12.55"], &["BH02", "N/A"]],
            ),
            gl("1DP", "BH03", "8.55"),
        ],
        TypeClashMode::Round,
        EmitMode::Report,
    )
    .expect("report emits");
    assert_eq!(
        column(&r, "LOCA_GL"),
        (
            "1DP".into(),
            vec!["12.6".into(), "N/A".into(), "8.55".into()]
        )
    );
    assert_eq!(kinds(&r), ["type_rounded", "round_value_kept_verbatim"]);
}

/// `SAMP_TOP` is a KEY heading of SAMP: rounding it would change which row a
/// value identifies, so the column is refused rather than rounded.
#[test]
fn round_refuses_a_key_heading() {
    let samp = |ty: &str, top: &str| {
        parse_str(&format!(
            "\"GROUP\",\"SAMP\"\n\"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_BASE\"\n\
             \"UNIT\",\"\",\"m\",\"m\"\n\"TYPE\",\"ID\",\"{ty}\",\"{ty}\"\n\
             \"DATA\",\"BH01\",\"{top}\",\"{top}\"\n"
        ))
        .unwrap()
    };
    let err = merge(
        &[samp("2DP", "1.55"), samp("1DP", "2.5")],
        TypeClashMode::Round,
    )
    .expect_err("a KEY heading is never rounded");
    assert_eq!(
        unsettled(&err),
        ["SAMP.SAMP_TOP"],
        "SAMP_BASE is not a KEY heading, so only SAMP_TOP is refused"
    );
    assert!(err.to_string().contains("KEY heading"), "{err}");
}

/// Rounding is reported by `type_rounded`, not as a row revision: a revision is
/// a later file changing a value, judged on what the merged file can hold.
#[test]
fn rounding_a_value_is_not_a_row_revision() {
    let revisions = |first: ParsedFile, second: ParsedFile| {
        merge(&[first, second], TypeClashMode::Round)
            .expect("valid")
            .revisions
    };
    // One file's value rounds; no later file touched it.
    assert!(revisions(gl("2DP", "BH01", "12.55"), gl("1DP", "BH02", "8.5")).is_empty());
    // The same borehole restated at the coarser precision, in either order,
    // lands on the same rounded value.
    assert!(revisions(gl("2DP", "BH01", "12.55"), gl("1DP", "BH01", "12.6")).is_empty());
    assert!(revisions(gl("1DP", "BH01", "12.6"), gl("2DP", "BH01", "12.55")).is_empty());
    // A different rounded value is a real change.
    let r = revisions(gl("2DP", "BH01", "12.55"), gl("1DP", "BH01", "12.7"));
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].changed, ["LOCA_GL"]);
}

/// The same for coerce: `8.50` restated as `8.5` in an `X` column is one value.
#[test]
fn coercing_a_value_is_not_a_row_revision() {
    let r = merge(
        &[gl("2DP", "BH01", "8.50"), gl("X", "BH01", "8.5")],
        TypeClashMode::Coerce,
    )
    .expect("valid");
    assert!(r.revisions.is_empty(), "{:?}", r.revisions);
    let r = merge(
        &[gl("2DP", "BH01", "8.50"), gl("X", "BH01", "9")],
        TypeClashMode::Coerce,
    )
    .expect("valid");
    assert_eq!(r.revisions.len(), 1);
}

// ---------------------------------------------------------------------------
// What no value changes.
// ---------------------------------------------------------------------------

#[test]
fn a_unit_clash_stops_under_every_value() {
    for mode in TypeClashMode::ALL {
        let err = merge(
            &[
                gl("2DP", "BH01", "10.00"),
                doc(&[("LOCA_GL", "mm", "1DP")], &[&["BH02", "10500.0"]]),
            ],
            mode,
        )
        .expect_err("no value absorbs a unit clash");
        assert!(
            matches!(err, MergeError::UnitConflict { .. }),
            "{mode:?}: {err:?}"
        );
    }
}

#[test]
fn an_unknown_value_is_refused_naming_the_five_valid_ones() {
    let err = "widenn".parse::<TypeClashMode>().unwrap_err();
    assert_eq!(
        err,
        r#"unknown on_type_clash "widenn"; expected one of error, promote, coerce, widen, round"#
    );
    for mode in TypeClashMode::ALL {
        assert_eq!(mode.as_str().parse::<TypeClashMode>(), Ok(mode));
    }
}

// ---------------------------------------------------------------------------
// Kept values when the caller asks the write to repair (#1278).
//
// The tests above reach for Report or Strict, neither of which repairs
// anything. `AutoFix` was every surface's default until #1302 and is still a
// caller's to set; its Rule 8 repair re-renders a number through `f64` — and
// so used to shorten the very value a `*_value_kept_verbatim` warning had
// just said was kept.
// ---------------------------------------------------------------------------

fn autofix(files: &[ParsedFile], mode: TypeClashMode) -> MergeResult {
    merge_as(files, mode, EmitMode::AutoFix).expect("AutoFix always emits")
}

/// The Rule 8 findings on the merged file, as their descriptions.
fn rule_8(r: &MergeResult) -> Vec<String> {
    use laterite_ags4_validator::{CheckOptions, DictVersion, Dictionary, WorldScope};
    let dict = Dictionary::bundled(DictVersion::V4_1_1);
    let mut opts = CheckOptions::default();
    opts.dict_version = Some(DictVersion::V4_1_1);
    laterite_ags4_validator::check_parsed(&reparse(r), &dict, &opts, &WorldScope::None)
        .expect("the merged file parses")
        .findings
        .get("AGS Format Rule 8")
        .map(|found| found.iter().map(|f| f.desc.clone()).collect())
        .unwrap_or_default()
}

fn kept_count(r: &MergeResult, kind: &str) -> usize {
    r.warnings.iter().filter(|w| w.kind == kind).count()
}

/// The issue's first case, with a value merge DID pad beside it: the padded
/// one is written padded, the kept one exactly as written, and Rule 8 reports
/// the kept one and nothing else.
#[test]
fn coerce_writes_a_too_precise_number_as_written_under_autofix() {
    let r = autofix(
        &[
            gl("2DP", "BH01", "12.50"),
            doc(
                &[("LOCA_GL", "m", "X")],
                &[&["BH02", "8.5"], &["BH03", "8.555"]],
            ),
        ],
        TypeClashMode::Coerce,
    );
    assert_eq!(
        column(&r, "LOCA_GL"),
        (
            "2DP".into(),
            vec!["12.50".into(), "8.50".into(), "8.555".into()]
        ),
        "8.5 is padded by merge; 8.555 is not shortened by the emit after it"
    );
    assert_eq!(kept_count(&r, "coerce_value_kept_verbatim"), 1);
    let found = rule_8(&r);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("8.555"), "{found:?}");
}

/// The issue's second case: the value was already invalid where it was
/// written, and promote hands it on rather than rounding it.
#[test]
fn promote_writes_a_too_precise_number_as_written_under_autofix() {
    let r = autofix(
        &[
            doc(
                &[("LOCA_GL", "m", "2DP")],
                &[&["BH01", "10.0000012"], &["BH02", "8.50"]],
            ),
            gl("5DP", "BH03", "20.12345"),
        ],
        TypeClashMode::Promote,
    );
    assert_eq!(
        column(&r, "LOCA_GL"),
        (
            "5DP".into(),
            vec!["10.0000012".into(), "8.50000".into(), "20.12345".into()]
        )
    );
    assert_eq!(kept_count(&r, "promote_value_kept_verbatim"), 1);
    let found = rule_8(&r);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("10.0000012"), "{found:?}");
}

/// Text was never repaired — the repair only reads numbers — and still is not.
#[test]
fn coerce_still_writes_real_text_as_written_under_autofix() {
    let r = autofix(
        &[gl("2DP", "BH01", "12.50"), gl("X", "BH02", "about 9")],
        TypeClashMode::Coerce,
    );
    assert_eq!(column(&r, "LOCA_GL").1, ["12.50", "about 9"]);
    assert_eq!(rule_8(&r).len(), 1);
}

/// A number the repair can read but merge cannot pad or round (`1e3` is not
/// decimal text) is a kept value like any other, under every rung that keeps.
#[test]
fn a_kept_value_the_repair_could_read_is_left_alone_on_every_rung() {
    let x = |v| gl("X", "BH02", v);
    for (mode, files, kind) in [
        (
            TypeClashMode::Promote,
            [gl("2DP", "BH01", "12.50"), gl("1DP", "BH02", "1e3")],
            "promote_value_kept_verbatim",
        ),
        (
            TypeClashMode::Coerce,
            [gl("2DP", "BH01", "12.50"), x("1e3")],
            "coerce_value_kept_verbatim",
        ),
        (
            TypeClashMode::Coerce,
            [gl("2DP", "BH01", "12.50"), x("nan")],
            "coerce_value_kept_verbatim",
        ),
        (
            TypeClashMode::Coerce,
            [gl("U", "BH01", "12.5"), x("inf")],
            "coerce_value_kept_verbatim",
        ),
        (
            TypeClashMode::Round,
            [gl("1DP", "BH01", "12.5"), gl("2DP", "BH02", "1e3")],
            "round_value_kept_verbatim",
        ),
    ] {
        let wrote = files[1].groups["LOCA"].cell(1, 0).unwrap().to_string();
        let r = autofix(&files, mode);
        assert_eq!(kept_count(&r, kind), 1, "{mode:?} {wrote}");
        assert_eq!(column(&r, "LOCA_GL").1[1], wrote, "{mode:?}");
        assert_eq!(rule_8(&r).len(), 1, "{mode:?} {wrote}");
    }
}

/// A kept-value message has to be true of every value it counts. `+1`, `-.5`
/// and `1e3` are numbers with no more places than the target, so "not a
/// number, or has more than 2 decimal places" described none of them, and "not
/// decimal numbers" did not describe the first two. The messages say what
/// merge rewrites instead, and that everything else is kept. What is kept and
/// what is written are as they were.
#[test]
fn a_kept_value_message_is_true_of_a_number_written_another_way() {
    for wrote in ["+1", "-.5", "1e3", "about 9", "8.555"] {
        let r = autofix(
            &[gl("2DP", "BH01", "12.50"), gl("X", "BH02", wrote)],
            TypeClashMode::Coerce,
        );
        assert_eq!(column(&r, "LOCA_GL").1, ["12.50", wrote]);
        assert_eq!(rule_8(&r).len(), 1, "{wrote}");
        let w = r
            .warnings
            .iter()
            .find(|w| w.kind == "coerce_value_kept_verbatim")
            .unwrap_or_else(|| panic!("{wrote}: counted as kept"));
        assert_eq!(
            w.message,
            "1 value(s) in LOCA.LOCA_GL were kept as written under the coerced TYPE 2DP. \
             merge zero-pads a value written as plain digits, with an optional minus sign \
             and up to 2 decimal places, and never rounds. Anything else is kept: text, more \
             decimal places, or a number written another way, such as +1, .5 or 1e3. Rule 8 \
             reports them on the merged file",
            "{wrote}"
        );
    }
    for wrote in ["+1.55", "-.55", "1e3", "N/A"] {
        let r = autofix(
            &[gl("1DP", "BH01", "12.5"), gl("2DP", "BH02", wrote)],
            TypeClashMode::Round,
        );
        assert_eq!(column(&r, "LOCA_GL").1, ["12.5", wrote]);
        assert_eq!(rule_8(&r).len(), 1, "{wrote}");
        let w = r
            .warnings
            .iter()
            .find(|w| w.kind == "round_value_kept_verbatim")
            .unwrap_or_else(|| panic!("{wrote}: counted as kept"));
        assert_eq!(
            w.message,
            "1 value(s) in LOCA.LOCA_GL could not be rounded to 1DP and were kept as written. \
             merge rounds a value written as plain digits, with an optional minus sign and \
             decimal places. Anything else is kept: text, or a number written another way, \
             such as +1, .5 or 1e3. Rule 8 reports them on the merged file",
            "{wrote}"
        );
    }
}

/// Only the flagged cells are spared. A second column of the same merge that
/// nobody spoke for is still repaired, on the same row as a kept value and
/// holding the same text.
#[test]
fn autofix_still_repairs_what_merge_did_not_flag() {
    let two = |gl_ty: &str, id: &str| {
        doc(
            &[("LOCA_GL", "m", gl_ty), ("LOCA_NATE", "m", "2DP")],
            &[&[id, "8.555", "8.555"]],
        )
    };
    let r = autofix(
        &[two("2DP", "BH01"), two("X", "BH02")],
        TypeClashMode::Coerce,
    );
    assert_eq!(
        column(&r, "LOCA_GL").1,
        ["8.555", "8.555"],
        "identical text in a kept column is kept wherever it sits"
    );
    let nate = column(&r, "LOCA_NATE").1;
    assert!(
        nate.iter().all(|v| v != "8.555" && v.len() == 4),
        "LOCA_NATE was not part of any clash, so its Rule 8 repair still runs: {nate:?}"
    );
    assert_eq!(rule_8(&r).len(), 2, "the two kept cells, and only those");
}

/// A merge that keeps nothing goes through emit exactly as it did before:
/// same bytes as the entry point that has never heard of kept cells.
#[test]
fn a_merge_that_keeps_nothing_is_emitted_exactly_as_before() {
    let files = [gl("2DP", "BH01", "12.50"), gl("X", "BH02", "8.5")];
    let r = autofix(&files, TypeClashMode::Coerce);
    assert!(kinds(&r).iter().all(|k| !k.ends_with("_kept_verbatim")));
    // Strict repairs nothing, so equal bytes mean AutoFix had nothing to do
    // and took no other path through the writer.
    let strict = merge(&files, TypeClashMode::Coerce).expect("valid");
    assert_eq!(r.bytes, strict.bytes);
    assert_eq!(column(&r, "LOCA_GL").1, ["12.50", "8.50"]);
}
