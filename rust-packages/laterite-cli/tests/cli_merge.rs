//! End-to-end `lat merge` tests — spawn the built binary and assert real output
//! + exit codes (not just "it runs").

use std::path::PathBuf;
use std::process::Command;

const A: &str = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\"DATA\",\"P1\",\"Demo\"\r\n\r\n\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\",\"LOCA_GL\"\r\n\"UNIT\",\"\",\"m\",\"m\"\r\n\"TYPE\",\"ID\",\"2DP\",\"2DP\"\r\n\"DATA\",\"BH1\",\"100.00\",\"10.00\"\r\n";
// B re-types LOCA_NATE 2DP → X (the type conflict) and revises BH1's GL.
const B: &str = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\"UNIT\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"X\"\r\n\"DATA\",\"P1\",\"Demo\"\r\n\r\n\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_NATE\",\"LOCA_GL\"\r\n\"UNIT\",\"\",\"m\",\"m\"\r\n\"TYPE\",\"ID\",\"X\",\"2DP\"\r\n\"DATA\",\"BH1\",\"100.00\",\"11.50\"\r\n";

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lat_merge_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn merge_errors_on_type_conflict_exit_6_and_offers_both_ways_out() {
    let d = scratch();
    let (a, b, out) = (d.join("a.ags"), d.join("b.ags"), d.join("strict.ags"));
    std::fs::write(&a, A).unwrap();
    std::fs::write(&b, B).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge"])
        .args([&a, &b])
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(6),
        "TYPE conflict → schema-violation exit 6"
    );
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("TYPE conflict in LOCA.LOCA_NATE"),
        "stderr: {err}"
    );
    // Both escape hatches must be offered — naming only the lossy one would push
    // every clash toward X, which is what the lattice (laterite-dev#500) set out to stop.
    assert!(
        err.contains("--on-type-clash promote"),
        "offers promote: {err}"
    );
    assert!(err.contains("--on-type-clash widen"), "offers widen: {err}");
}

#[test]
fn merge_widen_writes_output_and_reports_the_real_revision() {
    let d = scratch();
    let (a, b, out) = (d.join("a2.ags"), d.join("b2.ags"), d.join("merged.ags"));
    std::fs::write(&a, A).unwrap();
    std::fs::write(&b, B).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge"])
        .args([&a, &b])
        .arg("--out")
        .arg(&out)
        .args([
            "--on-type-clash",
            "widen",
            "--tran-issue",
            "3",
            "--tran-date",
            "2024-03-01",
            "--tran-producer",
            "Merger",
            "--tran-recipient",
            "Client",
            "--tran-status",
            "Merged",
        ])
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "widen merge succeeds: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(stdout.contains("merged 2 files"), "stdout: {stdout}");
    // Only LOCA_GL genuinely changed; LOCA_NATE's identical raw value must NOT be a
    // reported revision despite the 2DP→X widen.
    assert!(
        stdout.contains("LOCA_GL"),
        "reports the GL revision: {stdout}"
    );
    assert!(
        !stdout
            .lines()
            .any(|l| l.contains("changed") && l.contains("LOCA_NATE")),
        "the type-widened equal value is not a revision: {stdout}"
    );
    // ...but the column that stopped being typed is named, in the one line the
    // human output gives a warning (#1249).
    assert!(
        stdout
            .lines()
            .any(|l| l.contains("warning [type_absorbed_by_x]") && l.contains("LOCA.LOCA_NATE")),
        "the 2DP column absorbed by X is announced: {stdout}"
    );
    // The merged file was actually written and re-parses as AGS4.
    let bytes = std::fs::read(&out).unwrap();
    assert!(bytes.starts_with(b"\"GROUP\""));
}

