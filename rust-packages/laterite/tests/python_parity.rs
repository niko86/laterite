//! The options the crate shares with the Python surface give Python's answer.
//!
//! Each expectation under `fixtures/python_parity/expected/` was recorded from
//! the Python wheel built from the same tree, over the synthetic inputs beside
//! it; the comment on each test names the Python call that produced it. Small
//! answers live in `expected/facts.json`, keyed as the tests below read them.
//! Re-record them when an engine change moves Python's answer, never to make
//! one of these pass on its own.

use std::path::{Path, PathBuf};

use laterite::ErrorKind;
use laterite::ags4::{
    self, Cell, CodeCase, DateMismatch, DictRows, GroupData, Resolution, RowOrder, Severity,
};
use serde_json::Value;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/python_parity")
        .join(name)
}

fn bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(fixture("expected").join(name)).unwrap()
}

/// The shared custom dictionary the engine's own tests use: it defines one
/// bespoke group, `XTRA`, under `SAMP`.
fn xtra_dict() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-validator/tests/fixtures/custom_dict/xtra.dict.json")
}

fn custom_delivery() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../laterite-ags4-validator/tests/fixtures/custom_dict/delivery_with_xtra.ags"),
    )
    .unwrap()
}

fn facts() -> Value {
    serde_json::from_str(&expected("facts.json")).unwrap()
}

fn strs(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect()
}

// --- report -----------------------------------------------------------------

/// Python: `r = laterite.validate(codes_bytes, warnings=True, fyi=True)`, then
/// `r.to_json()`, `r.to_ndjson()`, `r.dict_version`, `r.resolution` and
/// `r.by_rule()`.
#[test]
fn a_report_renders_and_groups_as_pythons_does() {
    let report = ags4::validate_bytes(bytes("codes.ags"))
        .warnings(true)
        .fyi(true)
        .run()
        .unwrap();
    let facts = facts();
    let want = &facts["report_codes"];

    assert_eq!(report.to_json(), expected("report_codes.json"));
    assert_eq!(report.to_ndjson(), expected("report_codes.ndjson"));
    assert_eq!(report.edition(), want["edition"]);
    assert_eq!(report.resolution().as_str(), want["resolution"]);
    assert_eq!(report.resolution(), Resolution::Exact);

    let by_rule: Vec<(&str, usize)> = report
        .by_rule()
        .into_iter()
        .map(|(rule, findings)| (rule, findings.len()))
        .collect();
    let want_by_rule: Vec<(&str, usize)> = want["by_rule"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(rule, n)| (rule.as_str(), usize::try_from(n.as_u64().unwrap()).unwrap()))
        .collect();
    assert_eq!(by_rule, want_by_rule);
    // Each group holds that rule's findings and nothing else.
    for (rule, findings) in report.by_rule() {
        assert!(findings.iter().all(|f| f.rule() == rule));
    }
}

#[test]
fn a_path_report_names_the_path_in_its_json() {
    let path = fixture("codes.ags");
    let report = ags4::validate(&path).run().unwrap();
    let json: Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(json["file"], path.display().to_string());
    let text = ags4::validate_str(String::from_utf8(bytes("codes.ags")).unwrap())
        .run()
        .unwrap();
    let json: Value = serde_json::from_str(&text.to_json()).unwrap();
    assert_eq!(json["file"], "<text>");
}

#[test]
fn a_clean_report_renders_empty_ndjson() {
    let report = ags4::validate_bytes(bytes("xtra_clean.ags"))
        .dictionary(xtra_dict())
        .run()
        .unwrap();
    assert!(report.is_empty());
    assert_eq!(report.to_ndjson(), "");
    assert!(report.by_rule().is_empty());
}

// --- validate ---------------------------------------------------------------

