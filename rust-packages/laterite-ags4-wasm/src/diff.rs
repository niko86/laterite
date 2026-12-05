//! `diff()` — the KEY-aware, type-aware revision comparison.
//!
//! The comparison itself lives in the shared `laterite-ags4-diff` leaf (PyO3 and
//! the CLI reuse it); this parses both sides, decides which edition's KEY
//! headings identify a row, and hands the result back. That decision is the
//! only real one here, and getting it wrong silently changes what counts as
//! "the same row".
use crate::boundary::{Kind, Refusal, WasmOptions, decode_opts, to_js};
use crate::resolve::{build_custom_dict, resolve_dict_override, resolve_encoding};
use laterite_ags4_validator::{dict::Dictionary, resolve_dict_version, tran_ags_of};
use wasm_bindgen::prelude::*;

// The `diff` result. The shapes are `laterite-ags4-diff`'s, not this crate's —
// but publishing them here is still right: this is the door a JS caller comes
// through, and the alternative (what the web app did) is every consumer keeping
// its own copy. `ts_interfaces_match_the_serde_structs` binds these to the leaf's
// real structs, so "owned elsewhere" does not mean "unchecked here".
ts_section! {
    #[cfg(feature = "diff")]
    TS_DIFF_RESULT,
    TS_DIFF_RESULT_SECTION,
    r#"
/** One changed cell of a row matched on both sides. */
export interface CellDelta {
  heading: string;
  /** The AGS TYPE code the two cells were compared AS — a numeric compare is
   *  value-wise, so `"1.50"` and `"1.5"` are equal under `2DP` but differ as
   *  raw text. */
  type: string;
  /** Raw value on each side; `null` when that side's row is shorter than the
   *  heading list. */
  a: string | null;
  b: string | null;
}

/** One row's verdict. */
export interface RowDelta {
  kind: "added" | "removed" | "changed";
  /** The KEY values identifying the row — or the whole-row tuple when the
   *  group has no dictionary KEY headings (see `GroupDelta.keyed`). */
  key: string[];
  line_a: number | null;
  line_b: number | null;
  /** Populated only for `kind === "changed"`. */
  cells: CellDelta[];
}

/** One group's change summary. */
export interface GroupDelta {
  code: string;
  /** TRUE totals, independent of any `maxRowsPerGroup` cap — so `rows.length`
   *  may be smaller than `added + removed + changed`. */
  added: number;
  removed: number;
  changed: number;
  /** Structural change: headings present on only one side. */
  headings_added: string[];
  headings_removed: string[];
  /** `false` ⇒ rows were matched on the whole-row tuple because the dictionary
   *  gave this group no KEY headings. Matching is weaker; a row that changed
   *  in every cell reads as one removal plus one addition. */
  keyed: boolean;
  key_headings: string[];
  rows: RowDelta[];
}

/** The `diff` result: a KEY-aware, type-aware comparison of two files. */
export interface RevisionDelta {
  /** Groups with at least one row or heading change, in `b`'s file order,
   *  then the groups only `a` had. */
  groups: GroupDelta[];
  groups_added: string[];
  groups_removed: string[];
  total_added: number;
  total_removed: number;
  total_changed: number;
}
"#
}

#[cfg(feature = "diff")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "RevisionDelta")]
    pub type RevisionDeltaJs;
}

/// `diff`'s named options. `encoding`, not `encodingLabel` — see [`MergeOptions`].
#[cfg(feature = "diff")]
#[cfg_attr(test, derive(serde::Serialize))]
#[derive(serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct DiffOptions {
    /// Force the edition instead of reading it from `b`'s `TRAN_AGS` (#1311):
    /// `merge`'s and `validate`'s option, and what every other surface's diff
    /// takes. With a `dictionary` it is that dictionary's base.
    dict_version: Option<String>,
    encoding: Option<String>,
    max_rows_per_group: Option<u32>,
    /// A custom dictionary's bytes (#1305): it supplies the KEY headings, as
    /// `validate`'s `dictionary` supplies the definitions.
    #[serde(with = "serde_bytes")]
    dictionary: Option<Vec<u8>>,
    dict_replace: Option<bool>,
    /// Compare a row's excess fields away rather than refuse it, as `read`'s
    /// option of the same name (#1416).
    truncate_excess_fields: Option<bool>,
}

#[cfg(feature = "diff")]
impl WasmOptions for DiffOptions {
    const KEYS: &'static [&'static str] = &[
        "dictVersion",
        "encoding",
        "maxRowsPerGroup",
        "dictionary",
        "dictReplace",
        "truncateExcessFields",
    ];
    const WHAT: &'static str = "diff options";
}

