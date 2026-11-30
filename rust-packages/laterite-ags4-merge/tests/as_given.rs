//! Merge writes every DATA value as its input had it (#1302).
//!
//! Until #1302 merge ended in an emit that repaired what it wrote, so a value
//! that did not fit its column's TYPE came out changed with nothing said: two
//! `1DP` files merged plainly turned `8.555` into `8.6`. The owner ruling is
//! that merge changes a value only where it was asked to (`on_type_clash`'s
//! pad or round, a recode) and reports that; everything else is written as
//! given, the rule that covers it reports it on the merged file as it would on
//! the input, and `fix` on the merged file is the repair.
//!
//! The comparison is against the INPUTS' own findings, not a hand-kept list:
//! "reported as it would be on the input" is then the assertion itself. A
//! short hand-kept list rides beside it so the table cannot go quiet.

use std::collections::{BTreeMap, BTreeSet};

use laterite_ags4_merge::{MergeOpts, MergeResult, TypeClashMode, merge_parsed};
use laterite_ags4_parse::{ParsedFile, parse_str};
use laterite_ags4_validator::findings::Target;
use laterite_ags4_validator::{CheckOptions, DictVersion, Dictionary, WorldScope};

/// `(heading, unit, type, values)`. Every value gets a LOCA row of its own,
/// alternating between the two files, with the row's other cells empty.
type Column = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);

/// One column per way a value can sit in a file: valid, too many decimals, too
/// few, text where a number belongs, another spelling of a number, padded with
/// spaces, a date in another form, a qualified number, a padded code, and text
/// the writer has to quote. No two files disagree about any of these columns.
const COLUMNS: &[Column] = &[
    (
        "LOCA_GL",
        "m",
        "2DP",
        &["8.50", "8.555", "8.5", "n/a", " 8.50 ", "+1", ".5", "1e3"],
    ),
    ("LOCA_NATE", "m", "2SF", &["12", "123", "0.5"]),
    ("LOCA_NATN", "m", "2SCI", &["1.23e2", "123"]),
    ("LOCA_LOCX", "m", "U", &["7", "1,5", " 7 "]),
    // Every value in another form: the one case the write step used to settle
    // for the whole column at once.
    (
        "LOCA_STAR",
        "yyyy-mm-dd",
        "DT",
        &["18/08/2020", "25/12/2021"],
    ),
    (
        "LOCA_ENDD",
        "yyyy-mm-dd",
        "DT",
        &["2021-12-25", "25 Dec 2021"],
    ),
    ("LOCA_LOCZ", "m", "XN", &["<5", ">10.123", "5"]),
    ("LOCA_TYPE", "", "PA", &["CP", " CP", "CP "]),
    ("LOCA_CKBY", "", "YN", &["Y", "yes"]),
    (
        "LOCA_REM",
        "",
        "X",
        &["a, \"b\" c", "  padded  ", "plain", "trailing,"],
    ),
];

/// Values the table must show reported, whatever else it shows. Each was
/// rewritten by the write step before #1302.
const KNOWN_MISFITS: &[(&str, &str)] = &[
    ("LOCA_GL", "8.555"),
    ("LOCA_GL", "8.5"),
    ("LOCA_GL", "+1"),
    ("LOCA_GL", ".5"),
    ("LOCA_GL", "1e3"),
    ("LOCA_NATE", "123"),
    ("LOCA_NATN", "123"),
    ("LOCA_STAR", "18/08/2020"),
    ("LOCA_STAR", "25/12/2021"),
];

