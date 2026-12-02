//! Property + fixture-corpus invariants for the fix engine.
//!
//! These assert the guarantees the example tests never did — the gaps that let
//! three real bugs through: a risky transliteration that folded a curly quote to
//! a bare `"` and TRUNCATED the field; a no-op path that leaked non-UTF-8 bytes;
//! and fixes that were only ever checked with `out.contains(...)`, never
//! re-parsed. The meta-property, over generated dirty-but-well-formed AGS4 and
//! over the whole vendored fixture corpus:
//!
//!   (a) fix output is valid UTF-8 (for a UTF-8 source, or whenever a fix ran),
//!   (b) it re-parses,
//!   (c) every line keeps at least its field count — no fix ever drops a field
//!       (the truncation signature) — and lines no fix touched are byte-identical,
//!   (d) re-fixing reaches a fixpoint within a few passes (idempotence is FALSE
//!       in one pass — nSF decade-crossers and ≥3-dup headings need a second).
//!
//! NOT asserted (deliberately): finding-count *monotonicity* ("a fix never adds
//! an error rule"). It is FALSE by design — a structural fix (e.g. `StripEmbeddedCr`
//! removing a stray CR that was corrupting the parse) makes the file parse cleanly,
//! which *unmasks* content findings the broken parse couldn't evaluate. That is
//! correct behaviour, not a regression; genuine corruption is already caught by
//! (b) + (c).
//!
//! Also excluded from the generator (documented sharp edges, filed separately):
//! lone-CR (Mac-classic) line terminators, which `StripEmbeddedCr` mangles.

use std::collections::HashSet;

use encoding_rs::UTF_8;
use laterite_ags4_parse::{line_spans, numbered_line_spans, split_ags_line};
use laterite_ags4_validator::CheckOptions;
use laterite_ags4_validator::fixes::{Fix, FixKind, fix_document};
use laterite_ags4_validator::parse::parse_bytes;
use proptest::prelude::*;

// --- shared helpers -----------------------------------------------------

/// `include_fyi` so Rule 1 (non-ASCII findings are FYI-severity) actually
/// yields the typography fix — the same profile the in-crate `check()` uses.
fn check_opts() -> CheckOptions {
    let mut o = CheckOptions::default();
    o.include_fyi = true;
    o
}

/// The 1-based line numbers any applied `SpanEdit` touched.
fn edited_lines(applied: &[Fix]) -> HashSet<u32> {
    applied
        .iter()
        .flat_map(|f| f.edits.iter().map(|e| e.line))
        .collect()
}

/// (c) — cell preservation / anti-truncation. Compares RECORDS (a leading BOM is
/// stripped first; terminators are not part of a record), so the whole-doc fixes
/// (CRLF/BOM) don't perturb it. For every record the field count never shrinks
/// (a shrink is the truncation signature); and a record no `SpanEdit` touched is
/// byte-identical field-for-field.
///
/// Records, not `str::lines()`: an edit's line is the engine's PHYSICAL line,
/// which counts a lone CR embedded in a quoted cell as a line break (as an editor
/// and python-ags4 do) where `str::lines()` does not (#1052). They pair up by
/// position once the records a `RemoveDuplicateRow` fix dropped are set aside —
/// no other fix in the default menu changes the record count — and the original
/// record's physical number is what an edit names. A dropped record is held to
/// its own promise instead: it must repeat, field for field, an earlier record
/// that stays.
fn assert_cells_preserved(raw: &[u8], fixed: &[u8], applied: &[Fix]) -> Result<(), TestCaseError> {
    let orig = String::from_utf8_lossy(raw);
    let out = String::from_utf8_lossy(fixed);
    let orig = orig.strip_prefix('\u{feff}').unwrap_or(&orig);
    let out = out.strip_prefix('\u{feff}').unwrap_or(&out);
    let mut ol: Vec<(u32, &str)> = numbered_line_spans(orig.as_bytes())
        .map(|(n, s)| (n, &orig[s.start..s.body_end]))
        .collect();
    let dropped: HashSet<u32> = applied
        .iter()
        .filter(|f| f.kind == FixKind::RemoveDuplicateRow)
        .flat_map(|f| f.edits.iter().map(|e| e.line))
        .collect();
    for (line, o) in ol.iter().filter(|(n, _)| dropped.contains(n)) {
        let of = split_ags_line(o);
        prop_assert!(
            ol.iter()
                .any(|(n, e)| n < line && !dropped.contains(n) && split_ags_line(e) == of),
            "line {} was removed but repeats no earlier surviving record: {:?}",
            line,
            o
        );
    }
    ol.retain(|(n, _)| !dropped.contains(n));
    let nl: Vec<&str> = line_spans(out.as_bytes())
        .map(|s| &out[s.start..s.body_end])
        .collect();
    prop_assert_eq!(
        ol.len(),
        nl.len(),
        "fix changed the record COUNT beyond the duplicate rows it removed"
    );
    let touched = edited_lines(applied);
    for ((line, o), n) in ol.iter().zip(nl.iter()) {
        let of = split_ags_line(o);
        let nf = split_ags_line(n);
        prop_assert!(
            nf.len() >= of.len(),
            "line {} lost fields {} -> {} (truncation): {:?} -> {:?}",
            line,
            of.len(),
            nf.len(),
            o,
            n
        );
        if !touched.contains(line) {
            prop_assert_eq!(&of, &nf, "untouched line {} changed", line);
        }
    }
    Ok(())
}