#[cfg(feature = "diff")]
#[wasm_bindgen(typescript_custom_section)]
const TS_DIFF_OPTIONS: &'static str = r#"
/** Named options for `diff`. */
export interface DiffOptions {
  /** Force the edition rather than reading it from `b`'s `TRAN_AGS`. It
   *  decides which headings are a group's KEY, so which rows are the same
   *  row. With `dictionary` it is that dictionary's base. */
  dictVersion?: "auto" | "4.0.3" | "4.0.4" | "4.1" | "4.1.1" | "4.2";
  /** `"utf-8"` (default) or `"windows-1252"`, applied to BOTH inputs. */
  encoding?: "utf-8" | "windows-1252";
  /** Cap how many per-row deltas each group SERIALISES. The
   *  `added`/`removed`/`changed` counts stay true totals either way, so a cap
   *  bounds the payload without lying about the size of the change. Omit for
   *  everything. */
  maxRowsPerGroup?: number;
  /** A custom AGS4 dictionary (`.ags` or JSON) as raw bytes, layered over a
   *  base edition detected from the dictionary itself unless `dictVersion`
   *  forces it. It supplies the KEY
   *  headings rows are matched on, so a group only it defines pairs a revised
   *  row with its prior self instead of reading as a removal and an addition.
   *  `b`'s `TRAN_AGS` is then not consulted. */
  dictionary?: Uint8Array;
  /** With `dictionary`, replace the bundled base entirely rather than
   *  overlaying on it. Contradicts `dictVersion`; both is an error. */
  dictReplace?: boolean;
  /** Compare a DATA row with more fields than its group has headings without
   *  the extra values, as `read`'s option of the same name reads it, instead
   *  of throwing as `read` does (default `false`). */
  truncateExcessFields?: boolean;
}
"#;

#[cfg(feature = "diff")]
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "DiffOptions")]
    pub type DiffOptionsJs;
}

/// Compare two AGS4 files.
///
/// * `opts` — a `DiffOptions` object; every field optional, so `diff(a, b)`
///   is a complete call. An unrecognised key is refused by name.
///
/// Behind the `diff` feature (#330).
#[cfg(feature = "diff")]
#[wasm_bindgen]
pub fn diff(a: &[u8], b: &[u8], opts: Option<DiffOptionsJs>) -> Result<RevisionDeltaJs, Refusal> {
    console_error_panic_hook::set_once();
    let o: DiffOptions = decode_opts(opts.map(JsValue::from))?;
    let delta = diff_core(a, b, &o)?;
    to_js(&delta)
}