/// Python: `laterite.validate(src, warnings=True, fyi=True)` and the same with
/// `dictionary=xtra.dict.json`, then `.to_json()`, `.dict_version`,
/// `.resolution` and `.is_valid`, over `xtra_clean.ags` and the engine's
/// `delivery_with_xtra.ags`.
#[test]
fn validate_judges_against_a_custom_dictionary_as_python_does() {
    let facts = facts();
    for (name, src) in [
        ("xtra_clean", bytes("xtra_clean.ags")),
        ("delivery", custom_delivery()),
    ] {
        let want = &facts[format!("validate_{name}")];
        let plain = ags4::validate_bytes(src.clone())
            .warnings(true)
            .fyi(true)
            .run()
            .unwrap();
        let custom = ags4::validate_bytes(src)
            .warnings(true)
            .fyi(true)
            .dictionary(xtra_dict())
            .run()
            .unwrap();
        for (label, report, file) in [("plain", &plain, "plain"), ("dict", &custom, "dict")] {
            assert_eq!(
                report.to_json(),
                expected(&format!("validate_{name}_{file}.json")),
                "{name} {label}"
            );
            let [edition, resolution, valid] = want[label].as_array().unwrap().as_slice() else {
                panic!("facts for {name} {label}")
            };
            assert_eq!(report.edition(), edition, "{name} {label}");
            assert_eq!(report.resolution().as_str(), resolution, "{name} {label}");
            assert_eq!(
                report.is_valid(),
                valid.as_bool().unwrap(),
                "{name} {label}"
            );
        }
    }
}

#[test]
fn validate_takes_the_dictionary_as_bytes_too() {
    let from_path = ags4::validate_bytes(custom_delivery())
        .dictionary(xtra_dict())
        .run()
        .unwrap();
    let from_bytes = ags4::validate_bytes(custom_delivery())
        .dictionary_bytes(std::fs::read(xtra_dict()).unwrap())
        .run()
        .unwrap();
    assert_eq!(from_path.to_json(), from_bytes.to_json());
}

/// Python: `laterite.validate(xtra_clean_bytes, dictionary=xtra.dict.json,
/// dict_replace=True)` raises `BadDictError` (exit 5): the dictionary's `XTRA`
/// names a parent no replacement defines.
#[test]
fn validate_refuses_a_replacement_dictionary_as_python_does() {
    assert_eq!(
        facts()["validate_replace"],
        serde_json::json!(["BadDictError", 5])
    );
    let err = ags4::validate_bytes(bytes("xtra_clean.ags"))
        .dictionary(xtra_dict())
        .dictionary_replace(true)
        .run()
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BadDictionary);
    assert_eq!(err.kind().exit_code(), 5);

    // A replacement contradicts a forced base, before anything is read.
    let err = ags4::validate_bytes(bytes("xtra_clean.ags"))
        .dictionary(xtra_dict())
        .dictionary_replace(true)
        .edition("4.1.1")
        .run()
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BadDictionary);
}

/// Python: `laterite.validate(tran_unrecognised_bytes, warnings_as_errors=w)`
/// for both values of `w`, then `.is_valid`, `.warnings`, `.dict_version`,
/// `.resolution`.
#[test]
fn warnings_as_errors_decides_the_verdict_as_python_does() {
    let facts = facts();
    for (flag, key) in [(false, "False"), (true, "True")] {
        let report = ags4::validate_bytes(bytes("tran_unrecognised.ags"))
            .warnings(true)
            .warnings_as_errors(flag)
            .run()
            .unwrap();
        let [valid, warnings, edition, resolution] = facts["warnings_as_errors"][key]
            .as_array()
            .unwrap()
            .as_slice()
        else {
            panic!("facts for warnings_as_errors={key}")
        };
        assert_eq!(report.is_valid(), valid.as_bool().unwrap(), "{key}");
        assert_eq!(
            report.count(Severity::Warning) as u64,
            warnings.as_u64().unwrap()
        );
        assert_eq!(report.edition(), edition);
        assert_eq!(report.resolution().as_str(), resolution);
    }
    // Without warnings collected there is nothing to escalate, as on Python.
    let report = ags4::validate_bytes(bytes("tran_unrecognised.ags"))
        .warnings_as_errors(true)
        .run()
        .unwrap();
    assert!(report.is_valid());
}

