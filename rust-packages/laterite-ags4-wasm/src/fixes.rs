//! Apply-Fixes: `compute_fixes()` / `apply_fixes()`.
//!
//! A separate surface from `validate()` so the byte-faithful finding JSON is
//! never perturbed. Both reuse the validate skeleton — resolve the encoding,
//! parse, resolve the dictionary, run the rules — so a fix is computed against
//! exactly the findings the report shows.
use crate::boundary::{Kind, Refusal, WasmOptions, decode_opts};
use crate::resolve::{build_custom_dict, classify, resolve_dict_override, resolve_encoding};
use laterite_ags4_validator::fixes::{DateMismatchMode, Recode, compute_recode_fix};
use laterite_ags4_validator::{CheckOptions, CodeRewrite, WorldScope, check_parsed_with_dict};
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// `compute_fixes`' named options. `dictVersion` and `encoding` were
/// positional until the ABBR code rewrite (#1024) needed two more: an export
/// takes its inputs, then one options object.
#[cfg_attr(test, derive(serde::Serialize))]
#[derive(serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct FixOptions {
    /// Force the edition instead of reading the file's `TRAN_AGS`.
    dict_version: Option<String>,
    /// The source's text encoding (a WHATWG label); UTF-8 when absent.
    encoding: Option<String>,
    /// `"keep"` (default) | `"standard"`, parsed by the engine's `FromStr`
    /// so the browser refuses exactly what every other surface refuses.
    on_code_case: Option<String>,
    /// `{heading: {fromCode: toCode}}` — caller-named code rewrites.
    recode: Option<Recode>,
    /// `"values"` (default) | `"unit"`, parsed by the engine's `FromStr` like
    /// `on_code_case`.
    on_date_mismatch: Option<String>,
    /// A custom dictionary as raw bytes, as `validate` takes it (#1306).
    #[serde(with = "serde_bytes")]
    dictionary: Option<Vec<u8>>,
    dict_replace: Option<bool>,
}

impl WasmOptions for FixOptions {
    const KEYS: &'static [&'static str] = &[
        "dictVersion",
        "encoding",
        "onCodeCase",
        "recode",
        "onDateMismatch",
        "dictionary",
        "dictReplace",
    ];
    const WHAT: &'static str = "fix options";
}

impl FixOptions {
    fn rewrite(&mut self) -> Result<CodeRewrite, Refusal> {
        Ok(CodeRewrite {
            on_code_case: self
                .on_code_case
                .as_deref()
                .unwrap_or("keep")
                .parse()
                .map_err(|m| Kind::InvalidArgument.with(m))?,
            recode: self.recode.take().unwrap_or_default(),
        })
    }

    fn date_mismatch(&self) -> Result<DateMismatchMode, Refusal> {
        self.on_date_mismatch
            .as_deref()
            .unwrap_or("values")
            .parse()
            .map_err(|m| Kind::InvalidArgument.with(m))
    }
}

#[wasm_bindgen(typescript_custom_section)]
const TS_FIX_OPTIONS: &'static str = r#"
/** Named options for `compute_fixes`. */
export interface FixOptions {
  /** Force the edition (`"4.0.3"`…`"4.2"`) instead of reading `TRAN_AGS`.
   *  One it does not know throws. */
  dictVersion?: string;
  /** The source's text encoding (a WHATWG label); UTF-8 when absent. One it
   *  does not know throws. */
  encoding?: string;
  /* `onCodeCase` and `recode` ask for an ABBR code rewrite. The engine never
   * chooses one: without them no code is rewritten. */
  /** `"keep"` (default) leaves ABBR codes that differ only by letter case as
   *  written; `"standard"` rewrites such a set to the edition's standard code
   *  when exactly one matches it ignoring case. */
  onCodeCase?: "keep" | "standard";
  /** Rewrites you name, `{heading: {fromCode: toCode}}`, applied before
   *  `onCodeCase`. A heading the file does not type `PA`, or a code it does
   *  not use, throws. */
  recode?: Record<string, Record<string, string>>;
  /** Which way a `DT` column that disagrees with its declared UNIT is settled.
   *  `"values"` (default) offers rewrites of the values into the declared
   *  format. `"unit"` offers no value rewrite and, for a column whose every
   *  value shares one form, one risky `rewrite_datetime_unit` fix that changes
   *  the UNIT to declare the values as they stand. */
  onDateMismatch?: "values" | "unit";
  /** A custom AGS4 dictionary (`.ags` or JSON) as raw bytes, as `validate`
   *  takes it. The fixes are computed against it, so pass the one the report
   *  was validated with. One that will not load throws. */
  dictionary?: Uint8Array;
  /** With `dictionary`, replace the bundled base entirely rather than
   *  overlaying on it. Contradicts `dictVersion`; both throws. */
  dictReplace?: boolean;
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "FixOptions")]
    pub type FixOptionsJs;
}

