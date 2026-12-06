//! End-to-end tests for the `lat` binary's core verbs — `validate`, `fix`,
//! `rules`, `diff` (coverage campaign, Rust phase). Spawns the built binary and
//! asserts the real exit code AND the substance of the output — the specific
//! findings, that the three render formats agree on the count, that `fix`
//! actually removes the defect it names, and the diff delta values — never
//! merely "it runs" / "it's valid JSON". Exit codes: 0 clean · 1 findings ·
//! 3 not-found/io · 4 parse · 5 bad-args/dict · 6 schema.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

/// The canonical hand-authored fixtures (referenced, not copied — a second copy
/// is a second thing to drift). They live in the validator crate.
fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-validator/tests/fixtures")
        .join(name)
}

fn scratch() -> PathBuf {
    // A fresh dir per call. Tests run in parallel threads of ONE process, so a
    // pid-only dir would let two tests collide on a shared filename (e.g. two
    // `clean.ags`) — one test's `fs::copy` truncating the file mid-read of
    // another. The counter isolates every scratch to its own caller.
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lat_verbs_{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn lat<I, S>(args: I) -> Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(args)
        .output()
        .expect("spawn lat")
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}
fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The `validate --json` shape is `{file, findings: {rule: [..], ..}}`; the total
/// finding count is the sum of the per-rule lists (what the plain "N finding(s)"
/// header and the ndjson line count must both agree with).
fn json_finding_count(v: &Value) -> usize {
    v["findings"].as_object().map_or(0, |m| {
        m.values().filter_map(|l| l.as_array()).map(Vec::len).sum()
    })
}

fn has_rule(v: &Value, rule: &str) -> bool {
    v["findings"].get(rule).is_some()
}

// A standalone LOCA group appended to make a file that differs by one group.
const LOCA_GROUP: &str = "\r\n\"GROUP\",\"LOCA\"\r\n\"HEADING\",\"LOCA_ID\"\r\n\"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\"DATA\",\"BH1\"\r\n";

// --- validate ---------------------------------------------------------------

#[test]
fn validate_clean_file_exits_0() {
    let o = lat(["validate", fixture("clean_minimal.ags").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(stdout(&o).contains("clean (0 findings)"), "{}", stdout(&o));
}

#[test]
fn bare_file_is_validate_shorthand() {
    // `lat <file>` with no verb runs validate — same verdict as the explicit form.
    let bare = lat([fixture("clean_minimal.ags").to_str().unwrap()]);
    let explicit = lat(["validate", fixture("clean_minimal.ags").to_str().unwrap()]);
    assert_eq!(bare.status.code(), Some(0), "stderr: {}", stderr(&bare));
    assert_eq!(stdout(&bare), stdout(&explicit));
}

#[test]
fn validate_dirty_file_names_the_specific_rules() {
    // rule5_unquoted.ags carries exactly four findings: a missing TRAN/UNIT/TYPE
    // group (Rules 14/15/17) plus the unquoted DATA field (Rule 5, line 5).
    let o = lat(["validate", fixture("rule5_unquoted.ags").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("4 finding(s)"), "{out}");
    // the RIGHT problem is named, not just "some finding"
    assert!(
        out.contains("not enclosed in double quotes"),
        "Rule 5 desc missing: {out}"
    );
    for rule in ["5", "14", "15", "17"] {
        assert!(out.contains(rule), "rule {rule} absent from table: {out}");
    }
}

#[test]
fn validate_formats_agree_on_the_finding_set() {
    // The plain header count, the --json total, and the --ndjson line count must
    // all describe the SAME finding set — the contract that keeps a scripted
    // consumer and a human reading the same file from disagreeing.
    let f = fixture("rule5_unquoted.ags");
    let plain = lat(["validate", f.to_str().unwrap()]);
    let json = lat(["validate", "--json", f.to_str().unwrap()]);
    let ndjson = lat(["validate", "--ndjson", f.to_str().unwrap()]);
    assert_eq!(plain.status.code(), Some(1));

    let v: Value = serde_json::from_str(&stdout(&json)).expect("valid JSON");
    let json_n = json_finding_count(&v);
    let ndjson_n = stdout(&ndjson)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();

    assert_eq!(json_n, 4, "json findings: {}", stdout(&json));
    assert_eq!(ndjson_n, 4, "ndjson lines: {}", stdout(&ndjson));
    assert!(stdout(&plain).contains("4 finding(s)"));
    // the Rule 5 finding is in the structured output with its real line number
    assert!(has_rule(&v, "AGS Format Rule 5"));
    assert_eq!(v["findings"]["AGS Format Rule 5"][0]["line"], 5);
}

#[test]
fn validate_warnings_are_on_by_default_and_no_warnings_drops_them() {
    // rule18_malformed_dict.ags carries a warning-tier finding on top of its
    // errors. Warnings are ON by default (so the default run sees it) and
    // --no-warnings drops exactly that one — pinning the flag → CheckOptions
    // .include_warnings wiring that mutation testing showed was unasserted.
    let f = fixture("rule18_malformed_dict.ags");
    let default: Value =
        serde_json::from_str(&stdout(&lat(["validate", "--json", f.to_str().unwrap()]))).unwrap();
    let quiet: Value = serde_json::from_str(&stdout(&lat([
        "validate",
        "--no-warnings",
        "--json",
        f.to_str().unwrap(),
    ])))
    .unwrap();
    assert_eq!(json_finding_count(&default), 4, "warnings on by default");
    assert_eq!(
        json_finding_count(&quiet),
        3,
        "--no-warnings drops the warning"
    );
}

#[test]
fn validate_missing_file_exits_3() {
    let o = lat(["validate", "/no/such/file_xyz.ags"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("read"), "{}", stderr(&o));
}

#[test]
fn validate_out_writes_the_same_report_it_would_print() {
    // --out redirects the plain report to a file; the file must carry the real
    // report (the findings), not a stub — and stdout keeps only the confirmation.
    let d = scratch();
    let out = d.join("report.txt");
    let o = lat([
        "validate",
        fixture("rule5_unquoted.ags").to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stdout(&o).contains("wrote 4 finding(s)"), "{}", stdout(&o));
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(
        written.contains("not enclosed in double quotes") && written.contains("4 finding(s)"),
        "redirected report is not the real report: {written}"
    );
}

#[test]
fn validate_json_out_tees_the_same_json_as_stdout() {
    // The tee'd artifact must be byte-identical to what `--json` prints — one
    // report, two destinations, no divergence.
    let d = scratch();
    let j = d.join("report.json");
    let teed = lat([
        "validate",
        fixture("rule5_unquoted.ags").to_str().unwrap(),
        "--json-out",
        j.to_str().unwrap(),
    ]);
    assert_eq!(teed.status.code(), Some(1));
    assert!(
        stderr(&teed).contains("JSON written to"),
        "{}",
        stderr(&teed)
    );
    let stdout_json = lat([
        "validate",
        "--json",
        fixture("rule5_unquoted.ags").to_str().unwrap(),
    ]);
    let artifact: Value = serde_json::from_str(&std::fs::read_to_string(&j).unwrap()).unwrap();
    let printed: Value = serde_json::from_str(&stdout(&stdout_json)).unwrap();
    assert_eq!(artifact, printed, "tee'd JSON differs from --json stdout");
}

/// A file with LF line endings: one Rule 2a finding per line, so a per-rule cap
/// has something to cut.
fn lf_file() -> PathBuf {
    let src = std::fs::read_to_string(fixture("clean_minimal.ags")).unwrap();
    let p = scratch().join("lf.ags");
    std::fs::write(&p, src.replace("\r\n", "\n")).unwrap();
    p
}

#[test]
fn validate_max_findings_per_rule_caps_what_is_shown_and_not_what_is_counted() {
    let f = lf_file();
    let f = f.to_str().unwrap();
    let full = lat(["validate", "--json", f]);
    let full_v: Value = serde_json::from_str(&stdout(&full)).unwrap();
    let total = full_v["findings"]["AGS Format Rule 2a"]
        .as_array()
        .expect("the LF file must fire Rule 2a")
        .len();
    assert!(total > 2, "{total}");
    assert!(
        full_v.get("truncated").is_none(),
        "nothing cut without a cap"
    );

    let capped = lat(["validate", "--json", "--max-findings-per-rule", "2", f]);
    assert_eq!(
        capped.status.code(),
        full.status.code(),
        "the verdict moved"
    );
    let v: Value = serde_json::from_str(&stdout(&capped)).unwrap();
    assert_eq!(
        v["findings"]["AGS Format Rule 2a"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        v["truncated"]["AGS Format Rule 2a"],
        serde_json::json!({"shown": 2, "total": total})
    );

    let nd = lat(["validate", "--ndjson", "--max-findings-per-rule", "2", f]);
    let last: Value = serde_json::from_str(stdout(&nd).lines().last().unwrap()).unwrap();
    assert_eq!(last["truncated"], v["truncated"]);

    // `0`: the counts alone. The plain head line still states the total.
    let zero = lat(["validate", "--max-findings-per-rule", "0", f]);
    assert_eq!(zero.status.code(), full.status.code());
    let plain = lat(["validate", f]);
    let head = |o: &Output| stdout(o).lines().next().unwrap_or_default().to_string();
    assert_eq!(head(&zero), head(&plain));
    assert!(
        stdout(&zero).contains(&format!(
            "truncated: AGS Format Rule 2a — 0 of {total} shown"
        )),
        "{}",
        stdout(&zero)
    );
}

// --- fix --------------------------------------------------------------------

#[test]
fn fix_clean_file_applies_nothing_and_stays_clean() {
    let d = scratch();
    let src = d.join("clean.ags");
    std::fs::copy(fixture("clean_minimal.ags"), &src).unwrap();
    let o = lat(["fix", src.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(stdout(&o).contains("no fixes applicable"), "{}", stdout(&o));
    assert!(stdout(&o).contains("clean (0 findings)"), "{}", stdout(&o));
    // the sibling is a faithful copy of an already-clean file
    let sibling = std::fs::read(d.join("clean.fixed.ags")).unwrap();
    assert_eq!(sibling, std::fs::read(&src).unwrap());
}

#[test]
fn fix_repairs_the_defect_it_names() {
    // rule8_dp_wrong_precision.ags has a 2DP value at the wrong precision — a
    // mechanically-safe reformat. Assert fix (a) names that exact fix, and
    // (b) actually removes the Rule 8 finding from the repaired file.
    let d = scratch();
    let src = d.join("r8.ags");
    std::fs::copy(fixture("rule8_dp_wrong_precision.ags"), &src).unwrap();

    // before: the file HAS a Rule 8 finding
    let before: Value =
        serde_json::from_str(&stdout(&lat(["validate", "--json", src.to_str().unwrap()]))).unwrap();
    assert!(has_rule(&before, "AGS Format Rule 8"), "precondition");

    let fixed = lat(["fix", "--json", "--in-place", src.to_str().unwrap()]);
    let report: Value = serde_json::from_str(&stdout(&fixed)).expect("fix --json");
    assert_eq!(report["applied"][0]["kind"], "reformat_numeric");
    assert_eq!(report["applied"][0]["rule"], "AGS Format Rule 8");

    // after: the repaired file no longer trips Rule 8
    let after: Value =
        serde_json::from_str(&stdout(&lat(["validate", "--json", src.to_str().unwrap()]))).unwrap();
    assert!(
        !has_rule(&after, "AGS Format Rule 8"),
        "fix did not remove the Rule 8 defect"
    );
}

#[test]
fn fix_in_place_overwrites_source_without_a_sibling() {
    let d = scratch();
    let src = d.join("inplace.ags");
    std::fs::copy(fixture("rule8_dp_wrong_precision.ags"), &src).unwrap();
    let before = std::fs::read(&src).unwrap();
    let o = lat(["fix", "--in-place", src.to_str().unwrap()]);
    assert!(
        o.status.code() == Some(0) || o.status.code() == Some(1),
        "stderr: {}",
        stderr(&o)
    );
    assert!(
        !d.join("inplace.fixed.ags").exists(),
        "no sibling on --in-place"
    );
    // the source itself was rewritten (the reformat landed)
    assert_ne!(std::fs::read(&src).unwrap(), before, "source unchanged");
}

#[test]
fn fix_missing_file_exits_3() {
    let o = lat(["fix", "/no/such/file_xyz.ags"]);
    assert_eq!(o.status.code(), Some(3));
    assert!(stderr(&o).contains("error"), "{}", stderr(&o));
}

#[test]
fn fix_out_write_failure_exits_3() {
    // write_atomic creates missing parent dirs, so a genuine failure needs a
    // parent that is a regular FILE (creating a dir under it is ENOTDIR).
    let d = scratch();
    let src = d.join("in2.ags");
    std::fs::copy(fixture("clean_minimal.ags"), &src).unwrap();
    let blocker = d.join("blocker");
    std::fs::write(&blocker, b"i am a file, not a dir").unwrap();
    let o = lat([
        "fix",
        src.to_str().unwrap(),
        "--fix-out",
        blocker.join("out.ags").to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(3), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("writing"), "{}", stderr(&o));
}

#[test]
fn fix_json_residual_counts_warnings_and_drives_the_exit_code() {
    // rule18_malformed_dict carries three errors + one warning, none mechanically
    // fixable, so fix leaves all four. `fix` runs with include_warnings=true, so
    // the residual is 4 (not 3) and the exit is 1; a clean file leaves 0 and exits
    // 0. Pins both the warnings-in-residual wiring and the sign of the --json exit
    // code — two live behaviours mutation testing showed were unasserted.
    let d = scratch();
    let dirty = d.join("r18.ags");
    std::fs::copy(fixture("rule18_malformed_dict.ags"), &dirty).unwrap();
    let o = lat(["fix", "--json", dirty.to_str().unwrap()]);
    let report: Value = serde_json::from_str(&stdout(&o)).expect("fix --json");
    assert_eq!(
        report["residual"],
        4,
        "residual must count the warning tier: {}",
        stdout(&o)
    );
    assert_eq!(o.status.code(), Some(1), "residual > 0 must exit 1");

    let clean = d.join("clean.ags");
    std::fs::copy(fixture("clean_minimal.ags"), &clean).unwrap();
    let c = lat(["fix", "--json", clean.to_str().unwrap()]);
    let creport: Value = serde_json::from_str(&stdout(&c)).expect("fix --json clean");
    assert_eq!(creport["residual"], 0, "a clean file has no residual");
    assert_eq!(c.status.code(), Some(0), "residual == 0 must exit 0");
}

#[test]
fn fix_risky_hint_shows_only_when_risky_fixes_are_withheld() {
    // rule1_non_ascii has an intent-guessing (risky) transliteration fix that a
    // plain `fix` withholds — the hint must name it and its count. A clean file
    // has no withheld fix and must NOT print the hint. The hint names the flag as
    // the parser spells it: it used to say `--fix-risky`, which `lat` rejects.
    // Pins the `!risky && risky_available > 0` gate the sweep found unasserted.
    let d = scratch();
    let risky = d.join("r1.ags");
    std::fs::copy(fixture("rule1_non_ascii.ags"), &risky).unwrap();
    let o = lat(["fix", risky.to_str().unwrap()]);
    assert!(
        stdout(&o).contains("1 more fixable with --risky "),
        "risky hint missing: {}",
        stdout(&o)
    );

    let clean = d.join("clean.ags");
    std::fs::copy(fixture("clean_minimal.ags"), &clean).unwrap();
    let c = lat(["fix", clean.to_str().unwrap()]);
    assert!(
        !stdout(&c).contains("more fixable with"),
        "hint shown for a file with no withheld fix: {}",
        stdout(&c)
    );
}

#[test]
fn an_undeclared_concatenator_is_hinted_and_declared_only_under_risky() {
    // #1243 / O-64: TRAN lacks TRAN_DLIM / TRAN_RCON, so `CP+RC` is checked
    // whole. `--show-fyi` names the parts; `fix` leaves TRAN alone and counts
    // one risky fix; `fix --risky` declares both columns and the file is clean.
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-xcheck/cases/inputs/undeclared_concatenator.ags");
    let v = lat(["validate", "--show-fyi", src.to_str().unwrap()]);
    assert!(
        stdout(&v).contains("would be defined as \"CP\" and \"RC\""),
        "{}",
        stdout(&v)
    );

    let d = scratch();
    let file = d.join("a.ags");
    let out = d.join("out.ags");
    std::fs::copy(&src, &file).unwrap();
    let safe = lat([
        "fix",
        file.to_str().unwrap(),
        "--fix-out",
        out.to_str().unwrap(),
    ]);
    assert!(
        stdout(&safe).contains("1 more fixable with --risky "),
        "{}",
        stdout(&safe)
    );
    assert!(!std::fs::read_to_string(&out).unwrap().contains("TRAN_RCON"));

    let risky = lat([
        "fix",
        file.to_str().unwrap(),
        "--fix-out",
        out.to_str().unwrap(),
        "--risky",
    ]);
    assert_eq!(risky.status.code(), Some(0), "{}", stdout(&risky));
    assert!(
        std::fs::read_to_string(&out).unwrap().contains(
            "\"DATA\",\"1\",\"2026-01-01\",\"A\",\"Draft\",\"4.1.1\",\"B\",\"|\",\"+\",\"\""
        ),
        "{}",
        std::fs::read_to_string(&out).unwrap()
    );
}

// --- rules ------------------------------------------------------------------

#[test]
fn rules_table_and_json_agree_on_the_catalogue() {
    let table = lat(["rules"]);
    let json = lat(["rules", "--json"]);
    assert_eq!(table.status.code(), Some(0));
    assert_eq!(json.status.code(), Some(0));

    let v: Value = serde_json::from_str(&stdout(&json)).expect("rules --json");
    let rules = v["rules"].as_array().expect("rules array");
    assert!(
        rules.len() > 20,
        "catalogue looks truncated: {}",
        rules.len()
    );

    // the human table is the same catalogue: its header, a distinctive rule title
    // (Rule 1 "Character Set"), and the multi-part rule ids (2a/10a) all appear.
    let table_out = stdout(&table);
    assert!(table_out.contains("Rule") && table_out.contains("Severity"));
    let r1_title = rules[0]["title"].as_str().unwrap();
    assert!(
        table_out.contains(r1_title),
        "table missing '{r1_title}': {table_out}"
    );
    for id in ["2a", "10a"] {
        assert!(
            rules.iter().any(|r| r["rule"] == id),
            "json missing rule {id}"
        );
        assert!(table_out.contains(id), "table missing rule {id}");
    }
    // Rule 8 (numeric precision) is fixable — the flag the `fix` verb relies on,
    // and which `fix_repairs_the_defect_it_names` exercises end-to-end.
    let r8 = rules
        .iter()
        .find(|r| r["rule"] == "8")
        .expect("Rule 8 in catalogue");
    assert_eq!(r8["fixable"], true);
}

// --- diff -------------------------------------------------------------------

fn write_pair() -> (PathBuf, PathBuf, PathBuf) {
    let d = scratch();
    let base = d.join("base.ags");
    let plus = d.join("plus.ags");
    let clean = std::fs::read(fixture("clean_minimal.ags")).unwrap();
    std::fs::write(&base, &clean).unwrap();
    let mut extended = clean.clone();
    extended.extend_from_slice(LOCA_GROUP.as_bytes());
    std::fs::write(&plus, &extended).unwrap();
    (d, base, plus)
}

#[test]
fn diff_identical_files_reports_zero_delta() {
    let (_d, base, _plus) = write_pair();
    let o = lat(["diff", base.to_str().unwrap(), base.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("total: +0 added"), "{out}");
    assert!(
        !out.contains("groups added:"),
        "no groups should differ: {out}"
    );
}

#[test]
fn diff_names_the_added_and_removed_group() {
    let (_d, base, plus) = write_pair();
    // base → plus adds LOCA; plus → base removes it. The delta is symmetric.
    let added = lat(["diff", base.to_str().unwrap(), plus.to_str().unwrap()]);
    let a = stdout(&added);
    assert_eq!(added.status.code(), Some(0));
    assert!(a.contains("groups added:   LOCA"), "{a}");
    assert!(!a.contains("groups removed:"), "{a}");

    let removed = lat(["diff", plus.to_str().unwrap(), base.to_str().unwrap()]);
    let r = stdout(&removed);
    assert!(r.contains("groups removed: LOCA"), "{r}");
    assert!(!r.contains("groups added:"), "{r}");
}

#[test]
fn diff_json_carries_the_group_delta() {
    let (_d, base, plus) = write_pair();
    let o = lat([
        "diff",
        "--json",
        base.to_str().unwrap(),
        plus.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&stdout(&o)).expect("diff --json");
    // the structured delta agrees with the human summary: LOCA was added
    let added = v["groups_added"].as_array().expect("groups_added");
    assert_eq!(added.iter().filter(|g| *g == "LOCA").count(), 1, "{v}");
}

/// A KEY both files type as a number pairs by value, as merge matches it
/// (#1331): the SAMP sample at `1.5` under 1DP and at `1.50` under 2DP, with a
/// different remark, is one changed row whose one changed cell is the remark.
/// It used to be a removal and an addition.
#[test]
fn diff_pairs_a_numeric_key_by_value() {
    let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../laterite-ags4-xcheck/cases/inputs");
    let base = inputs.join("merge_numeric_key_a.ags");
    let rev = inputs.join("merge_numeric_key_b.ags");
    let (base, rev) = (base.to_str().unwrap(), rev.to_str().unwrap());
    let human = lat(["diff", base, rev]);
    assert_eq!(human.status.code(), Some(0), "stderr: {}", stderr(&human));
    let out = stdout(&human);
    let words: Vec<&str> = out.split_whitespace().collect();
    let at = words.iter().position(|w| *w == "SAMP").expect("SAMP line");
    assert_eq!(words[at + 1..at + 4], ["+0", "-0", "~1"], "{out}");

    let json = lat(["diff", "--json", base, rev]);
    let delta: Value = serde_json::from_str(&stdout(&json)).expect("diff --json");
    let samp = delta["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["code"] == "SAMP")
        .expect("SAMP");
    let cells: Vec<&str> = samp["rows"][0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["heading"].as_str().unwrap())
        .collect();
    assert_eq!(cells, ["SAMP_REM"], "{delta}");
}

#[test]
fn diff_missing_file_exits_3() {
    let (_d, base, _plus) = write_pair();
    let o = lat(["diff", base.to_str().unwrap(), "/no/such/file_xyz.ags"]);
    assert_eq!(o.status.code(), Some(3));
}

#[test]
fn diff_unparseable_file_exits_4() {
    let d = scratch();
    let garbage = d.join("garbage.ags");
    std::fs::write(&garbage, "not ags4 at all\r\n").unwrap();
    let (_d, base, _plus) = write_pair();
    let o = lat(["diff", base.to_str().unwrap(), garbage.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
}

/// #1417. A structure the codec cannot walk is not AGS4 to read: exit 4, as
/// the Rust crate's `read` numbers it, where `lat read` said 6.
#[test]
fn read_a_data_row_before_any_group_exits_4() {
    let f = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-xcheck/cases/inputs/data_before_group.ags");
    for argv in [vec!["read"], vec!["read", "PROJ"]] {
        let mut argv: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
        argv.insert(1, f.as_os_str());
        let o = lat(&argv);
        assert_eq!(o.status.code(), Some(4), "{argv:?}: {}", stderr(&o));
        assert_eq!(
            stderr(&o),
            "error: schema error: DATA row before any GROUP\n"
        );
    }
}

/// #1417. A partial `--tran-*` stamp is a bad argument: exit 5, the class the
/// other launchers give it, where this exited 2.
#[test]
fn merge_a_partial_tran_stamp_exits_5() {
    let clean = fixture("clean_minimal.ags");
    let out = scratch().join("m.ags");
    let o = lat([
        "merge".as_ref(),
        clean.as_os_str(),
        clean.as_os_str(),
        "--out".as_ref(),
        out.as_os_str(),
        "--tran-issue".as_ref(),
        "1".as_ref(),
        "--quiet".as_ref(),
    ]);
    assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));
    assert!(
        stderr(&o)
            .starts_with("error: incomplete TRAN: missing date, producer, recipient, status. "),
        "{}",
        stderr(&o)
    );
    assert!(!out.exists());
}

/// #1423. `diff` and `merge` refuse a row with more fields than headings, exit
/// 6 in `read`'s sentence, rather than compare or merge it without its extra
/// values; `--truncate-excess-fields` reads it as `read` does with the flag.
#[test]
fn diff_and_merge_refuse_excess_fields_unless_truncated() {
    let excess = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-xcheck/cases/inputs/excess_fields.ags");
    let excess = excess.to_str().unwrap();
    let out = scratch().join("m.ags");
    let out = out.to_str().unwrap();
    let refusal = format!(
        "error: {}\n",
        laterite_ags4_parse::excess_fields_refusal("LOCA", 11, 3, 2, "--truncate-excess-fields")
    );
    for argv in [
        vec!["diff", excess, excess, "--quiet"],
        vec!["merge", excess, excess, "--out", out, "--quiet"],
    ] {
        let o = lat(&argv);
        assert_eq!(o.status.code(), Some(6), "{argv:?}: {}", stderr(&o));
        assert_eq!(stderr(&o), refusal, "{argv:?}");
        let mut truncated = argv.clone();
        truncated.push("--truncate-excess-fields");
        let o = lat(&truncated);
        assert_eq!(o.status.code(), Some(0), "{argv:?}: {}", stderr(&o));
    }
}

// --- read -------------------------------------------------------------------

#[test]
fn read_lists_group_codes_in_source_order() {
    // No group named → the file's group codes, one per line, in source order.
    let o = lat(["read", fixture("clean_minimal.ags").to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "PROJ\nTRAN\nUNIT\nTYPE\n");
}

#[test]
fn read_json_lists_groups_as_an_array() {
    let o = lat([
        "read",
        "--json",
        fixture("clean_minimal.ags").to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0));
    let v: Value = serde_json::from_str(&stdout(&o)).expect("read --json");
    let codes: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(codes, ["PROJ", "TRAN", "UNIT", "TYPE"]);
}

#[test]
fn read_renders_a_named_groups_cells() {
    // A named group → its rows; the projected cells (the id + the project name)
    // appear, in the group's heading order.
    let o = lat([
        "read",
        fixture("clean_minimal.ags").to_str().unwrap(),
        "PROJ",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains("PROJ_ID") && out.contains("PROJ_NAME"),
        "headers: {out}"
    );
    assert!(
        out.contains("P1") && out.contains("Clean minimal AGS4 fixture"),
        "cells: {out}"
    );
}

#[test]
fn read_csv_quotes_the_comma_bearing_cell() {
    // --csv is RFC-4180: the header row is the headings, and the project name
    // (which contains commas) is double-quoted — real CSV, not a naive join.
    let o = lat([
        "read",
        "--csv",
        fixture("clean_minimal.ags").to_str().unwrap(),
        "PROJ",
    ]);
    assert_eq!(o.status.code(), Some(0));
    let out = stdout(&o);
    assert_eq!(out.lines().next(), Some("PROJ_ID,PROJ_NAME"));
    assert!(
        out.contains("P1,\"Clean minimal"),
        "row not RFC-4180 quoted: {out}"
    );
}

#[test]
fn read_unknown_group_exits_4_and_lists_whats_present() {
    // A named-but-absent group is a schema miss (exit 4) that names the groups
    // that ARE present, so the user can retry — not a bare failure.
    let o = lat([
        "read",
        fixture("clean_minimal.ags").to_str().unwrap(),
        "ZZZZ",
    ]);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("not found"), "{err}");
    assert!(err.contains("PROJ"), "present-list missing: {err}");
}

#[test]
fn read_missing_file_exits_3_not_4() {
    // A genuine I/O miss is exit 3 — read pre-checks existence so it isn't mapped
    // to the codec's schema-error 4.
    let o = lat(["read", "/no/such/file_xyz.ags"]);
    assert_eq!(o.status.code(), Some(3), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("not found"), "{}", stderr(&o));
}

#[test]
fn read_out_writes_the_body_and_keeps_stdout_clean() {
    // --out sends the rendered body to a file (with a stderr note); stdout stays
    // empty so a pipeline sees only what it redirected.
    let d = scratch();
    let out = d.join("proj.csv");
    let o = lat([
        "read",
        "--csv",
        fixture("clean_minimal.ags").to_str().unwrap(),
        "PROJ",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(stdout(&o).is_empty(), "stdout not clean: {}", stdout(&o));
    assert!(stderr(&o).contains("written to"), "{}", stderr(&o));
    let written = std::fs::read_to_string(&out).unwrap();
    assert_eq!(written.lines().next(), Some("PROJ_ID,PROJ_NAME"));
}

/// A sound group either side of one whose HEADING row names `LOCA_ID` twice.
const REPEATED_HEADING: &str = "\"GROUP\",\"PROJ\"\r\n\
     \"HEADING\",\"PROJ_ID\",\"PROJ_NAME\"\r\n\
     \"UNIT\",\"\",\"\"\r\n\
     \"TYPE\",\"ID\",\"X\"\r\n\
     \"DATA\",\"P1\",\"Demo\"\r\n\
     \r\n\
     \"GROUP\",\"LOCA\"\r\n\
     \"HEADING\",\"LOCA_ID\",\"LOCA_ID\",\"LOCA_FDEP\"\r\n\
     \"UNIT\",\"\",\"\",\"m\"\r\n\
     \"TYPE\",\"ID\",\"ID\",\"2DP\"\r\n\
     \"DATA\",\"BH01\",\"BH02\",\"1.00\"\r\n\
     \r\n\
     \"GROUP\",\"SAMP\"\r\n\
     \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\"\r\n\
     \"UNIT\",\"\",\"m\"\r\n\
     \"TYPE\",\"ID\",\"2DP\"\r\n\
     \"DATA\",\"BH01\",\"0.50\"\r\n";

fn repeated_heading_file() -> PathBuf {
    let path = scratch().join("twice.ags");
    std::fs::write(&path, REPEATED_HEADING).unwrap();
    path
}

#[test]
fn read_lists_every_group_of_a_file_that_repeats_a_heading() {
    // The file holds LOCA whether or not it can be a table. One bad HEADING
    // row used to fail the listing, exit 6.
    let file = repeated_heading_file();
    let o = lat(["read", file.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "PROJ\nLOCA\nSAMP\n");
    let o = lat(["read", file.to_str().unwrap(), "--json"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v, serde_json::json!(["PROJ", "LOCA", "SAMP"]));
}

#[test]
fn read_prints_the_sound_groups_of_a_file_that_repeats_a_heading() {
    // In every output mode, and byte for byte what the group reads as in a
    // file without the bad group beside it.
    let file = repeated_heading_file();
    let sound = scratch().join("sound.ags");
    let (before, rest) = REPEATED_HEADING.split_once("\"GROUP\",\"LOCA\"").unwrap();
    let (_, after) = rest.split_once("\"GROUP\",\"SAMP\"").unwrap();
    std::fs::write(&sound, format!("{before}\"GROUP\",\"SAMP\"{after}")).unwrap();
    for group in ["PROJ", "SAMP"] {
        for mode in [&[][..], &["--json"][..], &["--csv"][..]] {
            let run = |path: &Path| {
                let mut args = vec!["read", path.to_str().unwrap(), group];
                args.extend(mode);
                lat(args)
            };
            let (got, want) = (run(&file), run(&sound));
            assert_eq!(
                got.status.code(),
                Some(0),
                "{group} {mode:?}: {}",
                stderr(&got)
            );
            assert_eq!(stdout(&got), stdout(&want), "{group} {mode:?}");
            assert!(!stdout(&got).is_empty());
        }
    }
    // --out writes the same body.
    let out = scratch().join("proj.csv");
    let o = lat([
        "read",
        file.to_str().unwrap(),
        "PROJ",
        "--csv",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "PROJ_ID,PROJ_NAME\nP1,Demo\n"
    );
}

#[test]
fn read_refuses_the_group_that_repeats_a_heading_and_says_what_reads_it() {
    let file = repeated_heading_file();
    for mode in [&[][..], &["--json"][..], &["--csv"][..]] {
        let mut args = vec!["read", file.to_str().unwrap(), "LOCA"];
        args.extend(mode);
        let o = lat(args);
        assert_eq!(o.status.code(), Some(6), "{mode:?}: {}", stderr(&o));
        assert!(stdout(&o).is_empty(), "{mode:?}: {}", stdout(&o));
        assert_eq!(
            stderr(&o),
            "error: group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it \
             cannot be read as a table: two columns would share one name. `lat fix \
             --risky` renames the repeat, and --recover-duplicate-headings reads the \
             group with the repeat suffixed __2; the other groups in this file read \
             as usual.\n",
            "{mode:?}"
        );
    }
    // A group the file does not hold is still that, and the list it is shown
    // names every group the file does hold.
    let o = lat(["read", file.to_str().unwrap(), "ZZZZ"]);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).contains("(present: PROJ, LOCA, SAMP)"),
        "{}",
        stderr(&o)
    );
    // What the refusal offers does read it.
    let o = lat([
        "read",
        file.to_str().unwrap(),
        "LOCA",
        "--csv",
        "--recover-duplicate-headings",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "LOCA_ID,LOCA_ID__2,LOCA_FDEP\nBH01,BH02,1.00\n");
}

/// The repeated-heading file, with `LOCA_FDEP` renamed to the very name the
/// recovery flag would give the second `LOCA_ID`.
fn suffix_taken_file() -> PathBuf {
    let path = scratch().join("taken.ags");
    std::fs::write(&path, REPEATED_HEADING.replace("LOCA_FDEP", "LOCA_ID__2")).unwrap();
    path
}

#[test]
fn a_refusal_under_the_recovery_flag_does_not_offer_that_flag() {
    // The flag cannot read this group, and the refusal used to end by offering
    // it. Without the flag the sentence is the usual one.
    let file = suffix_taken_file();
    let o = lat([
        "read",
        file.to_str().unwrap(),
        "LOCA",
        "--recover-duplicate-headings",
    ]);
    assert_eq!(o.status.code(), Some(6), "stderr: {}", stderr(&o));
    assert_eq!(
        stderr(&o),
        "error: group 'LOCA' cannot be read as a table even with \
         --recover-duplicate-headings: the name that flag gives a repeated heading, \
         'LOCA_ID__2', is already a heading of the group (AGS4 Rule 7). `lat fix \
         --risky` renames the repeat; the other groups in this file read as usual.\n"
    );
    let o = lat(["read", file.to_str().unwrap(), "LOCA"]);
    assert_eq!(o.status.code(), Some(6), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).contains("repeats the heading 'LOCA_ID' "),
        "{}",
        stderr(&o)
    );

    let xlsx = scratch().join("taken.xlsx");
    let o = lat([
        "excel",
        file.to_str().unwrap(),
        xlsx.to_str().unwrap(),
        "--recover-duplicate-headings",
    ]);
    assert_eq!(o.status.code(), Some(6), "stderr: {}", stderr(&o));
    assert_eq!(
        stderr(&o),
        "error: group 'LOCA' cannot be written as a worksheet even with \
         --recover-duplicate-headings: the name that flag gives a repeated heading, \
         'LOCA_ID__2', is already a heading of the group (AGS4 Rule 7). `lat fix \
         --risky` renames the repeat.\n"
    );
    assert!(!xlsx.exists(), "a refused export wrote a workbook");

    // What the refusal offers does make the group readable.
    let fixed = scratch().join("taken.fixed.ags");
    lat([
        "fix",
        file.to_str().unwrap(),
        "--risky",
        "--fix-out",
        fixed.to_str().unwrap(),
    ]);
    let o = lat(["read", fixed.to_str().unwrap(), "LOCA", "--csv"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
}

#[test]
fn the_recovered_read_is_the_one_the_libraries_are_held_to() {
    // The Python, Node and browser tests compare their recovering `read` with
    // this file rather than spawn this binary, which their test jobs do not
    // build. So the file must stay what this binary prints.
    let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../laterite-ags4-xcheck/cases/inputs");
    let o = lat([
        "read",
        inputs.join("repeated_heading_thrice.ags").to_str().unwrap(),
        "LOCA",
        "--recover-duplicate-headings",
        "--json",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let held = std::fs::read_to_string(inputs.join("repeated_heading_thrice.LOCA.recovered.json"))
        .unwrap();
    assert_eq!(stdout(&o), held);
}

#[test]
fn the_truncated_read_is_the_one_the_libraries_are_held_to() {
    // As above, for a DATA row with more fields than headings: the libraries
    // compare their truncating `read` with this file, and their refusal with
    // the one printed here.
    let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../laterite-ags4-xcheck/cases/inputs");
    let file = inputs.join("excess_fields.ags");
    let o = lat([
        "read",
        file.to_str().unwrap(),
        "LOCA",
        "--truncate-excess-fields",
        "--json",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let held = std::fs::read_to_string(inputs.join("excess_fields.LOCA.truncated.json")).unwrap();
    assert_eq!(stdout(&o), held);
    let refused = lat(["read", file.to_str().unwrap(), "LOCA", "--json"]);
    assert_eq!(
        refused.status.code(),
        Some(6),
        "stderr: {}",
        stderr(&refused)
    );
    // The whole sentence, naming the flag rather than a Rust API (#1418).
    assert_eq!(
        stderr(&refused),
        format!(
            "error: {}\n",
            laterite_ags4_parse::excess_fields_refusal(
                "LOCA",
                11,
                3,
                2,
                "--truncate-excess-fields"
            )
        )
    );
}

// --- merge ------------------------------------------------------------------

/// A base file and a revision of it: the revision changes PROJ P1's `PROJ_NAME`
/// (a non-KEY field), so a KEY-aware merge reports exactly one row revision, won
/// by the second (newer) file.
fn write_merge_pair() -> (PathBuf, PathBuf, PathBuf) {
    let dir = scratch();
    let base_path = dir.join("a.ags");
    let rev_path = dir.join("b.ags");
    let base = std::fs::read_to_string(fixture("clean_minimal.ags")).unwrap();
    let revised = base.replace(
        "Clean minimal AGS4 fixture (hand-authored, MIT, ours)",
        "Revised project name",
    );
    assert_ne!(
        base, revised,
        "fixture project name changed — update this test"
    );
    std::fs::write(&base_path, &base).unwrap();
    std::fs::write(&rev_path, &revised).unwrap();
    (dir, base_path, rev_path)
}

#[test]
fn merge_reconciles_a_revision_last_wins() {
    let (dir, base, rev) = write_merge_pair();
    let out = dir.join("merged.ags");
    let o = lat([
        "merge",
        base.to_str().unwrap(),
        rev.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let summary = stdout(&o);
    assert!(summary.contains("merged 2 files"), "{summary}");
    assert!(
        summary.contains("1 row revision"),
        "revision not reported: {summary}"
    );
    assert!(
        summary.contains("PROJ") && summary.contains("PROJ_NAME"),
        "revision detail: {summary}"
    );
    // last wins: the merged file carries the revision's name, not the base's.
    let merged = std::fs::read_to_string(&out).unwrap();
    assert!(
        merged.contains("Revised project name"),
        "last-wins not applied: {merged}"
    );
    assert!(
        !merged.contains("hand-authored"),
        "old value survived: {merged}"
    );
}

#[test]
fn merge_json_reports_the_revision_and_the_tran_warning() {
    let (dir, base, rev) = write_merge_pair();
    let out = dir.join("merged.ags");
    let o = lat([
        "merge",
        "--json",
        base.to_str().unwrap(),
        rev.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let v: Value = serde_json::from_str(&stdout(&o)).expect("merge --json");
    // exactly the PROJ P1 revision, won by the second (index 1) file
    let revs = v["revisions"].as_array().expect("revisions");
    assert_eq!(revs.len(), 1, "{v}");
    assert_eq!(revs[0]["group"], "PROJ");
    assert_eq!(revs[0]["key"][0], "P1");
    assert_eq!(revs[0]["changed"][0], "PROJ_NAME");
    assert_eq!(revs[0]["winner_file"], 1);
    // no TRAN stamp supplied → the documented fallback warning
    let warns = v["warnings"].as_array().expect("warnings");
    assert!(
        warns
            .iter()
            .any(|entry| entry["kind"] == "tran_not_stamped"),
        "{v}"
    );
    // the reported byte count is the file actually written
    assert_eq!(
        v["bytes"].as_u64().unwrap(),
        std::fs::metadata(&out).unwrap().len()
    );
}

#[test]
fn merge_row_order_key_sorts_the_merged_rows() {
    // #1008: two deliveries whose LOCA arrive BH10 then BH2. `input` (the
    // default) keeps arrival order; `key` writes them naturally sorted.
    let dir = scratch();
    let delivery = |name: &str, id: &str| {
        let p = dir.join(name);
        std::fs::write(
            &p,
            format!(
                "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
                 \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\"GROUP\",\"LOCA\"\r\n\
                 \"HEADING\",\"LOCA_ID\"\r\n\"UNIT\",\"\"\r\n\"TYPE\",\"ID\"\r\n\
                 \"DATA\",\"{id}\"\r\n"
            ),
        )
        .unwrap();
        p
    };
    let (a, b) = (delivery("a.ags", "BH10"), delivery("b.ags", "BH2"));
    let run = |mode: Option<&str>, name: &str| {
        let out = dir.join(name);
        let mut args = vec![
            "merge".to_string(),
            a.to_str().unwrap().to_string(),
            b.to_str().unwrap().to_string(),
            "--out".to_string(),
            out.to_str().unwrap().to_string(),
        ];
        if let Some(m) = mode {
            args.extend(["--row-order".to_string(), m.to_string()]);
        }
        let o = lat(args);
        assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
        std::fs::read_to_string(out).unwrap()
    };
    let at = |t: &str, id: &str| t.find(&format!("\"DATA\",\"{id}\"")).expect(id);
    let default = run(None, "default.ags");
    assert!(at(&default, "BH10") < at(&default, "BH2"), "{default}");
    assert_eq!(run(Some("input"), "input.ags"), default);
    let sorted = run(Some("key"), "key.ags");
    assert!(at(&sorted, "BH2") < at(&sorted, "BH10"), "{sorted}");

    let o = lat([
        "merge",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        "--out",
        dir.join("bogus.ags").to_str().unwrap(),
        "--row-order",
        "sorted",
    ]);
    // A bad flag value is a usage error (lat's exit 5), named by clap.
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("--row-order"), "{}", stderr(&o));
}

#[test]
fn merge_on_code_case_and_recode_settle_abbr_case_variants() {
    // #1010: one delivery writes TRIG_COND "UNDISTURBED", the next
    // "Undisturbed". The default warns and keeps both; `standard` and an
    // explicit `--recode` file both settle on the standard spelling.
    let dir = scratch();
    let delivery = |name: &str, code: &str| {
        let p = dir.join(name);
        std::fs::write(
            &p,
            format!(
                "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
                 \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\"GROUP\",\"ABBR\"\r\n\
                 \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
                 \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
                 \"DATA\",\"TRIG_COND\",\"{code}\",\"d\"\r\n\r\n\"GROUP\",\"TRIG\"\r\n\
                 \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\",\
                 \"SPEC_REF\",\"SPEC_DPTH\",\"TRIG_COND\"\r\n\
                 \"UNIT\",\"\",\"m\",\"\",\"\",\"\",\"\",\"m\",\"\"\r\n\
                 \"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\",\"X\",\"2DP\",\"PA\"\r\n\
                 \"DATA\",\"BH1\",\"1.00\",\"1\",\"U\",\"S1\",\"1\",\"1.00\",\"{code}\"\r\n"
            ),
        )
        .unwrap();
        p
    };
    // The non-standard spelling comes last, so it wins unless rewritten.
    let (a, b) = (
        delivery("a.ags", "UNDISTURBED"),
        delivery("b.ags", "Undisturbed"),
    );
    let run = |extra: &[&str], name: &str| {
        let out = dir.join(name);
        let mut args = vec![
            "merge",
            a.to_str().unwrap(),
            b.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--json",
        ];
        args.extend(extra);
        (lat(&args), out)
    };

    let (o, out) = run(&[], "keep.ags");
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    let case = v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["kind"] == "abbr_code_case")
        .expect("the warning")["case"]
        .clone();
    assert_eq!(case["suggested"], "UNDISTURBED");
    assert!(
        std::fs::read_to_string(&out)
            .unwrap()
            .contains("\"Undisturbed\"")
    );

    let (o, out) = run(&["--on-code-case", "standard"], "standard.ags");
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let standard = std::fs::read_to_string(out).unwrap();
    assert!(!standard.contains("\"Undisturbed\""), "{standard}");

    let recode = dir.join("recode.json");
    std::fs::write(&recode, r#"{"TRIG_COND": {"Undisturbed": "UNDISTURBED"}}"#).unwrap();
    let (o, out) = run(&["--recode", recode.to_str().unwrap()], "recode.ags");
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert_eq!(std::fs::read_to_string(out).unwrap(), standard);

    // Usage errors are lat's exit 5: a mode clap does not know, a recode the
    // deliveries cannot honour (named), a file that is not the mapping shape.
    let (o, _) = run(&["--on-code-case", "first"], "bad.ags");
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("--on-code-case"), "{}", stderr(&o));
    std::fs::write(&recode, r#"{"SAMP_REF": {"1": "2"}}"#).unwrap();
    let (o, _) = run(&["--recode", recode.to_str().unwrap()], "bad.ags");
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("SAMP_REF"), "{}", stderr(&o));
    std::fs::write(&recode, "[1, 2]").unwrap();
    let (o, _) = run(&["--recode", recode.to_str().unwrap()], "bad.ags");
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
}

#[test]
fn fix_on_code_case_and_recode_rewrite_and_skip_what_would_collide() {
    // #1024: one file carries both spellings of TRIG_COND, and two SAMP rows
    // whose KEYs differ only in SAMP_TYPE's case. `standard` settles TRIG_COND
    // and leaves SAMP_TYPE as written, saying so; the default rewrites nothing.
    let dir = scratch();
    let src = dir.join("case.ags");
    std::fs::write(
        &src,
        "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
         \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\"GROUP\",\"ABBR\"\r\n\
         \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
         \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
         \"DATA\",\"SAMP_TYPE\",\"U\",\"d\"\r\n\"DATA\",\"SAMP_TYPE\",\"u\",\"d\"\r\n\
         \"DATA\",\"TRIG_COND\",\"UNDISTURBED\",\"d\"\r\n\
         \"DATA\",\"TRIG_COND\",\"Undisturbed\",\"d\"\r\n\r\n\"GROUP\",\"SAMP\"\r\n\
         \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\"\r\n\
         \"UNIT\",\"\",\"m\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\"\r\n\
         \"DATA\",\"BH1\",\"1.00\",\"1\",\"U\",\"S1\"\r\n\
         \"DATA\",\"BH1\",\"1.00\",\"1\",\"u\",\"S1\"\r\n\r\n\"GROUP\",\"TRIG\"\r\n\
         \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\",\
         \"SPEC_REF\",\"SPEC_DPTH\",\"TRIG_COND\"\r\n\
         \"UNIT\",\"\",\"m\",\"\",\"\",\"\",\"\",\"m\",\"\"\r\n\
         \"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\",\"X\",\"2DP\",\"PA\"\r\n\
         \"DATA\",\"BH1\",\"1.00\",\"1\",\"U\",\"S1\",\"1\",\"1.00\",\"UNDISTURBED\"\r\n\
         \"DATA\",\"BH1\",\"1.00\",\"1\",\"U\",\"S1\",\"2\",\"1.00\",\"Undisturbed\"\r\n",
    )
    .unwrap();
    let run = |extra: &[&str], name: &str| {
        let out = dir.join(name);
        let mut args = vec![
            "fix",
            src.to_str().unwrap(),
            "--fix-out",
            out.to_str().unwrap(),
        ];
        args.extend(extra);
        let o = lat(&args);
        let written = std::fs::read_to_string(&out).unwrap_or_default();
        (o, written)
    };

    let (o, keep) = run(&["--json"], "keep.ags");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(v.get("skipped").is_none(), "{v}");
    assert!(keep.contains("\"Undisturbed\""), "{keep}");

    let (o, standard) = run(&["--json", "--on-code-case", "standard"], "standard.ags");
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert!(
        v["applied"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["kind"] == "recode_abbreviation"),
        "{v}"
    );
    assert_eq!(v["skipped"][0]["heading"], "SAMP_TYPE", "{v}");
    assert_eq!(v["skipped"][0]["codes"][0], "u", "{v}");
    assert!(!standard.contains("\"Undisturbed\""), "{standard}");
    assert!(standard.contains("\"u\",\"S1\""), "{standard}");

    let (o, _) = run(&["--on-code-case", "standard"], "human.ags");
    assert!(
        stdout(&o).contains("left \"u\" under SAMP_TYPE as written"),
        "{}",
        stdout(&o)
    );

    let recode = dir.join("recode.json");
    std::fs::write(&recode, r#"{"TRIG_COND": {"Undisturbed": "UNDISTURBED"}}"#).unwrap();
    let (_, named) = run(&["--recode", recode.to_str().unwrap()], "recode.ags");
    assert!(!named.contains("\"Undisturbed\""), "{named}");
    assert!(named.contains("\"u\",\"S1\""), "{named}");

    // Usage errors are lat's exit 5, as on merge.
    let (o, _) = run(&["--on-code-case", "first"], "bad.ags");
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    std::fs::write(&recode, r#"{"SAMP_REF": {"1": "2"}}"#).unwrap();
    let (o, _) = run(&["--recode", recode.to_str().unwrap()], "bad.ags");
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("SAMP_REF"), "{}", stderr(&o));
}

#[test]
fn fix_skips_a_code_rewrite_that_leaves_one_number_key_written_two_ways() {
    // #1332: two SAMP rows differ only in `u`/`U` and `1.5`/`1.50` under 2DP.
    // Settling the case, with the Rule 8 reformat beside it, would write two
    // rows with one KEY; `fix` leaves the set as written and says so.
    let dir = scratch();
    let src = dir.join("case-number.ags");
    std::fs::write(
        &src,
        "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
         \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\"GROUP\",\"ABBR\"\r\n\
         \"HEADING\",\"ABBR_HDNG\",\"ABBR_CODE\",\"ABBR_DESC\"\r\n\
         \"UNIT\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\"\r\n\
         \"DATA\",\"SAMP_TYPE\",\"U\",\"d\"\r\n\"DATA\",\"SAMP_TYPE\",\"u\",\"d\"\r\n\r\n\
         \"GROUP\",\"SAMP\"\r\n\
         \"HEADING\",\"LOCA_ID\",\"SAMP_TOP\",\"SAMP_REF\",\"SAMP_TYPE\",\"SAMP_ID\"\r\n\
         \"UNIT\",\"\",\"m\",\"\",\"\",\"\"\r\n\"TYPE\",\"ID\",\"2DP\",\"X\",\"PA\",\"ID\"\r\n\
         \"DATA\",\"BH1\",\"1.5\",\"1\",\"u\",\"S1\"\r\n\
         \"DATA\",\"BH1\",\"1.50\",\"1\",\"U\",\"S1\"\r\n",
    )
    .unwrap();
    let out = dir.join("case-number-fixed.ags");
    let o = lat([
        "fix",
        src.to_str().unwrap(),
        "--fix-out",
        out.to_str().unwrap(),
        "--json",
        "--on-code-case",
        "standard",
    ]);
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["skipped"][0]["heading"], "SAMP_TYPE", "{v}");
    assert_eq!(v["skipped"][0]["group"], "SAMP", "{v}");
    let fixed = std::fs::read_to_string(&out).unwrap();
    assert!(fixed.contains("\"1\",\"u\",\"S1\""), "{fixed}");
}

#[test]
fn fix_on_date_mismatch_picks_which_side_of_a_date_column_moves() {
    // #1241: two day-first dates under an ISO UNIT. By default the values are
    // rewritten; `unit` (with --risky) rewrites the UNIT and lists it instead.
    let dir = scratch();
    let src = dir.join("dates.ags");
    let text = "\"GROUP\",\"PROJ\"\r\n\"HEADING\",\"PROJ_ID\"\r\n\"UNIT\",\"\"\r\n\
         \"TYPE\",\"ID\"\r\n\"DATA\",\"P1\"\r\n\r\n\"GROUP\",\"LOCA\"\r\n\
         \"HEADING\",\"LOCA_ID\",\"LOCA_STAR\"\r\n\"UNIT\",\"\",\"yyyy-mm-dd\"\r\n\
         \"TYPE\",\"ID\",\"DT\"\r\n\"DATA\",\"ZH001\",\"18/02/2009\"\r\n\
         \"DATA\",\"ZH002\",\"25/12/2010\"\r\n\r\n\"GROUP\",\"UNIT\"\r\n\
         \"HEADING\",\"UNIT_UNIT\",\"UNIT_DESC\"\r\n\"UNIT\",\"\",\"\"\r\n\
         \"TYPE\",\"X\",\"X\"\r\n\"DATA\",\"yyyy-mm-dd\",\"d\"\r\n";
    std::fs::write(&src, text).unwrap();
    let run = |extra: &[&str], name: &str| {
        let out = dir.join(name);
        let mut args = vec![
            "fix",
            src.to_str().unwrap(),
            "--fix-out",
            out.to_str().unwrap(),
        ];
        args.extend(extra);
        let o = lat(&args);
        let written = std::fs::read_to_string(&out).unwrap_or_default();
        (o, written)
    };
    let kinds = |o: &std::process::Output| -> Vec<String> {
        let v: Value = serde_json::from_str(&stdout(o)).unwrap();
        v["applied"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["kind"].as_str().unwrap().to_string())
            .collect()
    };

    let (o, values) = run(&["--json"], "values.ags");
    assert_eq!(kinds(&o), ["canonicalize_datetime"]);
    assert_eq!(
        values,
        text.replace("18/02/2009", "2009-02-18")
            .replace("25/12/2010", "2010-12-25")
    );

    let (o, unit) = run(
        &["--json", "--risky", "--on-date-mismatch", "unit"],
        "unit.ags",
    );
    assert_eq!(kinds(&o), ["rewrite_datetime_unit"]);
    assert_eq!(
        unit,
        text.replace(
            "\"UNIT\",\"\",\"yyyy-mm-dd\"",
            "\"UNIT\",\"\",\"dd/mm/yyyy\""
        ) + "\"DATA\",\"dd/mm/yyyy\",\"Day month year\"\r\n"
    );

    // Usage errors are lat's exit 5: the unit side without --risky, which
    // could do nothing, and a side clap does not know. Neither writes a file.
    let (o, written) = run(&["--on-date-mismatch", "unit"], "refused.ags");
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("risky"), "{}", stderr(&o));
    assert_eq!(written, "");
    let (o, _) = run(&["--on-date-mismatch", "flip"], "bad.ags");
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("--on-date-mismatch"), "{}", stderr(&o));
}

#[test]
fn fix_risky_reads_a_month_first_column_and_plain_fix_leaves_it() {
    // #1342: every second number is above 12, so no value can be day-first.
    // The file the content gate runs every launcher on.
    let src = case_input("month_first_dates.ags");
    let text = std::fs::read_to_string(&src).unwrap();
    let dir = scratch();
    let run = |extra: &[&str], name: &str| {
        let out = dir.join(name);
        let mut args = vec![
            "fix",
            src.to_str().unwrap(),
            "--fix-out",
            out.to_str().unwrap(),
            "--json",
        ];
        args.extend(extra);
        let o = lat(&args);
        let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
        (v, std::fs::read_to_string(&out).unwrap_or_default())
    };

    let (v, plain) = run(&[], "plain.ags");
    assert_eq!(v["applied"], serde_json::json!([]), "{v}");
    assert_eq!(plain, text);

    let (v, risky) = run(&["--risky"], "risky.ags");
    assert_eq!(v["applied"][0]["kind"], "canonicalize_datetime", "{v}");
    assert_eq!(
        v["applied"][0]["label"],
        "Rewrite the 2 dates in LOCA.LOCA_STAR from mm/dd/yyyy to yyyy-mm-dd, reading each \
         month-first (Rule 8)",
        "{v}"
    );
    assert_eq!(
        risky,
        text.replace("02/18/2009", "2009-02-18")
            .replace("03/25/2009", "2009-03-25")
    );
}

#[test]
fn merge_dict_rows_prune_drops_the_restating_rows() {
    // Both deliveries restate a standard heading in DICT and declare one the
    // merged file never carries — the #1011 shape. `keep` (the default) writes
    // the union as given; `prune` leaves no row, so no DICT at all.
    let (dir, base, rev) = write_merge_pair();
    let dict = "\r\n\"GROUP\",\"DICT\"\r\n\
                \"HEADING\",\"DICT_TYPE\",\"DICT_GRP\",\"DICT_HDNG\",\"DICT_STAT\"\r\n\
                \"UNIT\",\"\",\"\",\"\",\"\"\r\n\"TYPE\",\"X\",\"X\",\"X\",\"X\"\r\n\
                \"DATA\",\"HEADING\",\"PROJ\",\"PROJ_NAME\",\"OTHER\"\r\n\
                \"DATA\",\"HEADING\",\"PROJ\",\"PROJ_GONE\",\"OTHER\"\r\n";
    for p in [&base, &rev] {
        let mut s = std::fs::read_to_string(p).unwrap();
        s.push_str(dict);
        std::fs::write(p, s).unwrap();
    }
    let run = |mode: Option<&str>, name: &str| {
        let out = dir.join(name);
        let mut args = vec![
            "merge".to_string(),
            base.to_str().unwrap().to_string(),
            rev.to_str().unwrap().to_string(),
            "--out".to_string(),
            out.to_str().unwrap().to_string(),
        ];
        if let Some(m) = mode {
            args.extend(["--dict-rows".to_string(), m.to_string()]);
        }
        let o = lat(args);
        assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
        std::fs::read_to_string(out).unwrap()
    };
    let default = run(None, "default.ags");
    assert!(default.contains("\"GROUP\",\"DICT\""), "{default}");
    assert_eq!(run(Some("keep"), "keep.ags"), default);
    let pruned = run(Some("prune"), "prune.ags");
    assert!(!pruned.contains("\"GROUP\",\"DICT\""), "{pruned}");

    let o = lat([
        "merge",
        base.to_str().unwrap(),
        rev.to_str().unwrap(),
        "--out",
        dir.join("bogus.ags").to_str().unwrap(),
        "--dict-rows",
        "trim",
    ]);
    // A bad flag value is a usage error (lat's exit 5), named by clap.
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("--dict-rows"), "{}", stderr(&o));
}

#[test]
fn merge_missing_file_exits_3() {
    let (dir, base, _rev) = write_merge_pair();
    let out = dir.join("merged.ags");
    let o = lat([
        "merge",
        base.to_str().unwrap(),
        "/no/such/file_xyz.ags",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(3), "stderr: {}", stderr(&o));
}

#[test]
fn merge_unparseable_file_exits_4() {
    let (dir, base, _rev) = write_merge_pair();
    let garbage = dir.join("garbage.ags");
    std::fs::write(&garbage, "not ags4 at all\r\n").unwrap();
    let out = dir.join("merged.ags");
    let o = lat([
        "merge",
        base.to_str().unwrap(),
        garbage.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
}

#[test]
fn merge_synthesises_a_tran_stamp_when_a_complete_stamp_is_given() {
    // With all five --tran-* flags, merge writes a fresh merge-TRAN — so the "not
    // stamped" fallback warning disappears and the date + a "Merged from N
    // deliveries" note land in the file's TRAN row. Pins the synthesis arm and the
    // `tran` MergeOpts field the sweep found unasserted.
    //
    // Was issue+date only. That is now a usage error rather than a stamp with
    // three blank REQUIRED cells — see
    // cli_merge::merge_rejects_a_partial_tran_stamp_naming_the_missing_flags.
    let (dir, base, rev) = write_merge_pair();
    let out = dir.join("stamped.ags");
    let o = lat([
        "merge",
        "--json",
        base.to_str().unwrap(),
        rev.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--tran-issue",
        "7",
        "--tran-date",
        "2026-07-27",
        "--tran-producer",
        "Merger",
        "--tran-recipient",
        "Client",
        "--tran-status",
        "Merged",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let v: Value = serde_json::from_str(&stdout(&o)).expect("merge --json");
    // a supplied stamp silences the fallback warning...
    let warns = v["warnings"].as_array().expect("warnings");
    assert!(
        !warns
            .iter()
            .any(|entry| entry["kind"] == "tran_not_stamped"),
        "a supplied stamp must silence the fallback warning: {v}"
    );
    // ...and lands in the merged file's TRAN row.
    let stamped = std::fs::read_to_string(&out).unwrap();
    assert!(
        stamped.contains("2026-07-27"),
        "TRAN date not stamped: {stamped}"
    );
    assert!(
        stamped.contains("Merged from 2 deliveries"),
        "merge TRAN_REM missing: {stamped}"
    );
    // #995: the record-link characters Rule 16 needs to split `B+D`.
    assert!(
        stamped.contains("\"TRAN_DLIM\",\"TRAN_RCON\""),
        "merge TRAN lacks TRAN_DLIM/TRAN_RCON: {stamped}"
    );
}

// --- transport (pack / unpack / lock / unlock) ------------------------------

fn pw_file(dir: &Path, name: &str, pw: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, pw).unwrap();
    p
}

#[test]
fn pack_then_unpack_round_trips() {
    // The zstd envelope is lossless: unpack(pack(x)) == x, byte for byte.
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let packed = dir.join("c.lat.zst");
    let out = dir.join("c.ags");
    let p = lat(["pack", src.to_str().unwrap(), packed.to_str().unwrap()]);
    assert_eq!(p.status.code(), Some(0), "stderr: {}", stderr(&p));
    assert!(stderr(&p).contains("packed"), "{}", stderr(&p));
    let u = lat(["unpack", packed.to_str().unwrap(), out.to_str().unwrap()]);
    assert_eq!(u.status.code(), Some(0), "stderr: {}", stderr(&u));
    assert_eq!(
        std::fs::read(&src).unwrap(),
        std::fs::read(&out).unwrap(),
        "pack → unpack changed the bytes"
    );
}

#[test]
fn pack_and_lock_refuse_a_level_zstd_does_not_have() {
    // zstd clamps a level outside its range, so `--level 999` used to exit 0 at
    // a level nobody asked for. It is an invalid value like any other: exit 5,
    // and nothing is written.
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let pw = pw_file(&dir, "pw.txt", "hunter2");
    for level in ["23", "999", "-131073"] {
        let flag = format!("--level={level}");
        let packed = dir.join(format!("pack-{level}.zst"));
        let p = lat([
            "pack",
            src.to_str().unwrap(),
            packed.to_str().unwrap(),
            flag.as_str(),
        ]);
        assert_eq!(p.status.code(), Some(5), "pack {flag}: {}", stderr(&p));
        assert!(stderr(&p).contains("--level"), "{}", stderr(&p));
        assert!(!packed.exists(), "pack {flag} wrote a file");

        let locked = dir.join(format!("lock-{level}.age"));
        let l = lat([
            "lock",
            src.to_str().unwrap(),
            locked.to_str().unwrap(),
            "--password-file",
            pw.to_str().unwrap(),
            "--log-n",
            "2",
            flag.as_str(),
        ]);
        assert_eq!(l.status.code(), Some(5), "lock {flag}: {}", stderr(&l));
        assert!(!locked.exists(), "lock {flag} wrote a file");
    }
    // Everything zstd accepts is accepted: both ends of its range, 0 (its own
    // default) and a negative (fast) level.
    for level in ["22", "0", "-1", "-131072"] {
        let flag = format!("--level={level}");
        let packed = dir.join(format!("ok-{level}.zst"));
        let out = dir.join(format!("ok-{level}.ags"));
        let p = lat([
            "pack",
            src.to_str().unwrap(),
            packed.to_str().unwrap(),
            flag.as_str(),
        ]);
        assert_eq!(p.status.code(), Some(0), "{flag}: {}", stderr(&p));
        let u = lat(["unpack", packed.to_str().unwrap(), out.to_str().unwrap()]);
        assert_eq!(u.status.code(), Some(0), "{flag}: {}", stderr(&u));
        assert_eq!(std::fs::read(&src).unwrap(), std::fs::read(&out).unwrap());
    }
}

#[test]
fn lock_refuses_a_log_n_scrypt_cannot_use_as_an_invalid_value() {
    // 0 and 21 to 255 fit the byte `--log-n` is held in, so they parsed and the
    // library refused them as a schema error (exit 6), while 256 was an invalid
    // value (exit 5): one bad flag, two exit codes. Every value outside the
    // usable range is an invalid value now, and nothing is written.
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let pw = pw_file(&dir, "pw.txt", "hunter2");
    for log_n in ["0", "21", "255", "256", "-1", "abc"] {
        let flag = format!("--log-n={log_n}");
        let locked = dir.join(format!("bad-{log_n}.age"));
        let l = lat([
            "lock",
            src.to_str().unwrap(),
            locked.to_str().unwrap(),
            "--password-file",
            pw.to_str().unwrap(),
            flag.as_str(),
        ]);
        assert_eq!(l.status.code(), Some(5), "lock {flag}: {}", stderr(&l));
        assert!(stderr(&l).contains("--log-n"), "{}", stderr(&l));
        assert!(!locked.exists(), "lock {flag} wrote a file");
    }
    // The bottom of the range is a work factor. (So is the top, at a cost in
    // memory no test should pay.)
    let locked = dir.join("ok-1.age");
    let l = lat([
        "lock",
        src.to_str().unwrap(),
        locked.to_str().unwrap(),
        "--password-file",
        pw.to_str().unwrap(),
        "--log-n=1",
    ]);
    assert_eq!(l.status.code(), Some(0), "stderr: {}", stderr(&l));
}

#[test]
fn a_missing_password_file_exits_3_with_the_os_reason() {
    // The wheel and Node are held to this line by the launcher content gate (#1426).
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let pw = dir.join("no-such.pw");
    let out = dir.join("o.out");
    for verb in ["lock", "unlock"] {
        let o = lat([
            verb,
            src.to_str().unwrap(),
            out.to_str().unwrap(),
            "--password-file",
            pw.to_str().unwrap(),
        ]);
        assert_eq!(o.status.code(), Some(3), "{verb}: {}", stderr(&o));
        assert_eq!(
            stderr(&o),
            format!(
                "error: --password-file {}: No such file or directory (os error 2)\n",
                pw.display()
            )
        );
    }
}

#[test]
fn lock_then_unlock_round_trips_with_a_passphrase() {
    // The age passphrase envelope: unlock(lock(x, pw), pw) == x. --log-n 2 keeps
    // the scrypt KDF fast for the test (18 is the shipped default).
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let pw = pw_file(&dir, "pw.txt", "hunter2");
    let locked = dir.join("c.lat.age");
    let out = dir.join("c.ags");
    let l = lat([
        "lock",
        src.to_str().unwrap(),
        locked.to_str().unwrap(),
        "--password-file",
        pw.to_str().unwrap(),
        "--log-n",
        "2",
    ]);
    assert_eq!(l.status.code(), Some(0), "stderr: {}", stderr(&l));
    let u = lat([
        "unlock",
        locked.to_str().unwrap(),
        out.to_str().unwrap(),
        "--password-file",
        pw.to_str().unwrap(),
    ]);
    assert_eq!(u.status.code(), Some(0), "stderr: {}", stderr(&u));
    assert_eq!(
        std::fs::read(&src).unwrap(),
        std::fs::read(&out).unwrap(),
        "lock → unlock changed the bytes"
    );
    // the locked file is genuinely encrypted, not the plaintext copied through
    assert_ne!(
        std::fs::read(&locked).unwrap(),
        std::fs::read(&src).unwrap()
    );
}

#[test]
fn unlock_with_the_wrong_passphrase_exits_6() {
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let right = pw_file(&dir, "right.txt", "correct-horse");
    let wrong = pw_file(&dir, "wrong.txt", "battery-staple");
    let locked = dir.join("c.lat.age");
    let out = dir.join("c.ags");
    let l = lat([
        "lock",
        src.to_str().unwrap(),
        locked.to_str().unwrap(),
        "--password-file",
        right.to_str().unwrap(),
        "--log-n",
        "2",
    ]);
    assert_eq!(l.status.code(), Some(0), "stderr: {}", stderr(&l));
    let u = lat([
        "unlock",
        locked.to_str().unwrap(),
        out.to_str().unwrap(),
        "--password-file",
        wrong.to_str().unwrap(),
    ]);
    assert_eq!(u.status.code(), Some(6), "stderr: {}", stderr(&u));
    assert!(stderr(&u).contains("decrypt"), "{}", stderr(&u));
}

#[test]
fn pack_missing_input_exits_3() {
    let dir = scratch();
    let out = dir.join("x.zst");
    let p = lat(["pack", "/no/such/file_xyz.ags", out.to_str().unwrap()]);
    assert_eq!(p.status.code(), Some(3), "stderr: {}", stderr(&p));
    assert!(stderr(&p).contains("not found"), "{}", stderr(&p));
}

#[test]
fn unpack_a_non_envelope_exits_6() {
    // A plain .ags is not a zstd frame → a schema/transport error, not a crash.
    let dir = scratch();
    let out = dir.join("x.ags");
    let u = lat([
        "unpack",
        fixture("clean_minimal.ags").to_str().unwrap(),
        out.to_str().unwrap(),
    ]);
    assert_eq!(u.status.code(), Some(6), "stderr: {}", stderr(&u));
}

#[test]
fn lock_reads_the_passphrase_from_the_env_var() {
    // With no --password-file, the passphrase comes from $LAT_TRANSPORT_PASSWORD.
    // Set per-child via Command::env (NOT env::set_var), so there is no cross-test
    // race. Round-trips through unlock reading the same env var.
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let locked = dir.join("c.lat.age");
    let out = dir.join("c.ags");
    let lock = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args([
            "lock",
            src.to_str().unwrap(),
            locked.to_str().unwrap(),
            "--log-n",
            "2",
        ])
        .env("LAT_TRANSPORT_PASSWORD", "hunter2")
        .output()
        .expect("spawn lat");
    assert_eq!(lock.status.code(), Some(0), "stderr: {}", stderr(&lock));
    let unlock = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(["unlock", locked.to_str().unwrap(), out.to_str().unwrap()])
        .env("LAT_TRANSPORT_PASSWORD", "hunter2")
        .output()
        .expect("spawn lat");
    assert_eq!(unlock.status.code(), Some(0), "stderr: {}", stderr(&unlock));
    assert_eq!(
        std::fs::read(&src).unwrap(),
        std::fs::read(&out).unwrap(),
        "env-passphrase round-trip differs"
    );
}

// --- certify / cert (the .ags.idx certificate) ------------------------------

#[test]
fn certify_a_clean_file_writes_a_valid_cert() {
    let dir = scratch();
    let src = dir.join("c.ags");
    std::fs::copy(fixture("clean_minimal.ags"), &src).unwrap();
    let o = lat(["certify", src.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(
        stdout(&o).contains("certificate written to"),
        "{}",
        stdout(&o)
    );
    // the sidecar is real: format 2, the file's true size, the laterite validator
    let cert = dir.join("c.ags.idx");
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(&cert).unwrap()).expect("cert is JSON");
    assert_eq!(v["version"], 2);
    assert_eq!(v["file"]["size"], 726);
    assert_eq!(v["validation"]["validator"], "laterite_ags4");
}

#[test]
fn certify_a_file_with_errors_is_not_certifiable() {
    let dir = scratch();
    let src = dir.join("dirty.ags");
    std::fs::copy(fixture("rule5_unquoted.ags"), &src).unwrap();
    let o = lat(["certify", src.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(1), "stderr: {}", stderr(&o));
    let err = stderr(&o);
    assert!(
        err.contains("cannot certify") && err.contains("error-severity"),
        "{err}"
    );
    assert!(
        err.contains("lat validate"),
        "no pointer to validate: {err}"
    );
    // no certificate is minted for an uncertifiable file
    assert!(
        !dir.join("dirty.ags.idx").exists(),
        "a cert was written despite errors"
    );
}

#[test]
fn certify_missing_file_exits_3() {
    let o = lat(["certify", "/no/such/file_xyz.ags"]);
    assert_eq!(o.status.code(), Some(3), "stderr: {}", stderr(&o));
}

#[test]
fn validate_index_with_a_fresh_cert_skips_the_engine() {
    let dir = scratch();
    let src = dir.join("c.ags");
    std::fs::copy(fixture("clean_minimal.ags"), &src).unwrap();
    let cert = dir.join("c.ags.idx");
    assert_eq!(
        lat(["certify", src.to_str().unwrap()]).status.code(),
        Some(0)
    );

    let o = lat([
        "validate",
        "--index",
        cert.to_str().unwrap(),
        src.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    // the engine was skipped on the certificate's authority, and the run says so
    assert!(
        stderr(&o).contains("certified clean by") && stderr(&o).contains("rule engine skipped"),
        "no skip note: {}",
        stderr(&o)
    );
    assert!(stdout(&o).contains("clean (0 findings)"), "{}", stdout(&o));
}

#[test]
fn validate_index_with_a_stale_cert_revalidates() {
    let dir = scratch();
    let src = dir.join("c.ags");
    std::fs::copy(fixture("clean_minimal.ags"), &src).unwrap();
    let cert = dir.join("c.ags.idx");
    assert_eq!(
        lat(["certify", src.to_str().unwrap()]).status.code(),
        Some(0)
    );

    // change the file after minting: the cert is now stale and must NOT be trusted
    let mut bytes = std::fs::read(&src).unwrap();
    bytes.extend_from_slice(b"\r\n\"GROUP\",\"XXXX\"\r\n");
    std::fs::write(&src, &bytes).unwrap();

    let o = lat([
        "validate",
        "--index",
        cert.to_str().unwrap(),
        src.to_str().unwrap(),
    ]);
    // the engine runs for real (the junk group trips findings) — the cert was
    // refused with the "stale" reason, not silently honoured
    assert_eq!(o.status.code(), Some(1), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).contains("stale") && stderr(&o).contains("not used"),
        "no stale note: {}",
        stderr(&o)
    );
    assert!(
        !stdout(&o).contains("clean (0 findings)"),
        "a stale cert was trusted: {}",
        stdout(&o)
    );
}

#[test]
fn validate_index_with_a_missing_cert_says_so_without_the_os_text() {
    // The wheel's `lat` and the Node `lat` print this note too. The OS error text
    // is the one part no two runtimes spell alike, so a missing certificate is
    // named in words all three share.
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let missing = dir.join("no-such.ags.idx");
    let o = lat([
        "validate",
        src.to_str().unwrap(),
        "--index",
        missing.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let note = format!(
        "note: --index not used (cannot read certificate {}: not found); running the full check",
        missing.display()
    );
    assert!(stderr(&o).contains(&note), "{}", stderr(&o));
}

#[test]
fn a_refused_flag_value_reads_as_the_other_two_launchers_print_it() {
    // The wheel's `lat` and the Node `lat` print these lines from their own
    // parsers, and their tests pin the same text. This one holds the reference:
    // if clap rewords a line, it fails here rather than leaving the three apart.
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let out = dir.join("never.zst");
    let tip = "\n\nFor more information, try '--help'.\n";
    for (args, first) in [
        (
            vec!["pack", "--level=abc"],
            "error: invalid value 'abc' for '--level <LEVEL>': invalid digit found in string",
        ),
        (
            vec!["pack", "--level=999"],
            "error: invalid value '999' for '--level <LEVEL>': 999 is not in -131072..=22",
        ),
        (
            vec!["pack", "--level="],
            "error: invalid value '' for '--level <LEVEL>': cannot parse integer from empty string",
        ),
        (
            vec!["lock", "--log-n=0"],
            "error: invalid value '0' for '--log-n <N>': 0 is not in 1..=20",
        ),
        (
            vec!["pack", "--level"],
            "error: a value is required for '--level <LEVEL>' but none was supplied",
        ),
        // A negative number after a space is the flag's value, not another
        // flag: the other two launchers read it so, and clap must be told to.
        (
            vec!["lock", "--log-n", "-1"],
            "error: invalid value '-1' for '--log-n <N>': -1 is not in 1..=20",
        ),
    ] {
        let o = lat([args[0], src.to_str().unwrap(), out.to_str().unwrap()]
            .into_iter()
            .chain(args[1..].iter().copied()));
        assert_eq!(o.status.code(), Some(5), "{args:?}: {}", stderr(&o));
        assert_eq!(stderr(&o), format!("{first}{tip}"), "{args:?}");
    }
    let o = lat([
        "validate",
        src.to_str().unwrap(),
        "--max-findings-per-rule",
        "-1",
    ]);
    assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));
    assert_eq!(
        stderr(&o),
        format!(
            "error: invalid value '-1' for '--max-findings-per-rule <N>': \
             invalid digit found in string{tip}"
        )
    );
    // A flag with a closed set lists it under the same first line.
    let o = lat(["fix", src.to_str().unwrap(), "--on-code-case"]);
    assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));
    assert_eq!(
        stderr(&o),
        format!(
            "error: a value is required for '--on-code-case <MODE>' but none was supplied\n  \
             [possible values: keep, standard]{tip}"
        )
    );
}

#[test]
fn a_mode_outside_its_set_and_an_empty_value_read_as_the_other_two_print_them() {
    // The same reference, for the refusals the wheel's `lat` and the Node `lat`
    // took up next: a value outside a closed set, clap's suggestion for a near
    // miss, and the empty value clap counts as none supplied. Empty text is a
    // value to clap, so `--dict-version=` runs.
    let dir = scratch();
    let src = fixture("clean_minimal.ags");
    let out = dir.join("never.ags");
    let tip = "\n\nFor more information, try '--help'.\n";
    let merge = |flag: &str| {
        lat([
            "merge",
            src.to_str().unwrap(),
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            flag,
        ])
    };
    for (flag, text) in [
        (
            "--on-type-clash=bogus",
            "error: invalid value 'bogus' for '--on-type-clash <MODE>'\n  \
             [possible values: error, promote, coerce, widen, round]",
        ),
        (
            "--on-type-clash=erro",
            "error: invalid value 'erro' for '--on-type-clash <MODE>'\n  \
             [possible values: error, promote, coerce, widen, round]\n\n  \
             tip: a similar value exists: 'error'",
        ),
        (
            "--row-order=",
            "error: a value is required for '--row-order <ORDER>' but none was supplied\n  \
             [possible values: input, key]",
        ),
        (
            "--recode=",
            "error: a value is required for '--recode <PATH>' but none was supplied",
        ),
    ] {
        let o = merge(flag);
        assert_eq!(o.status.code(), Some(5), "{flag}: {}", stderr(&o));
        assert_eq!(stderr(&o), format!("{text}{tip}"), "{flag}");
        assert!(!out.exists(), "{flag}: nothing is written");
    }
    let o = lat(["validate", src.to_str().unwrap(), "--index="]);
    assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));
    assert_eq!(
        stderr(&o),
        format!("error: a value is required for '--index <PATH>' but none was supplied{tip}")
    );
    let o = lat(["validate", src.to_str().unwrap(), "--dict-version="]);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let o = lat(["validate", src.to_str().unwrap(), "--dict-version=bogus"]);
    assert_eq!(o.status.code(), Some(5), "{}", stderr(&o));
    assert!(
        stderr(&o).starts_with("error: --dict-version: unknown edition \"bogus\"; expected auto|"),
        "{}",
        stderr(&o)
    );
}

// --- dict / encoding (shared flag folding: commands/common.rs) ---------------

/// The `--dict` overlay changes the verdict, and a forced base (`--dict-version`)
/// is a legitimate companion to it — not the `--dict-replace` conflict.
///
/// Bare, the bespoke `XTRA` group (hung off `SAMP`) is unknown and flagged across
/// the delivery. With the overlay forced onto its own detected base (4.2), `XTRA`
/// is first-class and those findings vanish — while the delivery's unrelated
/// findings (a missing TRAN key) keep the exit at 1. The forced-base run must NOT
/// trip the `--dict-replace`/`--dict-version` conflict guard, which would exit 5:
/// the guard is `dict_replace && dict_version.is_some()`, so `--dict-version`
/// alone alongside `--dict` is allowed.
#[test]
fn dict_overlay_makes_a_bespoke_group_known_without_tripping_the_conflict_guard() {
    let delivery = fixture("custom_dict/delivery_with_xtra.ags");
    let dict = fixture("custom_dict/xtra.dict.json");

    // bare: XTRA is an unknown group, flagged across the delivery
    let bare = lat(["validate", delivery.to_str().unwrap(), "--json"]);
    assert_eq!(bare.status.code(), Some(1), "stderr: {}", stderr(&bare));
    assert!(
        stdout(&bare).contains("XTRA"),
        "the bundled dictionary should flag the unknown XTRA group: {}",
        stdout(&bare)
    );

    // overlay + forced base: no conflict (exit stays 1, not 5), XTRA now known
    let over = lat([
        "validate",
        "--dict",
        dict.to_str().unwrap(),
        "--dict-version",
        "4.2",
        delivery.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(
        over.status.code(),
        Some(1),
        "a forced base must validate, not trip the conflict guard: {}",
        stderr(&over)
    );
    assert!(
        !stderr(&over).contains("cannot be combined"),
        "--dict-version alongside --dict is not the --dict-replace conflict: {}",
        stderr(&over)
    );
    assert!(
        !stdout(&over).contains("XTRA"),
        "the overlay should make XTRA a recognised group: {}",
        stdout(&over)
    );
}

/// `--dict-replace` with no `--dict` has nothing to replace the edition with,
/// so every verb that takes it refuses it, exit 5, rather than run against the
/// bundled edition as if the flag were not there (#1416).
#[test]
fn dict_replace_without_dict_is_refused_on_every_verb() {
    let delivery = fixture("custom_dict/delivery_with_xtra.ags");
    let d = delivery.to_str().unwrap();
    // Refused before anything is written, so the path is never created.
    let out = std::env::temp_dir().join("laterite-dict-replace-refused.ags");
    let out = out.to_str().unwrap();
    for argv in [
        vec!["validate", "--dict-replace", d],
        vec!["fix", "--dict-replace", d],
        vec!["certify", "--dict-replace", d],
        vec!["diff", "--dict-replace", d, d],
        vec!["merge", "--dict-replace", "--out", out, d, d],
    ] {
        let o = lat(&argv);
        assert_eq!(o.status.code(), Some(5), "{argv:?}: {}", stderr(&o));
        assert_eq!(
            stderr(&o),
            "error: --dict-replace needs --dict (a full replacement needs a dictionary to \
             replace the edition with)\n",
            "{argv:?}"
        );
    }
}

/// `fix --dict` judges the file against the dictionary, as `validate --dict`
/// does (#1306). The delivery writes its one XTRA row twice, and only the
/// custom dictionary gives XTRA a KEY, so only with it is the repeat a
/// duplicate to remove.
#[test]
fn fix_dict_changes_the_fixes_offered() {
    let delivery = fixture("custom_dict/delivery_with_xtra_twice.ags");
    let dict = fixture("custom_dict/xtra.dict.ags");
    let out = scratch().join("fixed.ags");
    let applied = |extra: &[&str]| -> Vec<(String, Value)> {
        let mut args = vec!["fix", delivery.to_str().unwrap()];
        args.extend_from_slice(extra);
        args.extend(["--json", "--fix-out", out.to_str().unwrap()]);
        let o = lat(&args);
        let report: Value = serde_json::from_str(&stdout(&o)).expect("fix --json");
        report["applied"]
            .as_array()
            .expect("applied")
            .iter()
            .map(|a| (a["kind"].as_str().unwrap().to_string(), a["line"].clone()))
            .collect()
    };
    assert_eq!(applied(&[]), vec![]);
    assert_eq!(
        applied(&["--dict", dict.to_str().unwrap()]),
        vec![("remove_duplicate_row".to_string(), Value::from(26))]
    );
}

/// `diff --dict` decides which rows are the same row (#1305). `XTRA` is a group
/// only the dictionary keys: bare, the revised test reads as one row removed and
/// one added; with the dictionary it is one changed row. Both runs must differ —
/// the flag was once parsed and then dropped, and a run that only exits 0 could
/// not tell.
#[test]
fn diff_dict_keys_a_user_defined_group() {
    let a = fixture("custom_dict/xtra_rev_a.ags");
    let b = fixture("custom_dict/xtra_rev_b.ags");
    let dict = fixture("custom_dict/xtra.dict.json");
    let xtra = |o: &Output| -> serde_json::Value {
        assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(o));
        let v: serde_json::Value = serde_json::from_str(&stdout(o)).unwrap();
        v["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["code"] == "XTRA")
            .cloned()
            .expect("XTRA changed")
    };

    let bare = xtra(&lat([
        "diff",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        "--json",
    ]));
    assert_eq!(
        (
            &bare["keyed"],
            &bare["added"],
            &bare["removed"],
            &bare["changed"]
        ),
        (&false.into(), &1.into(), &1.into(), &0.into())
    );

    let with = xtra(&lat([
        "diff",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        "--dict",
        dict.to_str().unwrap(),
        "--json",
    ]));
    assert_eq!(
        (
            &with["keyed"],
            &with["added"],
            &with["removed"],
            &with["changed"]
        ),
        (&true.into(), &0.into(), &0.into(), &1.into())
    );
}

/// `merge --dict` merges a group the dictionary keys on its KEY (#1305): the two
/// revisions of one `XTRA` test are one row, revised by the later file, where
/// bare they are two rows and no revision.
#[test]
fn merge_dict_keys_a_user_defined_group() {
    let a = fixture("custom_dict/xtra_rev_a.ags");
    let b = fixture("custom_dict/xtra_rev_b.ags");
    let dict = fixture("custom_dict/xtra.dict.json");
    let dir = scratch();
    let run = |out: &str, with_dict: bool| -> (serde_json::Value, String) {
        let out = dir.join(out);
        let mut args = vec![
            "merge".to_string(),
            a.to_str().unwrap().to_string(),
            b.to_str().unwrap().to_string(),
            "--out".to_string(),
            out.to_str().unwrap().to_string(),
            "--json".to_string(),
        ];
        if with_dict {
            args.extend(["--dict".to_string(), dict.to_str().unwrap().to_string()]);
        }
        let o = lat(&args);
        assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
        (
            serde_json::from_str(&stdout(&o)).unwrap(),
            std::fs::read_to_string(out).unwrap(),
        )
    };
    let xtra_rows = |text: &str| {
        text.split("\"GROUP\"")
            .find(|s| s.starts_with(",\"XTRA\""))
            .map_or(0, |s| s.matches("\"DATA\"").count())
    };
    let revised = |v: &serde_json::Value| {
        v["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["group"] == "XTRA")
    };

    let (bare, bare_text) = run("bare.ags", false);
    assert_eq!(xtra_rows(&bare_text), 2);
    assert!(!revised(&bare));

    let (with, with_text) = run("with.ags", true);
    assert_eq!(xtra_rows(&with_text), 1, "{with_text}");
    assert!(revised(&with), "{with}");
}

/// `--encoding` resolves a valid label and rejects an unknown one (exit 5). A
/// clean file read as utf-8 still validates clean; a bogus label is named and
/// refused. Guards `resolve_encoding` against returning a blanket `None`, which
/// would make even `utf-8` unrecognised and turn every `--encoding` into an exit 5.
#[test]
fn encoding_flag_accepts_a_valid_label_and_rejects_an_unknown_one() {
    let clean = fixture("clean_minimal.ags");

    let ok = lat(["validate", "--encoding", "utf-8", clean.to_str().unwrap()]);
    assert_eq!(ok.status.code(), Some(0), "stderr: {}", stderr(&ok));

    let bad = lat([
        "validate",
        "--encoding",
        "no-such-encoding",
        clean.to_str().unwrap(),
    ]);
    assert_eq!(bad.status.code(), Some(5), "stderr: {}", stderr(&bad));
    // The whole line: the wheel's and the Node `lat` print it too (#1296).
    assert_eq!(
        stderr(&bad),
        "error: --encoding \"no-such-encoding\" not recognised (common: utf-8 / cp1252 \
         / latin1 / iso-8859-1 / latin-9; any WHATWG encoding label is accepted)\n"
    );
}

/// clap's text for a flag given twice and for two flags it will not take
/// together. Nothing here words either, but the wheel's `lat` and the Node `lat`
/// print these lines by hand (#1296), so a clap that words them differently, or
/// a flag that becomes repeatable, has to show up where the reference is.
#[test]
fn a_repeated_flag_and_a_refused_pair_are_refused_in_claps_words() {
    let clean = fixture("clean_minimal.ags");
    let f = clean.to_str().unwrap();
    let tip = "\n\nFor more information, try '--help'.\n";
    for (args, first, usage) in [
        (
            vec!["validate", f, "--out", "a.json", "--out", "b.json"],
            "the argument '--out <PATH>' cannot be used multiple times",
            "lat validate [OPTIONS] <FILE>".to_string(),
        ),
        (
            vec!["read", f, "--csv", "--csv"],
            "the argument '--csv' cannot be used multiple times",
            "lat read [OPTIONS] <FILE> [GROUP]".to_string(),
        ),
        (
            vec!["merge", f, f, "--out", "m.ags", "--out=n.ags"],
            "the argument '--out <PATH>' cannot be used multiple times",
            "lat merge [OPTIONS] --out <PATH> <FILES> <FILES>...".to_string(),
        ),
        (
            vec!["validate", f, "--quiet", "--ndjson", "--json"],
            "the argument '--ndjson' cannot be used with '--json'",
            "lat validate --quiet --ndjson <FILE>".to_string(),
        ),
        (
            vec!["validate", f, "--warnings-as-errors", "--no-warnings"],
            "the argument '--warnings-as-errors' cannot be used with '--no-warnings'",
            "lat validate --warnings-as-errors <FILE>".to_string(),
        ),
        (
            vec!["read", f, "PROJ", "--csv", "--json"],
            "the argument '--csv' cannot be used with '--json'",
            "lat read --csv <FILE> <GROUP>".to_string(),
        ),
        (
            vec!["fix", f, "--fix-out", "o.ags", "--in-place", "--risky"],
            "the argument '--fix-out <PATH>' cannot be used with '--in-place'",
            "lat fix --fix-out <PATH> --risky <FILE>".to_string(),
        ),
        (
            vec!["excel", f, "o.dat", "--export", "--import"],
            "the argument '--export' cannot be used with '--import'",
            "lat excel --export <INPUT> <OUTPUT>".to_string(),
        ),
    ] {
        let o = lat(&args);
        assert_eq!(o.status.code(), Some(5), "{args:?}: {}", stderr(&o));
        assert!(stdout(&o).is_empty(), "{args:?}: {}", stdout(&o));
        assert_eq!(
            stderr(&o),
            format!("error: {first}\n\nUsage: {usage}{tip}"),
            "{args:?}"
        );
    }
    // `--quiet` ahead of a written verb is the root command's, so once there
    // and once after the verb is not a repeat.
    let o = lat(["--quiet", "validate", f, "--quiet"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
}

// --- excel (AGS4 <-> XLSX round-trip) ---------------------------------------

/// `lat excel` round-trips AGS4 → XLSX → AGS4, with `--no-format-numeric` toggling
/// the numeric re-formatting on import.
///
/// Direction is inferred from the output extension (`.xlsx` ⇒ export, `.ags` ⇒
/// import). On import, a DATA cell is re-formatted to its column's TYPE precision
/// by default: a 3DP column holding `523145.1` becomes the canonical `523145.100`.
/// `--no-format-numeric` leaves it raw. This pins the default-on wiring
/// (`!args.no_format_numeric`) — a flipped default would silently stop padding.
#[test]
fn excel_round_trip_reformats_numerics_by_default_and_no_format_numeric_opts_out() {
    let dir = scratch();
    let src = dir.join("in.ags");
    // a 3DP column carrying an under-precise value — its canonical form is 523145.100
    std::fs::write(
        &src,
        "\"GROUP\",\"LOCA\"\r\n\
         \"HEADING\",\"LOCA_ID\",\"LOCA_NATE\"\r\n\
         \"UNIT\",\"\",\"m\"\r\n\
         \"TYPE\",\"ID\",\"3DP\"\r\n\
         \"DATA\",\"BH01\",\"523145.1\"\r\n",
    )
    .unwrap();
    let xlsx = dir.join("mid.xlsx");

    // export (direction inferred from the .xlsx output)
    let exp = lat(["excel", src.to_str().unwrap(), xlsx.to_str().unwrap()]);
    assert_eq!(exp.status.code(), Some(0), "stderr: {}", stderr(&exp));
    assert!(xlsx.exists(), "no xlsx written");

    // import, default: the 3DP cell is padded to its column precision
    let fmt = dir.join("out_fmt.ags");
    let imp = lat(["excel", xlsx.to_str().unwrap(), fmt.to_str().unwrap()]);
    assert_eq!(imp.status.code(), Some(0), "stderr: {}", stderr(&imp));
    let fmt_body = std::fs::read_to_string(&fmt).unwrap();
    assert!(
        fmt_body.contains("523145.100"),
        "default import should re-format to the 3DP column precision: {fmt_body}"
    );

    // import with --no-format-numeric: the raw value is kept as-is
    let raw = dir.join("out_raw.ags");
    let imp2 = lat([
        "excel",
        "--no-format-numeric",
        xlsx.to_str().unwrap(),
        raw.to_str().unwrap(),
    ]);
    assert_eq!(imp2.status.code(), Some(0), "stderr: {}", stderr(&imp2));
    let raw_body = std::fs::read_to_string(&raw).unwrap();
    assert!(
        raw_body.contains("523145.1\"") && !raw_body.contains("523145.100"),
        "--no-format-numeric should keep the raw value, unpadded: {raw_body}"
    );
}

#[test]
fn excel_refuses_a_repeated_heading_and_the_flag_it_names_writes_the_workbook() {
    let file = repeated_heading_file();
    let xlsx = scratch().join("out.xlsx");
    let o = lat(["excel", file.to_str().unwrap(), xlsx.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(6), "stderr: {}", stderr(&o));
    assert_eq!(
        stderr(&o),
        "error: group 'LOCA' repeats the heading 'LOCA_ID' (AGS4 Rule 7), so it \
         cannot be written as a worksheet: two columns would share one name. `lat \
         fix --risky` renames the repeat, and --recover-duplicate-headings writes \
         the workbook with the repeat suffixed __2.\n"
    );
    assert!(!xlsx.exists(), "a refused export wrote a workbook");

    // The message named a flag `lat excel` did not take.
    let o = lat([
        "excel",
        file.to_str().unwrap(),
        xlsx.to_str().unwrap(),
        "--recover-duplicate-headings",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).contains("(3 sheet(s), 3 row(s))"),
        "{}",
        stderr(&o)
    );
    // Read back: both columns are there, the second under its suffixed name,
    // which is no AGS4 heading and so is named as the import drops it.
    let back = scratch().join("back.ags");
    let o = lat(["excel", xlsx.to_str().unwrap(), back.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("LOCA_ID__2"), "{}", stderr(&o));
    let body = std::fs::read_to_string(&back).unwrap();
    assert!(
        body.contains("\"HEADING\",\"LOCA_ID\",\"LOCA_FDEP\""),
        "{body}"
    );
    assert!(body.contains("\"DATA\",\"BH01\",\"1.00\""), "{body}");
}

#[test]
fn excel_names_its_own_flag_for_a_row_with_more_fields_and_takes_it() {
    // The codec's sentence named its Rust option, `ExcessFields::Truncate`,
    // and the verb had no flag to type instead (#1417).
    let xlsx = scratch().join("out.xlsx");
    let src = fixture("rule4_field_count.ags");
    let o = lat(["excel", src.to_str().unwrap(), xlsx.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(6), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o)
            .ends_with("Re-read with --truncate-excess-fields to discard them deliberately.\n"),
        "{}",
        stderr(&o)
    );
    assert!(!xlsx.exists(), "a refused export wrote a workbook");
    let o = lat([
        "excel",
        src.to_str().unwrap(),
        xlsx.to_str().unwrap(),
        "--truncate-excess-fields",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(xlsx.exists());
}

#[test]
fn excel_missing_input_exits_3_in_both_directions() {
    // A missing file is exit 3 on every verb. This one let the converter open
    // it and reported the failure as a schema error, exit 6.
    let dir = scratch();
    for (input, output) in [("missing.ags", "out.xlsx"), ("missing.xlsx", "out.ags")] {
        let (input, output) = (dir.join(input), dir.join(output));
        let o = lat(["excel", input.to_str().unwrap(), output.to_str().unwrap()]);
        assert_eq!(o.status.code(), Some(3), "stderr: {}", stderr(&o));
        assert_eq!(
            stderr(&o),
            format!("error: {}: not found\n", input.display())
        );
        assert!(!output.exists());
    }
}

// --- the flags #1310 added ----------------------------------------------------

/// The xcheck case inputs, which the content gate runs the three launchers on.
fn case_input(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../laterite-ags4-xcheck/cases/inputs")
        .join(name)
}

#[test]
fn read_encoding_reads_a_file_the_default_refuses() {
    let file = case_input("cp1252_cell.ags");
    let file = file.to_str().unwrap();
    // Not UTF-8, so the default read refuses it as not AGS4, exit 4, as `lat
    // validate` refuses it (#1374).
    let o = lat(["read", file, "PROJ", "--csv"]);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
    assert_eq!(stderr(&o), "error: input is not valid UTF-8\n");

    let o = lat(["read", file, "PROJ", "--csv", "--encoding", "cp1252"]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "PROJ_ID,PROJ_NAME\nP1,Café at 5°\n");

    // An unknown label is refused before the file is opened, in the words the
    // dictionary verbs use.
    let o = lat(["read", "no-such.ags", "--encoding", "cp1252x"]);
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).starts_with("error: --encoding \"cp1252x\" not recognised"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn excel_groups_writes_only_the_named_groups_in_their_order() {
    let dir = scratch();
    let xlsx = dir.join("out.xlsx");
    let src = case_input("diff_base.ags");
    let o = lat([
        "excel",
        src.to_str().unwrap(),
        xlsx.to_str().unwrap(),
        "--groups",
        "LOCA,NOPE,PROJ",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    // Two sheets, LOCA's two rows and PROJ's one; the group the file lacks is
    // named, not fatal.
    assert!(
        stderr(&o)
            .contains("(2 sheet(s), 3 row(s))\n  warning: skip NOPE: not in parsed AGS4 input"),
        "{}",
        stderr(&o)
    );
    // Read back: the sheets in the order asked for.
    let back = dir.join("back.ags");
    let o = lat(["excel", xlsx.to_str().unwrap(), back.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let body = std::fs::read_to_string(&back).unwrap();
    let (loca, proj) = (
        body.find("\"LOCA\"").unwrap(),
        body.find("\"PROJ\"").unwrap(),
    );
    assert!(loca < proj, "{body}");

    // A group that repeats a heading stops only an export that names it.
    let twice = repeated_heading_file();
    let o = lat([
        "excel",
        twice.to_str().unwrap(),
        xlsx.to_str().unwrap(),
        "--groups",
        "PROJ,SAMP",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let o = lat([
        "excel",
        twice.to_str().unwrap(),
        xlsx.to_str().unwrap(),
        "--groups",
        "SAMP,LOCA",
    ]);
    assert_eq!(o.status.code(), Some(6), "stderr: {}", stderr(&o));
    assert!(stderr(&o).starts_with("error: group 'LOCA' repeats the heading"));

    // An empty item is no group, refused as clap refuses a value not given.
    let o = lat([
        "excel",
        src.to_str().unwrap(),
        xlsx.to_str().unwrap(),
        "--groups",
        "LOCA,",
    ]);
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o)
            .starts_with("error: a value is required for '--groups <CODES>' but none was supplied")
    );
}

#[test]
fn excel_encoding_decodes_the_source_before_export() {
    let dir = scratch();
    let xlsx = dir.join("out.xlsx");
    let src = case_input("cp1252_cell.ags");
    let o = lat(["excel", src.to_str().unwrap(), xlsx.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
    let o = lat([
        "excel",
        src.to_str().unwrap(),
        xlsx.to_str().unwrap(),
        "--encoding",
        "cp1252",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let back = dir.join("back.ags");
    let o = lat(["excel", xlsx.to_str().unwrap(), back.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let body = std::fs::read_to_string(&back).unwrap();
    assert!(
        body.contains("Café at 5°") && body.contains("½ m below"),
        "{body}"
    );
}

#[test]
fn excel_refuses_the_export_flags_on_an_import() {
    // A workbook has no encoding and is imported whole: on an import either
    // flag would be dropped without a word.
    let dir = scratch();
    let xlsx = dir.join("out.xlsx");
    let src = case_input("diff_base.ags");
    let o = lat(["excel", src.to_str().unwrap(), xlsx.to_str().unwrap()]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    let back = dir.join("back.ags");
    // The recovery flag names headings a file is read under, so an import
    // dropped it as well (#1418).
    for (flag, value) in [
        ("--groups", Some("LOCA")),
        ("--encoding", Some("cp1252")),
        ("--recover-duplicate-headings", None),
        ("--truncate-excess-fields", None),
    ] {
        let mut argv = vec![
            "excel",
            xlsx.to_str().unwrap(),
            back.to_str().unwrap(),
            flag,
        ];
        argv.extend(value);
        let o = lat(&argv);
        assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
        assert_eq!(
            stderr(&o),
            format!(
                "error: {flag} applies only to an export (→ .xlsx), and this is an import (→ .ags)\n"
            )
        );
        assert!(!back.exists());
    }
}

#[test]
fn fix_only_and_exclude_choose_the_rules_fixed() {
    // One Rule 8 fix on offer, and findings of other rules no fix repairs.
    let dir = scratch();
    let src = dir.join("dirty.ags");
    std::fs::copy(fixture("rule8_dp_wrong_precision.ags"), &src).unwrap();
    let out = dir.join("out.ags");
    let applied = |extra: &[&str]| -> usize {
        let mut args = vec![
            "fix",
            src.to_str().unwrap(),
            "--fix-out",
            out.to_str().unwrap(),
            "--json",
        ];
        args.extend_from_slice(extra);
        let o = lat(&args);
        assert_eq!(o.status.code(), Some(1), "stderr: {}", stderr(&o));
        let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
        v["applied"].as_array().unwrap().len()
    };
    assert_eq!(applied(&[]), 1);
    assert_eq!(applied(&["--only", "8"]), 1);
    assert_eq!(applied(&["--only", "4,16"]), 0);
    assert_eq!(applied(&["--exclude", "8"]), 0);
    assert_eq!(applied(&["--exclude", "4"]), 1);

    // A label outside the fixable set is refused as clap refuses any value
    // outside a closed set, naming the item.
    let o = lat(["fix", src.to_str().unwrap(), "--only", "8,9"]);
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).starts_with(
            "error: invalid value '9' for '--only <RULES>'\n  [possible values: 1, 2a, 4, 5, 6, \
             7, 8, 10a, 11a, 11b, 16]\n"
        ),
        "{}",
        stderr(&o)
    );

    // A repair asked for while the selection leaves its rule out.
    let o = lat([
        "fix",
        src.to_str().unwrap(),
        "--only",
        "8",
        "--on-code-case",
        "standard",
    ]);
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert_eq!(
        stderr(&o),
        "error: --recode / --on-code-case standard ask for an ABBR code rewrite, which is a \
         rule \"16\" repair, but --only / --exclude leave rule \"16\" out\n"
    );
    let o = lat([
        "fix",
        src.to_str().unwrap(),
        "--exclude",
        "8",
        "--on-date-mismatch",
        "unit",
        "--risky",
    ]);
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert_eq!(
        stderr(&o),
        "error: --on-date-mismatch unit is a rule \"8\" repair, but --only / --exclude leave \
         rule \"8\" out\n"
    );
    // Neither refusal wrote a sibling.
    assert!(!dir.join("dirty.fixed.ags").exists());
}

#[test]
fn diff_max_rows_per_group_caps_the_rows_listed_not_the_counts() {
    let (a, b) = (
        case_input("diff_base.ags"),
        case_input("diff_rev_facts.ags"),
    );
    let loca = |extra: &[&str]| -> Value {
        let mut args = vec!["diff", a.to_str().unwrap(), b.to_str().unwrap(), "--json"];
        args.extend_from_slice(extra);
        let o = lat(&args);
        assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
        let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
        v["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["code"] == "LOCA")
            .unwrap()
            .clone()
    };
    let whole = loca(&[]);
    assert_eq!(whole["rows"].as_array().unwrap().len(), 3);
    for (cap, listed) in [("1", 1), ("0", 0)] {
        let capped = loca(&["--max-rows-per-group", cap]);
        assert_eq!(capped["rows"].as_array().unwrap().len(), listed);
        for count in ["added", "removed", "changed"] {
            assert_eq!(capped[count], whole[count], "{count} under a cap of {cap}");
        }
    }

    let o = lat([
        "diff",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        "--max-rows-per-group",
        "-1",
    ]);
    assert_eq!(o.status.code(), Some(5), "stderr: {}", stderr(&o));
    assert!(stderr(&o).starts_with(
        "error: invalid value '-1' for '--max-rows-per-group <N>': invalid digit found in string\n"
    ));
}

// --- stdin (#1310) ------------------------------------------------------------

/// `lat` with `bytes` piped to stdin, run in `dir`.
fn lat_stdin(args: &[&str], bytes: &[u8], dir: &Path) -> Output {
    use std::io::Write as _;
    let mut child = Command::new(env!("CARGO_BIN_EXE_lat"))
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn lat");
    // A refusal exits without reading, so a closed pipe is not a failure here.
    let _ = child.stdin.take().unwrap().write_all(bytes);
    child.wait_with_output().expect("wait for lat")
}

#[test]
fn validate_reads_stdin_and_names_it() {
    let bytes = std::fs::read(fixture("rule8_dp_wrong_precision.ags")).unwrap();
    let dir = scratch();
    // The same report as the file gives, under the stdin label.
    let file = lat([
        "validate",
        fixture("rule8_dp_wrong_precision.ags").to_str().unwrap(),
        "--json",
    ]);
    let o = lat_stdin(&["validate", "-", "--json"], &bytes, &dir);
    assert_eq!(o.status.code(), Some(1), "stderr: {}", stderr(&o));
    let (piped, named): (Value, Value) = (
        serde_json::from_str(&stdout(&o)).unwrap(),
        serde_json::from_str(&stdout(&file)).unwrap(),
    );
    assert_eq!(piped["file"], "<stdin>");
    assert_eq!(piped["findings"], named["findings"]);
    assert!(has_rule(&piped, "AGS Format Rule 8"));

    // A bare `-` is the default verb's file, as a bare path is.
    let o = lat_stdin(&["-", "--quiet"], &bytes, &dir);
    assert_eq!(o.status.code(), Some(1), "stderr: {}", stderr(&o));
    assert!(
        stdout(&o).starts_with("<stdin>: 5 finding(s) — dictionary"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn read_stdin_decodes_with_encoding_as_a_file() {
    let bytes = std::fs::read(case_input("cp1252_cell.ags")).unwrap();
    let dir = scratch();
    let o = lat_stdin(&["read", "-", "PROJ", "--csv"], &bytes, &dir);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
    let o = lat_stdin(
        &["read", "-", "PROJ", "--csv", "--encoding", "cp1252"],
        &bytes,
        &dir,
    );
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "PROJ_ID,PROJ_NAME\nP1,Café at 5°\n");
    // A group stdin lacks is named against the stdin label.
    let o = lat_stdin(&["read", "-", "NOPE", "--encoding", "cp1252"], &bytes, &dir);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
    assert!(
        stderr(&o).starts_with("error: group \"NOPE\" not found in <stdin> (present: "),
        "{}",
        stderr(&o)
    );
}

#[test]
fn fix_and_certify_read_stdin_into_the_named_destination() {
    let dirty = std::fs::read(fixture("rule8_dp_wrong_precision.ags")).unwrap();
    let clean = std::fs::read(fixture("clean_minimal.ags")).unwrap();
    let dir = scratch();

    let o = lat_stdin(
        &["fix", "-", "--fix-out", "out.ags", "--json", "--quiet"],
        &dirty,
        &dir,
    );
    assert_eq!(o.status.code(), Some(1), "stderr: {}", stderr(&o));
    let v: Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v["file"], "<stdin>");
    assert_eq!(v["dest"], "out.ags");
    let fixed = std::fs::read_to_string(dir.join("out.ags")).unwrap();
    assert!(fixed.contains("\"10.50\""), "{fixed}");

    let o = lat_stdin(
        &["certify", "-", "--out", "c.ags.idx", "--quiet"],
        &clean,
        &dir,
    );
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "certificate written to c.ags.idx\n");
    // A certificate of the piped bytes vouches for the file they came from.
    let o = lat([
        "validate",
        fixture("clean_minimal.ags").to_str().unwrap(),
        "--index",
        dir.join("c.ags.idx").to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(o.status.code(), Some(0), "stderr: {}", stderr(&o));
    assert!(stderr(&o).contains("rule engine skipped"), "{}", stderr(&o));
}

#[test]
fn stdin_refusals_name_what_stdin_lacks() {
    let clean = std::fs::read(fixture("clean_minimal.ags")).unwrap();
    let dir = scratch();
    for (args, why) in [
        (
            &["validate", "-", "--check-files"][..],
            "--check-files cannot be used with '-': Rule 20 looks for a FILE folder \
             beside the file, and stdin has none",
        ),
        (
            &["fix", "-"][..],
            "fix needs --fix-out <PATH> to read '-': there is no file to write the \
             repair beside",
        ),
        (
            &["fix", "-", "--in-place"][..],
            "--in-place cannot be used with '-': there is no file to overwrite; give \
             --fix-out <PATH>",
        ),
        (
            &["certify", "-"][..],
            "certify needs --out <PATH> to read '-': there is no file to write the \
             certificate beside",
        ),
    ] {
        let o = lat_stdin(args, &clean, &dir);
        assert_eq!(o.status.code(), Some(5), "{args:?}: {}", stderr(&o));
        assert_eq!(stderr(&o), format!("error: {why}\n"), "{args:?}");
        assert_eq!(stdout(&o), "", "{args:?}");
    }
    // Nothing was written beside or for stdin.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
}

#[test]
fn verbs_that_do_not_read_stdin_refuse_dash() {
    let clean = std::fs::read(fixture("clean_minimal.ags")).unwrap();
    let dir = scratch();
    std::fs::write(dir.join("a.ags"), &clean).unwrap();
    let mut cases: Vec<(&str, Vec<&str>)> = vec![
        ("diff", vec!["diff", "-", "a.ags"]),
        ("diff", vec!["diff", "a.ags", "-"]),
        ("merge", vec!["merge", "a.ags", "-", "--out", "m.ags"]),
    ];
    if cfg!(feature = "transport") {
        for verb in ["pack", "unpack", "lock", "unlock"] {
            cases.push((verb, vec![verb, "-", "out.bin"]));
            cases.push((verb, vec![verb, "a.ags", "-"]));
        }
    }
    if cfg!(feature = "excel") {
        cases.push(("excel", vec!["excel", "-", "out.xlsx"]));
        cases.push(("excel", vec!["excel", "a.ags", "-"]));
    }
    for (verb, args) in cases {
        let o = lat_stdin(&args, &clean, &dir);
        assert_eq!(o.status.code(), Some(5), "{args:?}: {}", stderr(&o));
        assert_eq!(
            stderr(&o),
            format!(
                "error: '-' reads stdin only on validate, read, fix and certify; \
                 {verb} needs a file path\n"
            ),
            "{args:?}"
        );
    }
    // Only the input the cases were given: nothing was written.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}