// --- fix --------------------------------------------------------------------

/// Python: `laterite.fix(codes_bytes, recode={"SAMP_TYPE": {"UNDIST": "U"}}).text`.
#[test]
fn fix_recode_rewrites_as_python_does() {
    let fixed = ags4::fix_bytes(bytes("codes.ags"))
        .recode("SAMP_TYPE", "UNDIST", "U")
        .run()
        .unwrap();
    assert_eq!(fixed.text(), expected("fix_recode.ags"));
}

/// Python: `laterite.fix(codes_bytes, on_code_case="standard").text`.
#[test]
fn fix_on_code_case_settles_variants_as_python_does() {
    let fixed = ags4::fix_bytes(bytes("codes.ags"))
        .on_code_case(CodeCase::Standard)
        .run()
        .unwrap();
    assert_eq!(fixed.text(), expected("fix_code_case.ags"));
}

/// Python: `laterite.fix(dates_bytes).text` and
/// `laterite.fix(dates_bytes, on_date_mismatch="unit", risky=True).text`.
#[test]
fn fix_on_date_mismatch_moves_the_side_python_moves() {
    let values = ags4::fix_bytes(bytes("dates.ags"))
        .on_date_mismatch(DateMismatch::Values)
        .run()
        .unwrap();
    assert_eq!(values.text(), expected("fix_date_values.ags"));
    let unit = ags4::fix_bytes(bytes("dates.ags"))
        .on_date_mismatch(DateMismatch::Unit)
        .risky(true)
        .run()
        .unwrap();
    assert_eq!(unit.text(), expected("fix_date_unit.ags"));
}

/// Python: `laterite.fix(delivery_with_xtra_bytes)` and the same with
/// `dictionary=xtra.dict.json` — `.text`, `.dict_version` and the rules left in
/// `.findings`.
#[test]
fn fix_judges_against_a_custom_dictionary_as_python_does() {
    let facts = facts();
    let want = &facts["fix_dict"];
    let rules = |f: &ags4::Fixed| {
        let mut r: Vec<String> = f.findings().iter().map(|x| x.rule().to_string()).collect();
        r.sort();
        r.dedup();
        r
    };

    let plain = ags4::fix_bytes(custom_delivery()).run().unwrap();
    assert_eq!(rules(&plain), strs(&want["plain_residual"]));

    let custom = ags4::fix_bytes(custom_delivery())
        .dictionary(xtra_dict())
        .run()
        .unwrap();
    assert_eq!(custom.text(), expected("fix_dict.ags"));
    assert_eq!(custom.edition(), want["edition"]);
    assert_eq!(rules(&custom), strs(&want["dict_residual"]));
    assert_eq!(
        custom.findings().len() as u64,
        want["dict_residual_count"].as_u64().unwrap()
    );
}