/// Compute the safe fixes for AGS4 bytes in the browser.
///
/// Parses + runs the full rule engine (FYI on, so e.g. the Rule 1 BOM
/// path is seen), then `laterite_ags4_validator::fixes::compute_fixes`. Returns a
/// JSON-compatible `Fix[]`.
///
/// Throws for a file `read` refuses, in `read`'s words (#1382): one with no
/// GROUP row (an empty file among them), one in AGS3's syntax, and bytes the
/// encoding does not decode, which a fix would otherwise write back as U+FFFD.
/// `lat fix` and the Python and Node `fix` refuse the same files. So does a
/// file whose `TRAN_AGS` names an edition `validate` refuses, AGS3's among
/// them, in `validate`'s words (#1385).
///
/// * `opts` — a `FixOptions` object; every field optional, so
///   `compute_fixes(data)` is a complete call. An unrecognised key is refused
///   by name.
///
/// `onCodeCase` / `recode` ask for an ABBR code rewrite (#1024): it comes back
/// as one `recode_abbreviation` fix, safe, under Rule 16. A set whose rewrite
/// would give two rows one KEY is left out of it. Also throws on the caller's
/// own mistake — an unknown option, mode, `dictVersion` or `encoding`, a
/// `recode` the file cannot honour, or a `dictionary` that will not load —
/// where an empty list would read as "nothing to fix" (#1385).
///
/// `dictionary` / `dictReplace` (#1306) are `validate`'s: the fixes are
/// computed against that dictionary, as the report was.
///
/// `onDateMismatch: "unit"` (#1241) swaps the date rewrites for the fixes that
/// change a column's UNIT instead; each is risky, under Rule 8.
#[wasm_bindgen]
pub fn compute_fixes(data: &[u8], opts: Option<FixOptionsJs>) -> Result<FixesJs, Refusal> {
    console_error_panic_hook::set_once();
    let mut o: FixOptions = decode_opts(opts.map(JsValue::from))?;
    let rewrite = o.rewrite()?;
    let dates = o.date_mismatch()?;
    let fixes = compute_fixes_core(
        data,
        o.dict_version.as_deref(),
        o.encoding.as_deref(),
        o.dictionary.as_deref(),
        o.dict_replace.unwrap_or(false),
        &rewrite,
        dates,
    )?;
    let serializer = serde_wasm_bindgen::Serializer::json_compatible();
    Ok(fixes
        .iter()
        .map(FixDto::of)
        .collect::<Vec<_>>()
        .serialize(&serializer)
        .expect("Fixes is plain data and always serialises")
        .unchecked_into())
}

/// One `compute_fixes` fix on the wire: the engine's `Fix`, field for field,
/// with each edit saying whether it removes its line. The engine decides that
/// ([`Fix::removes_line`](laterite_ags4_validator::fixes::Fix::removes_line)),
/// so a caller previewing the fix need not re-derive it. `apply_fixes` reads
/// the plain `Fix` back and ignores the extra field.
#[derive(Serialize)]
pub(crate) struct FixDto<'a> {
    kind: laterite_ags4_validator::FixKind,
    label: &'a str,
    rule: &'a str,
    line: Option<u32>,
    risk: laterite_ags4_validator::fixes::FixRisk,
    edits: Vec<SpanEditDto<'a>>,
}

/// One `SpanEdit` on the wire, plus the engine's `removes_line` for it.
#[derive(Serialize)]
pub(crate) struct SpanEditDto<'a> {
    line: u32,
    start: u32,
    end: u32,
    replacement: &'a str,
    expected: &'a str,
    removes_line: bool,
}

impl<'a> FixDto<'a> {
    pub(crate) fn of(fix: &'a laterite_ags4_validator::fixes::Fix) -> Self {
        Self {
            kind: fix.kind,
            label: &fix.label,
            rule: &fix.rule,
            line: fix.line,
            risk: fix.risk,
            edits: fix
                .edits
                .iter()
                .map(|e| SpanEditDto {
                    line: e.line,
                    start: e.start,
                    end: e.end,
                    replacement: &e.replacement,
                    expected: &e.expected,
                    removes_line: fix.removes_line(e),
                })
                .collect(),
        }
    }
}

/// The host-testable core of [`compute_fixes`].
///
/// Nothing here answers with an empty list for a question it could not ask:
/// an empty list reads as "nothing to fix" in a file that was never judged.
///
/// An unknown edition or encoding label is an `Err`, as `lat fix` refuses it
/// (#1385). So is a file `read` refuses, as it is from `read` and from every
/// other surface's `fix` (#1382): no GROUP row, AGS3's syntax, or a byte the
/// encoding does not decode, which fixes would write into the file as U+FFFD.
/// So is a file whose `TRAN_AGS` names an edition the check refuses, AGS3's
/// among them, in `validate`'s words for it (#1385).
///
/// A requested rewrite the file cannot honour is an `Err`: it is the caller's
/// argument, and an empty list would read as "nothing to rewrite". So is a
/// `dictionary` that will not load or contradicts `dict_replace` (#1306): an
/// empty list would read as "nothing to fix" when nothing was judged against it.
fn compute_fixes_core(
    data: &[u8],
    dict_version: Option<&str>,
    encoding_label: Option<&str>,
    dictionary: Option<&[u8]>,
    dict_replace: bool,
    rewrite: &CodeRewrite,
    dates: DateMismatchMode,
) -> Result<Vec<laterite_ags4_validator::fixes::Fix>, Refusal> {
    let dict_over = resolve_dict_override(dict_version)?;
    let encoding = resolve_encoding(encoding_label)?;
    let custom = build_custom_dict(dictionary, dict_replace, dict_over, encoding)?;
    // The fixes read KEYs from the dictionary as well as the findings do, so they
    // need the same layered view the check builds from it.
    let delta = custom
        .as_ref()
        .map(laterite_ags4_validator::overlay::CustomDict::build_delta)
        .transpose()
        .map_err(|e| Kind::BadDict.with(e.to_string()))?;
    let parsed = crate::read::parse_as_read(data, encoding)?;
    let mut opts = CheckOptions::default();
    opts.dict_version = dict_over;
    opts.include_fyi = true;
    opts.encoding = encoding;
    opts.custom_dict = custom;
    // Through the door, so the fixes offered in the browser are computed against the
    // same dictionary `lat fix` would use on the same bytes (the O-42 guard included).
    // A file that reads but cannot be judged (a `TRAN_AGS` naming AGS3) is
    // refused in `validate`'s words, as `lat fix` refuses it (#1385).
    let (
        laterite_ags4_validator::findings::Collected {
            findings: found, ..
        },
        dv,
        _kind,
    ) = check_parsed_with_dict(&parsed, &opts, &WorldScope::None).map_err(|e| classify(&e))?;
    let dict = delta.as_ref().map_or_else(
        || laterite_ags4_validator::dict::Dictionary::bundled(dv),
        laterite_ags4_validator::dict::Dictionary::layered,
    );
    let mut fixes =
        laterite_ags4_validator::fixes::compute_fixes_directed(&parsed, &found, dict, dates);
    if rewrite.is_requested() {
        let planned = compute_recode_fix(&parsed, dict, rewrite)
            .map_err(|e| Kind::InvalidArgument.with(e.to_string()))?;
        fixes.extend(planned.fix);
    }
    Ok(fixes)
}