fn quoted(cells: &[String]) -> String {
    cells
        .iter()
        .map(|c| format!("\"{}\"", c.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(",")
}

/// LOCA rows as `(LOCA_ID, one value per column)`.
type Rows = Vec<(String, Vec<String>)>;

/// The two files' LOCA rows. `clash` adds a `LOCA_LOCY` column the files type
/// differently, as `(file A's rows, file B's rows)` of `(id, value)`.
fn rows(clash: Option<&Clash>) -> [Rows; 2] {
    let width = COLUMNS.len() + usize::from(clash.is_some());
    let mut out: [Rows; 2] = [Vec::new(), Vec::new()];
    let mut n = 0;
    for (ci, (_, _, _, values)) in COLUMNS.iter().enumerate() {
        for v in *values {
            let mut cells = vec![String::new(); width];
            cells[ci] = (*v).to_string();
            out[n % 2].push((format!("R{n:02}"), cells));
            n += 1;
        }
    }
    if let Some(c) = clash {
        for (fi, values) in [c.a_values, c.b_values].into_iter().enumerate() {
            for (i, v) in values.iter().enumerate() {
                let mut cells = vec![String::new(); width];
                cells[width - 1] = (*v).to_string();
                out[fi].push((format!("C{fi}{i}"), cells));
            }
        }
    }
    out
}

/// A column two files type differently, and what the mode is expected to write.
struct Clash {
    a_type: &'static str,
    b_type: &'static str,
    a_values: &'static [&'static str],
    b_values: &'static [&'static str],
    merged_type: &'static str,
    /// The merged column, file A's rows then file B's.
    merged: &'static [&'static str],
    warnings: &'static [&'static str],
}

/// A LOCA column's `(heading, unit, type)`.
type Meta = (&'static str, &'static str, &'static str);

fn file(isno: &str, rows: &Rows, clash_type: Option<&'static str>) -> String {
    let mut cols: Vec<Meta> = COLUMNS.iter().map(|c| (c.0, c.1, c.2)).collect();
    if let Some(ty) = clash_type {
        cols.push(("LOCA_LOCY", "m", ty));
    }
    let mut types: Vec<&str> = vec!["ID", "X", "DT"];
    for (_, _, ty) in &cols {
        if !types.contains(ty) {
            types.push(ty);
        }
    }
    let s = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
    let mut lines: Vec<String> = vec![
        r#""GROUP","PROJ""#.into(),
        r#""HEADING","PROJ_ID","PROJ_NAME""#.into(),
        r#""UNIT","","""#.into(),
        r#""TYPE","ID","X""#.into(),
        r#""DATA","P1","As-given fixture""#.into(),
        String::new(),
        r#""GROUP","TRAN""#.into(),
        r#""HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON""#.into(),
        r#""UNIT","","yyyy-mm-dd","","","","","","""#.into(),
        r#""TYPE","X","DT","X","X","X","X","X","X""#.into(),
        quoted(&s(&["DATA", isno, "2020-08-18", "Producer", "Draft", "4.1", "Recipient", "|", "+"])),
        String::new(),
        r#""GROUP","ABBR""#.into(),
        r#""HEADING","ABBR_HDNG","ABBR_CODE","ABBR_DESC""#.into(),
        r#""UNIT","","","""#.into(),
        r#""TYPE","X","X","X""#.into(),
        r#""DATA","LOCA_TYPE","CP","Cable percussion""#.into(),
        String::new(),
        r#""GROUP","LOCA""#.into(),
    ];
    let head = |tag: &str, pick: fn(&Meta) -> &'static str, first: &str| {
        let mut v = vec![tag.to_string(), first.to_string()];
        v.extend(cols.iter().map(|c| pick(c).to_string()));
        quoted(&v)
    };
    lines.push(head("HEADING", |c| c.0, "LOCA_ID"));
    lines.push(head("UNIT", |c| c.1, ""));
    lines.push(head("TYPE", |c| c.2, "ID"));
    for (id, cells) in rows {
        let mut v = vec!["DATA".to_string(), id.clone()];
        v.extend(cells.iter().cloned());
        lines.push(quoted(&v));
    }
    lines.extend([
        String::new(),
        r#""GROUP","TYPE""#.into(),
        r#""HEADING","TYPE_TYPE","TYPE_DESC""#.into(),
        r#""UNIT","","""#.into(),
        r#""TYPE","X","X""#.into(),
    ]);
    lines.extend(types.iter().map(|ty| quoted(&s(&["DATA", ty, "A type"]))));
    lines.extend([
        String::new(),
        r#""GROUP","UNIT""#.into(),
        r#""HEADING","UNIT_UNIT","UNIT_DESC""#.into(),
        r#""UNIT","","""#.into(),
        r#""TYPE","X","X""#.into(),
        r#""DATA","m","metres""#.into(),
        r#""DATA","yyyy-mm-dd","year month day""#.into(),
        String::new(),
    ]);
    lines.join("\r\n")
}

