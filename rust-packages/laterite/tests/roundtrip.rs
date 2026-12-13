//! Read → modify → write, through the public surface only.
//!
//! Deliberately uses nothing but `laterite::*`. If a test here needs an engine
//! crate to express itself, the facade has a hole — that is the point of not
//! importing one.

use laterite::ags4;

/// A minimal valid-ish AGS4 file. Written out longhand rather than generated,
/// so a change in how the writer quotes or orders things shows up as a diff
/// here rather than being regenerated into agreement with itself.
const SAMPLE: &str = concat!(
    "\"GROUP\",\"PROJ\"\r\n",
    "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"X\"\r\n",
    "\"DATA\",\"P1\",\"Old name\"\r\n",
    "\"GROUP\",\"LOCA\"\r\n",
    "\"HEADING\",\"LOCA_ID\",\"LOCA_TYPE\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"X\"\r\n",
    "\"DATA\",\"BH01\",\"CP\"\r\n",
    "\"DATA\",\"BH02\",\"CP\"\r\n",
);

/// A group declared with no DATA rows — itself a Rule 2 violation, which is why
/// no valid fixture can supply the empty-group case.
const NO_ROWS: &str = concat!(
    "\"GROUP\",\"LOCA\"\r\n",
    "\"HEADING\",\"LOCA_ID\",\"LOCA_TYPE\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"X\"\r\n",
);

/// A group whose HEADING row declares nothing, so its DATA row has no cells.
/// The only route to an empty [`ags4::Row`] through the public surface.
const NO_HEADINGS: &str = concat!(
    "\"GROUP\",\"LOCA\"\r\n",
    "\"HEADING\"\r\n",
    "\"UNIT\"\r\n",
    "\"TYPE\"\r\n",
    "\"DATA\"\r\n",
);

fn sample() -> ags4::Document {
    ags4::read_bytes(SAMPLE.as_bytes()).run().expect("reads")
}

#[test]
fn reads_groups_in_file_order() {
    let doc = sample();
    assert_eq!(doc.codes(), ["PROJ", "LOCA"]);
    assert_eq!(doc.len(), 2);
    assert!(doc.contains("LOCA"));
    assert!(!doc.contains("SAMP"));
}

#[test]
fn walks_headings_and_rows() {
    let doc = sample();
    let loca = doc.group("LOCA").expect("LOCA is present");
    assert_eq!(loca.code(), "LOCA");
    assert_eq!(loca.headings(), ["LOCA_ID", "LOCA_TYPE"]);
    assert_eq!(loca.types(), ["ID", "X"]);
    assert_eq!(loca.len(), 2);

    let ids: Vec<&str> = loca.rows().filter_map(|r| r.cell("LOCA_ID")).collect();
    assert_eq!(ids, ["BH01", "BH02"]);
}

/// `Rows` reports its length without being consumed — the property that makes
/// it usable for pre-sizing a collection.
#[test]
fn rows_is_an_exact_size_iterator() {
    let doc = sample();
    let loca = doc.group("LOCA").unwrap();
    assert_eq!(loca.rows().len(), 2);

    // Counted by walking to the end, because "it terminates" is half of what is
    // being claimed — but with a ceiling, so an iterator that never advances
    // fails HERE rather than spinning, which a bare `.count()` does.
    //
    // Note what this does not buy: a sweep still records `next` losing its
    // increment as a TIMEOUT rather than a failure, because
    // `walks_headings_and_rows` collects from `rows()` and hangs on the same
    // mutant, and one hung test holds the whole binary open however fast its
    // siblings fail. Bounding every consumer to change that would put a ceiling
    // in tests that are not about iteration, which reads worse than it repays —
    // and a timeout is still a kill, not a survivor.
    let mut seen = 0;
    for _ in loca.rows() {
        seen += 1;
        assert!(seen <= 100, "rows() did not terminate");
    }
    assert_eq!(seen, 2);
}

