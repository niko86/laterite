//! Line-level lexical rules: AGS4.1 Rules 1, 3, 5, 6.
//!
//! CLEAN-ROOM. Implemented from the AGS4.1 specification
//! (`reports/AGS 4_1.pdf` §4.1.1). python-ags4 (LGPL-3.0) was read only
//! to learn how the spec's deliberately-loose wording is interpreted in
//! practice — those interpretations are facts about the AGS standard,
//! not copyrightable expression. No python-ags4 code, structure, or
//! algorithm was copied; this design operates over the pre-parsed
//! `ParsedFile` rather than python-ags4's stream-with-mutable-dict
//! approach.
//!
//! Spec text (verbatim, for the implementer):
//!
//! * **Rule 1** — "The data file shall be entirely composed of ASCII
//!   characters." In practice the AGS toolchain treats code points
//!   128–255 (extended/Latin-1, e.g. `°`) as a tolerated FYI, and only
//!   code points > 255 (smart quotes, em-dashes, …) as a hard Rule 1
//!   error. We follow that interpretation: the FYI is suppressed unless
//!   `include_fyi`, matching `ags4_cli check`'s default of errors-only.
//!   (We're UTF-8-only and reject non-UTF-8 at parse time, so a line
//!   here is always valid Unicode; the only question is code-point
//!   range.)
//! * **Rule 3** — every non-blank row must start with one of the five
//!   data descriptors GROUP / HEADING / UNIT / TYPE / DATA.
//! * **Rule 5** — every field enclosed in `"..."`; an embedded quote
//!   doubled (`""`). A line ending in `","` has an empty *unquoted*
//!   trailing field → violation.
//! * **Rule 6** — comma separator; no CR/LF inside a row. python-ags4
//!   no-ops this (says 2a/4b/5 subsume it). We add one cheap,
//!   independent check the spec explicitly demands and python skips: a
//!   stray CR (U+000D) *inside* the line content (our parser strips the
//!   legitimate line-terminator CR, so any remaining CR is embedded and
//!   illegal).

use crate::CheckOptions;
use crate::findings::{Location, Severity, Sink, add, add_at};
use crate::parse::ParsedFile;
use laterite_ags4_parse::scan::first_field;

pub(crate) const RULE_1: &str = "AGS Format Rule 1";
const RULE_1_FYI: &str = "FYI (Related to Rule 1)";
const RULE_3: &str = "AGS Format Rule 3";
pub(crate) const RULE_5: &str = "AGS Format Rule 5";
pub(crate) const RULE_6: &str = "AGS Format Rule 6";

const DESCRIPTORS: [&str; 5] = ["GROUP", "HEADING", "UNIT", "TYPE", "DATA"];

pub fn check(parsed: &ParsedFile, opts: &CheckOptions, found: &mut impl Sink) {
    // BOM finding fires once at line 1 if the file started with EF BB BF
    // (`parse_file_with_encoding` sets the flag — see parse.rs). python-ags4
    // emits a Rule 1 error AND a FYI (Related to Rule 1) for the BOM case;
    // we mirror both. The per-line non-ASCII loop below still runs (a BOM-
    // bearing file may also have extended-ASCII content downstream).
    if parsed.has_bom {
        add(
            found,
            RULE_1,
            Some(1),
            "",
            "Has Non-ASCII character(s) (assuming that file encoding \
             is 'utf-8') and/or a byte-order-mark (BOM).",
        );
        if opts.include_fyi {
            add_at(
                found,
                RULE_1_FYI,
                Some(1),
                "",
                "If a BOM is present, then it is highly recommended \
                 that the file be saved without BOM encoding to avoid \
                 issues with other software.",
                Location::default(),
                Severity::Fyi,
            );
        }
    }
    for rl in &parsed.raw_lines {
        let line = parsed.line_text(rl);
        let n = rl.number;

        rule_1(line, n, opts, found);

        // Blank / whitespace-only lines are legitimate group separators
        // (Rule 2a context); the structural rules below don't apply.
        if line.trim().is_empty() {
            continue;
        }

        rule_3(line, n, found);
        rule_5(line, n, found);
        rule_6(line, n, found);
    }
}

