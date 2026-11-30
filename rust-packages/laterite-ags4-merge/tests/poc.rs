//! POC acceptance tests for `merge_parsed`, all asserted against the actual
//! re-emitted bytes re-parsed via `parse_bytes` — proving the reconciliation
//! survives the real write path, not just an in-memory model.

use laterite_ags4_merge::{MergeError, MergeOpts, TranStamp, TypeClashMode, merge_parsed};
use laterite_ags4_parse::{DataRow, ParsedFile, ParsedGroup, parse_str};

fn load(name: &str) -> ParsedFile {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap();
    parse_str(&text).unwrap()
}

fn stamp() -> TranStamp {
    TranStamp::new("3", "2024-03-01", "Merger", "Client", "Merged")
}

fn lenient() -> MergeOpts {
    MergeOpts {
        on_type_clash: TypeClashMode::Widen,
        tran: Some(stamp()),
        ..Default::default()
    }
}

fn row_by_key<'a>(g: &'a ParsedGroup, key_h: &str, key_v: &str) -> Option<&'a DataRow> {
    let ci = g.headings.iter().position(|h| h == key_h)?;
    g.rows.iter().find(|r| g.value_at(r, ci) == Some(key_v))
}

fn cell(g: &ParsedGroup, r: &DataRow, h: &str) -> Option<String> {
    let ci = g.headings.iter().position(|x| x == h)?;
    g.value_at(r, ci).map(str::to_string)
}

fn type_of(g: &ParsedGroup, h: &str) -> Option<String> {
    let ci = g.headings.iter().position(|x| x == h)?;
    g.types.get(ci).cloned()
}

/// Merge [a,b] leniently and re-parse the emitted bytes.
fn merged_ab() -> (ParsedFile, Vec<laterite_ags4_merge::MergeWarning>) {
    let (a, b) = (load("delivery_a.ags"), load("delivery_b.ags"));
    let res = merge_parsed(&[a, b], &lenient()).expect("lenient merge should succeed");
    let text = std::str::from_utf8(&res.bytes).expect("output is UTF-8");
    (parse_str(text).expect("output must re-parse"), res.warnings)
}

// --- 1. argument order wins on a revision ---------------------------------
#[test]
fn argument_order_wins_on_revision() {
    let (out, _) = merged_ab();
    let loca = &out.groups["LOCA"];
    let bh01 = row_by_key(loca, "LOCA_ID", "BH01").expect("BH01 present");
    // A had GL=10.00, B (later) has 11.50 → B wins.
    assert_eq!(cell(loca, bh01, "LOCA_GL").as_deref(), Some("11.50"));
}

// --- 2/3. recency cross-check --------------------------------------------
#[test]
fn no_recency_warning_when_argument_order_matches_dates() {
    let (_, warns) = merged_ab();
    assert!(
        !warns.iter().any(|w| w.kind == "recency_contradiction"),
        "b's TRAN_DATE is later, argument order [a,b] agrees → no contradiction: {warns:?}"
    );
}

#[test]
fn recency_contradiction_when_order_reversed() {
    let (a, b) = (load("delivery_a.ags"), load("delivery_b.ags"));
    // [b,a]: b (2024-02-15) first, then a (2024-01-15) is earlier → one warning.
    let res = merge_parsed(&[b, a], &lenient()).unwrap();
    let n = res
        .warnings
        .iter()
        .filter(|w| w.kind == "recency_contradiction")
        .count();
    assert_eq!(
        n, 1,
        "exactly one recency contradiction: {:?}",
        res.warnings
    );
}

// --- 4. column union ------------------------------------------------------
#[test]
fn column_union_adds_loca_lett_once_and_blank_for_a_only_rows() {
    let (out, _) = merged_ab();
    let loca = &out.groups["LOCA"];
    assert_eq!(
        loca.headings.iter().filter(|h| *h == "LOCA_LETT").count(),
        1,
        "LOCA_LETT (only in B) appears exactly once in the union schema"
    );
    // BH00 is only in A, which never carried LOCA_LETT → blank, not an error.
    let bh00 = row_by_key(loca, "LOCA_ID", "BH00").expect("BH00 survives");
    assert_eq!(cell(loca, bh00, "LOCA_LETT").as_deref(), Some(""));
}

