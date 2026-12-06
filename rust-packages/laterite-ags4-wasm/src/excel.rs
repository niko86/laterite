//! AGS4 ↔ XLSX (laterite-dev#359).
//!
//! The FS-free `laterite-ags4-excel` cores (`ags4_bytes_to_xlsx` /
//! `xlsx_bytes_to_ags4`) drive the browser Excel surface: the Tools pane hands
//! us bytes and gets bytes + warnings back, no filesystem. calamine reads and
//! rust_xlsxwriter writes — both pure-Rust and wasm-clean.
//!
//! Behind the `excel` feature (#330), and the heaviest gate after `arrow` — a
//! page that never opens a workbook was paying for all of it. The weights are
//! in the crate's own `[features]` comments.
use crate::boundary::{Kind, Refusal};
use wasm_bindgen::prelude::*;

/// The result of an Excel conversion: the output `bytes` (a JS `Uint8Array` —
/// the `.xlsx` or `.ags` file), plus the `warnings` and counts the UI surfaces
/// (dropped non-Rule-19 columns, skipped sheets, …).
#[cfg(feature = "excel")]
#[wasm_bindgen]
pub struct ExcelResult {
    bytes: Vec<u8>,
    warnings: Vec<String>,
    sheets: usize,
    rows: usize,
}

#[cfg(feature = "excel")]
#[wasm_bindgen]
impl ExcelResult {
    #[wasm_bindgen(getter)]
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn warnings(&self) -> Vec<String> {
        self.warnings.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn sheets(&self) -> usize {
        self.sheets
    }
    #[wasm_bindgen(getter)]
    pub fn rows(&self) -> usize {
        self.rows
    }
}

/// `ags4_to_xlsx`'s named options. The two read recoveries were positional
/// until `encoding` (#1385) would have made a fourth argument: an export takes
/// its inputs, then one options object.
#[cfg(feature = "excel")]
#[cfg_attr(test, derive(serde::Serialize))]
#[derive(serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Ags4ToXlsxOptions {
    recover_duplicate_headings: bool,
    truncate_excess_fields: bool,
    /// `read`'s option, as `lat excel --encoding` is.
    encoding: Option<String>,
}

#[cfg(feature = "excel")]
impl crate::boundary::WasmOptions for Ags4ToXlsxOptions {
    const KEYS: &'static [&'static str] = &[
        "recoverDuplicateHeadings",
        "truncateExcessFields",
        "encoding",
    ];
    const WHAT: &'static str = "ags4_to_xlsx options";
}

#[cfg(feature = "excel")]
#[wasm_bindgen(typescript_custom_section)]
const TS_AGS4_TO_XLSX_OPTIONS: &'static str = r#"
/** Named options for `ags4_to_xlsx`. */
export interface Ags4ToXlsxOptions {
  /** Write a group whose HEADING row names one heading twice, the repeat
   *  suffixed `__2`, as `read`'s option of the same name reads it. Default
   *  **false**: such a group is refused. */
  recoverDuplicateHeadings?: boolean;
  /** Write a DATA row with more fields than its group has headings without
   *  the extra values. Default **false**: such a row is refused. */
  truncateExcessFields?: boolean;
  /** `"utf-8"` (default) or `"windows-1252"`, as for `read`. A byte the
   *  encoding does not decode is refused, never replaced. */
  encoding?: "utf-8" | "windows-1252";
}
"#;

#[cfg(feature = "excel")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "Ags4ToXlsxOptions")]
    pub type Ags4ToXlsxOptionsJs;
}