/// Rule 1 — character set.
fn rule_1(line: &str, n: u32, opts: &CheckOptions, found: &mut impl Sink) {
    // The overwhelmingly common case is a pure-ASCII line, which is compliant.
    // `str::is_ascii` is a word-at-a-time byte scan, where the old per-char
    // `max_cp` loop decoded every scalar — so this replaces the hot path's only
    // full-line walk with a vectorised one, and the scalar decode below now runs
    // only on the rare line that actually carries a non-ASCII character.
    if line.is_ascii() {
        return; // pure ASCII — compliant
    }
    let max_cp = line.chars().map(|c| c as u32).max().unwrap_or(0);
    if max_cp > 255 {
        let desc = if n == 1 {
            "Line contains non-ASCII character(s) (code point > 255), or a \
             byte-order mark. Save the file as plain UTF-8 ASCII."
        } else {
            "Line contains non-ASCII character(s) (code point > 255)."
        };
        // Span the first offending char (the half-open [i, i+1) range, in
        // char offsets) so the UI lights exactly it, not the whole line.
        let span = first_codepoint_over(line, 255).map(|i| (i, i + 1));
        add_at(
            found,
            RULE_1,
            Some(n),
            "",
            desc,
            Location {
                char_span: span,
                ..Default::default()
            },
            Severity::Error,
        );
    } else if opts.include_fyi {
        // 128..=255: extended/Latin-1. Tolerated; informational only.
        // Tint the first offending char so the UI can point at it.
        let span = first_codepoint_over(line, 127).map(|i| (i, i + 1));
        add_at(
            found,
            RULE_1_FYI,
            Some(n),
            "",
            "Line contains extended-ASCII character(s) (code point 128–255). \
             Permitted but plain ASCII is preferred.",
            Location {
                char_span: span,
                ..Default::default()
            },
            Severity::Fyi,
        );
    }
}

/// Char offset (Unicode scalar count, not byte) of the first char whose
/// code point exceeds `threshold`, or `None` if every char is at/below
/// it. Used to point Rule 1's span at the exact offending character.
// `i` is a char offset within ONE AGS4 line — bounded well under u32::MAX.
#[allow(clippy::cast_possible_truncation)]
fn first_codepoint_over(line: &str, threshold: u32) -> Option<u32> {
    line.chars()
        .position(|c| c as u32 > threshold)
        .map(|i| i as u32)
}

/// Rule 3 — leading data descriptor.
fn rule_3(line: &str, n: u32, found: &mut impl Sink) {
    // Only field 0 is needed. This used to call `split_ags_line`, which
    // allocates a Vec<String> of EVERY field (~21 allocations on a 20-column
    // DATA row) and then read one of them — on every line of every file, making
    // it ~68% of this rule family's cost. `first_field` borrows instead.
    //
    // Same RAW value policy `split_ags_line` uses, so an unquoted or
    // unterminated field reads identically. It cannot unescape a `""`, which is
    // sound here: no descriptor contains a quote.
    let first = first_field(line).unwrap_or("");
    if !DESCRIPTORS.contains(&first) {
        add(
            found,
            RULE_3,
            Some(n),
            "",
            "Row does not start with a valid data descriptor \
             (GROUP / HEADING / UNIT / TYPE / DATA).",
        );
    }
}