/// The remaining count goes DOWN as the iterator is stepped, and the values come
/// out in order.
///
/// The bounded walk above proves the iterator terminates on the right total; this
/// pins WHERE it is between steps, which is what `size_hint` promises a caller
/// pre-sizing a collection. Mutating `self.next += 1` to `*= 1` fails both, and
/// failed neither before (#377).
#[test]
fn stepping_rows_consumes_them() {
    let doc = sample();
    let loca = doc.group("LOCA").unwrap();
    let mut rows = loca.rows();

    assert_eq!(rows.len(), 2);
    assert_eq!(rows.next().unwrap().cell("LOCA_ID"), Some("BH01"));
    assert_eq!(rows.len(), 1, "the iterator did not advance");
    assert_eq!(rows.next().unwrap().cell("LOCA_ID"), Some("BH02"));
    assert_eq!(rows.len(), 0);
    assert!(rows.next().is_none(), "the iterator ran past its own end");
}

/// The `is_empty` half of every length accessor.
///
/// `len()` is asserted all over this file and `is_empty()` nowhere, so
/// `Document::is_empty`, `Group::is_empty` and `Row::is_empty` could each be
/// replaced by a constant (#377). Each needs BOTH answers to be reached, which is
/// the part that takes a fixture rather than a line.
#[test]
fn emptiness_is_asked_of_documents_groups_and_rows() {
    let mut doc = sample();

    // A document with groups, and then one without — `remove_group` is the only
    // way to reach the second state through the public surface.
    assert!(!doc.is_empty());
    assert!(doc.remove_group("PROJ"));
    assert!(doc.remove_group("LOCA"));
    assert!(doc.is_empty(), "every group was removed: {:?}", doc.codes());
    assert_eq!(doc.len(), 0);

    // A group with rows, and a group declared with none.
    let empty_doc = ags4::read_bytes(NO_ROWS.as_bytes()).run().expect("reads");
    let empty_group = empty_doc.group("LOCA").expect("LOCA is declared");
    assert!(empty_group.is_empty(), "the group has no DATA rows");
    assert_eq!(empty_group.len(), 0);
    assert!(empty_group.row(0).is_none());

    let full = sample();
    let loca = full.group("LOCA").unwrap();
    assert!(!loca.is_empty());

    // A row's own width — one cell per heading.
    let row = loca.row(0).unwrap();
    assert_eq!(row.len(), 2, "one cell per heading");
    assert!(!row.is_empty());

    // And a row with no cells at all. The first attempt at this test assumed that
    // was unreachable and asserted only the populated side, which left
    // `Row::is_empty -> false` alive. `NO_HEADINGS` parses.
    let bare = ags4::read_bytes(NO_HEADINGS.as_bytes())
        .run()
        .expect("reads");
    let bare_row = bare
        .group("LOCA")
        .expect("LOCA is declared")
        .row(0)
        .expect("the DATA row is there");
    assert_eq!(bare_row.len(), 0);
    assert!(bare_row.is_empty(), "a row with no headings has no cells");
}

/// `push_row` refuses a heading the group does not have — the counterpart of
/// `set_cell_refuses_what_it_cannot_do`, which covers only `set_cell`.
///
/// Its heading check was free: inverting the comparison inside it survived
/// (#377), because inverting `any(|x| x == h)` on a group with two headings is
/// true for every `h`, so the guard stops rejecting anything at all.
#[test]
fn push_row_refuses_a_heading_the_group_does_not_have() {
    let mut doc = sample();

    let err = doc
        .push_row("LOCA", &[("LOCA_TYPO", "x")])
        .expect_err("a heading that does not exist must be refused");
    assert_eq!(err.kind(), laterite::ErrorKind::InvalidArgument);
    assert!(
        err.to_string().contains("LOCA_TYPO"),
        "the message must name the heading it rejected: {err}"
    );

    // A real heading alongside a bogus one is still refused — the check is per
    // cell, not "did any of these look right".
    assert!(
        doc.push_row("LOCA", &[("LOCA_ID", "BH03"), ("LOCA_TYPO", "x")])
            .is_err()
    );
    assert_eq!(
        doc.group("LOCA").unwrap().len(),
        2,
        "a refused push must not have appended anything"
    );

    let err = doc
        .push_row("NOPE", &[("LOCA_ID", "BH03")])
        .expect_err("a group that does not exist must be refused");
    assert_eq!(err.kind(), laterite::ErrorKind::InvalidArgument);
}