// --- 5. group union -------------------------------------------------------
#[test]
fn group_union_keeps_b_only_abbr() {
    let (out, _) = merged_ab();
    let abbr = out.groups.get("ABBR").expect("ABBR (only in B) survives");
    assert!(row_by_key(abbr, "ABBR_CODE", "CP").is_some());
}

// --- 6. STRICT errors on the type mismatch -------------------------------
#[test]
fn strict_errors_on_type_mismatch() {
    let (a, b) = (load("delivery_a.ags"), load("delivery_b.ags"));
    let opts = MergeOpts {
        on_type_clash: TypeClashMode::Error,
        tran: Some(stamp()),
        ..Default::default()
    };
    match merge_parsed(&[a, b], &opts) {
        Err(MergeError::TypeConflict {
            group,
            heading,
            types,
        }) => {
            assert_eq!(group, "LOCA");
            assert_eq!(heading, "LOCA_NATE");
            assert!(
                types.contains(&"2DP".to_string()) && types.contains(&"X".to_string()),
                "{types:?}"
            );
        }
        other => panic!("expected TypeConflict, got {other:?}"),
    }
}

// --- 7. LENIENT widens the merged type to X ------------------------------
#[test]
fn lenient_widens_merged_type_to_x() {
    let (out, _) = merged_ab();
    let loca = &out.groups["LOCA"];
    assert_eq!(
        type_of(loca, "LOCA_NATE").as_deref(),
        Some("X"),
        "LOCA_NATE (2DP in A, X in B) widens to X"
    );
    // LOCA_GL agreed (2DP in both) → keeps its type.
    assert_eq!(type_of(loca, "LOCA_GL").as_deref(), Some("2DP"));
}

// --- 8. typed-vs-X is reported, under its own kind (#1249) ----------------
//
// This used to be silent, on the reasoning that merge made no choice. It made
// none, but the file that declared `2DP` stops reading as a number all the same,
// so the caller is told — as `type_absorbed_by_x`, never as `type_widened`,
// which stays reserved for two typed files that disagreed with each other.
#[test]
fn typed_vs_x_widen_warns_as_absorbed_not_widened() {
    let (_, warns) = merged_ab();
    let absorbed: Vec<_> = warns
        .iter()
        .filter(|w| w.kind == "type_absorbed_by_x")
        .collect();
    assert_eq!(absorbed.len(), 1, "once per heading: {warns:?}");
    assert_eq!(absorbed[0].group.as_deref(), Some("LOCA"));
    assert_eq!(absorbed[0].heading.as_deref(), Some("LOCA_NATE"));
    assert!(
        !warns.iter().any(|w| w.kind == "type_widened"),
        "2DP-vs-X is not a disagreement between typed files: {warns:?}"
    );
}

/// One LOCA row whose `LOCA_FDEP` is declared `ty` — the issue's own shape.
fn one_hole(id: &str, depth: &str, ty: &str) -> ParsedFile {
    parse_str(&format!(
        "\"GROUP\",\"LOCA\"\n\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\"\n\
         \"UNIT\",\"\",\"m\"\n\"TYPE\",\"ID\",\"{ty}\"\n\"DATA\",\"{id}\",\"{depth}\"\n"
    ))
    .unwrap()
}

/// The type-resolution warnings for one merge, as `(kind, heading)` pairs.
fn type_warnings(files: &[ParsedFile], mode: TypeClashMode) -> Vec<(&'static str, String)> {
    let res = merge_parsed(
        files,
        &MergeOpts {
            on_type_clash: mode,
            ..Default::default()
        },
    )
    .unwrap();
    res.warnings
        .iter()
        .filter(|w| w.kind.starts_with("type_"))
        .map(|w| (w.kind, w.heading.clone().unwrap_or_default()))
        .collect()
}