/// The invariant bundle (a)-(d) for one input, in one risk mode.
fn assert_fix_invariants(raw: &[u8], risky: bool) -> Result<(), TestCaseError> {
    let opts = check_opts();
    let input_utf8 = std::str::from_utf8(raw).is_ok();

    let out = fix_document(raw, &opts, risky)
        .map_err(|e| TestCaseError::fail(format!("fix_document errored: {e}")))?;

    // (a) valid UTF-8 — always for a UTF-8 source, and whenever a fix re-emitted.
    // (A non-UTF-8 file read with the default encoding is passed through verbatim
    // per the #416 contract, so only require UTF-8 output when that can't apply.)
    if input_utf8 || !out.applied.is_empty() {
        std::str::from_utf8(&out.fixed)
            .map_err(|e| TestCaseError::fail(format!("output is not valid UTF-8: {e}")))?;
    }

    // (b) re-parses.
    parse_bytes(&out.fixed, UTF_8)
        .map_err(|e| TestCaseError::fail(format!("output did not re-parse: {e:?}")))?;

    // (c) cell preservation / no truncation.
    assert_cells_preserved(raw, &out.fixed, &out.applied)?;

    // (d) fixpoint within 4 passes (idempotence is false in one).
    let mut cur = out.fixed;
    let mut reached = false;
    for _ in 0..4 {
        let step = fix_document(&cur, &opts, risky)
            .map_err(|e| TestCaseError::fail(format!("fix_document errored on re-pass: {e}")))?;
        if step.applied.is_empty() {
            prop_assert_eq!(&step.fixed, &cur, "a no-op pass still changed bytes");
            reached = true;
            break;
        }
        cur = step.fixed;
    }
    prop_assert!(reached, "no fixpoint within 4 passes");

    Ok(())
}

// --- generator ----------------------------------------------------------

/// Arbitrary cell text — the parse leaf's field shape widened with the
/// syntactically-loaded troublemakers: `"` and `,`, curly quotes (fold to `"`),
/// an ideographic comma (folds to `,`), the replacement char (folds to `?`),
/// accents, a CJK slice — but never a raw line terminator.
fn cell_text() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            prop::char::range(' ', '~'),
            Just('"'),
            Just(','),
            prop::char::range('\u{00a1}', '\u{017f}'),
            prop::char::range('\u{4e00}', '\u{4e80}'),
            Just('°'),
            Just('µ'),
            Just('\u{201c}'),
            Just('\u{201d}'),
            Just('\u{3001}'),
            Just('\u{2028}'), // line separator — folds to "\n" (must not split the record)
            Just('\u{2029}'), // paragraph separator — same
            Just('\u{fffd}'),
            Just('🦀'),
        ]
        .prop_filter("no line terminators", |c| *c != '\r' && *c != '\n'),
        0..8,
    )
    .prop_map(|cs| cs.into_iter().collect())
}