/// The four `Debug` impls print SHAPE, never contents.
///
/// That is a deliberate choice — the module's own comment says a `dbg!` of a
/// document should not print a delivery — and nothing enforced it: all four
/// survived being stubbed to an empty rendering (#377). An empty rendering also
/// satisfies "does not leak", so the assertion has to be that each one is
/// informative AND that the cell values are absent.
#[test]
fn the_debug_renderings_show_shape_and_not_contents() {
    let doc = sample();
    let loca = doc.group("LOCA").unwrap();

    let rendered = format!("{doc:?}");
    assert!(rendered.starts_with("Document {"), "got: {rendered}");
    for field in ["groups", "codes", "source_bytes", "encoding", "sliced"] {
        assert!(rendered.contains(field), "{field} missing from: {rendered}");
    }
    assert!(
        !rendered.contains("BH01"),
        "a document's Debug must not print the delivery: {rendered}"
    );

    let rendered = format!("{loca:?}");
    assert!(rendered.starts_with("Group {"), "got: {rendered}");
    for field in ["code", "headings", "rows"] {
        assert!(rendered.contains(field), "{field} missing from: {rendered}");
    }
    assert!(rendered.contains("LOCA"), "got: {rendered}");
    assert!(!rendered.contains("BH01"), "got: {rendered}");

    let rendered = format!("{:?}", loca.row(0).unwrap());
    assert!(rendered.starts_with("Row {"), "got: {rendered}");
    assert!(rendered.contains("cells"), "got: {rendered}");
    assert!(
        !rendered.contains("BH01"),
        "a row's Debug must not print its own cells: {rendered}"
    );

    let rendered = format!("{:?}", loca.rows());
    assert!(rendered.starts_with("Rows {"), "got: {rendered}");
    for field in ["group", "remaining"] {
        assert!(rendered.contains(field), "{field} missing from: {rendered}");
    }
    assert!(!rendered.contains("BH01"), "got: {rendered}");
}

#[test]
fn a_missing_heading_reads_as_none_not_empty() {
    let doc = sample();
    let row = doc.group("LOCA").unwrap().row(0).unwrap();
    assert_eq!(row.cell("LOCA_ID"), Some("BH01"));
    assert_eq!(
        row.cell("LOCA_NATE"),
        None,
        "an absent heading and a heading holding an empty string are different \
         facts about a delivery, and the API must not conflate them"
    );
}

#[test]
fn set_cell_changes_one_value() {
    let mut doc = sample();
    doc.set_cell("PROJ", 0, "PROJ_NAME", "New name").unwrap();
    let v = doc.group("PROJ").unwrap().row(0).unwrap().cell("PROJ_NAME");
    assert_eq!(v, Some("New name"));
}

#[test]
fn set_cell_refuses_what_it_cannot_do() {
    let mut doc = sample();
    for (group, row, heading) in [
        ("NOPE", 0, "PROJ_NAME"),
        ("PROJ", 99, "PROJ_NAME"),
        ("PROJ", 0, "PROJ_TYPO"),
    ] {
        let err = doc
            .set_cell(group, row, heading, "x")
            .expect_err("must refuse");
        assert_eq!(
            err.kind(),
            laterite::ErrorKind::InvalidArgument,
            "{group}/{row}/{heading}"
        );
    }
}

#[test]
fn push_row_appends_and_fills_unnamed_headings() {
    let mut doc = sample();
    doc.push_row("LOCA", &[("LOCA_ID", "BH03")]).unwrap();
    let loca = doc.group("LOCA").unwrap();
    assert_eq!(loca.len(), 3);
    let added = loca.row(2).unwrap();
    assert_eq!(added.cell("LOCA_ID"), Some("BH03"));
    assert_eq!(
        added.cell("LOCA_TYPE"),
        Some(""),
        "an unnamed heading is written empty, not omitted — a short row is a \
         Rule 4 violation and the writer would emit it"
    );
}

#[test]
fn remove_group_drops_it_from_order_too() {
    let mut doc = sample();
    assert!(doc.remove_group("LOCA"));
    assert!(!doc.remove_group("LOCA"), "second removal is a no-op");
    assert_eq!(doc.codes(), ["PROJ"]);
}