/// AGS4 bytes → an `.xlsx` workbook (one sheet per group, python-ags4's
/// layout). `JsError` if the input carries no valid AGS4 groups.
///
/// * `opts` — an `Ags4ToXlsxOptions` object; every field optional, so
///   `ags4_to_xlsx(data)` is a complete call. An unrecognised key is refused
///   by name.
///
/// A group whose HEADING row names one heading twice is refused in the words
/// `rows_json` refuses it in, naming the group and the heading. The risky fix
/// from `compute_fixes` renames the repeat; `recoverDuplicateHeadings` writes
/// the workbook as it stands, the repeat suffixed `__2`. A DATA row with more
/// fields than its group has headings is refused in the words `rows_json`
/// refuses it in; `truncateExcessFields` drops the extra values.
///
/// `encoding` is `read`'s (#1385), as `lat excel --encoding` is. A file `read`
/// refuses is refused in its words: no GROUP row, AGS3's syntax, or a byte the
/// encoding does not decode, which is never replaced, `"utf-8"` named or not.
#[cfg(feature = "excel")]
#[wasm_bindgen]
pub fn ags4_to_xlsx(
    data: &[u8],
    opts: Option<Ags4ToXlsxOptionsJs>,
) -> Result<ExcelResult, Refusal> {
    console_error_panic_hook::set_once();
    let o: Ags4ToXlsxOptions = crate::boundary::decode_opts(opts.map(JsValue::from))?;
    ags4_to_xlsx_core(
        data,
        o.recover_duplicate_headings,
        o.truncate_excess_fields,
        o.encoding.as_deref(),
    )
}

/// The host-testable core of [`ags4_to_xlsx`].
#[cfg(feature = "excel")]
fn ags4_to_xlsx_core(
    data: &[u8],
    recover_duplicate_headings: bool,
    truncate_excess_fields: bool,
    encoding_label: Option<&str>,
) -> Result<ExcelResult, Refusal> {
    use laterite_ags4_core::ags4_codec::ReadOptions;
    use laterite_ags4_core::error::CliError;
    // The converter takes UTF-8, so a named encoding decodes first, as `lat
    // excel --encoding` does; without one the bytes go as they came. A byte
    // the encoding does not decode is refused, never handed on as U+FFFD.
    let decoded;
    let data = match encoding_label {
        None => data,
        Some(label) => {
            let (text, _, had_errors) = crate::resolve::resolve_encoding(Some(label))?.decode(data);
            if had_errors {
                return Err(crate::resolve::parse_refusal(
                    laterite_ags4_parse::ParseError::NotUtf8,
                ));
            }
            decoded = text;
            decoded.as_bytes()
        }
    };
    // Both leniencies are off by default here as on every read surface; the
    // browser caller opts into the suffixed recovery read, or into discarding
    // fields that bind to no heading.
    let opts = ReadOptions::from_flags(recover_duplicate_headings, truncate_excess_fields);
    let (bytes, stats) =
        laterite_ags4_excel::ags4_bytes_to_xlsx_with(data, None, opts).map_err(|e| match e {
            // The codec's own words for this differ from the ones the row
            // doors refuse the same group in, so a caller would meet two
            // accounts of one fault.
            //
            // Both are the facade's `Other`, as `lat excel` exits 6 for them.
            CliError::DuplicateHeading { group, heading } => Kind::Other.with(
                crate::read::repeated_heading_export_refusal(&group, &heading),
            ),
            // The codec's sentence names its Rust option; a caller here is
            // owed this function's own, which is spelled as `read`'s is.
            CliError::ExcessFields {
                group,
                line,
                found,
                declared,
            } => Kind::Other.with(laterite_ags4_parse::excess_fields_refusal(
                &group,
                line,
                found,
                declared,
                "{ truncateExcessFields: true }",
            )),
            // The codec numbers a file that is not AGS4 to read at all
            // (empty, AGS3, not UTF-8) among its own failures, in words of its
            // own. Asked why once it has failed, the read refuses it in the
            // words `read` gives, as `lat excel` refuses it (#1374).
            e => crate::read::parse_as_read(data, encoding_rs::UTF_8)
                .err()
                .unwrap_or_else(|| Kind::Other.with(e.to_string())),
        })?;
    Ok(ExcelResult {
        bytes,
        warnings: stats.warnings,
        sheets: stats.sheets_written,
        rows: stats.rows_written,
    })
}

/// An `.xlsx` workbook's bytes → AGS4 bytes. Each sheet with a `HEADING` column
/// becomes a group; non-Rule-19 columns and non-`UNIT`/`TYPE`/`DATA` rows are
/// dropped (surfaced in `warnings`). `format_numeric` re-pads DATA cells to
/// their column's TYPE (mirrors python-ags4's `convert_to_text`). `JsError` if
/// no sheet yields a valid group.
#[cfg(feature = "excel")]
#[wasm_bindgen]
pub fn xlsx_to_ags4(data: &[u8], format_numeric: bool) -> Result<ExcelResult, Refusal> {
    console_error_panic_hook::set_once();
    xlsx_to_ags4_core(data, format_numeric)
}