/// Apply a user-selected subset of fixes to AGS4 bytes, returning the new
/// file as **UTF-8 bytes** (a JS `Uint8Array`). The input is decoded with
/// `encoding_label` (capturing whether it carried a BOM), the fixes are
/// applied by the shared engine, and the result is always re-encoded as
/// UTF-8 — so applying to a cp1252 file also normalises its encoding
/// (Rule-1-friendly, and the caller resets its encoding select to utf-8).
///
/// Throws on an unknown `encoding_label`. This used to be infallible and fell back
/// to UTF-8 — meaning it would REWRITE a file it had just mis-decoded, which is the
/// one place a silent fallback does permanent damage. The worker already turns a
/// throw into an `ok: false` reply, and the UI's encoding select is a closed union,
/// so the browser cannot reach this path; a direct wasm caller can, and should be
/// told rather than handed a corrupted file.
#[wasm_bindgen]
pub fn apply_fixes(
    data: &[u8],
    encoding_label: Option<String>,
    fixes_json: JsValue,
) -> Result<Vec<u8>, Refusal> {
    console_error_panic_hook::set_once();
    // A fix list that will not deserialise becomes an EMPTY list, so the call
    // returns the file unchanged rather than throwing. Only the decode is
    // JS-shaped; the work is in the core below.
    let fixes: Vec<laterite_ags4_validator::fixes::Fix> =
        serde_wasm_bindgen::from_value(fixes_json).unwrap_or_default();
    apply_fixes_core(data, encoding_label.as_deref(), &fixes)
}

/// The host-testable core of [`apply_fixes`]: decode with the caller's
/// encoding, apply, re-encode as UTF-8.
///
/// A byte the encoding does not decode is refused in `read`'s words, never
/// written into the output as U+FFFD (#1382).
///
/// The BOM capture is the load-bearing part — `apply_fixes` honours "keep the
/// BOM" when `StripBom` was not among the selected fixes, so this has to read
/// the raw bytes rather than the decoded text (`encoding_rs` eats the mark).
fn apply_fixes_core(
    data: &[u8],
    encoding_label: Option<&str>,
    fixes: &[laterite_ags4_validator::fixes::Fix],
) -> Result<Vec<u8>, Refusal> {
    let encoding = resolve_encoding(encoding_label)?;
    // Decode to text + capture the BOM the same way the engine does, so
    // apply_fixes can honour "keep the BOM" when StripBom isn't selected.
    let has_bom = data.starts_with(&[0xEF, 0xBB, 0xBF]);
    let (text, _enc, had_errors) = encoding.decode(data);
    if had_errors {
        return Err(crate::resolve::parse_refusal(
            laterite_ags4_parse::ParseError::NotUtf8,
        ));
    }
    let out = laterite_ags4_validator::fixes::apply_fixes(&text, has_bom, fixes);
    Ok(out.into_bytes())
}