fn parsed(text: &str) -> ParsedFile {
    parse_str(text).expect("fixture parses")
}

fn merge(files: &[ParsedFile], mode: TypeClashMode) -> MergeResult {
    // The DEFAULT options otherwise: what every binding and `lat` merge under.
    merge_parsed(
        files,
        &MergeOpts {
            on_type_clash: mode,
            ..Default::default()
        },
    )
    .expect("merge")
}

/// `LOCA_ID -> heading -> value` for a file's LOCA group.
fn loca(f: &ParsedFile) -> BTreeMap<String, BTreeMap<String, String>> {
    let g = &f.groups["LOCA"];
    let id = g.headings.iter().position(|h| h == "LOCA_ID").unwrap();
    g.rows
        .iter()
        .map(|row| {
            let cells = g
                .headings
                .iter()
                .enumerate()
                .map(|(ci, h)| (h.clone(), g.value_at(row, ci).unwrap_or("").to_string()))
                .collect();
            (g.value_at(row, id).unwrap().to_string(), cells)
        })
        .collect()
}

/// Every group's DATA rows, each as `heading -> value`, order set aside.
fn all_rows(f: &ParsedFile) -> BTreeSet<(String, BTreeMap<String, String>)> {
    f.groups
        .iter()
        .flat_map(|(code, g)| {
            g.rows.iter().map(move |row| {
                let cells = g
                    .headings
                    .iter()
                    .enumerate()
                    .map(|(ci, h)| (h.clone(), g.value_at(row, ci).unwrap_or("").to_string()))
                    .collect();
                (code.clone(), cells)
            })
        })
        .collect()
}

/// What the rule engine says about a file's LOCA cells: `(LOCA_ID, heading,
/// rule)` for a finding that names a cell, and `(rule, description)` for the
/// LOCA findings that name none (Rule 16 reports a code, not where it sits).
type Reported = (
    BTreeSet<(String, String, String)>,
    BTreeSet<(String, String)>,
);

fn reported(f: &ParsedFile) -> Reported {
    let dict = Dictionary::bundled(DictVersion::V4_1_1);
    let mut opts = CheckOptions::default();
    opts.dict_version = Some(DictVersion::V4_1_1);
    let found = laterite_ags4_validator::check_parsed(f, &dict, &opts, &WorldScope::None)
        .expect("checks")
        .findings;
    let g = &f.groups["LOCA"];
    let id = g.headings.iter().position(|h| h == "LOCA_ID").unwrap();
    let (mut cells, mut loose) = (BTreeSet::new(), BTreeSet::new());
    for (rule, items) in &found {
        for item in items {
            match (item.location.target, item.line, item.location.field_index) {
                (Target::Cell, Some(line), Some(ci)) if item.group == "LOCA" => {
                    let row = g.rows.iter().find(|r| r.line == line).unwrap();
                    cells.insert((
                        g.value_at(row, id).unwrap().to_string(),
                        g.headings[ci as usize].clone(),
                        rule.clone(),
                    ));
                }
                // Rule 14 counts TRAN rows, which an unstamped merge adds to.
                _ if rule.ends_with("Rule 14") => {}
                _ if item.line.is_none() => {
                    loose.insert((rule.clone(), item.desc.clone()));
                }
                _ => {}
            }
        }
    }
    (cells, loose)
}

const NO_CLASH: Option<&Clash> = None;

const PAD: Clash = Clash {
    a_type: "1DP",
    b_type: "2DP",
    a_values: &["1.5", "8.555"],
    b_values: &["2.25", "n/a"],
    merged_type: "2DP",
    // 8.555 has more places than the join and `n/a` is not a number: neither
    // can be padded, so both are kept and counted.
    merged: &["1.50", "8.555", "2.25", "n/a"],
    warnings: &["type_promoted", "promote_value_kept_verbatim"],
};