/// Rule 5 — every field double-quote enclosed; embedded quotes doubled.
///
/// python-ags4 emits two distinct messages depending on which Rule 5
/// sub-violation tripped — and its own `test_rule_5`_{1,2} asserts on
/// the exact wording. We classify the deviation type and emit
/// matching distinct descs so `compat.check_file` can parity-match
/// without a translator branch.
fn rule_5(line: &str, n: u32, found: &mut impl Sink) {
    let desc = match check_quoting(line) {
        QuotingDeviation::Ok => return,
        QuotingDeviation::EmbeddedQuote => {
            "Row has an embedded double-quote that is not doubled \
             (\"\") — a quote inside a data field must be written as \
             two consecutive quotes."
        }
        QuotingDeviation::NotEnclosed => "Row has field(s) not enclosed in double quotes.",
    };
    add(found, RULE_5, Some(n), "", desc);
}

#[derive(Debug, PartialEq, Eq)]
enum QuotingDeviation {
    Ok,
    /// A field's closing quote was followed by non-comma, non-EOL text
    /// — the author probably intended an embedded quote that should
    /// have been doubled (`""`). Distinguishes rule5-1 (`"ACME "Gas
    /// Works" Redevelopment"`) from rule5-2 (open field never closes).
    EmbeddedQuote,
    /// A field opened but never closed, or the line doesn't start with
    /// a quote at all. rule5-2 territory.
    NotEnclosed,
}

/// Rule 6 — embedded carriage return inside row content. (Comma
/// separation and inter-field newlines surface via Rule 5 / structural
/// rules; this is the one independent Rule 6 check worth making.)
fn rule_6(line: &str, n: u32, found: &mut impl Sink) {
    // A CR or LF surviving in the line body is EMBEDDED: the quote-aware
    // splitter keeps an in-quote newline in the field (a row is NOT torn on
    // it — #422), and every legitimate terminator is consumed, so any CR/LF
    // left here is illegal *within* a row (§4.1.1 Rule 6 bans both). Anchor on
    // the first one; its char offset is its char position (CR/LF is one scalar)
    // so [i, i+1) spans it.
    // CR and LF are ASCII, so a byte scan finds the first one without decoding
    // every scalar — the common case has none and pays only the byte walk. Only
    // at a hit do we convert the byte offset to the char offset the span wants
    // (chars before the CR/LF may be multi-byte), by counting scalars in the
    // prefix — a walk bounded to the rare offending line.
    if let Some(b) = line.bytes().position(|b| b == b'\r' || b == b'\n') {
        // A char offset within ONE AGS4 line — bounded well under u32::MAX.
        #[allow(clippy::cast_possible_truncation)]
        let i = line[..b].chars().count() as u32;
        add_at(
            found,
            RULE_6,
            Some(n),
            "",
            "Row contains an embedded carriage return or line feed (ASCII 13 / 10). \
             CR/LF are not allowed within or between data variables.",
            Location {
                char_span: Some((i, i + 1)),
                ..Default::default()
            },
            Severity::Error,
        );
    }
}

