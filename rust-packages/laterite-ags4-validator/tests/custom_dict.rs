//! End-to-end coverage for the `--dict` custom-dictionary overlay (laterite-dev#568 Phase 3).
//!
//! Proves the whole arc a client wants: a bespoke group hung off a standard one
//! (`XTRA` off `SAMP`, borrowing the standard `SAMP_ID` KEY) is UNKNOWN to the
//! bundled dictionary — and flagged — but becomes a first-class group once the
//! same delivery is validated against the custom dictionary, in either the `.ags`
//! or JSON spelling of that dictionary.

use std::path::{Path, PathBuf};

use laterite_ags4_validator::{
    CheckOptions, DictResolution, DictVersion, check_file,
    overlay::{self, BaseSpec, DictFormat},
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/custom_dict")
        .join(name)
}

fn parse_fixture_dict(name: &str) -> overlay::CustomDict {
    let bytes = std::fs::read(fixture(name)).expect("read dict fixture");
    overlay::parse_dict(
        &bytes,
        DictFormat::Auto,
        CheckOptions::default().encoding,
        BaseSpec::Auto,
        name,
    )
    .expect("dict parses")
}

/// Findings on the delivery that reference the bespoke `XTRA` group.
fn xtra_findings(opts: &CheckOptions) -> usize {
    let found = check_file(&fixture("delivery_with_xtra.ags"), opts).expect("validates");
    found
        .values()
        .flatten()
        .filter(|f| f.group == "XTRA" || f.desc.contains("XTRA"))
        .count()
}

#[test]
fn additive_dict_detects_latest_base_without_replacement() {
    // The B2 regression guard: a purely-additive dict overlays the latest edition
    // and never silently becomes a replacement.
    let d = parse_fixture_dict("xtra.dict.json");
    assert_eq!(d.base_version, DictVersion::V4_2);
    assert_eq!(d.resolution, DictResolution::StructuralBase);
    assert!(d.fall_through, "additive overlay must not discard the base");
}

#[test]
fn ags_and_json_dict_fixtures_converge() {
    let j = parse_fixture_dict("xtra.dict.json");
    let a = parse_fixture_dict("xtra.dict.ags");
    assert_eq!(
        j.hash, a.hash,
        "the .ags and JSON twins are the same dictionary"
    );
}

#[test]
fn overlay_makes_a_bespoke_group_valid() {
    let mut with = CheckOptions::default();
    with.custom_dict = Some(parse_fixture_dict("xtra.dict.json"));
    with.include_warnings = true;
    with.include_fyi = true;
    let mut without = CheckOptions::default();
    without.include_warnings = true;
    without.include_fyi = true;

    let without_n = xtra_findings(&without);
    let with_n = xtra_findings(&with);
    assert!(
        without_n > 0,
        "the bundled dictionary must flag the unknown XTRA group"
    );
    assert_eq!(
        with_n, 0,
        "the overlay makes XTRA a recognised group ({with_n} residual XTRA findings)"
    );
}

/// `fix` judges a file against the dictionary it was told to use, as `check` does
/// (#1306). The delivery repeats one `XTRA` row word for word. Only the custom
/// dictionary gives `XTRA` a KEY, so only with it is the repeat a Rule 10a
/// duplicate with a fix; the bundled dictionary has no KEY to compare on.
#[test]
fn fix_uses_the_custom_dictionary_it_is_given() {
    use laterite_ags4_validator::{CodeRewrite, DateMismatchMode, FixKind, fix_document_directed};

    let raw = std::fs::read(fixture("delivery_with_xtra_twice.ags")).expect("read delivery");
    let fix = |opts: &CheckOptions| {
        fix_document_directed(
            &raw,
            opts,
            false,
            None,
            &[],
            &CodeRewrite::default(),
            DateMismatchMode::Values,
        )
        .expect("fixes")
    };
    let mut without = CheckOptions::default();
    without.include_warnings = true;
    let mut with = without.clone();
    with.custom_dict = Some(parse_fixture_dict("xtra.dict.ags"));

    let plain = fix(&without);
    assert!(plain.applied.is_empty(), "{:?}", plain.applied);

    let custom = fix(&with);
    let kinds: Vec<_> = custom.applied.iter().map(|f| (f.kind, f.line)).collect();
    assert_eq!(kinds, vec![(FixKind::RemoveDuplicateRow, Some(26))]);
    // The residual is judged against the same dictionary, so XTRA is known there.
    let xtra = custom
        .residual
        .values()
        .flatten()
        .filter(|f| f.group == "XTRA" || f.desc.contains("XTRA"))
        .count();
    assert_eq!(xtra, 0, "{:?}", custom.residual);
}