#[test]
fn writes_ags4_that_reads_back_identically() {
    let mut doc = sample();
    doc.set_cell("PROJ", 0, "PROJ_NAME", "Round trip").unwrap();

    let written = ags4::write(&doc).to_bytes().expect("writes");
    let back = ags4::read_bytes(written.bytes()).run().expect("re-reads");

    assert_eq!(
        back.group("PROJ")
            .unwrap()
            .row(0)
            .unwrap()
            .cell("PROJ_NAME"),
        Some("Round trip"),
        "the edit survives a write/read cycle"
    );
    assert_eq!(
        back.group("LOCA").unwrap().len(),
        2,
        "untouched data survives too"
    );
}

/// No `TRAN` unless the caller states one — the writer does not invent a claim
/// about who transferred what to whom.
#[test]
fn tran_is_absent_until_stated_and_present_after() {
    let doc = sample();

    let plain = ags4::write(&doc).to_bytes().unwrap();
    let plain_doc = ags4::read_bytes(plain.bytes()).run().unwrap();
    assert!(
        !plain_doc.contains("TRAN"),
        "a TRAN nobody supplied would be a fabricated provenance record"
    );

    let stamped = ags4::write(&doc)
        .transmission("1", "2026-08-01", "Producer", "Recipient", "Final")
        .to_bytes()
        .unwrap();
    let stamped_doc = ags4::read_bytes(stamped.bytes()).run().unwrap();
    let tran = stamped_doc.group("TRAN").expect("TRAN was stated");
    assert_eq!(tran.row(0).unwrap().cell("TRAN_PROD"), Some("Producer"));
}

#[test]
fn synthesise_metadata_derives_the_type_catalogue_and_can_be_turned_off() {
    let doc = sample();

    let with = ags4::read_bytes(ags4::write(&doc).to_bytes().unwrap().bytes())
        .run()
        .unwrap();
    assert!(
        with.contains("TYPE"),
        "the TYPE catalogue is derived from the types in use: {:?}",
        with.codes()
    );

    let without = ags4::read_bytes(
        ags4::write(&doc)
            .synthesise_metadata(false)
            .to_bytes()
            .unwrap()
            .bytes(),
    )
    .run()
    .unwrap();
    assert!(
        !without.contains("TYPE"),
        "turning it off has to actually reach the engine: {:?}",
        without.codes()
    );
}

/// UNIT is synthesised only when a unit is actually used — not unconditionally.
///
/// Worth pinning, because the obvious expectation ("metadata synthesis emits
/// UNIT and TYPE") is wrong and the reason is not obvious: a group with no DATA
/// rows is itself a Rule 2 error, so minting an empty UNIT catalogue would trade
/// a Rule 15 finding for a Rule 2 one and call that synthesis.
#[test]
fn unit_catalogue_appears_only_when_a_unit_is_in_use() {
    const UNITLESS: &str = concat!(
        "\"GROUP\",\"PROJ\"\r\n",
        "\"HEADING\",\"PROJ_ID\"\r\n",
        "\"UNIT\",\"\"\r\n",
        "\"TYPE\",\"ID\"\r\n",
        "\"DATA\",\"P1\"\r\n",
    );
    const WITH_UNIT: &str = concat!(
        "\"GROUP\",\"LOCA\"\r\n",
        "\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\"\r\n",
        "\"UNIT\",\"\",\"m\"\r\n",
        "\"TYPE\",\"ID\",\"2DP\"\r\n",
        "\"DATA\",\"BH01\",\"12.50\"\r\n",
    );

    for (src, expect_unit) in [(UNITLESS, false), (WITH_UNIT, true)] {
        let doc = ags4::read_bytes(src.as_bytes()).run().unwrap();
        let out = ags4::read_bytes(ags4::write(&doc).to_bytes().unwrap().bytes())
            .run()
            .unwrap();
        assert_eq!(
            out.contains("UNIT"),
            expect_unit,
            "expected UNIT present={expect_unit}, got {:?}",
            out.codes()
        );
    }
}

#[test]
fn unknown_edition_and_encoding_are_named_not_swallowed() {
    let doc = sample();
    let err = ags4::write(&doc).edition("9.9").to_bytes().unwrap_err();
    assert_eq!(err.kind(), laterite::ErrorKind::BadDictionary);
    assert!(
        err.to_string().contains("9.9"),
        "the message must name what was rejected: {err}"
    );

    let err = ags4::read_bytes(SAMPLE.as_bytes())
        .encoding("klingon-1")
        .run()
        .unwrap_err();
    assert_eq!(err.kind(), laterite::ErrorKind::InvalidArgument);
}