/// Python: `laterite.fix(...)` raises `ValueError` for a rewrite with rule 16
/// excluded, for `on_date_mismatch="unit"` without `risky=True`, and for it
/// with `only=["16"]`; and `BadDictError` (exit 5) for a recode naming a code
/// the file does not use.
#[test]
fn fix_refuses_what_python_refuses() {
    let facts = facts();
    for key in [
        "fix_recode_without_16",
        "fix_unit_without_risky",
        "fix_unit_without_8",
    ] {
        assert_eq!(facts[key][0], "ValueError", "{key}");
    }
    assert_eq!(
        facts["fix_recode_absent_code"],
        serde_json::json!(["BadDictError", 5])
    );

    let cases = [
        ags4::fix_bytes(bytes("codes.ags"))
            .recode("SAMP_TYPE", "UNDIST", "U")
            .exclude(["16"]),
        ags4::fix_bytes(bytes("codes.ags"))
            .on_code_case(CodeCase::Standard)
            .only(["8"]),
        ags4::fix_bytes(bytes("dates.ags")).on_date_mismatch(DateMismatch::Unit),
        ags4::fix_bytes(bytes("dates.ags"))
            .on_date_mismatch(DateMismatch::Unit)
            .risky(true)
            .only(["16"]),
        ags4::fix_bytes(bytes("codes.ags")).recode("SAMP_TYPE", "NOPE", "U"),
    ];
    for fix in cases {
        let shown = format!("{fix:?}");
        let err = fix.run().unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidArgument, "{shown}");
        assert_eq!(err.kind().exit_code(), 5, "{shown}");
    }
}

// --- merge ------------------------------------------------------------------

fn merge_inputs() -> [PathBuf; 2] {
    [fixture("merge_a.ags"), fixture("merge_b.ags")]
}

/// Python: `laterite.merge(merge_a, merge_b).text` — the baseline the four
/// options below each move away from.
#[test]
fn a_default_merge_is_pythons() {
    let merged = ags4::merge(merge_inputs()).run().unwrap();
    assert_eq!(merged.text(), expected("merge_default.ags"));
}

/// Python: `laterite.merge(merge_a, merge_b, dict_rows="prune").text`.
#[test]
fn merge_dict_rows_prunes_as_python_does() {
    let merged = ags4::merge(merge_inputs())
        .dict_rows(DictRows::Prune)
        .run()
        .unwrap();
    assert_eq!(merged.text(), expected("merge_dict_rows.ags"));
}

/// Python: `laterite.merge(merge_a, merge_b, row_order="key").text`.
#[test]
fn merge_row_order_sorts_as_python_does() {
    let merged = ags4::merge(merge_inputs())
        .row_order(RowOrder::Key)
        .run()
        .unwrap();
    assert_eq!(merged.text(), expected("merge_row_order.ags"));
}

/// Python: `laterite.merge(merge_a, merge_b, on_code_case="standard").text`.
#[test]
fn merge_on_code_case_settles_variants_as_python_does() {
    let merged = ags4::merge(merge_inputs())
        .on_code_case(CodeCase::Standard)
        .run()
        .unwrap();
    assert_eq!(merged.text(), expected("merge_code_case.ags"));
}

/// Python: `laterite.merge(merge_a, merge_b, recode={"SAMP_TYPE": {"UNDIST":
/// "U"}}).text`; and with `{"NOPE": "U"}` it raises `BadDictError` (exit 5).
#[test]
fn merge_recode_rewrites_as_python_does() {
    let merged = ags4::merge(merge_inputs())
        .recode("SAMP_TYPE", "UNDIST", "U")
        .run()
        .unwrap();
    assert_eq!(merged.text(), expected("merge_recode.ags"));

    assert_eq!(
        facts()["merge_recode_absent"],
        serde_json::json!(["BadDictError", 5])
    );
    let err = ags4::merge(merge_inputs())
        .recode("SAMP_TYPE", "NOPE", "U")
        .run()
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);
    assert_eq!(err.kind().exit_code(), 5);
}

// --- build ------------------------------------------------------------------

