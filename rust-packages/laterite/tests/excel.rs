//! AGS4 ↔ XLSX conversion, behind the `excel` feature.
//!
//! Public API only. The properties worth nailing down are the ones a converter
//! can get quietly wrong:
//!
//! - the UNIT/TYPE pseudo-rows must SURVIVE the workbook round trip — losing
//!   them still yields a plausible-looking file, just one whose typed columns
//!   have silently become text,
//! - declared TYPE formatting drives the way back: a spreadsheet holds numbers
//!   as floats, so `523145.10` only comes home under its `2DP` if the TYPE row
//!   made the trip and the re-formatter ran,
//! - the recovery and formatting knobs must actually reach the engine — a
//!   builder that dropped one would still compile and still convert,
//! - what cannot be converted errors under the kind the caller can act on.

#![cfg(feature = "excel")]

use std::fs;

use laterite::ErrorKind;
use laterite::ags4;

/// Two groups, three DATA rows. `LOCA_NATE` is `2DP` and its values are
/// deliberately NOT 2DP-formatted, so the round trip's formatting step is
/// observable rather than a no-op.
const DELIVERY: &str = concat!(
    "\"GROUP\",\"PROJ\"\r\n",
    "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"X\"\r\n",
    "\"DATA\",\"P1\",\"A site\"\r\n",
    "\r\n",
    "\"GROUP\",\"LOCA\"\r\n",
    "\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\"\r\n",
    "\"UNIT\",\"\",\"m\"\r\n",
    "\"TYPE\",\"ID\",\"2DP\"\r\n",
    "\"DATA\",\"BH01\",\"523145.1\"\r\n",
    "\"DATA\",\"BH02\",\"523200\"\r\n",
);

/// A group declaring the same heading twice — refused by default, exactly as
/// [`ags4::read`] refuses it, and for the same reason: read naively, the second
/// column silently overwrites the first.
const DOUBLED_HEADING: &str = concat!(
    "\"GROUP\",\"PROJ\"\r\n",
    "\"HEADING\",\"PROJ_ID\",\"PROJ_ID\"\r\n",
    "\"UNIT\",\"\",\"\"\r\n",
    "\"TYPE\",\"ID\",\"ID\"\r\n",
    "\"DATA\",\"P1\",\"P2\"\r\n",
);

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("laterite-excel-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_round_trip_reformats_typed_columns() {
    let workbook = ags4::to_excel_bytes(DELIVERY).run().unwrap();
    assert_eq!(workbook.sheets_written(), 2);
    assert_eq!(workbook.rows_written(), 3);
    assert!(workbook.warnings().is_empty(), "{:?}", workbook.warnings());

    let back = ags4::from_excel_bytes(workbook.bytes()).run().unwrap();
    assert_eq!(back.sheets_written(), 2);
    assert_eq!(back.rows_written(), 3);
    // The 2DP TYPE survived the trip AND drove the re-format — `523145.1`
    // comes home canonical. Both values, so a formatter that only handled
    // fractional input would still fail here on the integer one.
    assert!(back.text().contains("\"523145.10\""), "{}", back.text());
    assert!(back.text().contains("\"523200.00\""), "{}", back.text());
    // The text and byte views are one value.
    assert_eq!(back.text().as_bytes(), back.bytes());
}

#[test]
fn numeric_formatting_can_be_declined() {
    let workbook = ags4::to_excel_bytes(DELIVERY).run().unwrap();
    let raw = ags4::from_excel_bytes(workbook.bytes())
        .format_numeric_columns(false)
        .run()
        .unwrap();
    // The spreadsheet held the float `523145.1`; declining the re-format keeps
    // it that way. This is the assertion that proves the knob reaches the
    // engine — with it dropped, the default re-format runs and `523145.10`
    // appears.
    assert!(raw.text().contains("\"523145.1\""), "{}", raw.text());
    assert!(!raw.text().contains("\"523145.10\""), "{}", raw.text());
}

#[test]
fn to_path_writes_what_it_returns() {
    let dir = scratch("to-path");
    let src = dir.join("delivery.ags");
    fs::write(&src, DELIVERY).unwrap();

    let xlsx = dir.join("delivery.xlsx");
    let workbook = ags4::to_excel(&src).to_path(&xlsx).unwrap();
    assert_eq!(fs::read(&xlsx).unwrap(), workbook.bytes());

    let back_path = dir.join("back.ags");
    let converted = ags4::from_excel(&xlsx).to_path(&back_path).unwrap();
    assert_eq!(fs::read(&back_path).unwrap(), converted.bytes());
    assert!(converted.text().contains("\"523145.10\""));
}

#[test]
fn the_owning_accessors_agree_with_the_borrowing_ones() {
    // `into_bytes`/`into_text` are the same value as `bytes`/`text`, not a
    // second computation — each pair asserted against a copy taken first,
    // since the owning call consumes.
    let workbook = ags4::to_excel_bytes(DELIVERY).run().unwrap();
    let wb_bytes = workbook.bytes().to_vec();
    assert!(!wb_bytes.is_empty());
    assert_eq!(workbook.into_bytes(), wb_bytes);

    let make = || {
        let wb = ags4::to_excel_bytes(DELIVERY).run().unwrap();
        ags4::from_excel_bytes(wb.bytes()).run().unwrap()
    };
    let converted = make();
    let text = converted.text().to_string();
    assert_eq!(converted.into_text(), text);
    let converted = make();
    let bytes = converted.bytes().to_vec();
    assert!(converted.warnings().is_empty());
    assert_eq!(converted.into_bytes(), bytes);
}