// The `compute_fixes` result — `laterite-ags4-validator`'s `fixes::Fix`, as
// `FixDto` puts it on the wire. `FixKind` and `FixRisk` are declared here once
// and are also `AppliedFix.kind` / `.risk`; both are checked against the enums
// themselves by `fix_unions_match_the_validators_enums` rather than trusted as
// prose.
ts_section! {
    TS_FIXES_RESULT,
    TS_FIXES_RESULT_SECTION,
    r#"
/** Which kind of fix: what `compute_fixes` offers and `build_ags4` reports it
 *  applied. */
export type FixKind = "normalize_crlf" | "strip_bom" | "strip_embedded_cr"
  | "rename_duplicate_heading" | "insert_tran_dlim" | "insert_tran_rcon"
  | "reformat_numeric" | "canonicalize_datetime" | "normalize_typography"
  | "pad_short_row" | "quote_unquoted_row" | "trim_abbreviation"
  | "recode_abbreviation" | "remove_duplicate_row" | "rewrite_datetime_unit";

/** `safe` is bulk-applicable: unambiguous from the file alone. `risky` guesses
 *  intent and is opt-in only, excluded from bulk apply. */
export type FixRisk = "safe" | "risky";

/** One in-line text edit: replace the half-open char range `[start, end)` on a
 *  1-based line. */
export interface SpanEdit {
  line: number;
  start: number;
  end: number;
  replacement: string;
  /** What the span should currently hold. The engine SKIPS the edit if it does
   *  not match, so a stale fix computed against older bytes cannot corrupt the
   *  file — it simply does nothing. */
  expected: string;
  /** Whether applying this edit deletes its line outright rather than
   *  rewriting it. Decided by the engine; `apply_fixes` ignores it. */
  removes_line: boolean;
}

/** One fix the engine can apply. */
export interface Fix {
  kind: FixKind;
  label: string;
  /** The exact rule label (`"AGS Format Rule 8"`, …), for cross-linking back to
   *  the finding it resolves. */
  rule: string;
  /** Anchor line for ordering/preview; `null` for whole-file kinds. */
  line: number | null;
  risk: FixRisk;
  /** EMPTY for the byte-level kinds (`normalize_crlf`, `strip_bom`), which
   *  operate on the whole document rather than a span. On a
   *  `recode_abbreviation` or `remove_duplicate_row` fix, an edit spanning a
   *  whole line with an empty `replacement` removes that line, and its
   *  `removes_line` is true. On a
   *  `rewrite_datetime_unit` fix, an edit at the end of a line whose
   *  `replacement` starts with a line break adds the row that follows it. */
  edits: SpanEdit[];
}
"#
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::testdata::{CLEAN, err};

    #[test]
    fn apply_fixes_encoding_path_transcodes_cp1252_to_utf8() {
        // Mirror apply_fixes' encoding pipeline (decode → apply → into_bytes)
        // without the wasm-bindgen JsValue: a cp1252 0xE9 byte must come back as
        // the UTF-8 encoding of 'é' (0xC3 0xA9), even with no fixes selected.
        let data = [b'a', 0xE9, b'b'];
        let encoding = resolve_encoding(Some("windows-1252")).unwrap();
        let (text, _, _) = encoding.decode(&data);
        let out = laterite_ags4_validator::fixes::apply_fixes(&text, false, &[]).into_bytes();
        assert_eq!(out, vec![b'a', 0xC3, 0xA9, b'b']);
    }

    // ---------------------------------------------------------------
    // compute_fixes_core — two ways to return nothing, and the refusals
    // ---------------------------------------------------------------

    /// `compute_fixes_core` with no rewrite asked for, so an `Err` is about
    /// the file, never the options.
    fn refused(data: &[u8], encoding_label: Option<&str>) -> Option<String> {
        compute_fixes_core(
            data,
            None,
            encoding_label,
            None,
            false,
            &CodeRewrite::default(),
            DateMismatchMode::Values,
        )
        .err()
        .map(|r| r.message)
    }

    /// `compute_fixes_core` with no rewrite asked for — the two ways to
    /// nothing below are about the labels, never the file.
    fn core(
        data: &[u8],
        dict_version: Option<&str>,
        encoding_label: Option<&str>,
    ) -> Vec<laterite_ags4_validator::fixes::Fix> {
        compute_fixes_core(
            data,
            dict_version,
            encoding_label,
            None,
            false,
            &CodeRewrite::default(),
            DateMismatchMode::Values,
        )
        .expect("no rewrite, nothing to refuse")
    }

    /// One delivery: ABBR declares `Undisturbed` and `UNDISTURBED` under
    /// `TRIG_COND`, and two TRIG rows use one each.
    const CASE_PAIR: &[u8] = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
        \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\"GROUP\",\"ABBR\"\r\n\
        \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
        \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
        \"DATA\",\"TRIG_COND\",\"Undisturbed\",\"d\"\r\n\
        \"DATA\",\"TRIG_COND\",\"UNDISTURBED\",\"d\"\r\n\r\n\
        \"GROUP\",\"TRIG\"\r\n\"HEADING\",\"SPEC_REF\",\"TRIG_COND\"\r\n\
        \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"PA\"\r\n\
        \"DATA\",\"1\",\"Undisturbed\"\r\n\"DATA\",\"2\",\"UNDISTURBED\"\r\n";

    fn rewrite(mut opts: FixOptions) -> Result<Vec<laterite_ags4_validator::fixes::Fix>, Refusal> {
        compute_fixes_core(
            CASE_PAIR,
            Some("4.1.1"),
            None,
            None,
            false,
            &opts.rewrite()?,
            DateMismatchMode::Values,
        )
    }

    /// LOCA with two day-first dates under an ISO UNIT, and a UNIT group that
    /// lists only the ISO one. Invented IDs and dates.
    const DAY_FIRST: &[u8] = b"\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_STAR\"\r\n\
        \"UNIT\",\"\",\"yyyy-mm-dd\"\r\n\"TYPE\",\"ID\",\"DT\"\r\n\
        \"DATA\",\"ZH001\",\"18/02/2009\"\r\n\"DATA\",\"ZH002\",\"25/12/2010\"\r\n\r\n\
        \"GROUP\",\"UNIT\"\r\n\"HEADING\",\"UNIT_UNIT\",\"UNIT_DESC\"\r\n\
        \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\"\r\n\"DATA\",\"yyyy-mm-dd\",\"d\"\r\n";

    fn dated(opts: &FixOptions) -> Result<Vec<laterite_ags4_validator::fixes::Fix>, Refusal> {
        compute_fixes_core(
            DAY_FIRST,
            None,
            None,
            None,
            false,
            &CodeRewrite::default(),
            opts.date_mismatch()?,
        )
    }

    #[test]
    fn on_date_mismatch_picks_which_side_of_a_date_column_moves() {
        use laterite_ags4_validator::FixKind;
        use laterite_ags4_validator::fixes::FixRisk;
        // #1241. Default: one safe fix rewrites the whole column.
        let values = dated(&FixOptions::default()).expect("computes");
        let v: Vec<_> = values
            .iter()
            .filter(|f| f.kind == FixKind::CanonicalizeDatetime)
            .collect();
        assert_eq!(v.len(), 1, "{values:?}");
        assert_eq!((v[0].risk, v[0].edits.len()), (FixRisk::Safe, 2));
        let text = String::from_utf8(apply_fixes_core(DAY_FIRST, None, &values).expect("applies"))
            .expect("utf-8");
        assert!(
            text.contains("\"2009-02-18\"") && text.contains("\"2010-12-25\""),
            "{text}"
        );

        // "unit": no value moves; one risky fix changes the UNIT and lists it.
        let unit = dated(&FixOptions {
            on_date_mismatch: Some("unit".into()),
            ..Default::default()
        })
        .expect("computes");
        assert!(!unit.iter().any(|f| f.kind == FixKind::CanonicalizeDatetime));
        let u: Vec<_> = unit
            .iter()
            .filter(|f| f.kind == FixKind::RewriteDatetimeUnit)
            .collect();
        assert_eq!(u.len(), 1, "{unit:?}");
        assert_eq!(u[0].risk, FixRisk::Risky);
        let text = String::from_utf8(apply_fixes_core(DAY_FIRST, None, &unit).expect("applies"))
            .expect("utf-8");
        assert!(text.contains("\"UNIT\",\"\",\"dd/mm/yyyy\""), "{text}");
        assert!(text.contains("\"18/02/2009\""), "{text}");
        assert!(
            text.ends_with("\"DATA\",\"dd/mm/yyyy\",\"Day month year\"\r\n"),
            "{text}"
        );
    }

    #[test]
    fn a_bad_date_mismatch_mode_is_refused_by_name() {
        let e = dated(&FixOptions {
            on_date_mismatch: Some("flip".into()),
            ..Default::default()
        })
        .expect_err("refused");
        assert_eq!(e.kind, Kind::InvalidArgument);
        assert!(e.message.contains("values, unit"), "{e}");
    }

    #[test]
    fn recode_and_on_code_case_offer_one_safe_recode_fix() {
        // #1024: neither asked for, no recode fix; `standard` and the named
        // recode each offer one, and applying it settles the pair.
        let kind = laterite_ags4_validator::FixKind::RecodeAbbreviation;
        assert!(
            !core(CASE_PAIR, Some("4.1.1"), None)
                .iter()
                .any(|f| f.kind == kind)
        );
        let std = rewrite(FixOptions {
            on_code_case: Some("standard".into()),
            ..Default::default()
        })
        .expect("computes");
        let mut recode = Recode::new();
        recode
            .entry("TRIG_COND".into())
            .or_default()
            .insert("Undisturbed".into(), "UNDISTURBED".into());
        let named = rewrite(FixOptions {
            recode: Some(recode),
            ..Default::default()
        })
        .expect("computes");
        for fixes in [&std, &named] {
            let r: Vec<_> = fixes.iter().filter(|f| f.kind == kind).collect();
            assert_eq!(r.len(), 1, "{fixes:?}");
            assert_eq!(r[0].risk, laterite_ags4_validator::fixes::FixRisk::Safe);
        }
        let out = apply_fixes_core(CASE_PAIR, None, &std).expect("applies");
        let text = String::from_utf8(out).expect("utf-8");
        assert!(!text.contains("\"Undisturbed\""), "{text}");
        assert_eq!(
            apply_fixes_core(CASE_PAIR, None, &named).expect("applies"),
            text.as_bytes()
        );
    }

    #[test]
    fn a_bad_mode_or_recode_is_refused_by_name() {
        let e = rewrite(FixOptions {
            on_code_case: Some("first".into()),
            ..Default::default()
        })
        .expect_err("refused");
        assert_eq!(e.kind, Kind::InvalidArgument);
        assert!(e.message.contains("keep, standard"), "{e}");
        let mut recode = Recode::new();
        recode
            .entry("SPEC_REF".into())
            .or_default()
            .insert("1".into(), "2".into());
        let e = rewrite(FixOptions {
            recode: Some(recode),
            ..Default::default()
        })
        .expect_err("refused");
        // A recode naming what the file does not have is the caller's
        // argument, as the facade classes it.
        assert_eq!(e.kind, Kind::InvalidArgument);
        assert!(e.message.contains("SPEC_REF"), "{e}");
    }

    #[test]
    fn a_fixable_file_yields_fixes() {
        // LF line endings breach Rule 2 and are safely fixable, so this is the
        // baseline the four failure paths below are contrasted against — without
        // it, "returns empty" proves nothing.
        let lf: Vec<u8> = CLEAN.iter().copied().filter(|&b| b != b'\r').collect();
        let fixes = core(&lf, None, None);
        assert!(
            !fixes.is_empty(),
            "a file with LF endings must offer at least the CRLF fix"
        );
    }

    /// An edition or encoding the door does not know, and a `TRAN_AGS` naming
    /// an edition the check refuses, are refused as `lat fix` refuses them,
    /// where they used to yield no fixes, which read as "nothing to fix"
    /// (#1385). The fixture is fixable, so an empty list would be a lie.
    #[test]
    fn what_lat_fix_refuses_is_refused_not_answered_with_no_fixes() {
        let lf: Vec<u8> = CLEAN.iter().copied().filter(|&b| b != b'\r').collect();
        assert!(
            !core(&lf, None, None).is_empty(),
            "the fixture must be fixable, or the refusals below prove nothing"
        );
        let refusal = |dict_version, encoding_label| {
            compute_fixes_core(
                &lf,
                dict_version,
                encoding_label,
                None,
                false,
                &CodeRewrite::default(),
                DateMismatchMode::Values,
            )
            .expect_err("refused")
        };
        // Each in the facade's kind (#1298): an edition names a dictionary, an
        // encoding label is an argument.
        let edition = refusal(Some("9.9"), None);
        assert_eq!(edition.kind, Kind::BadDict);
        assert!(
            edition.message.contains("unknown edition \"9.9\""),
            "{edition}"
        );
        let encoding = refusal(None, Some("klingon-1"));
        assert_eq!(encoding.kind, Kind::InvalidArgument);
        assert!(encoding.message.contains("unknown encoding"), "{encoding}");

        let tran3 = std::str::from_utf8(&lf)
            .expect("ascii")
            .replace("\"4.2\"", "\"3.1\"");
        assert_ne!(tran3.as_bytes(), &lf[..], "CLEAN declares TRAN_AGS 4.2");
        let why = refused(tran3.as_bytes(), None).expect("an AGS3 TRAN_AGS is refused");
        assert!(
            why.contains("AGS edition \"3.1\" is not supported"),
            "{why}"
        );
    }

    /// A file `read` refuses is refused here, in `read`'s words, where it used
    /// to yield no fixes, which read as "nothing to fix" (#1382).
    #[test]
    fn a_file_read_refuses_is_refused_not_answered_with_no_fixes() {
        for (what, data) in [
            ("empty", &b""[..]),
            ("no GROUP row", &b"not an ags file at all"[..]),
        ] {
            let why = refused(data, None).unwrap_or_else(|| panic!("{what}: not refused"));
            assert!(why.contains("not a parseable AGS4 file"), "{what}: {why}");
        }
        let ags3 = refused(b"\"**PROJ\"\r\n\"*PROJ_ID\"\r\n\"P1\"\r\n", None)
            .expect("an AGS3 file is refused");
        assert!(ags3.contains("not supported"), "{ags3}");
        // A byte UTF-8 does not decode: refused whether or not utf-8 is named,
        // fixed once windows-1252 is. The LF ending gives it a fix to offer.
        let cp = b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
\"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"90\xB0\"\n";
        for label in [None, Some("utf-8")] {
            let why = refused(cp, label).unwrap_or_else(|| panic!("{label:?}: not refused"));
            assert!(why.contains("not valid UTF-8"), "{label:?}: {why}");
        }
        assert!(!core(cp, None, Some("windows-1252")).is_empty());
    }

    /// The delivery with its one XTRA row written twice, and the dictionary that
    /// defines XTRA. Only that dictionary gives XTRA a KEY, so only with it is the
    /// repeat a Rule 10a duplicate to remove (#1306).
    const XTRA_TWICE: &[u8] = include_bytes!(
        "../../laterite-ags4-validator/tests/fixtures/custom_dict/delivery_with_xtra_twice.ags"
    );
    const XTRA_DICT: &[u8] =
        include_bytes!("../../laterite-ags4-validator/tests/fixtures/custom_dict/xtra.dict.ags");

    /// The lines whose duplicate row `compute_fixes` offers to remove.
    fn rows_removed(opts: &FixOptions) -> Result<Vec<Option<u32>>, Refusal> {
        let fixes = compute_fixes_core(
            XTRA_TWICE,
            opts.dict_version.as_deref(),
            None,
            opts.dictionary.as_deref(),
            opts.dict_replace.unwrap_or(false),
            &CodeRewrite::default(),
            DateMismatchMode::Values,
        )?;
        Ok(fixes
            .iter()
            .filter(|f| f.kind == laterite_ags4_validator::FixKind::RemoveDuplicateRow)
            .map(|f| f.line)
            .collect())
    }

    #[test]
    fn compute_fixes_uses_the_custom_dictionary_it_is_given() {
        assert_eq!(rows_removed(&FixOptions::default()), Ok(vec![]));
        let with = FixOptions {
            dictionary: Some(XTRA_DICT.to_vec()),
            ..Default::default()
        };
        assert_eq!(rows_removed(&with), Ok(vec![Some(26)]));
    }

    #[test]
    fn a_dictionary_that_cannot_be_used_is_refused_not_ignored() {
        // An empty list would read as "nothing to fix" when the fixes were never
        // computed against the dictionary asked for.
        let broken = FixOptions {
            dictionary: Some(b"{ not a dictionary".to_vec()),
            ..Default::default()
        };
        assert!(rows_removed(&broken).is_err());
        let contradicted = FixOptions {
            dictionary: Some(XTRA_DICT.to_vec()),
            dict_replace: Some(true),
            dict_version: Some("4.1".into()),
            ..Default::default()
        };
        let e = rows_removed(&contradicted).expect_err("refused");
        assert_eq!(e.kind, Kind::BadDict);
        assert!(e.message.contains("replace"), "{e}");
    }

    // ---------------------------------------------------------------
    // apply_fixes_core
    // ---------------------------------------------------------------

    #[test]
    fn applying_fixes_with_an_unknown_encoding_is_refused() {
        // This used to fall back to UTF-8 and REWRITE a file it had just
        // mis-decoded — the one place a silent fallback does permanent damage.
        let msg = err(apply_fixes_core(CLEAN, Some("klingon-1"), &[]));
        assert!(
            msg.to_ascii_lowercase().contains("encoding")
                || msg.to_ascii_lowercase().contains("klingon"),
            "the rejection must name the encoding, got: {msg}"
        );
    }

    #[test]
    fn applying_fixes_to_bytes_the_encoding_does_not_decode_is_refused() {
        // They would otherwise come back as U+FFFD, written into the file (#1382).
        let mut bad = CLEAN.to_vec();
        bad.extend_from_slice(b"\"DATA\",\"\xB0\"\r\n");
        let msg = err(apply_fixes_core(&bad, None, &[]));
        assert!(msg.contains("not valid UTF-8"), "{msg}");
        assert!(apply_fixes_core(&bad, Some("windows-1252"), &[]).is_ok());
    }

    #[test]
    fn applying_no_fixes_returns_the_bytes_unchanged() {
        let out = apply_fixes_core(CLEAN, None, &[]).expect("applies");
        assert_eq!(out, CLEAN, "an empty fix list must be a no-op");
    }

    #[test]
    fn a_bom_survives_when_stripping_it_was_not_selected() {
        // apply_fixes honours "keep the BOM" only because the core reads the RAW
        // bytes for it — encoding_rs eats the mark during decode, so a version
        // that inspected the decoded text would drop it silently.
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(CLEAN);
        let out = apply_fixes_core(&bom, None, &[]).expect("applies");
        assert!(
            out.starts_with(&[0xEF, 0xBB, 0xBF]),
            "the BOM was dropped without a strip_bom fix being selected"
        );
    }

    #[test]
    fn a_cp1252_file_comes_back_as_utf8() {
        // Applying to a cp1252 file also normalises its encoding, which is why
        // the UI resets its encoding select afterwards. 0xB0 is DEGREE SIGN in
        // cp1252 and invalid as standalone UTF-8.
        let mut cp = Vec::from(&b"\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n"[..]);
        cp.extend_from_slice(b"\"UNIT\",\"\"\r\n\"TYPE\",\"X\"\r\n\"DATA\",\"90");
        cp.push(0xB0);
        cp.extend_from_slice(b"\"\r\n");
        let out = apply_fixes_core(&cp, Some("windows-1252"), &[]).expect("applies");
        let text = String::from_utf8(out).expect("output must be valid UTF-8");
        assert!(
            text.contains('\u{00B0}'),
            "the degree sign did not survive the re-encode: {text}"
        );
    }

    /// The web app used to decide for itself whether an edit removes its line
    /// (`web/src/lib/fixpreview.ts`, before #1346). It now reads the engine's
    /// `removes_line`; this is that old test, kept only to show the switch
    /// changed no answer the engine gives.
    fn the_apps_old_test(e: &laterite_ags4_validator::fixes::SpanEdit) -> bool {
        e.start == 0
            && e.replacement.is_empty()
            && e.end > 0
            && e.end as usize == e.expected.chars().count()
    }

    /// The #1243 file: TRAN without TRAN_DLIM / TRAN_RCON, ABBR defining `CP`
    /// and `RC`, and a PA cell `CP+RC`.
    pub(crate) const NO_CONCATENATOR: &[u8] = b"\"GROUP\",\"TRAN\"\r\n\
        \"HEADING\",\"TRAN_ISNO\",\"TRAN_AGS\"\r\n\"UNIT\",\"\",\"\"\r\n\
        \"TYPE\",\"X\",\"X\"\r\n\"DATA\",\"1\",\"4.1\"\r\n\r\n\
        \"GROUP\",\"ABBR\"\r\n\"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
        \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
        \"DATA\",\"LOCA_TYPE\",\"CP\",\"Cable percussion\"\r\n\
        \"DATA\",\"LOCA_TYPE\",\"RC\",\"Rotary cored\"\r\n\r\n\
        \"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_TYPE\"\r\n\
        \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"PA\"\r\n\"DATA\",\"BH1\",\"CP+RC\"\r\n";

    #[test]
    fn an_undeclared_concatenator_is_offered_as_one_risky_fix() {
        use laterite_ags4_validator::FixKind;
        use laterite_ags4_validator::fixes::FixRisk;
        let fixes = core(NO_CONCATENATOR, None, None);
        let concat: Vec<_> = fixes
            .iter()
            .filter(|f| f.kind == FixKind::InsertTranRcon)
            .collect();
        assert_eq!(concat.len(), 1, "{fixes:?}");
        assert_eq!(
            (concat[0].risk, concat[0].rule.as_str()),
            (FixRisk::Risky, "AGS Format Rule 16")
        );
        let text = String::from_utf8(
            apply_fixes_core(NO_CONCATENATOR, None, &[concat[0].clone()]).expect("applies"),
        )
        .expect("utf-8");
        assert!(
            text.contains("\"HEADING\",\"TRAN_ISNO\",\"TRAN_AGS\",\"TRAN_DLIM\",\"TRAN_RCON\"\r\n")
                && text.contains("\"DATA\",\"1\",\"4.1\",\"|\",\"+\"\r\n"),
            "{text}"
        );
    }

    /// For a fix of every kind, `removes_line` on the wire equals the app's old
    /// answer, and is true on the two kinds that drop a row.
    #[test]
    fn removes_line_agrees_with_the_apps_old_test_for_every_fix_kind() {
        let proj = |data: &str| {
            format!(
                "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n{data}"
            )
        };
        let loca = |types: &str, data: &str| {
            format!(
                "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_GL\"\r\n\"UNIT\",\"\",\"m\"\r\n\
                 \"TYPE\",{types}\r\n{data}"
            )
        };
        let tran = |data: &str| {
            format!(
                "\"GROUP\",\"TRAN\"\r\n\"HEADING\",\"TRAN_DLIM\",\"TRAN_RCON\"\r\n\"UNIT\",\"\",\"\"\r\n\
                 \"TYPE\",\"X\",\"X\"\r\n{data}"
            )
        };
        let files: Vec<Vec<u8>> = vec![
            [&b"\xEF\xBB\xBF"[..], proj("\"DATA\",\"P1\"\r\n").as_bytes()].concat(),
            proj("\"DATA\",\"P1\"\r\n").replace("\r\n", "\n").into_bytes(),
            proj("\"DATA\",\"a\rb\"\r\n").into_bytes(),
            proj("\"DATA\",\"O\u{2019}Brien\"\r\n").into_bytes(),
            loca("\"ID\",\"ID\"", "\"DATA\",\"BH1\",\"BH1\"\r\n")
                .replace("\"LOCA_ID\",\"LOCA_GL\"", "\"LOCA_ID\",\"LOCA_ID\"")
                .into_bytes(),
            loca("\"ID\",\"2DP\"", "\"DATA\",\"BH1\",\"1.0\"\r\n").into_bytes(),
            loca("\"ID\",\"2DP\"", "\"DATA\",\"BH1\"\r\n").into_bytes(),
            loca("\"ID\",\"2DP\"", "DATA,BH1,1.00\r\n").into_bytes(),
            loca(
                "\"ID\",\"2DP\"",
                "\"DATA\",\"BH1\",\"10.00\"\r\n\"DATA\",\"BH1\",\"10.00\"\r\n",
            )
            .into_bytes(),
            tran("\"DATA\",\"\",\"+\"\r\n").into_bytes(),
            tran("\"DATA\",\"|\",\"\"\r\n").into_bytes(),
            b"\"GROUP\",\"SAMP\"\r\n\"HEADING\",\"SAMP_ID\",\"SAMP_TYPE\"\r\n\"UNIT\",\"\",\"\"\r\n\
              \"TYPE\",\"ID\",\"PA\"\r\n\"DATA\",\"S1\",\" D\"\r\n\r\n\
              \"GROUP\",\"ABBR\"\r\n\"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
              \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
              \"DATA\",\"SAMP_TYPE\",\"D\",\"Disturbed\"\r\n"
                .to_vec(),
        ];
        let mut fixes: Vec<laterite_ags4_validator::fixes::Fix> =
            files.iter().flat_map(|f| core(f, None, None)).collect();
        fixes.extend(dated(&FixOptions::default()).expect("computes"));
        fixes.extend(
            dated(&FixOptions {
                on_date_mismatch: Some("unit".into()),
                ..Default::default()
            })
            .expect("computes"),
        );
        fixes.extend(
            rewrite(FixOptions {
                on_code_case: Some("standard".into()),
                ..Default::default()
            })
            .expect("computes"),
        );

        let mut kinds: Vec<&str> = fixes.iter().map(|f| f.kind.as_str()).collect();
        kinds.sort_unstable();
        kinds.dedup();
        let every: Vec<String> = serde_json::from_str::<laterite_ags4_validator::FixKind>("\"_\"")
            .expect_err("a bogus kind does not deserialise")
            .to_string()
            .split('`')
            .skip(3)
            .step_by(2)
            .map(str::to_string)
            .collect();
        let mut every: Vec<&str> = every.iter().map(String::as_str).collect();
        every.sort_unstable();
        assert_eq!(kinds, every, "a fixture for every fix kind");

        let mut removals = Vec::new();
        for fix in &fixes {
            let wire = serde_json::to_value(FixDto::of(fix)).expect("plain data");
            for (edit, sent) in fix
                .edits
                .iter()
                .zip(wire["edits"].as_array().expect("edits"))
            {
                let sent = sent["removes_line"].as_bool().expect("a bool");
                assert_eq!(sent, the_apps_old_test(edit), "{:?}: {edit:?}", fix.kind);
                if sent {
                    removals.push(fix.kind);
                }
            }
        }
        removals.sort_by_key(|k| k.as_str());
        removals.dedup();
        assert_eq!(
            removals,
            [
                laterite_ags4_validator::FixKind::RecodeAbbreviation,
                laterite_ags4_validator::FixKind::RemoveDuplicateRow
            ]
        );
    }
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "Fix[]")]
    pub type FixesJs;
}