// Until #1276 `promote` reached this too, by falling back to a widen. It now
// stops instead (pinned in `ladder.rs`), so `widen` is the one mode that can
// produce an absorption.
#[test]
fn typed_vs_x_warns_once_under_widen() {
    {
        let mode = TypeClashMode::Widen;
        let files = [
            one_hole("BH01", "12.50", "2DP"),
            one_hole("BH03", "about 9", "X"),
        ];
        let res = merge_parsed(
            &files,
            &MergeOpts {
                on_type_clash: mode,
                ..Default::default()
            },
        )
        .unwrap();
        let typed: Vec<_> = res
            .warnings
            .iter()
            .filter(|w| w.kind.starts_with("type_"))
            .collect();
        assert_eq!(typed.len(), 1, "{mode:?}: {:?}", res.warnings);
        let w = typed[0];
        assert_eq!(w.kind, "type_absorbed_by_x", "{mode:?}");
        assert_eq!(w.group.as_deref(), Some("LOCA"));
        assert_eq!(w.heading.as_deref(), Some("LOCA_FDEP"));
        // The CLI prints only the message, so it has to carry the column itself.
        for needle in ["LOCA", "LOCA_FDEP", "2DP", "X"] {
            assert!(w.message.contains(needle), "{needle}: {}", w.message);
        }
        // The resolution itself is unchanged: still X.
        let out = parse_str(std::str::from_utf8(&res.bytes).unwrap()).unwrap();
        assert_eq!(
            type_of(&out.groups["LOCA"], "LOCA_FDEP").as_deref(),
            Some("X")
        );
    }
}

// `lat merge` prints a warning as its kind and message alone, so a message that
// leaves the column out tells a terminal reader a type changed without saying
// where.
#[test]
fn promoted_and_widened_messages_name_the_column() {
    for (mode, kind) in [
        (TypeClashMode::Promote, "type_promoted"),
        (TypeClashMode::Widen, "type_widened_to_u"),
    ] {
        let files = [
            one_hole("BH01", "12.50", "2DP"),
            one_hole("BH02", "8.5", "1DP"),
        ];
        let res = merge_parsed(
            &files,
            &MergeOpts {
                on_type_clash: mode,
                ..Default::default()
            },
        )
        .unwrap();
        let w = res
            .warnings
            .iter()
            .find(|w| w.kind == kind)
            .unwrap_or_else(|| panic!("no {kind}: {:?}", res.warnings));
        assert!(w.message.contains("LOCA.LOCA_FDEP"), "{}", w.message);
    }
}

#[test]
fn the_other_type_outcomes_keep_their_kinds() {
    let a = || one_hole("BH01", "12.50", "2DP");
    let fdep = |kind| vec![(kind, "LOCA_FDEP".to_string())];

    // An nDP clash under promote is a promotion and nothing else.
    assert_eq!(
        type_warnings(
            &[a(), one_hole("BH02", "8.5", "1DP")],
            TypeClashMode::Promote
        ),
        fdep("type_promoted")
    );
    // Two number types widen only as far as `U`, under a kind of their own
    // (#1276): `type_widened` still means the column is now `X`.
    assert_eq!(
        type_warnings(&[a(), one_hole("BH02", "8.5", "1DP")], TypeClashMode::Widen),
        fdep("type_widened_to_u")
    );
    assert_eq!(
        type_warnings(
            &[a(), one_hole("BH02", "8.50", "3SF")],
            TypeClashMode::Widen
        ),
        fdep("type_widened_to_u")
    );
    // A number type beside a non-number type has only `X` above both.
    assert_eq!(
        type_warnings(
            &[a(), one_hole("BH02", "2024-01-15", "DT")],
            TypeClashMode::Widen
        ),
        fdep("type_widened")
    );
    // Agreement on X is agreement.
    assert_eq!(
        type_warnings(
            &[
                one_hole("BH01", "twelve", "X"),
                one_hole("BH03", "about 9", "X")
            ],
            TypeClashMode::Promote
        ),
        vec![]
    );
}

/// Three files. Exactly one warning per heading either way, and which kind is
/// decided by how many *typed* declarations disagree: one distinct type beside
/// an `X` was absorbed; two were already a `type_widened` before the `X` joined
/// them, and that warning's message lists the `X` too.
#[test]
fn three_files_with_one_x_report_the_heading_once() {
    let x = || one_hole("BH03", "about 9", "X");
    let fdep = |kind| vec![(kind, "LOCA_FDEP".to_string())];
    // `widen` alone: `promote` stops on any clash involving `X` (#1276).
    {
        let mode = TypeClashMode::Widen;
        assert_eq!(
            type_warnings(
                &[
                    one_hole("BH01", "12.50", "2DP"),
                    one_hole("BH02", "8.50", "2DP"),
                    x()
                ],
                mode
            ),
            fdep("type_absorbed_by_x"),
            "{mode:?}: the two typed files agree"
        );
        assert_eq!(
            type_warnings(
                &[
                    one_hole("BH01", "12.50", "2DP"),
                    one_hole("BH02", "8.5", "1DP"),
                    x()
                ],
                mode
            ),
            fdep("type_widened"),
            "{mode:?}: the two typed files disagree"
        );
    }
}