#[test]
fn editions_are_reported_and_usable() {
    let all = ags4::editions();
    assert!(!all.is_empty(), "zero is a bad witness");
    let doc = sample();
    for edition in all {
        ags4::write(&doc)
            .edition(edition)
            .to_bytes()
            .unwrap_or_else(|e| panic!("edition {edition} was advertised but rejected: {e}"));
    }
}

#[test]
fn a_duplicate_heading_is_refused_by_default_and_recoverable_on_request() {
    const DUPED: &str = concat!(
        "\"GROUP\",\"LOCA\"\r\n",
        "\"HEADING\",\"LOCA_ID\",\"LOCA_ID\"\r\n",
        "\"UNIT\",\"\",\"\"\r\n",
        "\"TYPE\",\"ID\",\"ID\"\r\n",
        "\"DATA\",\"BH01\",\"BH02\"\r\n",
    );
    // The group is refused rather than read with a column silently dropped;
    // the file still opens (#1440).
    let doc = ags4::read_bytes(DUPED.as_bytes()).run().unwrap();
    assert!(doc.group("LOCA").is_none());
    assert!(
        doc.refusal("LOCA").is_some(),
        "read must refuse rather than silently drop a column"
    );

    let doc = ags4::read_bytes(DUPED.as_bytes())
        .recover_duplicate_headings(true)
        .run()
        .expect("recovery was requested");
    let loca = doc.group("LOCA").unwrap();
    assert_eq!(
        loca.headings().len(),
        2,
        "both columns survive recovery: {:?}",
        loca.headings()
    );
}

/// A recovered group is written under the file's own headings, as the Python
/// and Node `.text` write it: `LOCA_ID__2` is a name the read gave the repeat,
/// not a heading the file has (#1416). A file whose headings really are `A`
/// and `A__2` keeps both, since nothing about it was recovered.
#[test]
fn write_puts_a_recovered_group_back_under_the_files_own_headings() {
    const DUPED: &str = concat!(
        "\"GROUP\",\"LOCA\"\r\n",
        "\"HEADING\",\"LOCA_ID\",\"LOCA_ID\",\"LOCA_REM\",\"LOCA_REM__2\"\r\n",
        "\"UNIT\",\"\",\"\",\"\",\"\"\r\n",
        "\"TYPE\",\"ID\",\"ID\",\"X\",\"X\"\r\n",
        "\"DATA\",\"BH01\",\"BH02\",\"a\",\"b\"\r\n",
    );
    let doc = ags4::read_str(DUPED)
        .recover_duplicate_headings(true)
        .run()
        .expect("recovery was requested");
    assert_eq!(
        doc.group("LOCA").unwrap().headings(),
        ["LOCA_ID", "LOCA_ID__2", "LOCA_REM", "LOCA_REM__2"]
    );
    let written = ags4::write(&doc)
        .mode(ags4::WriteMode::Report)
        .synthesise_metadata(false)
        .to_bytes()
        .unwrap();
    let text = std::str::from_utf8(written.bytes()).unwrap();
    assert!(
        text.contains(
            "\"HEADING\",\"LOCA_ID\",\"LOCA_ID\",\"LOCA_REM\",\"LOCA_REM__2\"\r\n\
             \"UNIT\",\"\",\"\",\"\",\"\"\r\n\
             \"TYPE\",\"ID\",\"ID\",\"X\",\"X\"\r\n\
             \"DATA\",\"BH01\",\"BH02\",\"a\",\"b\"\r\n"
        ),
        "{text}"
    );
}

/// A file whose LOCA repeats a heading between two groups that do not.
const MIXED: &str = concat!(
    "\"GROUP\",\"PROJ\"\r\n",
    "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"X\"\r\n",
    "\"DATA\",\"P1\",\"Demo\"\r\n",
    "\"GROUP\",\"LOCA\"\r\n",
    "\"HEADING\",\"LOCA_ID\",\"LOCA_ID\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"ID\"\r\n",
    "\"DATA\",\"BH01\",\"BH02\"\r\n",
    "\"GROUP\",\"SAMP\"\r\n",
    "\"HEADING\",\"LOCA_ID\",\"SAMP_TOP\"\r\n",
    "\"UNIT\",\"\",\"m\"\r\n",
    "\"TYPE\",\"ID\",\"2DP\"\r\n",
    "\"DATA\",\"BH01\",\"0.50\"\r\n",
);