/// One cell: mostly arbitrary text (the typography/quoting stress), sometimes a
/// numeric or datetime literal so that — landing under a numeric/DT column — the
/// reformat / canonicalise fixes fire too.
fn any_cell() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => cell_text(),
        1 => prop_oneof![
            Just("1.5"), Just("0.997"), Just("150"), Just("12.30"), Just("1234.5678"), Just("-0.99"),
        ].prop_map(str::to_string),
        1 => prop_oneof![
            // Unambiguous (Safe, applied under the default tier) + one genuinely
            // mm/dd-ambiguous value (Risky, applied only in the risky run).
            Just("2020-08-18"), Just("18/08/2020"), Just("2020-8-1"),
            Just("01/02/2020"), Just("notadate"),
        ].prop_map(str::to_string),
    ]
}

fn type_code() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("X"),
        Just("2DP"),
        Just("1SCI"),
        Just("3SF"),
        Just("DT"),
    ]
    .prop_map(str::to_string)
}

fn group_code() -> impl Strategy<Value = String> {
    "[A-Z]{4}".prop_filter("not PROJ/TRAN", |c: &String| {
        c.as_str() != "PROJ" && c.as_str() != "TRAN"
    })
}

/// One non-PROJ group: a KEY `<CODE>_ID` column plus 0-2 further typed columns
/// (`types`), and 1-2 data rows.
#[derive(Debug, Clone)]
struct Grp {
    code: String,
    types: Vec<String>,
    rows: Vec<Vec<String>>,
}

fn grp() -> impl Strategy<Value = Grp> {
    (group_code(), prop::collection::vec(type_code(), 0..3))
        .prop_flat_map(|(code, types)| {
            let ncols = types.len() + 1; // + the ID column
            (
                Just(code),
                Just(types),
                prop::collection::vec(prop::collection::vec(any_cell(), ncols..=ncols), 1..3),
            )
        })
        .prop_map(|(code, types, rows)| Grp { code, types, rows })
}

#[derive(Debug, Clone)]
struct Dirt {
    bom: bool,
    lf_only: bool,
    no_trailing_nl: bool,
    dup_heading: bool,
    short_row: bool,
    cr_in_cell: bool,
}

fn dirt() -> impl Strategy<Value = Dirt> {
    (
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(bom, lf_only, no_trailing_nl, dup_heading, short_row, cr_in_cell)| Dirt {
                bom,
                lf_only,
                no_trailing_nl,
                dup_heading,
                short_row,
                cr_in_cell,
            },
        )
}

#[derive(Debug, Clone)]
struct Doc {
    groups: Vec<Grp>,
    dirt: Dirt,
}

fn doc() -> impl Strategy<Value = Doc> {
    (prop::collection::vec(grp(), 1..3), dirt()).prop_map(|(groups, dirt)| Doc { groups, dirt })
}

fn q(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}
fn row(cells: &[String]) -> String {
    cells.iter().map(|c| q(c)).collect::<Vec<_>>().join(",")
}