/// The data Python's `build_ags4` was given, as `(code, polars frame)` pairs
/// with `units={"LOCA": {"LOCA_GL": "m"}}`, types for PROJ and LOCA, none for
/// DICT (the dictionary's), and `synthesise_metadata=False`.
fn build_input() -> ags4::Build {
    let proj = GroupData::new("PROJ", ["PROJ_ID", "PROJ_NAME"])
        .units(["", ""])
        .types(["ID", "X"])
        .row(["P1", "Synthetic site"]);
    let loca = GroupData::new("LOCA", ["LOCA_ID", "LOCA_GL"])
        .units(["", "m"])
        .types(["ID", "2DP"])
        .row(["BH10", "10.00"])
        .row(["BH2", "12.00"])
        .row(["BH1", "9.50"]);
    let dict = GroupData::new(
        "DICT",
        [
            "DICT_TYPE",
            "DICT_GRP",
            "DICT_HDNG",
            "DICT_STAT",
            "DICT_DTYP",
            "DICT_DESC",
            "DICT_UNIT",
            "DICT_EXMP",
            "DICT_PGRP",
            "DICT_REM",
            "FILE_FSET",
        ],
    )
    .row(
        [
            "HEADING",
            "LOCA",
            "LOCA_ID",
            "KEY",
            "ID",
            "Location identifier",
            "",
            "",
            "",
            "",
            "",
        ]
        .map(Cell::from),
    );
    ags4::build(vec![proj, loca, dict]).synthesise_metadata(false)
}

/// Python: `laterite.build_ags4(groups, **kw).text`, with `dict_rows="prune"`
/// and with `row_order="key"`.
#[test]
fn build_dict_rows_and_row_order_shape_the_file_as_pythons() {
    let default = build_input().run().unwrap();
    assert_eq!(default.text(), expected("build_default.ags"));
    let pruned = build_input().dict_rows(DictRows::Prune).run().unwrap();
    assert_eq!(pruned.text(), expected("build_dict_rows.ags"));
    let sorted = build_input().row_order(RowOrder::Key).run().unwrap();
    assert_eq!(sorted.text(), expected("build_row_order.ags"));
}

// --- certify ------------------------------------------------------------------

/// Python: `laterite.read(xtra_clean).certify(dictionary=xtra.dict.json)` — the
/// certificate's `validation.edition` and `validation.custom_dict`.
#[test]
fn certify_records_a_custom_dictionary_as_python_does() {
    let doc = ags4::read_bytes(bytes("xtra_clean.ags")).run().unwrap();
    // Without the dictionary the file has errors and cannot be certified.
    assert_eq!(
        doc.certify().to_bytes().unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );

    let cert = doc.certify().dictionary(xtra_dict()).to_bytes().unwrap();
    let json: Value = serde_json::from_slice(&cert).unwrap();
    let want = &facts()["certify_dict"];
    assert_eq!(json["validation"]["edition"], want["edition"]);
    assert_eq!(json["validation"]["custom_dict"], want["custom_dict"]);

    let in_memory = doc
        .certify()
        .dictionary_bytes(std::fs::read(xtra_dict()).unwrap())
        .to_bytes()
        .unwrap();
    let json: Value = serde_json::from_slice(&in_memory).unwrap();
    assert_eq!(
        json["validation"]["custom_dict"]["hash"],
        want["custom_dict"]["hash"]
    );

    // The certificate answers a validation under the same dictionary, and only
    // that one.
    let report = ags4::validate_bytes(bytes("xtra_clean.ags"))
        .dictionary(xtra_dict())
        .index_bytes(cert.clone())
        .run()
        .unwrap();
    assert!(report.certified());
    let report = ags4::validate_bytes(bytes("xtra_clean.ags"))
        .index_bytes(cert)
        .run()
        .unwrap();
    assert!(!report.certified());
    assert!(report.revalidate_reason().is_some());
}

// --- excel ------------------------------------------------------------------

/// Python: `laterite.to_excel(codes.ags, out, groups=["SAMP", "LOCA", "NOPE"])`
/// (its returned stats), then `laterite.from_excel(out).text`.
#[cfg(feature = "excel")]
#[test]
fn excel_groups_picks_and_orders_sheets_as_python_does() {
    let workbook = ags4::to_excel(fixture("codes.ags"))
        .groups(["SAMP", "LOCA", "NOPE"])
        .run()
        .unwrap();
    let facts = facts();
    let want = &facts["excel_groups"];
    assert_eq!(
        workbook.sheets_written() as u64,
        want["sheets_written"].as_u64().unwrap()
    );
    assert_eq!(
        workbook.rows_written() as u64,
        want["rows_written"].as_u64().unwrap()
    );
    assert_eq!(workbook.warnings(), strs(&want["warnings"]).as_slice());

    let back = ags4::from_excel_bytes(workbook.into_bytes()).run().unwrap();
    assert_eq!(back.text(), expected("excel_groups_roundtrip.ags"));
}