// --- 9. non-X-vs-non-X warns (lenient) and errors (strict) ---------------
fn two_files_typing(h_type_a: &str, h_type_b: &str) -> (ParsedFile, ParsedFile) {
    let mk = |t: &str, v: &str| {
        parse_str(&format!(
            "\"GROUP\",\"LOCA\"\n\"HEADING\",\"LOCA_ID\",\"LOCA_FOO\"\n\
             \"UNIT\",\"\",\"\"\n\"TYPE\",\"ID\",\"{t}\"\n\"DATA\",\"BH1\",\"{v}\"\n"
        ))
        .unwrap()
    };
    (mk(h_type_a, "1.0"), mk(h_type_b, "1.00"))
}

#[test]
fn non_x_vs_non_x_warns_under_lenient() {
    let (a, b) = two_files_typing("2DP", "1DP");
    let res = merge_parsed(
        &[a, b],
        &MergeOpts {
            on_type_clash: TypeClashMode::Widen,
            ..Default::default()
        },
    )
    .unwrap();
    let w = res
        .warnings
        .iter()
        .find(|w| w.kind == "type_widened_to_u")
        .expect("a widen warning");
    assert_eq!(w.heading.as_deref(), Some("LOCA_FOO"));
    assert!(
        w.message.contains("2DP") && w.message.contains("1DP"),
        "{}",
        w.message
    );
}