/// Render a `Doc` to AGS4 bytes with its dirt applied.
fn render(d: &Doc) -> Vec<u8> {
    // A minimal PROJ root (the fixer needs structure, not semantic validity).
    let mut lines: Vec<String> = vec![
        row(&["GROUP".into(), "PROJ".into()]),
        row(&["HEADING".into(), "PROJ_ID".into()]),
        row(&["UNIT".into(), String::new()]),
        row(&["TYPE".into(), "ID".into()]),
        row(&["DATA".into(), "P1".into()]),
    ];

    for (gi, g) in d.groups.iter().enumerate() {
        let mut headings: Vec<String> = vec!["HEADING".into(), format!("{}_ID", g.code)];
        for ci in 0..g.types.len() {
            headings.push(format!("{}_{}", g.code, ci));
        }
        // Rule 7 duplicate-heading dirt: make the 2nd heading equal the 1st.
        if d.dirt.dup_heading && gi == 0 && headings.len() >= 3 {
            let dup = headings[1].clone();
            headings[2] = dup;
        }
        let mut units: Vec<String> = vec!["UNIT".into(), String::new()];
        let mut types: Vec<String> = vec!["TYPE".into(), "ID".into()];
        for ty in &g.types {
            units.push(if ty == "DT" {
                "yyyy-mm-dd".into()
            } else {
                String::new()
            });
            types.push(ty.clone());
        }
        lines.push(row(&["GROUP".into(), g.code.clone()]));
        lines.push(row(&headings));
        lines.push(row(&units));
        lines.push(row(&types));
        for (ri, r) in g.rows.iter().enumerate() {
            let mut cells: Vec<String> = vec!["DATA".into()];
            cells.extend(r.iter().cloned());
            // short-row dirt: drop the final field of the very last data row.
            let short = d.dirt.short_row
                && gi + 1 == d.groups.len()
                && ri + 1 == g.rows.len()
                && cells.len() > 2;
            if short {
                cells.pop();
            }
            let mut line = row(&cells);
            // embedded-CR dirt: splice a lone \r inside a quoted DATA cell of the
            // first group's first row (Rule 6). Placed mid-line, never as a
            // terminator, so `str::lines()` keeps it in-line.
            if d.dirt.cr_in_cell
                && gi == 0
                && ri == 0
                && let Some(pos) = line.find("\",\"")
            {
                line.insert(pos + 3, '\r');
            }
            lines.push(line);
        }
    }

    let sep = if d.dirt.lf_only { "\n" } else { "\r\n" };
    let mut body = lines.join(sep);
    if !d.dirt.no_trailing_nl {
        body.push_str(sep);
    }
    let mut bytes = Vec::new();
    if d.dirt.bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

// --- properties ---------------------------------------------------------

proptest! {
    #[test]
    fn fix_invariants_safe(d in doc()) {
        assert_fix_invariants(&render(&d), false)?;
    }

    #[test]
    fn fix_invariants_risky(d in doc()) {
        assert_fix_invariants(&render(&d), true)?;
    }
}

// --- the one fix that removes records -----------------------------------

/// The generator above names its groups at random, so Rule 10a has no KEY to
/// judge them by and the duplicate-row removal never fires there. This drives
/// it through the same invariant bundle on a group the dictionary knows: copies
/// in both quotings, a KEY-sharing row that differs, and a row in between.
#[test]
fn duplicate_row_removal_upholds_the_invariants() {
    let raw = "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_REM\"\r\n\
               \"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\
               \"DATA\",\"BH1\",\"clay\"\r\n\"DATA\",\"BH1\",\"clay\"\r\n\
               \"DATA\",\"BH2\",\"sand\"\r\n\"DATA\",\"BH1\",\"silt\"\r\n\
               DATA,BH1,clay\r\n\"DATA\",\"BH2\",\"sand\"\r\n";
    for risky in [false, true] {
        let out = fix_document(raw.as_bytes(), &check_opts(), risky).expect("fixes");
        let removed = out
            .applied
            .iter()
            .filter(|f| f.kind == FixKind::RemoveDuplicateRow)
            .count();
        assert_eq!(removed, 3, "{:?}", out.applied);
        if let Err(e) = assert_fix_invariants(raw.as_bytes(), risky) {
            panic!("risky={risky}: {e:?}");
        }
    }
}

// --- deterministic sweep over the vendored fixture corpus ---------------

#[test]
fn fixture_corpus_upholds_the_invariants() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-corpus-qa/vendor/pyags4-tests");
    // Fail, never skip: this read a path that never existed and skipped on it,
    // so it passed on every run without checking a file (#1110). The corpus
    // is committed, so its absence is a broken path, not an optional input.
    assert!(
        dir.is_dir(),
        "fixture corpus not found at {} — the sweep would check nothing",
        dir.display()
    );
    let (mut checked, mut skipped) = (0, 0);
    for entry in std::fs::read_dir(&dir).expect("read vendor dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("ags") {
            continue;
        }
        let mut raw = std::fs::read(&path).expect("read fixture");
        // The cp1252 and latin1 Rule 1 fixtures are not UTF-8, which `fix`
        // refuses rather than write U+FFFD out (#1382). Swept as the text
        // their encoding names, so the corpus still covers them.
        if std::str::from_utf8(&raw).is_err() {
            raw = encoding_rs::WINDOWS_1252
                .decode(&raw)
                .0
                .into_owned()
                .into_bytes();
        }
        // A non-AGS4 fixture (e.g. the AGS3 sample) can't be fixed — fix_document
        // rejects the edition. That refusal is correct; skip it, don't fail.
        if fix_document(&raw, &check_opts(), false).is_err() {
            skipped += 1;
            continue;
        }
        for risky in [false, true] {
            if let Err(e) = assert_fix_invariants(&raw, risky) {
                panic!("{} (risky={risky}): {e:?}", path.display());
            }
        }
        checked += 1;
    }
    eprintln!("fixture sweep: {checked} checked, {skipped} skipped (non-AGS4)");
    assert!(
        checked >= 80,
        "expected the full vendored corpus, saw {checked}"
    );
}