// --- reference data -----------------------------------------------------------

/// Python: `laterite.list_rules()` — the labels, the fixable ones, and rule 1.
#[test]
fn the_rule_catalogue_is_pythons() {
    let rules = ags4::rules();
    let facts = facts();
    let want = &facts["rules"];
    let labels: Vec<&str> = rules.iter().map(ags4::Rule::rule).collect();
    assert_eq!(labels, strs(&want["labels"]));
    let fixable: Vec<&str> = rules
        .iter()
        .filter(|r| r.is_fixable())
        .map(ags4::Rule::rule)
        .collect();
    assert_eq!(fixable, strs(&want["fixable"]));
    assert_eq!(fixable, ags4::fixable_rules());

    let one = &rules[0];
    let want_one = &want["rule_1"];
    assert_eq!(one.rule(), want_one["rule"]);
    assert_eq!(one.title(), want_one["title"]);
    assert_eq!(one.severity(), want_one["severity"]);
    assert!(!one.checks().is_empty());
    let ids: Vec<&str> = one
        .observations()
        .iter()
        .map(ags4::RuleObservation::id)
        .collect();
    assert_eq!(ids, strs(&want_one["observations"]));
    assert!(one.observations().iter().all(|o| !o.note().is_empty()));
}

/// Python: `laterite.engine_version()` and `laterite.engine_fingerprint()`
/// return the engine's own constants, which move with every engine change, so
/// no literal can hold them. What is held instead: the fingerprint is the one a
/// certificate stamps (Python's certify stamps the same field), and the version
/// is a semver.
#[test]
fn the_engine_identity_is_the_one_certificates_carry() {
    let doc = ags4::read_bytes(bytes("xtra_clean.ags")).run().unwrap();
    let cert = doc.certify().dictionary(xtra_dict()).to_bytes().unwrap();
    let json: Value = serde_json::from_slice(&cert).unwrap();
    let stamped = json["validation"]["engine"].as_str().unwrap();
    assert!(!stamped.is_empty());
    assert!(ags4::engine_fingerprint().starts_with(stamped));
    assert!(
        ags4::engine_fingerprint()
            .chars()
            .all(|c| c.is_ascii_hexdigit())
    );
    let parts: Vec<&str> = ags4::engine_version().split('.').collect();
    assert_eq!(parts.len(), 3, "{}", ags4::engine_version());
    assert!(parts.iter().all(|p| p.parse::<u32>().is_ok()));
}

/// Python: `laterite.registry.dictionary("4.1.1")` (count, first group, SAMP and
/// its first five headings) and `registry.dictionary()["ags_edition"]`.
#[test]
fn the_dictionary_snapshot_is_pythons() {
    let facts = facts();
    let want = &facts["dictionary_4_1_1"];
    let dict = ags4::dictionary(Some("4.1.1")).unwrap();
    assert_eq!(dict.edition(), want["edition"]);
    assert_eq!(dict.groups().len() as u64, want["groups"].as_u64().unwrap());
    assert_eq!(dict.groups()[0].code(), want["first"]);

    let samp = dict.group("SAMP").unwrap();
    assert_eq!(samp.code(), want["samp"]["code"]);
    assert_eq!(samp.contents(), want["samp"]["contents"]);
    assert_eq!(samp.parent(), want["samp"]["parent"].as_str());
    let headings: Vec<Value> = samp.headings()[..5]
        .iter()
        .map(|h| serde_json::json!([h.name(), h.status(), h.ags_type(), h.unit()]))
        .collect();
    assert_eq!(Value::from(headings), want["samp"]["headings"]);
    assert!(samp.headings().iter().all(|h| !h.description().is_empty()));
    assert!(dict.group("NOPE").is_none());

    assert_eq!(
        ags4::dictionary(None).unwrap().edition(),
        facts["dictionary_default_edition"]
    );
    assert_eq!(
        ags4::dictionary(Some("9.9")).unwrap_err().kind(),
        ErrorKind::BadDictionary
    );
}