const COERCE: Clash = Clash {
    a_type: "2DP",
    b_type: "X",
    a_values: &["1.50", "8.555"],
    b_values: &["2.5", "about 9"],
    merged_type: "2DP",
    merged: &["1.50", "8.555", "2.50", "about 9"],
    warnings: &["type_coerced", "coerce_value_kept_verbatim"],
};

const WIDEN: Clash = Clash {
    merged_type: "U",
    merged: &["1.5", "8.555", "2.25", "n/a"],
    warnings: &["type_widened_to_u"],
    ..PAD
};

const ROUND: Clash = Clash {
    merged_type: "1DP",
    // File A already declared the target, so its cells are not merge's to
    // round: 8.555 is that file's own misfit and stays one.
    merged: &["1.5", "8.555", "2.3", "n/a"],
    warnings: &["type_rounded", "round_value_kept_verbatim"],
    ..PAD
};

fn case(mode: TypeClashMode) -> Option<&'static Clash> {
    match mode {
        TypeClashMode::Error => NO_CLASH,
        TypeClashMode::Promote => Some(&PAD),
        TypeClashMode::Coerce => Some(&COERCE),
        TypeClashMode::Widen => Some(&WIDEN),
        TypeClashMode::Round => Some(&ROUND),
    }
}

fn inputs(clash: Option<&Clash>) -> [ParsedFile; 2] {
    let [a, b] = rows(clash);
    [
        parsed(&file("1", &a, clash.map(|c| c.a_type))),
        parsed(&file("2", &b, clash.map(|c| c.b_type))),
    ]
}

/// Under every `on_type_clash` value, each DATA value merge was not asked to
/// change is the input's, and each one that does not fit is reported on the
/// merged file by the rule that reports it on the input.
#[test]
fn every_value_merge_did_not_settle_is_written_as_given_and_reported_as_on_the_input() {
    for mode in TypeClashMode::ALL {
        let clash = case(mode);
        let files = inputs(clash);
        let r = merge(&files, mode);
        let merged = parsed(std::str::from_utf8(&r.bytes).unwrap());

        let mut given = loca(&files[0]);
        given.extend(loca(&files[1]));
        let written = loca(&merged);
        assert_eq!(
            written.keys().collect::<Vec<_>>(),
            given.keys().collect::<Vec<_>>(),
            "{mode:?}: rows"
        );
        for (id, cells) in &given {
            for (heading, value) in cells {
                if heading == "LOCA_LOCY" {
                    continue; // the settled column, checked below
                }
                assert_eq!(
                    &written[id][heading], value,
                    "{mode:?}: {id}.{heading} is not the input's value"
                );
            }
        }

        // Reported as on the inputs — the settled column aside, whose TYPE the
        // mode changed on purpose.
        let unsettled = |r: Reported| -> Reported {
            (
                r.0.into_iter().filter(|c| c.1 != "LOCA_LOCY").collect(),
                r.1,
            )
        };
        let (mut cells, mut loose) = unsettled(reported(&files[0]));
        let b = unsettled(reported(&files[1]));
        cells.extend(b.0);
        loose.extend(b.1);
        let on_merged = unsettled(reported(&merged));
        assert_eq!(on_merged.0, cells, "{mode:?}: cell findings");
        assert_eq!(on_merged.1, loose, "{mode:?}: findings naming no cell");
        for (heading, value) in KNOWN_MISFITS {
            let id = given
                .iter()
                .find(|(_, c)| c[*heading] == *value)
                .map(|(id, _)| id.clone())
                .unwrap();
            assert!(
                on_merged
                    .0
                    .contains(&(id, (*heading).to_string(), "AGS Format Rule 8".into())),
                "{mode:?}: Rule 8 does not report {heading} {value:?}"
            );
        }
        assert!(
            on_merged
                .1
                .iter()
                .any(|(rule, desc)| rule.ends_with("Rule 16") && desc.contains("\" CP\"")),
            "{mode:?}: Rule 16 does not report the padded code: {:?}",
            on_merged.1
        );

        // What the mode WAS asked to change still changes, and is still said.
        if let Some(c) = clash {
            let g = &merged.groups["LOCA"];
            let ci = g.headings.iter().position(|h| h == "LOCA_LOCY").unwrap();
            assert_eq!(g.types[ci], c.merged_type, "{mode:?}");
            let ids = ["C00", "C01", "C10", "C11"];
            let settled: Vec<&str> = ids
                .iter()
                .map(|id| written[*id]["LOCA_LOCY"].as_str())
                .collect();
            assert_eq!(settled, c.merged, "{mode:?}: the settled column");
            let kinds: Vec<&str> = r
                .warnings
                .iter()
                .filter(|w| w.heading.as_deref() == Some("LOCA_LOCY"))
                .map(|w| w.kind)
                .collect();
            assert_eq!(kinds, c.warnings, "{mode:?}");
        }
    }
}