/// #1296. `only` names the groups the caller wants, so a HEADING row repeated in
/// a group it did not name is no reason to withhold the ones it did. Naming the
/// bad group is still refused, as the same error a whole read gives for it.
#[test]
fn only_reads_the_named_groups_beside_one_that_repeats_a_heading() {
    let whole = ags4::read_str(MIXED)
        .run()
        .unwrap()
        .refusal("LOCA")
        .expect("LOCA repeats a heading");

    let doc = ags4::read_str(MIXED)
        .only(["SAMP", "PROJ"])
        .run()
        .expect("neither named group repeats a heading");
    assert_eq!(doc.codes(), ["PROJ", "SAMP"], "file order, LOCA left out");
    let samp = doc.group("SAMP").unwrap();
    assert_eq!(samp.row(0).unwrap().cell("SAMP_TOP"), Some("0.50"));

    let named = ags4::read_str(MIXED)
        .only(["PROJ", "LOCA"])
        .run()
        .unwrap_err();
    assert_eq!(named.kind(), whole.kind());
    assert_eq!(format!("{named:#}"), format!("{whole:#}"));
}

/// #1440. A whole read refuses only the group that repeats a heading, as the
/// Python and Node reads do: the others read, and `refusal` says why the one
/// set aside was. Writing the document back would drop that group without a
/// word, so every writer refuses it until the caller removes the group.
#[test]
fn a_whole_read_sets_aside_only_the_group_that_repeats_a_heading() {
    let mut doc = ags4::read_str(MIXED)
        .run()
        .expect("only LOCA repeats a heading");
    assert_eq!(doc.codes(), ["PROJ", "SAMP"], "file order, LOCA set aside");
    assert_eq!(doc.refused(), ["LOCA"]);
    assert!(doc.group("LOCA").is_none());
    let samp = doc.group("SAMP").unwrap();
    assert_eq!(samp.row(0).unwrap().cell("SAMP_TOP"), Some("0.50"));

    let why = doc.refusal("LOCA").expect("LOCA was set aside");
    assert_eq!(why.kind(), laterite::ErrorKind::Other);
    assert_eq!(why.exit_code(), 6, "as `lat read` exits for it");
    let msg = format!("{why:#}");
    assert!(msg.contains("LOCA") && msg.contains("LOCA_ID"), "{msg}");
    assert!(doc.refusal("SAMP").is_none());
    assert!(doc.refusal("GEOL").is_none(), "not in the file at all");

    for (door, err) in [
        (
            "write",
            ags4::write(&doc).to_bytes().map(|_| ()).unwrap_err(),
        ),
        (
            "build_document",
            ags4::build_document(&doc).run().map(|_| ()).unwrap_err(),
        ),
        (
            "build_unchecked_document",
            ags4::build_unchecked_document(&doc)
                .run()
                .map(|_| ())
                .unwrap_err(),
        ),
    ] {
        assert_eq!(format!("{err:#}"), msg, "{door}");
    }

    assert!(doc.remove_group("LOCA"), "the file held it");
    assert!(doc.refused().is_empty());
    assert!(doc.refusal("LOCA").is_none());
    ags4::write(&doc)
        .mode(ags4::WriteMode::Report)
        .to_bytes()
        .expect("LOCA was removed deliberately");
}

/// A file with no repeated heading reads through `only` as it reads whole and
/// is then filtered: the same groups, in the same order, with the same cells.
#[test]
fn only_on_a_sound_file_is_the_whole_read_filtered() {
    let whole = sample();
    let doc = ags4::read_str(SAMPLE).only(["LOCA"]).run().unwrap();
    assert_eq!(doc.codes(), ["LOCA"]);
    let (got, want) = (doc.group("LOCA").unwrap(), whole.group("LOCA").unwrap());
    assert_eq!(got.headings(), want.headings());
    assert_eq!(got.units(), want.units());
    assert_eq!(got.types(), want.types());
    assert_eq!(got.len(), want.len());
    for i in 0..want.len() {
        for heading in want.headings() {
            assert_eq!(
                got.row(i).unwrap().cell(heading),
                want.row(i).unwrap().cell(heading)
            );
        }
    }
    // A group the file does not hold is still simply absent.
    let none = ags4::read_str(SAMPLE).only(["GEOL"]).run().unwrap();
    assert!(none.codes().is_empty());
}