/// The host-testable core of [`xlsx_to_ags4`].
#[cfg(feature = "excel")]
fn xlsx_to_ags4_core(data: &[u8], format_numeric: bool) -> Result<ExcelResult, Refusal> {
    // The facade's `Other`: a workbook's faults are a domain the shared tokens
    // do not name.
    let (bytes, stats) = laterite_ags4_excel::xlsx_bytes_to_ags4(data, format_numeric)
        .map_err(|e| Kind::Other.with(e.to_string()))?;
    Ok(ExcelResult {
        bytes,
        warnings: stats.warnings,
        sheets: stats.sheets_written,
        rows: stats.rows_written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdata::CLEAN;

    // ---------------------------------------------------------------
    // the Excel pair
    // ---------------------------------------------------------------

    #[cfg(feature = "excel")]
    #[test]
    fn an_ags_file_becomes_a_workbook_with_a_sheet_per_group() {
        let res = ags4_to_xlsx_core(CLEAN, false, false, None).expect("converts");
        assert!(res.sheets() > 0, "no sheets were written");
        assert!(res.rows() > 0, "no rows were written");
        // The xlsx magic — a zip container. Anything else is not a workbook,
        // however plausible the byte count.
        assert_eq!(&res.bytes()[..2], b"PK", "output must be a zip/xlsx");
        assert!(res.warnings().len() < 100, "warnings should be bounded");
    }

    #[cfg(feature = "excel")]
    #[test]
    fn duplicate_headings_are_fatal_unless_recovery_is_asked_for() {
        // Fatal by default on every read surface; the browser opts into the
        // suffixed recovery read. Both halves matter — a default that recovered
        // would silently invent column names.
        let dup: &[u8] = b"\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_ID\",\"LOCA_ID\"\r\n\
\"UNIT\",\"\",\"\"\r\n\
\"TYPE\",\"ID\",\"ID\"\r\n\
\"DATA\",\"BH01\",\"BH01\"\r\n";
        // In the words the row doors refuse the group in, not the codec's, but
        // for what becomes of the rest of the file: here nothing is written,
        // so it cannot say the other groups read (#1420).
        let refused = crate::testdata::err(ags4_to_xlsx_core(dup, false, false, None));
        assert_eq!(
            refused,
            crate::read::repeated_heading_export_refusal("LOCA", "LOCA_ID"),
            "duplicate headings must be fatal by default"
        );
        assert!(
            refused.starts_with("group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7)")
                && !refused.contains("other groups"),
            "{refused}"
        );
        assert!(
            ags4_to_xlsx_core(dup, true, false, None).is_ok(),
            "recovery must be reachable from the browser"
        );
    }

    #[cfg(feature = "excel")]
    #[test]
    fn excess_fields_are_refused_in_this_surfaces_words_unless_truncated() {
        let excess: &[u8] =
            include_bytes!("../../laterite-ags4-xcheck/cases/inputs/excess_fields.ags");
        let refusal = crate::testdata::err(ags4_to_xlsx_core(excess, false, false, None));
        assert_eq!(
            refusal,
            laterite_ags4_parse::excess_fields_refusal(
                "LOCA",
                11,
                3,
                2,
                "{ truncateExcessFields: true }"
            )
        );
        assert!(ags4_to_xlsx_core(excess, false, true, None).is_ok());
    }

    /// `CLEAN` with `°` written in windows-1252 (one byte, 0xB0, not UTF-8)
    /// in PROJ_NAME.
    #[cfg(feature = "excel")]
    fn cp1252() -> Vec<u8> {
        let text = std::str::from_utf8(CLEAN).expect("ascii");
        let (head, tail) = text.split_once("\"Clean minimal").expect("PROJ_NAME");
        [head.as_bytes(), b"\"\xB0 Clean minimal", tail.as_bytes()].concat()
    }

    #[cfg(feature = "excel")]
    #[test]
    fn a_named_encoding_reads_the_byte_utf8_refuses() {
        // #1385: `lat excel --encoding` read a windows-1252 file the browser
        // had no way to name.
        let book = ags4_to_xlsx_core(&cp1252(), false, false, Some("windows-1252"))
            .expect("windows-1252 decodes 0xB0");
        let back = xlsx_to_ags4_core(&book.bytes(), false).expect("from xlsx");
        let text = String::from_utf8(back.bytes()).expect("utf-8");
        assert!(text.contains("\u{B0} Clean minimal"), "{text}");
        assert!(!text.contains('\u{FFFD}'), "{text}");
        let unknown =
            crate::testdata::err(ags4_to_xlsx_core(CLEAN, false, false, Some("klingon-1")));
        assert!(unknown.contains("unknown encoding"), "{unknown}");
    }

    #[cfg(feature = "excel")]
    #[test]
    fn a_file_read_refuses_is_refused_in_reads_words() {
        // A byte UTF-8 does not decode is refused whether or not utf-8 is
        // named: naming it is no licence to replace the byte.
        for label in [None, Some("utf-8")] {
            let msg = crate::testdata::err(ags4_to_xlsx_core(&cp1252(), false, false, label));
            assert!(msg.contains("not valid UTF-8"), "{label:?}: {msg}");
        }
        for (what, data, says) in [
            ("empty", &b""[..], "not a parseable AGS4 file"),
            (
                "AGS3",
                &b"\"**PROJ\"\r\n\"*PROJ_ID\"\r\n\"P1\"\r\n"[..],
                "not supported",
            ),
        ] {
            let msg = crate::testdata::err(ags4_to_xlsx_core(data, false, false, None));
            assert!(msg.contains(says), "{what}: {msg}");
        }
    }

    #[cfg(feature = "excel")]
    #[test]
    fn non_workbook_bytes_are_refused() {
        assert!(xlsx_to_ags4_core(b"not a workbook", false).is_err());
    }

    #[cfg(feature = "excel")]
    #[test]
    fn import_writes_headings_in_the_order_rule_7_checks() {
        // #1394: the browser's import wrote a sheet's columns in the sheet's
        // order. Export keeps a file's order, so this workbook's LOCA sheet
        // holds LOCA_GL ahead of LOCA_ID, and the import puts them back.
        let text = std::str::from_utf8(CLEAN).expect("ascii");
        let loca = "\"GROUP\",\"LOCA\"\r\n\
\"HEADING\",\"LOCA_GL\",\"LOCA_ID\"\r\n\
\"UNIT\",\"m\",\"\"\r\n\
\"TYPE\",\"2DP\",\"ID\"\r\n\
\"DATA\",\"12.50\",\"BH1\"\r\n\
\"DATA\",\"7.25\",\"BH2\"\r\n";
        let ags = format!("{text}\r\n{loca}");
        let book = ags4_to_xlsx_core(ags.as_bytes(), false, false, None).expect("to xlsx");
        let back = xlsx_to_ags4_core(&book.bytes(), false).expect("from xlsx");
        let text = String::from_utf8(back.bytes()).expect("utf-8");
        let written = text
            .split("\r\n\r\n")
            .find(|b| b.starts_with("\"GROUP\",\"LOCA\""))
            .expect("LOCA");
        assert_eq!(
            written.lines().skip(1).collect::<Vec<_>>(),
            [
                "\"HEADING\",\"LOCA_ID\",\"LOCA_GL\"",
                "\"UNIT\",\"\",\"m\"",
                "\"TYPE\",\"ID\",\"2DP\"",
                "\"DATA\",\"BH1\",\"12.50\"",
                "\"DATA\",\"BH2\",\"7.25\"",
            ]
        );
    }

    #[cfg(feature = "excel")]
    #[test]
    fn a_workbook_round_trips_back_to_the_same_groups() {
        // The pair is only useful if it is a pair: converting out and back must
        // preserve the groups, not merely produce *some* AGS4.
        let book = ags4_to_xlsx_core(CLEAN, false, false, None).expect("to xlsx");
        let back = xlsx_to_ags4_core(&book.bytes(), false).expect("from xlsx");
        let text = String::from_utf8(back.bytes()).expect("utf-8");
        for group in ["PROJ", "TRAN", "UNIT", "TYPE"] {
            assert!(
                text.contains(&format!("\"GROUP\",\"{group}\"")),
                "{group} did not survive the round trip:\n{text}"
            );
        }
    }
}
