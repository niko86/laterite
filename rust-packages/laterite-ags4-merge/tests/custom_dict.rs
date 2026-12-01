//! A custom dictionary is the dictionary for the whole merge (#1305).
//!
//! `lat merge --dict` used to parse the dictionary and then merge against the
//! bundled edition, so a user-defined group the dictionary keys was merged as
//! if it had no KEY. Each test here merges the same inputs with and without
//! the dictionary and asserts the two results differ: a test that only checks
//! a file was written passed while the dictionary was being dropped.

use laterite_ags4_merge::{MergeOpts, MergeResult, merge_parsed, merge_parsed_in};
use laterite_ags4_parse::{ParsedFile, parse_bytes, resolve_encoding};
use laterite_ags4_validator::Dictionary;
use laterite_ags4_validator::overlay::{BaseSpec, DictFormat, OwnedDelta, parse_dict};

fn fixture(name: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-validator/tests/fixtures/custom_dict")
        .join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn parsed(name: &str) -> ParsedFile {
    parse_bytes(&fixture(name), resolve_encoding(None).unwrap()).unwrap()
}

/// `xtra.dict.json`: a bespoke `XTRA` group under `SAMP`, keyed on the SAMP
/// chain plus `XTRA_NO`.
fn xtra_delta() -> OwnedDelta {
    parse_dict(
        &fixture("xtra.dict.json"),
        DictFormat::Auto,
        resolve_encoding(None).unwrap(),
        BaseSpec::Auto,
        "xtra",
    )
    .unwrap()
    .build_delta()
    .unwrap()
}

fn text(r: &MergeResult) -> String {
    String::from_utf8(r.bytes.clone()).unwrap()
}

/// The `XTRA` section of a merged file, from its GROUP line to the next one.
fn xtra_section(r: &MergeResult) -> String {
    let t = text(r);
    let start = t.find("\"GROUP\",\"XTRA\"").expect("an XTRA group");
    let rest = &t[start + 1..];
    let end = rest.find("\"GROUP\"").map_or(rest.len(), |i| i);
    t[start..=start + end].to_string()
}

#[test]
fn the_dictionary_keys_a_user_defined_group_so_a_revised_row_is_one_row() {
    let files = [parsed("xtra_rev_a.ags"), parsed("xtra_rev_b.ags")];
    let opts = MergeOpts::default();

    // Without it XTRA has no KEY, so the two revisions of one test are two
    // rows and nothing reads as revised.
    let bare = merge_parsed(&files, &opts).unwrap();
    assert_eq!(xtra_section(&bare).matches("\"DATA\"").count(), 2);
    assert!(!bare.revisions.iter().any(|r| r.group == "XTRA"));

    let delta = xtra_delta();
    let with = merge_parsed_in(&files, &opts, &Dictionary::layered(&delta)).unwrap();
    assert_eq!(
        xtra_section(&with).matches("\"DATA\"").count(),
        1,
        "{}",
        xtra_section(&with)
    );
    let rev = with
        .revisions
        .iter()
        .find(|r| r.group == "XTRA")
        .expect("the later file revised the XTRA row");
    assert_eq!(rev.changed, vec!["XTRA_VAL".to_string()]);
    assert_eq!(rev.winner_file, 1);
}

#[test]
fn the_dictionary_orders_a_user_defined_groups_columns() {
    // The later revision lists XTRA_REM before XTRA_VAL; merged first, it
    // sets the union's order. Only a dictionary that knows XTRA can say that
    // is not the order Rule 7 wants.
    let files = [parsed("xtra_rev_b.ags"), parsed("xtra_rev_a.ags")];
    let opts = MergeOpts::default();
    let heading = |r: &MergeResult| {
        xtra_section(r)
            .lines()
            .find(|l| l.starts_with("\"HEADING\""))
            .unwrap()
            .to_string()
    };

    let bare = merge_parsed(&files, &opts).unwrap();
    assert!(
        heading(&bare).ends_with("\"XTRA_REM\",\"XTRA_VAL\""),
        "{}",
        heading(&bare)
    );

    let delta = xtra_delta();
    let with = merge_parsed_in(&files, &opts, &Dictionary::layered(&delta)).unwrap();
    assert!(
        heading(&with).ends_with("\"XTRA_VAL\",\"XTRA_REM\""),
        "{}",
        heading(&with)
    );
}

#[test]
fn a_revised_parent_names_the_child_the_dictionary_hangs_off_it() {
    // SAMP_REM differs between the two files, so SAMP is revised; only the
    // dictionary knows XTRA, present in both, is SAMP's child.
    let a = String::from_utf8(fixture("xtra_rev_a.ags")).unwrap();
    let b = a.replace("first look", "second look");
    let enc = resolve_encoding(None).unwrap();
    let files = [
        parse_bytes(a.as_bytes(), enc).unwrap(),
        parse_bytes(b.as_bytes(), enc).unwrap(),
    ];
    let opts = MergeOpts::default();
    let children_of_samp = |r: &MergeResult| {
        r.warnings
            .iter()
            .find(|w| {
                w.kind == "parent_revised_check_children" && w.group.as_deref() == Some("SAMP")
            })
            .map(|w| w.message.contains("XTRA"))
    };

    // Bare, SAMP has no child in the merge, so there is no warning at all.
    let bare = merge_parsed(&files, &opts).unwrap();
    assert_eq!(children_of_samp(&bare), None);

    let delta = xtra_delta();
    let with = merge_parsed_in(&files, &opts, &Dictionary::layered(&delta)).unwrap();
    assert_eq!(children_of_samp(&with), Some(true));
}
