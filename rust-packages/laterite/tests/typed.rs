//! `ags4::read_typed`, the `typed` feature (#1443): a file as one struct per
//! group, rooted at its PROJ, and what that view leaves out.
#![cfg(feature = "typed")]

use std::path::PathBuf;

use laterite::ErrorKind;
use laterite::ags4::{
    self,
    typed::{GroupDrops, TypedValue},
};

fn input(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-xcheck/cases/inputs")
        .join(name)
}

#[test]
fn the_root_is_the_proj_row_with_every_group_under_its_parent() {
    let read = ags4::read_typed(input("typed_standard.ags"))
        .run()
        .expect("reads");
    let proj = read.root();
    assert_eq!(proj.proj_id.as_deref(), Some("P1"));
    let ids: Vec<_> = proj.locas.iter().map(|l| l.loca_id.as_deref()).collect();
    assert_eq!(ids, [Some("BH01"), Some("BH02")]);

    let bh01 = &proj.locas[0];
    assert_eq!(bh01.loca_gl, Some(12.5));
    // A date is ISO text: no date library reaches this crate's API.
    assert_eq!(bh01.loca_star.as_deref(), Some("2024-03-01T00:00:00"));
    let samp = &bh01.samps[0];
    assert_eq!(samp.samp_ublo, Some(25));
    // A record link is text, as `RL` is on every surface.
    assert_eq!(samp.samp_link.as_deref(), Some("SAMP|BH01|1.00"));
    assert_eq!(bh01.ispts[0].ispt_rock, Some(false));
    assert!(read.report().is_empty(), "nothing is left out of this file");
}

#[test]
fn bytes_and_text_read_as_a_path_does() {
    let path = input("typed_standard.ags");
    let bytes = std::fs::read(&path).expect("fixture");
    let text = String::from_utf8(bytes.clone()).expect("utf-8");
    let by_path = ags4::read_typed(&path).run().expect("path");
    assert_eq!(ags4::read_typed_bytes(bytes).run().expect("bytes"), by_path);
    assert_eq!(ags4::read_typed_str(text).run().expect("text"), by_path);
}

#[test]
fn a_custom_group_hangs_off_loca_typed_by_its_type_row() {
    let read = ags4::read_typed(input("typed_custom.ags"))
        .run()
        .expect("reads");
    let custom = &read.root().locas[0].custom;
    assert_eq!(
        custom.len(),
        2,
        "no shared KEY, so both find the first LOCA"
    );
    assert_eq!(custom[0].code(), "ZZTS");
    assert_eq!(custom[0].get("ZZTS_VAL"), Some(&TypedValue::Decimal(123.4)));
    assert_eq!(
        custom[0].get("ZZTS_WHEN"),
        Some(&TypedValue::Datetime("2024-03-01T00:00:00".into()))
    );
}

#[test]
fn the_report_lists_what_the_typed_view_leaves_out() {
    let read = ags4::read_typed(input("typed_orphans.ags"))
        .run()
        .expect("reads");
    let report = read.report();
    let codes: Vec<_> = report.groups().iter().map(GroupDrops::code).collect();
    assert_eq!(codes, ["PROJ", "SAMP"]);
    assert_eq!(report.group("PROJ").expect("PROJ").orphans(), [6]);
    assert_eq!(report.group("SAMP").expect("SAMP").orphans(), [19]);
    assert_eq!(read.root().locas[0].samps.len(), 1);

    let merged = ags4::read_typed(input("typed_merged.ags"))
        .run()
        .expect("reads");
    let loca = merged.report().group("LOCA").expect("LOCA");
    assert_eq!(
        loca.merged_rows()
            .iter()
            .map(|m| (m.line(), m.into()))
            .collect::<Vec<_>>(),
        [(13, 11)]
    );

    let nulled = ags4::read_typed(input("typed_nulled.ags"))
        .run()
        .expect("reads");
    let cells: Vec<_> = nulled
        .report()
        .group("LOCA")
        .expect("LOCA")
        .nulled_cells()
        .iter()
        .map(|c| (c.line(), c.heading(), c.value()))
        .collect();
    assert_eq!(
        cells,
        [
            (11, "LOCA_GL", "not a level"),
            (11, "LOCA_STAR", "not a date"),
            (12, "LOCA_STAR", "2024-13-45"),
        ]
    );

    let unknown = ags4::read_typed(input("typed_not_in_dictionary.ags"))
        .run()
        .expect("reads");
    assert_eq!(
        unknown
            .report()
            .group("LOCA")
            .expect("LOCA")
            .headings_not_in_dictionary(),
        ["LOCA_ZZXX"]
    );
}

#[test]
fn refusals_take_the_kinds_every_surface_shares() {
    let err = ags4::read_typed(input("typed_no_proj.ags"))
        .run()
        .expect_err("no PROJ");
    assert_eq!(err.kind(), ErrorKind::NoProj);
    assert_eq!((err.kind_str(), err.exit_code()), ("no_proj", 6));

    let err = ags4::read_typed(input("repeated_heading.ags"))
        .run()
        .expect_err("a repeated heading");
    assert_eq!((err.kind_str(), err.exit_code()), ("error", 6));

    let err = ags4::read_typed(input("excess_fields.ags"))
        .run()
        .expect_err("an excess-field row");
    assert_eq!((err.kind_str(), err.exit_code()), ("error", 6));
    let read = ags4::read_typed(input("excess_fields.ags"))
        .truncate_excess_fields(true)
        .run()
        .expect("truncated");
    assert_eq!(read.root().locas.len(), 2);

    let err = ags4::read_typed_bytes(Vec::new()).run().expect_err("empty");
    assert_eq!(err.kind(), ErrorKind::NotAgs4);
}

#[test]
fn the_other_roots_stand_beside_proj_with_their_children() {
    let read = ags4::read_typed(input("typed_roots.ags"))
        .run()
        .expect("reads");
    assert_eq!(read.root().proj_id.as_deref(), Some("P1"));
    let roots = read.roots();
    let refs: Vec<_> = roots.lbsg.iter().map(|g| g.lbsg_ref.as_deref()).collect();
    assert_eq!(refs, [Some("SCHED1"), Some("SCHED2")]);
    let tests: Vec<_> = roots.lbsg[0]
        .lbsts
        .iter()
        .map(|t| t.lbst_test.as_deref())
        .collect();
    assert_eq!(tests, [Some("MC")]);
    assert!(roots.lbsg[1].lbsts.is_empty());
    assert_eq!(roots.prem.len(), 1);
    assert_eq!(roots.stnd[0].stnd_ref.as_deref(), Some("BS 5930"));
    // Parentless by the dictionary, so never orphans; an LBST whose LBSG is
    // missing is one.
    let codes: Vec<_> = read
        .report()
        .groups()
        .iter()
        .map(GroupDrops::code)
        .collect();
    assert_eq!(codes, ["LBST"]);
    assert_eq!(read.report().group("LBST").expect("LBST").orphans(), [37]);
}

#[test]
fn the_roots_struct_has_a_field_for_every_root_core_builds() {
    // `Roots` is written by hand, so this holds it to the dictionary.
    assert_eq!(
        laterite_ags4_core::typed_read::root_codes(),
        ["LBSG", "PREM", "STND"]
    );
}