/// Python: `laterite.registry.abbreviations("4.1.1")` — its length, first entry
/// and the `SAMP_TYPE` `B` entry.
#[test]
fn the_abbreviation_list_is_pythons() {
    let facts = facts();
    let want = &facts["abbreviations_4_1_1"];
    let list = ags4::abbreviations(Some("4.1.1")).unwrap();
    assert_eq!(list.len() as u64, want["count"].as_u64().unwrap());
    let as_json = |a: &ags4::Abbreviation| serde_json::json!({"heading": a.heading(), "code": a.code(), "description": a.description()});
    assert_eq!(as_json(&list[0]), want["first"]);
    let b = list
        .iter()
        .find(|a| a.heading() == "SAMP_TYPE" && a.code() == "B")
        .unwrap();
    assert_eq!(as_json(b), want["samp_type_b"]);
    assert_eq!(
        ags4::abbreviations(Some("9.9")).unwrap_err().kind(),
        ErrorKind::BadDictionary
    );
}

/// Python: `laterite.registry.ancestor_chain(code)` for GRAG, LOCA and PROJ,
/// and `ValueError` for an unknown code.
#[test]
fn the_parent_chain_is_pythons() {
    let facts = facts();
    for code in ["GRAG", "LOCA", "PROJ"] {
        assert_eq!(
            ags4::ancestor_chain(code).unwrap(),
            strs(&facts["ancestor_chain"][code]),
            "{code}"
        );
    }
    assert_eq!(facts["ancestor_chain_unknown"], "ValueError");
    assert_eq!(
        ags4::ancestor_chain("NOPE").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
}

// --- read -------------------------------------------------------------------

/// Python: `laterite.read(io.BytesIO(codes_bytes))` — each group's row count.
#[test]
fn read_reader_reads_what_python_reads() {
    let doc = ags4::read_reader(std::io::Cursor::new(bytes("codes.ags")))
        .unwrap()
        .run()
        .unwrap();
    let facts = facts();
    let want = facts["read_reader"].as_object().unwrap();
    let got: Vec<(String, u64)> = doc
        .groups()
        .iter()
        .map(|g| (g.code().to_string(), g.len() as u64))
        .collect();
    let mut got_sorted = got.clone();
    got_sorted.sort();
    let want: Vec<(String, u64)> = want
        .iter()
        .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
        .collect();
    assert_eq!(got_sorted, want);
}

#[test]
fn a_failing_reader_is_an_io_error() {
    struct Broken;
    impl std::io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the stream broke"))
        }
    }
    let err = ags4::read_reader(Broken).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Io);
}

#[test]
fn read_reader_honours_the_encoding_option() {
    // `°` in cp1252 is the single byte 0xB0, which is not UTF-8.
    let text = String::from_utf8(bytes("codes.ags"))
        .unwrap()
        .replace("Synthetic site", "Site at 10\u{b0}");
    let cp1252: Vec<u8> = text
        .chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap())
        .collect();
    let doc = ags4::read_reader(cp1252.as_slice())
        .unwrap()
        .encoding("windows-1252")
        .run()
        .unwrap();
    let proj = doc.group("PROJ").unwrap();
    assert_eq!(
        proj.row(0).unwrap().cell("PROJ_NAME"),
        Some("Site at 10\u{b0}")
    );
}