#[test]
fn non_x_vs_non_x_errors_under_strict() {
    let (a, b) = two_files_typing("2DP", "1DP");
    let err = merge_parsed(
        &[a, b],
        &MergeOpts {
            on_type_clash: TypeClashMode::Error,
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(matches!(err, MergeError::TypeConflict { .. }));
}

// --- 10. byte fidelity on an unchanged row -------------------------------
#[test]
fn byte_fidelity_on_unchanged_row_bh02() {
    let (out, _) = merged_ab();
    let loca = &out.groups["LOCA"];
    let bh02 = row_by_key(loca, "LOCA_ID", "BH02").unwrap();
    // Identical in both files → values preserved verbatim through the write path.
    assert_eq!(cell(loca, bh02, "LOCA_NATE").as_deref(), Some("120.00"));
    assert_eq!(cell(loca, bh02, "LOCA_GL").as_deref(), Some("12.00"));
    // And it picked up LOCA_LETT from B (union), not a conflict.
    assert_eq!(cell(loca, bh02, "LOCA_LETT").as_deref(), Some("GRID"));
}

// --- 12 (critic HIGH). silence is not deletion: A-only row + group survive
#[test]
fn silence_not_deletion_row_bh00_survives() {
    let (out, _) = merged_ab();
    let loca = &out.groups["LOCA"];
    let bh00 = row_by_key(loca, "LOCA_ID", "BH00").expect("BH00 (only in A) must survive");
    assert_eq!(cell(loca, bh00, "LOCA_GL").as_deref(), Some("5.00"));
}

#[test]
fn silence_not_deletion_group_myun_survives() {
    let (out, _) = merged_ab();
    let myun = out
        .groups
        .get("MYUN")
        .expect("MYUN (only in A, unkeyed) must survive");
    assert_eq!(myun.rows.len(), 1);
    assert_eq!(cell(myun, &myun.rows[0], "MYUN_A").as_deref(), Some("only"));
}

#[test]
fn new_row_bh03_added() {
    let (out, _) = merged_ab();
    assert!(row_by_key(&out.groups["LOCA"], "LOCA_ID", "BH03").is_some());
}

// --- merged TRAN is a synthesised single row with provenance --------------
#[test]
fn merged_tran_is_synthesised_with_provenance() {
    let (out, _) = merged_ab();
    let tran = out.groups.get("TRAN").expect("merged file has a TRAN");
    assert_eq!(
        tran.rows.len(),
        1,
        "one synthesised TRAN row, not the union of inputs"
    );
    let r = &tran.rows[0];
    assert_eq!(
        cell(tran, r, "TRAN_ISNO").as_deref(),
        Some("3"),
        "the merge stamp's ISNO"
    );
    let rem = cell(tran, r, "TRAN_REM").unwrap_or_default();
    assert!(rem.contains("Merged from 2"), "provenance recorded: {rem}");
}

// --- merged TRAN carries the record-link characters (#995) ------------------
//
// Without TRAN_RCON, Rule 16 cannot split a concatenated code, so a merge of two
// valid deliveries using `B+D` came out failing it.

/// One synthesised-metadata delivery at 4.2 whose `SAMP_TYPE` is the concatenated
/// `B+D`, each part defined in ABBR — valid on its own.
fn concatenated_code_delivery(loca: &str) -> ParsedFile {
    use laterite_ags4_emit::{Cell, DictVersion, EmitMode, EmitOpts, GroupInput, emit_ags4};
    let group = |code: &str, headings: &[&str], rows: Vec<Vec<&str>>| GroupInput {
        code: code.to_string(),
        headings: headings.iter().map(|h| (*h).to_string()).collect(),
        units: None,
        types: None,
        rows: rows
            .into_iter()
            .map(|r| r.into_iter().map(|c| Cell::Text(c.to_string())).collect())
            .collect(),
    };
    let groups = [
        group("PROJ", &["PROJ_ID"], vec![vec!["P1"]]),
        group(
            "ABBR",
            &["ABBR_HDNG", "ABBR_CODE", "ABBR_DESC"],
            vec![
                vec!["SAMP_TYPE", "B", "Bulk disturbed sample"],
                vec!["SAMP_TYPE", "D", "Small disturbed sample"],
            ],
        ),
        group("LOCA", &["LOCA_ID"], vec![vec![loca]]),
        group(
            "SAMP",
            &["LOCA_ID", "SAMP_TOP", "SAMP_REF", "SAMP_TYPE", "SAMP_ID"],
            vec![vec![loca, "1.00", "1", "B+D", ""]],
        ),
    ];
    // AutoFix: metadata synthesis runs in no other mode.
    let opts = EmitOpts {
        mode: EmitMode::AutoFix,
        edition: DictVersion::V4_2,
        tran: Some(TranStamp::new("1", "2026-01-01", "A", "B", "Draft")),
        synthesise_metadata: true,
        dict_rows: laterite_ags4_merge::DictRows::Keep,
        row_order: laterite_ags4_merge::RowOrder::Input,
    };
    let out = emit_ags4(&groups, &opts).unwrap();
    assert!(
        out.findings.is_empty(),
        "each input is valid on its own: {:?}",
        out.findings
    );
    parse_str(std::str::from_utf8(&out.bytes).unwrap()).unwrap()
}

fn strict_merge_opts() -> MergeOpts {
    MergeOpts {
        edition: laterite_ags4_emit::DictVersion::V4_2,
        emit_mode: laterite_ags4_emit::EmitMode::Strict,
        tran: Some(TranStamp::new("2", "2026-01-02", "A", "B", "Draft")),
        ..Default::default()
    }
}

#[test]
fn merged_tran_carries_record_link_characters() {
    let files = [
        concatenated_code_delivery("BH1"),
        concatenated_code_delivery("BH2"),
    ];
    // Strict refuses any error-severity finding, Rule 16 included — so Ok IS
    // the "merged file validates" assertion.
    let res = merge_parsed(&files, &strict_merge_opts()).expect("the merge must validate");
    let out = parse_str(std::str::from_utf8(&res.bytes).unwrap()).unwrap();
    let tran = &out.groups["TRAN"];
    let r = &tran.rows[0];
    assert_eq!(cell(tran, r, "TRAN_DLIM").as_deref(), Some("|"));
    assert_eq!(cell(tran, r, "TRAN_RCON").as_deref(), Some("+"));
}

#[test]
fn merged_tran_record_link_characters_match_build() {
    // Merge writes the two characters itself rather than sharing emit's; this is
    // what stops the copies drifting. The input's TRAN comes from emit's own
    // synthesiser, so compare the merged cells against it.
    let input = concatenated_code_delivery("BH1");
    let built = &input.groups["TRAN"];
    let res = merge_parsed(std::slice::from_ref(&input), &strict_merge_opts()).unwrap();
    let out = parse_str(std::str::from_utf8(&res.bytes).unwrap()).unwrap();
    let merged = &out.groups["TRAN"];
    for h in ["TRAN_DLIM", "TRAN_RCON"] {
        assert_eq!(
            cell(merged, &merged.rows[0], h),
            cell(built, &built.rows[0], h),
            "{h}: merge and build must stamp the same character"
        );
    }
}