#[test]
fn errors_name_their_input_by_shape() {
    // The subject line carries the input's SHAPE (byte count, path), which is
    // what lets a caller with several conversions in flight tell whose error
    // this is. Contents never appear — same contract as Debug.
    let err = ags4::to_excel_bytes("no AGS4 here").run().unwrap_err();
    assert!(err.to_string().contains("12 bytes"), "{err}");

    let dir = scratch("named");
    let err = ags4::to_excel(dir.join("absent.ags")).run().unwrap_err();
    assert!(err.to_string().contains("absent.ags"), "{err}");
}

#[test]
fn debug_renders_shape_and_settings_never_contents() {
    // The same privacy contract as the other builders (see document.rs): a
    // Debug rendering that leaked cell values would put delivery data in logs.
    let to_excel = ags4::to_excel_bytes(DELIVERY).encoding("windows-1252");
    let rendered = format!("{to_excel:?}");
    assert!(rendered.contains("ToExcel"), "{rendered}");
    assert!(rendered.contains("windows-1252"), "{rendered}");
    assert!(!rendered.contains("BH01"), "contents leaked: {rendered}");

    let workbook = ags4::to_excel_bytes(DELIVERY).run().unwrap();
    let rendered = format!("{workbook:?}");
    assert!(rendered.contains("Workbook"), "{rendered}");
    assert!(rendered.contains("sheets: 2"), "{rendered}");

    let from_excel = ags4::from_excel_bytes(workbook.bytes()).format_numeric_columns(false);
    let rendered = format!("{from_excel:?}");
    assert!(rendered.contains("FromExcel"), "{rendered}");
    assert!(
        rendered.contains("format_numeric_columns: false"),
        "{rendered}"
    );

    let converted = ags4::from_excel_bytes(workbook.bytes()).run().unwrap();
    let rendered = format!("{converted:?}");
    assert!(rendered.contains("Converted"), "{rendered}");
    assert!(rendered.contains("rows: 3"), "{rendered}");
    assert!(!rendered.contains("BH01"), "contents leaked: {rendered}");
}

#[test]
fn a_doubled_heading_is_refused_unless_recovery_is_asked_for() {
    let err = ags4::to_excel_bytes(DOUBLED_HEADING).run().unwrap_err();
    // The kind `read` gives the same refusal, and `lat excel`'s exit code
    // (#1344).
    assert_eq!(err.kind(), ErrorKind::Other);

    let workbook = ags4::to_excel_bytes(DOUBLED_HEADING)
        .recover_duplicate_headings(true)
        .run()
        .unwrap();
    assert_eq!(workbook.sheets_written(), 1);
}

/// #1417. The cause names this crate's option, as `read`'s does, not the
/// read codec's `ExcessFields::Truncate`, which no caller of this crate types.
#[test]
fn a_row_with_more_fields_than_headings_names_this_crates_option() {
    const EXCESS: &str = concat!(
        "\"GROUP\",\"PROJ\"\r\n",
        "\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n",
        "\"UNIT\",\"\",\"\"\r\n",
        "\"TYPE\",\"ID\",\"X\"\r\n",
        "\"DATA\",\"P1\",Old, name\r\n",
    );
    let err = ags4::to_excel_bytes(EXCESS).run().unwrap_err();
    let cause = format!("{err:#}");
    assert!(
        cause.ends_with("Re-read with truncate_excess_fields(true) to discard them deliberately."),
        "{cause}"
    );
    let workbook = ags4::to_excel_bytes(EXCESS)
        .truncate_excess_fields(true)
        .run()
        .unwrap();
    assert_eq!(workbook.sheets_written(), 1);
}

#[test]
fn a_legacy_encoding_is_decoded_when_named() {
    // `°` as cp1252's 0xB0 — invalid UTF-8, the byte that makes legacy
    // delivery files legacy.
    let cp1252: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\
\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
\"UNIT\",\"\",\"\"\r\n\
\"TYPE\",\"ID\",\"X\"\r\n\
\"DATA\",\"P1\",\"5\xB0 slope\"\r\n";

    let workbook = ags4::to_excel_bytes(cp1252)
        .encoding("windows-1252")
        .run()
        .unwrap();
    let back = ags4::from_excel_bytes(workbook.bytes()).run().unwrap();
    assert!(back.text().contains("5° slope"), "{}", back.text());
}

#[test]
fn an_unknown_encoding_label_is_refused_by_name() {
    let err = ags4::to_excel_bytes(DELIVERY)
        .encoding("not-a-charset")
        .run()
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);
}

#[test]
fn input_that_is_not_ags4_errors_as_such() {
    let err = ags4::to_excel_bytes("no AGS4 here").run().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotAgs4);
}

/// #1373: the converter reads through the same codec as `read`, so an AGS3
/// file is the unsupported edition `read` and `validate` call it.
#[test]
fn an_ags3_file_is_an_unsupported_edition() {
    let ags3 = "\"**PROJ\"\r\n\"*PROJ_ID\"\r\n\"P1\"\r\n";
    let err = ags4::to_excel_bytes(ags3).run().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::UnsupportedEdition);
}

#[test]
fn a_workbook_that_is_not_xlsx_carries_the_engine_message() {
    let err = ags4::from_excel_bytes("not a workbook").run().unwrap_err();
    // `Other` on purpose — a broken workbook is a domain the shared ErrorKind
    // vocabulary does not name; the engine's own message is the useful part.
    assert_eq!(err.kind(), ErrorKind::Other);
}

#[test]
fn a_missing_path_errors_as_io() {
    let dir = scratch("missing");
    let err = ags4::to_excel(dir.join("absent.ags")).run().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Io);
}