/// `--on-type-clash promote` — the nDP lattice join, end to end through the binary:
/// the merged column keeps the greatest precision and the coarser value is padded.
#[test]
fn merge_promote_keeps_the_greatest_precision_and_pads() {
    let d = scratch();
    let (a, b, out) = (d.join("a3.ags"), d.join("b3.ags"), d.join("promoted.ags"));
    // Same LOCA_GL column, typed 2DP in one delivery and 5DP in the other.
    std::fs::write(&a, A).unwrap();
    std::fs::write(
        &b,
        B.replace(r#""TYPE","ID","X","2DP""#, r#""TYPE","ID","2DP","5DP""#)
            .replace(
                r#""DATA","BH1","100.00","11.50""#,
                r#""DATA","BH2","200.00","20.12345""#,
            ),
    )
    .unwrap();

    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge"])
        .args([&a, &b])
        .arg("--out")
        .arg(&out)
        .args(["--on-type-clash", "promote"])
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "promote merge succeeds: {}",
        String::from_utf8_lossy(&o.stderr)
    );

    let merged = String::from_utf8(std::fs::read(&out).unwrap()).unwrap();
    assert!(
        merged.contains(r#""TYPE","ID","2DP","5DP""#),
        "LOCA_GL keeps 5DP, not X: {merged}"
    );
    assert!(
        merged.contains(r#""DATA","BH1","100.00","10.00000""#),
        "the 2DP value is zero-padded to 5 places: {merged}"
    );
    assert!(
        merged.contains(r#""DATA","BH2","200.00","20.12345""#),
        "the already-5DP value is untouched: {merged}"
    );
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(
        stdout.contains("type_promoted"),
        "the promote is announced: {stdout}"
    );
}

/// The vocabulary is projected from `TypeClashMode::ALL`, so clap rejects anything
/// else and lists exactly the modes the library accepts.
#[test]
fn merge_rejects_an_unknown_clash_mode() {
    let d = scratch();
    let (a, b, out) = (d.join("a4.ags"), d.join("b4.ags"), d.join("nope.ags"));
    std::fs::write(&a, A).unwrap();
    std::fs::write(&b, B).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge"])
        .args([&a, &b])
        .arg("--out")
        .arg(&out)
        .args(["--on-type-clash", "yolo"])
        .output()
        .unwrap();
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    for mode in ["error", "promote", "coerce", "widen", "round"] {
        assert!(err.contains(mode), "lists {mode}: {err}");
    }
}

/// One `LOCA_GL` column typed `ty`, one borehole — the smallest pair that clashes.
fn gl(ty: &str, id: &str, value: &str) -> String {
    format!(
        "\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\",\"LOCA_GL\",\"LOCA_NATE\"\r\n\
         \"UNIT\",\"\",\"m\",\"m\"\r\n\"TYPE\",\"ID\",\"{ty}\",\"{ty}\"\r\n\
         \"DATA\",\"{id}\",\"{value}\",\"{value}\"\r\n"
    )
}

/// `lat merge` over two deliveries with `--on-type-clash <mode>`; returns the
/// process output and the merged text (empty when nothing was written).
fn clash(name: &str, mode: &str, a: &str, b: &str) -> (std::process::Output, String) {
    let d = scratch();
    let (pa, pb, out) = (
        d.join(format!("{name}-a.ags")),
        d.join(format!("{name}-b.ags")),
        d.join(format!("{name}-out.ags")),
    );
    std::fs::write(&pa, a).unwrap();
    std::fs::write(&pb, b).unwrap();
    let _ = std::fs::remove_file(&out);
    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge"])
        .args([&pa, &pb])
        .arg("--out")
        .arg(&out)
        .args(["--on-type-clash", mode])
        .output()
        .unwrap();
    let merged = std::fs::read_to_string(&out).unwrap_or_default();
    (o, merged)
}

/// `promote` asked for numbers: a clash it cannot join exits 6 naming EVERY such
/// column, and writes nothing — it used to fall back to X with a warning (#1276).
#[test]
fn merge_promote_stops_naming_every_column_instead_of_widening() {
    let (o, merged) = clash(
        "strict-promote",
        "promote",
        &gl("2DP", "BH1", "12.50"),
        &gl("3SF", "BH2", "8.50"),
    );
    assert_eq!(o.status.code(), Some(6));
    assert!(merged.is_empty(), "nothing is written: {merged}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("--on-type-clash promote could not settle 2 column(s)"),
        "{err}"
    );
    for column in ["LOCA.LOCA_GL", "LOCA.LOCA_NATE"] {
        assert!(err.contains(column), "names {column}: {err}");
    }
    assert!(err.contains("hint: --on-type-clash widen"), "{err}");
}

/// `coerce`: the delivery that declared the column X joins the typed one.
#[test]
fn merge_coerce_joins_an_x_column_to_the_typed_one() {
    let (o, merged) = clash(
        "coerce",
        "coerce",
        &gl("2DP", "BH1", "12.50"),
        &gl("X", "BH2", "8.5"),
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(merged.contains(r#""TYPE","ID","2DP","2DP""#), "{merged}");
    assert!(merged.contains(r#""DATA","BH2","8.50","8.50""#), "{merged}");
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(
        stdout.contains("warning [type_coerced]") && stdout.contains("LOCA.LOCA_GL"),
        "{stdout}"
    );
}

/// `round`: the coarsest precision, half away from zero, with the count.
#[test]
fn merge_round_takes_the_coarsest_precision_and_reports_the_count() {
    let (o, merged) = clash(
        "round",
        "round",
        &gl("2DP", "BH1", "12.55"),
        &gl("1DP", "BH2", "8.5"),
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(merged.contains(r#""TYPE","ID","1DP","1DP""#), "{merged}");
    assert!(merged.contains(r#""DATA","BH1","12.6","12.6""#), "{merged}");
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert!(
        stdout.contains("warning [type_rounded]") && stdout.contains("1 value(s) lost"),
        "{stdout}"
    );
}

/// `widen` between two number types stops at U and rewrites nothing.
#[test]
fn merge_widen_stops_at_u_for_two_number_types() {
    let (o, merged) = clash(
        "widen-u",
        "widen",
        &gl("2DP", "BH1", "12.50"),
        &gl("1DP", "BH2", "8.5"),
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(merged.contains(r#""TYPE","ID","U","U""#), "{merged}");
    assert!(
        merged.contains(r#""DATA","BH1","12.50","12.50""#),
        "{merged}"
    );
    assert!(merged.contains(r#""DATA","BH2","8.5","8.5""#), "{merged}");
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("warning [type_widened_to_u]"),
        "the widen is announced"
    );
}

/// One SAMP sample whose `SAMP_TOP` KEY is typed `ty`, with a remark.
fn samp(ty: &str, top: &str, rem: &str) -> String {
    format!(
        "\"GROUP\",\"SAMP\"\r\n\
         \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\",\"SAMP_REM\"\r\n\
         \"UNIT\",\"\",\"m\",\"\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"{ty}\",\"X\",\"PA\",\"ID\",\"X\"\r\n\
         \"DATA\",\"BH1\",\"{top}\",\"1\",\"B\",\"S1\",\"{rem}\"\r\n"
    )
}

/// A KEY every delivery types as a number is matched by value (#1317): `1.5`
/// under 1DP and `1.50` under 2DP are one sample, revised once, written in the
/// later delivery's form. They used to be two samples.
#[test]
fn merge_matches_a_numeric_key_by_value() {
    let (o, merged) = clash(
        "numeric-key",
        "widen",
        &samp("1DP", "1.5", "old"),
        &samp("2DP", "1.50", "new"),
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let rows: Vec<&str> = merged
        .lines()
        .filter(|l| l.starts_with("\"DATA\""))
        .collect();
    assert_eq!(
        rows,
        [r#""DATA","BH1","1.50","1","B","S1","new""#],
        "{merged}"
    );
    let stdout = String::from_utf8_lossy(&o.stdout);
    let revised: Vec<&str> = stdout.lines().filter(|l| l.contains("changed")).collect();
    assert_eq!(revised.len(), 1, "{stdout}");
    assert!(
        revised[0].contains("SAMP_REM") && !revised[0].contains("SAMP_TOP"),
        "{stdout}"
    );
}

/// A code rewrite that leaves the same number written two ways as the only
/// difference between two samples would fold them into one, so `lat merge`
/// refuses it as a key collision, exit 6, and writes nothing (#1332). The
/// guard compared the KEY as text, and the merge wrote one sample.
#[test]
fn merge_refuses_a_code_rewrite_that_folds_two_samples_by_value() {
    let delivery = |top: &str, code: &str| {
        format!(
            "\"GROUP\",\"ABBR\"\r\n\"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
             \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
             \"DATA\",\"SAMP_TYPE\",\"{code}\",\"d\"\r\n\r\n\
             \"GROUP\",\"SAMP\"\r\n\
             \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\"\r\n\
             \"UNIT\",\"\",\"m\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\"\r\n\
             \"DATA\",\"BH1\",\"{top}\",\"1\",\"{code}\",\"S1\"\r\n"
        )
    };
    let d = scratch();
    let (a, b, out) = (
        d.join("fold-a.ags"),
        d.join("fold-b.ags"),
        d.join("fold-out.ags"),
    );
    std::fs::write(&a, delivery("1.5", "u")).unwrap();
    std::fs::write(&b, delivery("1.50", "U")).unwrap();
    let _ = std::fs::remove_file(&out);
    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge"])
        .args([&a, &b])
        .arg("--out")
        .arg(&out)
        .args(["--on-code-case", "standard"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(6), "stderr: {err}");
    assert!(err.contains("key collision in SAMP"), "stderr: {err}");
    assert!(
        err.contains("\"1.5\"") && err.contains("\"1.50\""),
        "names both rows as written: {err}"
    );
    assert!(!out.exists(), "nothing is written");
}

/// With no clash to settle, every value is written as its delivery had it: one
/// that does not fit its TYPE is not rounded on the way out, and `lat validate`
/// reports it on the merged file (#1302). Both were rewritten before, with
/// nothing said.
#[test]
fn merge_writes_a_value_that_does_not_fit_its_type_as_given() {
    let (o, merged) = clash(
        "as-given",
        "error",
        &gl("1DP", "BH1", "8.555"),
        &gl("1DP", "BH2", "12.55"),
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(
        merged.contains(r#""DATA","BH1","8.555","8.555""#),
        "{merged}"
    );
    assert!(
        merged.contains(r#""DATA","BH2","12.55","12.55""#),
        "{merged}"
    );
    assert!(
        !String::from_utf8_lossy(&o.stdout).contains("warning"),
        "nothing was settled, so nothing is announced"
    );

    let v = Command::new(env!("CARGO_BIN_EXE_lat"))
        .arg("validate")
        .arg(scratch().join("as-given-out.ags"))
        .arg("--json")
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&v.stdout);
    for value in ["8.555", "12.55"] {
        assert!(
            report.contains(&format!(
                r#"Value \"{value}\" in LOCA_GL does not match its declared TYPE \"1DP\"."#
            )),
            "Rule 8 reports {value}: {report}"
        );
    }
}

/// Four of five `--tran-*` flags is a USAGE error naming what's missing — not a
/// silently unstamped file, and not a TRAN with three blank REQUIRED cells.
///
/// The old rule was issue+date, so this exact invocation used to succeed and
/// write `TRAN_PROD`/`TRAN_RECV`/`TRAN_STAT` empty. The CLI arm of "all five or none".
#[test]
fn merge_rejects_a_partial_tran_stamp_naming_the_missing_flags() {
    let d = scratch();
    let (a, b, out) = (
        d.join("partial_a.ags"),
        d.join("partial_b.ags"),
        d.join("partial.ags"),
    );
    std::fs::write(&a, A).unwrap();
    std::fs::write(&b, B).unwrap();
    let _ = std::fs::remove_file(&out);

    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge"])
        .args([&a, &b])
        .arg("--out")
        .arg(&out)
        .args([
            "--on-type-clash",
            "widen",
            "--tran-issue",
            "3",
            "--tran-date",
            "2024-03-01",
        ])
        .output()
        .unwrap();

    assert!(!o.status.success(), "a partial stamp must not merge");
    let err = String::from_utf8_lossy(&o.stderr);
    for missing in ["producer", "recipient", "status"] {
        assert!(
            err.contains(missing),
            "the error must name {missing}, so the user knows which flag to add:\n{err}"
        );
    }
    // Naming what WAS supplied would send the user to change the wrong flag.
    assert!(
        !err.contains("missing issue") && !err.contains("issue,"),
        "it must not name the flags that were supplied:\n{err}"
    );
    assert!(!out.exists(), "nothing should be written on a usage error");
}

/// `--tran-description` / `--tran-remarks` reach the emitted TRAN row.
///
/// The five REQUIRED flags were already end-to-end; these two are OTHER, arrive
/// through a different arm of the stamp seam, and nothing spawned the binary with
/// them. The assertion is on the merged BYTES — the only thing a CLI user gets —
/// not on any intermediate the binary happens to build.
#[test]
fn merge_carries_description_and_remarks_into_the_emitted_tran() {
    let d = scratch();
    let (a, b, out) = (d.join("a4.ags"), d.join("b4.ags"), d.join("stamped.ags"));
    std::fs::write(&a, A).unwrap();
    std::fs::write(&b, B).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge"])
        .args([&a, &b])
        .arg("--out")
        .arg(&out)
        .args([
            "--on-type-clash",
            "widen",
            "--tran-issue",
            "7",
            "--tran-date",
            "2024-05-01",
            "--tran-producer",
            "Merger",
            "--tran-recipient",
            "Client",
            "--tran-status",
            "Merged",
            "--tran-description",
            "Combined ground investigation",
            "--tran-remarks",
            "Second issue supersedes the first",
        ])
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "stamped merge succeeds: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let merged = String::from_utf8(std::fs::read(&out).unwrap()).unwrap();
    assert!(
        merged.contains("Combined ground investigation"),
        "TRAN_DESC reached the file: {merged}"
    );
    // On a merge, remarks are APPENDED to the provenance note rather than
    // replacing it — so both the caller's text and the inputs' ISNOs survive.
    assert!(
        merged.contains("Second issue supersedes the first"),
        "TRAN_REM reached the file: {merged}"
    );
    assert!(
        merged.contains("TRAN_DESC") && merged.contains("TRAN_REM"),
        "both headings are declared: {merged}"
    );
}

/// Two deliveries leave a UNIT and TYPE blank; the merged file writes them
/// blank and reports what its inputs did, the blank TYPE cells (#1412) and
/// nothing more (#1316). Before, merge filled them from the dictionary, and the
/// merged file reported Rule 8 on values no input's TYPE judged, and Rule 17 on
/// a `2DP` no input declared.
#[test]
fn merge_writes_a_blank_unit_and_type_blank_and_adds_no_finding() {
    let inputs = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-xcheck/cases/inputs");
    let (a, b) = (
        inputs.join("merge_blank_type_a.ags"),
        inputs.join("merge_blank_type_b.ags"),
    );
    let out = scratch().join("blank_type.ags");
    // `(rule, group, desc)` for every finding, lines aside: the merged file's
    // rows sit on other lines than either input's.
    let validate = |p: &std::path::Path| {
        let o = Command::new(env!("CARGO_BIN_EXE_lat"))
            .args(["validate", "--json"])
            .arg(p)
            .output()
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for (rule, items) in v["findings"].as_object().unwrap() {
            for f in items.as_array().unwrap() {
                seen.insert((rule.clone(), f["group"].to_string(), f["desc"].to_string()));
            }
        }
        seen
    };
    let blank = |h: &str| {
        (
            "Error (Related to Rule 2b)".to_string(),
            "\"LOCA\"".to_string(),
            format!(
                "\"{h} has a blank TYPE cell. Every heading needs a data type, and no type-based check can run on this column without one.\""
            ),
        )
    };
    let expected: std::collections::BTreeSet<_> =
        [blank("LOCA_NATE"), blank("LOCA_GL")].into_iter().collect();
    for input in [&a, &b] {
        assert_eq!(validate(input), expected);
    }
    let o = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["merge", "--quiet"])
        .args([&a, &b])
        .arg("--out")
        .arg(&out)
        .args([
            "--tran-issue",
            "3",
            "--tran-date",
            "2026-02-01",
            "--tran-producer",
            "Merger",
            "--tran-recipient",
            "Client",
            "--tran-status",
            "Merged",
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let merged = String::from_utf8(std::fs::read(&out).unwrap()).unwrap();
    assert!(
        merged.contains("\"UNIT\",\"\",\"m\",\"\"\r\n\"TYPE\",\"ID\",\"\",\"\"\r\n"),
        "{merged}"
    );
    assert_eq!(
        validate(&out),
        expected,
        "the merged file reports what its inputs did"
    );
}

/// #1419. `--mode` is the libraries' `mode`, with their default: `report`
/// writes `300.0` under `2DP` as given, `autofix` pads it, and `strict`
/// refuses a merged file with errors, writing nothing.
#[test]
fn merge_mode_is_the_write_the_merge_ends_in() {
    let inputs = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-xcheck/cases/inputs");
    let (a, b) = (
        inputs.join("merge_mode_a.ags"),
        inputs.join("merge_mode_b.ags"),
    );
    let dir = scratch();
    let run = |mode: Option<&str>, out: &std::path::Path| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lat"));
        cmd.args(["merge", "--quiet"])
            .args([&a, &b])
            .arg("--out")
            .arg(out);
        if let Some(m) = mode {
            cmd.args(["--mode", m]);
        }
        cmd.output().unwrap()
    };
    let written = |mode: Option<&str>| {
        let out = dir.join(format!("{}.ags", mode.unwrap_or("default")));
        let o = run(mode, &out);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        std::fs::read_to_string(out).unwrap()
    };
    let report = written(Some("report"));
    assert!(report.contains("\"BH03\",\"300.0\"\r\n"), "{report}");
    assert_eq!(written(None), report, "report is the default");
    assert!(written(Some("autofix")).contains("\"BH03\",\"300.00\"\r\n"));

    let out = dir.join("strict.ags");
    let o = run(Some("strict"), &out);
    assert_eq!(o.status.code(), Some(6));
    assert!(
        String::from_utf8_lossy(&o.stderr)
            .starts_with("error: emitting merged file: ags4 emit: strict mode rejected output"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(!out.exists(), "a refused merge wrote a file");
}