/// With no clash, every group's rows are the inputs' rows and nothing else:
/// no row added, dropped or altered in any group, metadata groups included.
#[test]
fn a_merge_with_no_clash_alters_no_row_of_any_group() {
    let files = inputs(NO_CLASH);
    let r = merge(&files, TypeClashMode::Error);
    let merged = parsed(std::str::from_utf8(&r.bytes).unwrap());
    let mut given = all_rows(&files[0]);
    given.extend(all_rows(&files[1]));
    assert_eq!(all_rows(&merged), given);
}

/// One file in: every DATA value out is that file's. The fixture's groups and
/// columns are already where merge writes them (PROJ, TRAN, then by code;
/// columns in dictionary order), so here the bytes are the input's too.
#[test]
fn merging_one_file_returns_it_unchanged() {
    let text = [
        r#""GROUP","PROJ""#,
        r#""HEADING","PROJ_ID","PROJ_NAME""#,
        r#""UNIT","","""#,
        r#""TYPE","ID","X""#,
        r#""DATA","P1","One file""#,
        "",
        r#""GROUP","TRAN""#,
        r#""HEADING","TRAN_ISNO","TRAN_DATE","TRAN_PROD","TRAN_STAT","TRAN_AGS","TRAN_RECV","TRAN_DLIM","TRAN_RCON""#,
        r#""UNIT","","yyyy-mm-dd","","","","","","""#,
        r#""TYPE","X","DT","X","X","X","X","X","X""#,
        r#""DATA","1","18/08/2020","Producer","Draft","4.1","Recipient","","""#,
        "",
        r#""GROUP","LOCA""#,
        r#""HEADING","LOCA_ID","LOCA_TYPE","LOCA_GL""#,
        r#""UNIT","","","m""#,
        r#""TYPE","ID","PA","1DP""#,
        r#""DATA","BH01"," CP","8.555""#,
        r#""DATA","BH02","CP","12.55""#,
        "",
        r#""GROUP","TYPE""#,
        r#""HEADING","TYPE_TYPE","TYPE_DESC""#,
        r#""UNIT","","""#,
        r#""TYPE","X","X""#,
        r#""DATA","ID","Unique identifier""#,
        r#""DATA","X","Text""#,
        r#""DATA","DT","Date and time""#,
        r#""DATA","PA","Abbreviation""#,
        r#""DATA","1DP","One decimal place""#,
        "",
        r#""GROUP","UNIT""#,
        r#""HEADING","UNIT_UNIT","UNIT_DESC""#,
        r#""UNIT","","""#,
        r#""TYPE","X","X""#,
        r#""DATA","m","metres""#,
        r#""DATA","yyyy-mm-dd","year month day""#,
        "",
    ]
    .join("\r\n");
    let r = merge(&[parsed(&text)], TypeClashMode::Error);
    assert_eq!(std::str::from_utf8(&r.bytes).unwrap(), text);
}

/// Merging a merged file again changes nothing: there is no second pass of
/// anything left to apply.
#[test]
fn merging_a_merged_file_again_returns_the_same_bytes() {
    for mode in TypeClashMode::ALL {
        let once = merge(&inputs(case(mode)), mode);
        let text = std::str::from_utf8(&once.bytes).unwrap();
        let twice = merge(&[parsed(text)], TypeClashMode::Error);
        assert_eq!(std::str::from_utf8(&twice.bytes).unwrap(), text, "{mode:?}");
    }
}