/// Strict AGS4 quoting grammar:  `"f"` ( `,` `"f"` )*  where each `f`
/// may contain `""` (escaped quote) but no lone `"`. Returns the
/// **deviation type** on the first violation so Rule 5 can emit the
/// right desc — see [`QuotingDeviation`]. Strict counterpart to the
/// tolerant `split_ags_line` (same grammar, opposite intent).
fn check_quoting(line: &str) -> QuotingDeviation {
    // Byte-level, not char-level: this grammar branches only on `"` (0x22) and
    // `,` (0x2C), and no byte of a multi-byte UTF-8 scalar can equal an ASCII
    // byte, so a byte walk is exactly equivalent to the old `chars()` one — every
    // continuation/lead byte falls into the "other content" arm, as its scalar
    // did — while skipping UTF-8 decoding.
    let bytes = line.as_bytes();
    let mut i = 0;
    loop {
        // Each field must open with a quote.
        if bytes.get(i) != Some(&b'"') {
            return QuotingDeviation::NotEnclosed;
        }
        i += 1;
        // Consume field body until the closing quote.
        loop {
            match bytes.get(i) {
                None => return QuotingDeviation::NotEnclosed, // unterminated
                Some(&b'"') => {
                    if bytes.get(i + 1) == Some(&b'"') {
                        i += 2; // doubled quote — stays in field
                    } else {
                        i += 1;
                        break; // closing quote
                    }
                }
                Some(_) => i += 1,
            }
        }
        // After a closing quote: either end-of-line or a comma + more.
        // A non-comma non-EOL byte here indicates the previous quote
        // wasn't actually a field-closer — the author probably embedded
        // a lone `"` mid-field and meant to double it. python-ags4 emits
        // a distinct message for this case (test_rule_5_1) vs the
        // "not enclosed" case (test_rule_5_2).
        match bytes.get(i) {
            None => return QuotingDeviation::Ok,
            Some(&b',') => i += 1,
            Some(_) => return QuotingDeviation::EmbeddedQuote,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::findings::Findings;
    use crate::parse::parse_str;

    fn run(src: &str, fyi: bool) -> Findings {
        let pf = parse_str(src).expect("fixture parses");
        let opts = CheckOptions {
            include_fyi: fyi,
            ..Default::default()
        };
        let mut f = Findings::new();
        check(&pf, &opts, &mut f);
        f
    }

    // A minimal compliant 2-group file every test can prepend so the
    // parser accepts the input (needs ≥1 GROUP).
    const HEAD: &str = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
                        \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n";

    #[test]
    fn clean_file_has_no_line_findings() {
        let f = run(HEAD, true);
        assert!(f.is_empty(), "unexpected findings: {f:?}");
    }

    #[test]
    fn rule_1_flags_codepoint_over_255_as_error() {
        // U+2019 RIGHT SINGLE QUOTATION MARK (a "smart quote").
        let src = format!("{HEAD}\"GROUP\",\"NOTE\u{2019}S\"\r\n");
        let pf = parse_str(&src).unwrap();
        let mut f = Findings::new();
        check(&pf, &CheckOptions::default(), &mut f);
        let r1 = f.get(RULE_1).expect("Rule 1 error");
        assert_eq!(r1.len(), 1);
        assert_eq!(r1[0].line, Some(6));
        assert!(!f.contains_key(RULE_1_FYI));
    }

    #[test]
    fn rule_1_extended_ascii_is_fyi_only_and_suppressed_by_default() {
        // U+00B0 DEGREE SIGN — extended ASCII (176).
        let src = format!("{HEAD}\"GROUP\",\"TEMP\u{00b0}\"\r\n");

        // Default: FYI suppressed, no Rule 1 error.
        let pf = parse_str(&src).unwrap();
        let mut f = Findings::new();
        check(&pf, &CheckOptions::default(), &mut f);
        assert!(
            !f.contains_key(RULE_1),
            "extended ASCII must not be a Rule 1 error"
        );
        assert!(!f.contains_key(RULE_1_FYI), "FYI suppressed by default");

        // With include_fyi: surfaces as FYI, still not an error.
        let f2 = run(&src, true);
        assert!(!f2.contains_key(RULE_1));
        assert_eq!(f2[RULE_1_FYI].len(), 1);
    }

    // ---- mutation-sweep additions: the > 255 boundary and the char span ----

    #[test]
    fn first_codepoint_over_boundary() {
        assert_eq!(first_codepoint_over("ÿ", 255), None); // 255 is not > 255
        assert_eq!(first_codepoint_over("abĀ", 255), Some(2)); // Ā = 256 at index 2
        assert_eq!(first_codepoint_over("plain", 255), None);
    }

    #[test]
    fn rule_1_over_255_error_carries_a_single_char_span() {
        let src = format!("{HEAD}\"GROUP\",\"A\u{0100}\"\r\n"); // U+0100 = 256
        let f = run(&src, false);
        let span = f.get(RULE_1).expect("rule 1 error")[0]
            .location
            .char_span
            .expect("char_span present");
        assert_eq!(span.1, span.0 + 1, "half-open single-char span");
    }

    #[test]
    fn codepoint_exactly_255_is_fyi_not_an_over_255_error() {
        let src = format!("{HEAD}\"GROUP\",\"A\u{00ff}\"\r\n"); // U+00FF = 255
        let f = run(&src, true);
        assert!(!f.contains_key(RULE_1), "255 is extended-ASCII, not > 255");
        let span = f.get(RULE_1_FYI).expect("rule 1 fyi")[0]
            .location
            .char_span
            .expect("fyi char_span present");
        assert_eq!(span.1, span.0 + 1);
    }

    #[test]
    fn rule_3_flags_bad_descriptor() {
        let src = format!("{HEAD}\"WIBBLE\",\"x\"\r\n");
        let f = run(&src, false);
        let r3 = f.get(RULE_3).expect("Rule 3");
        assert_eq!(r3.len(), 1);
        assert_eq!(r3[0].line, Some(6));
    }

    #[test]
    fn rule_3_ignores_blank_separator_lines() {
        let src = format!(
            "{HEAD}\r\n\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\"\r\n\
                           \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"BH1\"\r\n"
        );
        let f = run(&src, false);
        assert!(!f.contains_key(RULE_3), "blank line wrongly flagged: {f:?}");
    }

    #[test]
    fn rule_5_flags_unquoted_field() {
        let src = format!("{HEAD}\"DATA\",unquoted\r\n");
        let f = run(&src, false);
        assert!(f.contains_key(RULE_5));
        assert_eq!(f[RULE_5][0].line, Some(6));
    }

    #[test]
    fn rule_5_flags_trailing_empty_unquoted_field() {
        // Ends in `","` — a trailing unquoted empty field.
        let src = format!("{HEAD}\"DATA\",\"x\",\r\n");
        let f = run(&src, false);
        assert!(f.contains_key(RULE_5), "trailing `\",\"` not caught: {f:?}");
    }

    #[test]
    fn rule_5_accepts_doubled_embedded_quote() {
        let src = format!("{HEAD}\"DATA\",\"he said \"\"hi\"\"\"\r\n");
        let f = run(&src, false);
        assert!(
            !f.contains_key(RULE_5),
            "valid doubled quote flagged: {f:?}"
        );
    }

    #[test]
    fn rule_6_flags_embedded_cr() {
        // Build raw lines with an embedded CR that is NOT the line
        // terminator. parse_str strips a *trailing* \r; an interior one
        // survives in raw_lines.text.
        let src = format!("{HEAD}\"DATA\",\"a\rb\"\r\n");
        let f = run(&src, false);
        assert!(f.contains_key(RULE_6), "embedded CR not caught: {f:?}");
        assert_eq!(f[RULE_6][0].line, Some(6));
    }

    #[test]
    fn rule_6_flags_embedded_lf() {
        // A LF inside a quoted field is kept in-field by the quote-aware
        // splitter (not a terminator, #422) and is illegal within a row — Rule
        // 6 (§4.1.1) bans LF as well as CR. Pure-LF was previously missed
        // because the `\n`-only walk split on it before Rule 6 ever saw it.
        let src = format!("{HEAD}\"DATA\",\"a\nb\"\r\n");
        let f = run(&src, false);
        assert!(f.contains_key(RULE_6), "embedded LF not caught: {f:?}");
        assert_eq!(f[RULE_6][0].line, Some(6));
    }

    #[test]
    fn rule_6_span_is_a_char_offset_not_a_byte_offset() {
        // A 2-byte scalar (é, U+00E9) sits before the embedded CR. Rule 6 now
        // finds the CR by a BYTE scan and must convert to the CHAR offset the
        // span carries: the CR is the 10th char (index 9) but the 11th byte
        // (index 10). A byte offset leaking through would read (10, 11).
        //   " D A T A " ,  "  é  \r
        //   0 1 2 3 4 5 6  7  8   9   ← char indices
        let src = format!("{HEAD}\"DATA\",\"\u{00e9}\rb\"\r\n");
        let f = run(&src, false);
        let r6 = f.get(RULE_6).expect("embedded CR after a multi-byte char");
        assert_eq!(
            r6[0].location.char_span,
            Some((9, 10)),
            "span must be the CR's CHAR offset, not its byte offset: {:?}",
            r6[0].location.char_span
        );
    }

    #[test]
    fn rule_1_flags_bom_error_and_fyi() {
        // A UTF-8 BOM (EF BB BF) ahead of an otherwise-clean file. Only
        // `parse_bytes`/`parse_file_with_encoding` set `has_bom`, so we
        // go through the byte path. python-ags4 emits a Rule 1 error AND
        // a FYI (Related to Rule 1); we mirror both.
        let mut bytes = vec![0xEFu8, 0xBB, 0xBF];
        bytes.extend_from_slice(HEAD.as_bytes());
        let pf = crate::parse::parse_bytes(&bytes, encoding_rs::UTF_8).expect("parses");
        assert!(pf.has_bom, "BOM must be sniffed");

        // Errors-only: the Rule 1 error fires at line 1, FYI suppressed.
        let mut f = Findings::new();
        check(&pf, &CheckOptions::default(), &mut f);
        let r1 = f.get(RULE_1).expect("Rule 1 BOM error");
        assert!(r1.iter().any(|x| x.line == Some(1)), "{r1:?}");
        assert!(!f.contains_key(RULE_1_FYI), "FYI suppressed by default");

        // include_fyi: the BOM-recommendation FYI also surfaces at line 1.
        let mut f2 = Findings::new();
        check(
            &pf,
            &CheckOptions {
                include_fyi: true,
                ..Default::default()
            },
            &mut f2,
        );
        assert!(
            f2.get(RULE_1_FYI)
                .is_some_and(|v| v.iter().any(|x| x.line == Some(1))),
            "{f2:?}"
        );
    }

    #[test]
    fn rule_1_over_255_on_line_1_uses_the_save_as_utf8_message() {
        // A >255 code point ON LINE 1 selects the n==1 desc variant
        // (lines 108-109) — distinct from the generic >255 message. The
        // smart quote rides in the GROUP name on the very first line.
        let src = "\"GROUP\",\"PROJ\u{2019}\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\
                   \"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n";
        let pf = parse_str(src).unwrap();
        let mut f = Findings::new();
        check(&pf, &CheckOptions::default(), &mut f);
        let r1 = f.get(RULE_1).expect("Rule 1");
        assert!(
            r1.iter()
                .any(|x| x.line == Some(1) && x.desc.contains("UTF-8")),
            "line-1 >255 must use the save-as-UTF-8 wording: {r1:?}"
        );
    }

    #[test]
    fn rule_5_classifies_embedded_undoubled_quote_distinctly() {
        // `"ACME "Gas""` — the inner `"Gas` opens after a closing quote
        // with no comma, so check_quoting returns EmbeddedQuote (not the
        // generic NotEnclosed). The two carry different descs.
        let src = format!("{HEAD}\"DATA\",\"ACME \"Gas\"\"\r\n");
        let f = run(&src, false);
        let r5 = f.get(RULE_5).expect("Rule 5");
        assert!(
            r5.iter().any(|x| x.desc.contains("embedded double-quote")),
            "expected the embedded-quote classification: {r5:?}"
        );
    }

    #[test]
    fn rule_5_flags_unterminated_open_field() {
        // A field that opens with `"` but never closes → the `None`
        // (unterminated) arm of check_quoting's inner loop (line 245).
        let src = format!("{HEAD}\"DATA\",\"never closes\r\n");
        let f = run(&src, false);
        let r5 = f.get(RULE_5).expect("Rule 5");
        assert!(
            r5.iter().any(|x| x.desc.contains("not enclosed")),
            "unterminated field must flag NotEnclosed: {r5:?}"
        );
    }
}