/// #776. `PROJ_NAME` was one authored value and lost its quotes, so the comma
/// AGS4 Rule 5 reserves as a separator split it in two — and the second half
/// binds to no heading at all.
///
/// Before the guard this read returned `Old` and threw `name` away, and every
/// downstream step then agreed the file was fine: the shortened row still
/// satisfies Rule 4, so it validates clean and certifies clean over a value that
/// is no longer there. The refusal is the only place that can tell.
#[test]
fn a_row_with_more_fields_than_headings_is_refused_by_default() {
    const AMBIGUOUS: &str = concat!(
        "\"GROUP\",\"PROJ\"\r\n",
        "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
        "\"UNIT\",\"\",\"\"\r\n",
        "\"TYPE\",\"ID\",\"X\"\r\n",
        "\"DATA\",\"P1\",Old, name\r\n",
    );
    let err = ags4::read_bytes(AMBIGUOUS.as_bytes()).run().unwrap_err();
    // Not `NotAgs4`: the file parses, and is refused because it cannot be read
    // faithfully, which `lat read` exits 6 for (#1344).
    assert_eq!(err.kind(), laterite::ErrorKind::Other);
    // `{:#}` is the form documented to append the cause; the terse `{}` stays a
    // wrapper's job. The detail a reader has to act on lives there.
    let msg = format!("{err:#}");
    assert!(
        msg.contains("PROJ") && msg.contains("line 5"),
        "the cause must name the group and the line: {msg}"
    );
    // This crate's option, not the read codec's, which no caller of this
    // crate can type (#1417).
    assert!(
        msg.ends_with("Re-read with truncate_excess_fields(true) to discard them deliberately."),
        "{msg}"
    );

    // The opt-out is the pre-#776 behaviour, and it is lossy on purpose: `name`
    // is gone and `PROJ_NAME` reads as a complete-looking `Old`.
    let doc = ags4::read_bytes(AMBIGUOUS.as_bytes())
        .truncate_excess_fields(true)
        .run()
        .expect("truncation was requested");
    let proj = doc.group("PROJ").unwrap();
    let row = proj.row(0).unwrap();
    assert_eq!(row.cell("PROJ_NAME"), Some("Old"));
}

/// A file in AGS3's own syntax, as `validate` sees it.
const AGS3: &str = concat!(
    "\"**PROJ\"\r\n",
    "\"*PROJ_ID\",\"*PROJ_NAME\"\r\n",
    "\"<UNITS>\",\"\"\r\n",
    "\"P1\",\"An AGS3 file\"\r\n",
);

/// #1373. The read codec reports an AGS3 file as a malformed one, so `read`
/// called it `NotAgs4` where `validate`, Python and Node all say
/// `UnsupportedEdition`. Every door that reads through the codec now asks.
#[test]
fn an_ags3_file_is_refused_as_an_unsupported_edition() {
    for (door, err) in [
        ("read_str", ags4::read_str(AGS3).run().unwrap_err()),
        ("read_bytes", ags4::read_bytes(AGS3).run().unwrap_err()),
        (
            "only",
            ags4::read_str(AGS3).only(["PROJ"]).run().unwrap_err(),
        ),
    ] {
        assert_eq!(
            err.kind(),
            laterite::ErrorKind::UnsupportedEdition,
            "{door}"
        );
        assert_eq!(err.exit_code(), 4, "{door}");
    }
    let validated = ags4::validate_str(AGS3).run().unwrap_err();
    assert_eq!(validated.kind(), laterite::ErrorKind::UnsupportedEdition);
}