/// The host-testable core of [`diff`]: decode both files, resolve the edition,
/// and run the shared comparison.
///
/// Which edition is a real decision and it is made here — KEY headings come
/// from the dictionary, and picking the wrong one silently changes what counts
/// as "the same row". It reads `b`'s `TRAN_AGS` (the newer file) unless
/// `dictVersion` forces one, and falls back to the standard, and none of that
/// could be reached from a test while it sat behind `RevisionDeltaJs`.
#[cfg(feature = "diff")]
fn diff_core(
    a: &[u8],
    b: &[u8],
    o: &DiffOptions,
) -> Result<laterite_ags4_diff::RevisionDelta, Refusal> {
    let encoding = resolve_encoding(o.encoding.as_deref())?;
    // Lossless, as `read` is: a byte the encoding does not decode is refused as
    // not AGS4 rather than compared as U+FFFD (#1382).
    let pa = crate::read::parse_as_read(a, encoding)?;
    let pb = crate::read::parse_as_read(b, encoding)?;
    crate::read::refuse_excess_fields(&[&pa, &pb], o.truncate_excess_fields.unwrap_or(false))?;

    // KEY headings come from the dictionary: a custom one when given (#1305),
    // else the edition `dictVersion` forces (#1311), else the revision's
    // TRAN_AGS (the "new" file), falling back to the standard. Without
    // `dictVersion` a custom dictionary's base is detected from the dictionary
    // itself, as before.
    let over = resolve_dict_override(o.dict_version.as_deref())?;
    let custom = build_custom_dict(
        o.dictionary.as_deref(),
        o.dict_replace.unwrap_or(false),
        over,
        encoding,
    )?
    .map(|c| {
        c.build_delta()
            .map_err(|e| Kind::BadDict.with(e.to_string()))
    })
    .transpose()?;
    let dict = match &custom {
        Some(overlay) => Dictionary::layered(overlay),
        None => Dictionary::bundled(
            resolve_dict_version(over, tran_ags_of(&pb).as_deref())
                .map(|(dv, _)| dv)
                .unwrap_or(laterite_ags4_validator::dict::FALLBACK),
        ),
    };
    let cap = o.max_rows_per_group.map(|c| c as usize);

    // The KEY-aware/type-aware comparison itself lives in the shared
    // laterite-ags4-diff leaf (so PyO3 + the CLI reuse it); this only parses,
    // resolves the dictionary, and hands the result back.
    Ok(laterite_ags4_diff::diff_parsed(&pa, &pb, &dict, cap))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdata::{LOCA_A, LOCA_B};

    // ---------------------------------------------------------------
    // diff_core
    // ---------------------------------------------------------------

    #[cfg(feature = "diff")]
    #[test]
    fn diffing_with_an_unknown_encoding_is_refused() {
        let o = DiffOptions {
            encoding: Some("klingon-1".into()),
            ..Default::default()
        };
        assert_eq!(
            crate::testdata::refused(diff_core(LOCA_A, LOCA_B, &o)),
            ("invalid_argument", 5)
        );
    }

    #[cfg(feature = "diff")]
    #[test]
    fn an_unparseable_side_is_reported() {
        // Either side, in `read`'s kind for the same bytes (#1298).
        let o = DiffOptions::default();
        assert_eq!(
            crate::testdata::refused(diff_core(b"junk", LOCA_B, &o)),
            ("not_ags4", 4)
        );
        assert_eq!(
            crate::testdata::refused(diff_core(LOCA_A, b"junk", &o)),
            ("not_ags4", 4)
        );
        let o = DiffOptions {
            dict_version: Some("9.9".into()),
            ..Default::default()
        };
        assert_eq!(
            crate::testdata::refused(diff_core(LOCA_A, LOCA_B, &o)),
            ("bad_dict", 5)
        );
    }

    /// A row with more fields than headings is refused on either side, in
    /// `read`'s words, rather than compared without its extra values (#1416);
    /// `truncateExcessFields` compares it as `read` with that option reads it.
    #[cfg(feature = "diff")]
    #[test]
    fn excess_fields_are_refused_as_read_refuses_them_unless_truncated() {
        let excess: &[u8] =
            include_bytes!("../../laterite-ags4-xcheck/cases/inputs/excess_fields.ags");
        let o = DiffOptions::default();
        for r in [diff_core(excess, LOCA_B, &o), diff_core(LOCA_A, excess, &o)] {
            let msg = crate::testdata::err(r);
            assert_eq!(
                msg,
                laterite_ags4_parse::excess_fields_refusal(
                    "LOCA",
                    11,
                    3,
                    2,
                    "{ truncateExcessFields: true }"
                )
            );
        }
        let truncated = DiffOptions {
            truncate_excess_fields: Some(true),
            ..Default::default()
        };
        assert!(diff_core(excess, excess, &truncated).is_ok());
    }

    #[cfg(feature = "diff")]
    #[test]
    fn a_custom_dictionary_decides_which_rows_are_the_same_row() {
        // XTRA is a group only the dictionary keys (#1305): bare, its revised
        // row is a removal and an addition; under the dictionary, one change.
        const A: &[u8] = include_bytes!(
            "../../laterite-ags4-validator/tests/fixtures/custom_dict/xtra_rev_a.ags"
        );
        const B: &[u8] = include_bytes!(
            "../../laterite-ags4-validator/tests/fixtures/custom_dict/xtra_rev_b.ags"
        );
        const DICT: &[u8] = include_bytes!(
            "../../laterite-ags4-validator/tests/fixtures/custom_dict/xtra.dict.json"
        );
        let xtra = |o: &DiffOptions| {
            let d = diff_core(A, B, o).expect("diffs");
            let g = d
                .groups
                .into_iter()
                .find(|g| g.code == "XTRA")
                .expect("XTRA");
            (g.keyed, g.added, g.removed, g.changed)
        };
        assert_eq!(xtra(&DiffOptions::default()), (false, 1, 1, 0));
        let with = DiffOptions {
            dictionary: Some(DICT.to_vec()),
            ..Default::default()
        };
        assert_eq!(xtra(&with), (true, 0, 0, 1));
        let junk = DiffOptions {
            dictionary: Some(b"not a dictionary".to_vec()),
            ..Default::default()
        };
        assert!(diff_core(A, B, &junk).is_err());
    }

    /// One `DISC` row whose `DISC_DIP` is `dip`, with no TYPE for that heading
    /// so the dictionary supplies it: `0DP` in 4.0.3, `X` from 4.0.4 on. No
    /// `TRAN_AGS`, so the edition is the fallback unless one is forced.
    #[cfg(feature = "diff")]
    fn disc(dip: &str) -> Vec<u8> {
        format!(
            "\"GROUP\",\"DISC\"\r\n\
             \"HEADING\",\"LOCA_ID\",\"DISC_TOP\",\"DISC_BASE\",\"FRAC_SET\",\"DISC_NUMB\",\"DISC_DIP\"\r\n\
             \"UNIT\",\"\",\"m\",\"m\",\"\",\"\",\"deg\"\r\n\
             \"TYPE\",\"ID\",\"2DP\",\"2DP\",\"X\",\"X\"\r\n\
             \"DATA\",\"BH01\",\"1.00\",\"2.00\",\"S1\",\"1\",\"{dip}\"\r\n"
        )
        .into_bytes()
    }

    /// `DISC`'s changed-row count between `disc("45")` and `disc("045")`.
    #[cfg(feature = "diff")]
    fn disc_changed(o: &DiffOptions) -> Result<usize, crate::boundary::Refusal> {
        let d = diff_core(&disc("45"), &disc("045"), o)?;
        Ok(d.groups
            .iter()
            .find(|g| g.code == "DISC")
            .map_or(0, |g| g.changed))
    }

    #[cfg(feature = "diff")]
    #[test]
    fn a_forced_edition_decides_how_a_cell_is_compared() {
        // #1311: `045` against `45` is a change as text and none as a number,
        // and which one `DISC_DIP` is depends on the edition alone.
        assert_eq!(disc_changed(&DiffOptions::default()), Ok(1));
        let forced = |dv: &str| DiffOptions {
            dict_version: Some(dv.into()),
            ..Default::default()
        };
        assert_eq!(disc_changed(&forced("4.0.3")), Ok(0));
        assert_eq!(disc_changed(&forced("4.2")), Ok(1));
        assert!(disc_changed(&forced("4.9")).is_err());
    }

    #[cfg(feature = "diff")]
    #[test]
    fn a_forced_edition_is_a_custom_dictionarys_base() {
        // With `dictionary`, `dictVersion` is its base, as on `merge`: DISC is
        // not in the XTRA dictionary, so the base types its `DISC_DIP`.
        const DICT: &[u8] = include_bytes!(
            "../../laterite-ags4-validator/tests/fixtures/custom_dict/xtra.dict.json"
        );
        let with = |dv: &str, replace: bool| DiffOptions {
            dict_version: Some(dv.into()),
            dictionary: Some(DICT.to_vec()),
            dict_replace: Some(replace),
            ..Default::default()
        };
        assert_eq!(disc_changed(&with("4.0.3", false)), Ok(0));
        assert_eq!(disc_changed(&with("4.2", false)), Ok(1));
        assert!(disc_changed(&with("4.2", true)).is_err());
    }

    #[cfg(feature = "diff")]
    #[test]
    fn a_file_diffed_against_itself_reports_nothing() {
        let d = diff_core(LOCA_A, LOCA_A, &DiffOptions::default()).expect("diffs");
        assert_eq!((d.total_added, d.total_removed, d.total_changed), (0, 0, 0));
        assert!(
            d.groups.is_empty(),
            "no group should be reported as changed"
        );
    }

    #[cfg(feature = "diff")]
    #[test]
    fn rows_are_matched_by_key_not_position() {
        // BH01 changed value, BH02 is gone, BH03 is new. Matching by position
        // instead would report two changes and no add/remove.
        let d = diff_core(LOCA_A, LOCA_B, &DiffOptions::default()).expect("diffs");
        assert_eq!(d.total_changed, 1, "BH01's coordinate changed");
        assert_eq!(d.total_removed, 1, "BH02 is gone");
        assert_eq!(d.total_added, 1, "BH03 is new");
        let loca = d.groups.iter().find(|g| g.code == "LOCA").expect("LOCA");
        assert!(loca.keyed, "LOCA has dictionary KEY headings");
        assert!(loca.key_headings.contains(&"LOCA_ID".to_string()));
    }

    #[cfg(feature = "diff")]
    #[test]
    fn a_row_cap_bounds_the_payload_without_lying_about_the_totals() {
        // The documented contract: `maxRowsPerGroup` caps what each group
        // SERIALISES, and the added/removed/changed counts stay true totals. A
        // cap that also truncated the counts would tell the user a three-row
        // change was a one-row change.
        let capped = DiffOptions {
            max_rows_per_group: Some(1),
            ..Default::default()
        };
        let d = diff_core(LOCA_A, LOCA_B, &capped).expect("diffs");
        let loca = d.groups.iter().find(|g| g.code == "LOCA").expect("LOCA");
        assert_eq!(loca.rows.len(), 1, "the cap must bound the serialised rows");
        assert_eq!(
            loca.added + loca.removed + loca.changed,
            3,
            "the totals must survive the cap"
        );
        assert_eq!(d.total_added + d.total_removed + d.total_changed, 3);
    }
}