/// #1376. A file with no GROUP row read as a document with no groups, where
/// `validate` and every other surface's `read` refuse it as not AGS4.
#[test]
fn a_file_with_no_group_row_is_refused_as_not_ags4() {
    for (input, why) in [
        ("", "empty"),
        ("   \r\n\r\n", "blank lines"),
        ("hello\r\n", "text"),
    ] {
        for (door, result) in [
            ("read_str", ags4::read_str(input).run()),
            ("read_bytes", ags4::read_bytes(input).run()),
            (
                "read_reader",
                ags4::read_reader(input.as_bytes()).unwrap().run(),
            ),
            ("only", ags4::read_str(input).only(["PROJ"]).run()),
        ] {
            let err = result.expect_err(why);
            assert_eq!(err.kind(), laterite::ErrorKind::NotAgs4, "{door}: {why}");
            assert_eq!(err.exit_code(), 4, "{door}: {why}");
        }
    }
    // A file whose only group is set aside by `only` still reads, as nothing.
    let only_a_repeat = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_ID\"\r\n";
    let doc = ags4::read_str(only_a_repeat).only(["PROJ"]).run().unwrap();
    assert!(doc.codes().is_empty());
}

#[test]
fn a_byte_the_named_encoding_does_not_decode_is_refused_not_replaced() {
    // 0xB0 alone is not UTF-8; it is the degree sign in windows-1252 (#1377).
    let src: &[u8] =
        b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P\xB0\"\r\n";
    for (door, result) in [
        ("read", ags4::read_bytes(src).run().map(|_| ())),
        (
            "read utf-8",
            ags4::read_bytes(src).encoding("utf-8").run().map(|_| ()),
        ),
        #[cfg(feature = "excel")]
        (
            "to_excel utf-8",
            ags4::to_excel_bytes(src)
                .encoding("utf-8")
                .run()
                .map(|_| ()),
        ),
    ] {
        let err = result.expect_err(door);
        assert_eq!(err.kind(), laterite::ErrorKind::NotAgs4, "{door}");
        assert_eq!(err.exit_code(), 4, "{door}");
    }
    let doc = ags4::read_bytes(src)
        .encoding("windows-1252")
        .run()
        .unwrap();
    let ids: Vec<&str> = doc
        .group("PROJ")
        .unwrap()
        .rows()
        .filter_map(|r| r.cell("PROJ_ID"))
        .collect();
    assert_eq!(ids, ["P\u{b0}"]);
}

/// #1382. `fix`, `diff` and `merge` decoded a byte that is not UTF-8 as
/// U+FFFD, and `fix` and `merge` wrote it into their output. Each refuses it
/// now as `read` does, named `utf-8` or not, and reads it once windows-1252 is
/// named. An empty file and an AGS3 one were refused already; held here too.
#[test]
fn fix_diff_and_merge_refuse_what_read_refuses() {
    let clean: &[u8] =
        b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n";
    let degree: &[u8] =
        b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P\xB0\"\r\n";
    for (what, bad, kind) in [
        ("not UTF-8", degree, laterite::ErrorKind::NotAgs4),
        ("empty", &b""[..], laterite::ErrorKind::NotAgs4),
        (
            "AGS3",
            AGS3.as_bytes(),
            laterite::ErrorKind::UnsupportedEdition,
        ),
    ] {
        for named in [None, Some("utf-8")] {
            let mut fix = ags4::fix_bytes(bad);
            let mut diff = ags4::diff_bytes(clean, bad);
            let mut merge = ags4::merge_bytes([clean, bad]);
            if let Some(label) = named {
                fix = fix.encoding(label);
                diff = diff.encoding(label);
                merge = merge.encoding(label);
            }
            for (door, result) in [
                ("fix", fix.run().map(|_| ())),
                ("diff", diff.run().map(|_| ())),
                ("merge", merge.run().map(|_| ())),
            ] {
                let err = result.expect_err(&format!("{door} {what} {named:?}"));
                assert_eq!(err.kind(), kind, "{door} {what} {named:?}: {err}");
                assert_eq!(err.exit_code(), 4, "{door} {what} {named:?}");
            }
        }
    }
    let fixed = ags4::fix_bytes(degree)
        .encoding("windows-1252")
        .run()
        .unwrap();
    assert!(fixed.text().contains("P\u{b0}"), "{}", fixed.text());
    let merged = ags4::merge_bytes([clean, degree])
        .encoding("windows-1252")
        .run()
        .unwrap();
    assert!(merged.text().contains("P\u{b0}"), "{}", merged.text());
    assert!(
        ags4::diff_bytes(clean, degree)
            .encoding("windows-1252")
            .run()
            .is_ok()
    );
}
