//! A UNIT or TYPE every input left blank is written blank (#1316).
//!
//! Merge used to hand such a column to emit with nothing declared, and emit
//! filled it from the dictionary. Two inputs that then validated clean,
//! because no TYPE judged their values (a blank TYPE cell is an error since
//! #1412), merged into a file reporting Rule 8 against a type neither declared. The assertion is the inputs' own findings: the
//! merged file reports, column for column, the union of what they report.

use std::collections::BTreeSet;

use laterite_ags4_merge::{MergeOpts, merge_parsed};
use laterite_ags4_parse::{ParsedFile, parse_str};
use laterite_ags4_validator::findings::Target;
use laterite_ags4_validator::{CheckOptions, DictVersion, Dictionary, WorldScope};

/// One synthetic delivery: PROJ, TRAN, the UNIT and TYPE catalogues, and one
/// LOCA row. `loca` is `(UNIT row, TYPE row, DATA row)` for the headings
/// `LOCA_ID, LOCA_NATE, LOCA_GL, LOCA_LOCX` (dictionary order, so Rule 7 is
/// quiet).
fn delivery(isno: &str, loca: [[&str; 4]; 3]) -> ParsedFile {
    let row = |tag: &str, cells: &[&str]| {
        std::iter::once(tag)
            .chain(cells.iter().copied())
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    let [units, types, data] = loca;
    let text = [
        row("GROUP", &["PROJ"]),
        row("HEADING", &["PROJ_ID", "PROJ_NAME"]),
        row("UNIT", &["", ""]),
        row("TYPE", &["ID", "X"]),
        row("DATA", &["P1", "Synthetic"]),
        String::new(),
        row("GROUP", &["TRAN"]),
        row(
            "HEADING",
            &[
                "TRAN_ISNO",
                "TRAN_DATE",
                "TRAN_PROD",
                "TRAN_STAT",
                "TRAN_AGS",
                "TRAN_RECV",
                "TRAN_DLIM",
                "TRAN_RCON",
            ],
        ),
        row("UNIT", &["", "yyyy-mm-dd", "", "", "", "", "", ""]),
        row("TYPE", &["X", "DT", "X", "X", "X", "X", "X", "X"]),
        row(
            "DATA",
            &[
                isno,
                "2026-01-01",
                "Prod",
                "Final",
                "4.1.1",
                "Recv",
                "|",
                "+",
            ],
        ),
        String::new(),
        row("GROUP", &["UNIT"]),
        row("HEADING", &["UNIT_UNIT", "UNIT_DESC"]),
        row("UNIT", &["", ""]),
        row("TYPE", &["X", "X"]),
        row("DATA", &["m", "metre"]),
        row("DATA", &["yyyy-mm-dd", "date"]),
        String::new(),
        row("GROUP", &["TYPE"]),
        row("HEADING", &["TYPE_TYPE", "TYPE_DESC"]),
        row("UNIT", &["", ""]),
        row("TYPE", &["X", "X"]),
        row("DATA", &["ID", "Unique identifier"]),
        row("DATA", &["X", "Text"]),
        row("DATA", &["DT", "Date"]),
        row("DATA", &["2DP", "Two decimal places"]),
        String::new(),
        row("GROUP", &["LOCA"]),
        row("HEADING", &["LOCA_ID", "LOCA_NATE", "LOCA_GL", "LOCA_LOCX"]),
        row("UNIT", &units),
        row("TYPE", &types),
        row("DATA", &data),
        String::new(),
    ]
    .join("\r\n");
    parse_str(&text).unwrap()
}

/// `(LOCA_ID, heading, rule)` for every LOCA finding that names a cell, and
/// `(rule, description)` for any LOCA finding that names none.
type Reported = (
    BTreeSet<(String, String, String)>,
    BTreeSet<(String, String)>,
);

fn loca_findings(f: &ParsedFile) -> Reported {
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
        for item in items.iter().filter(|i| i.group == "LOCA") {
            match (item.location.target, item.line, item.location.field_index) {
                (Target::Cell, Some(line), Some(ci)) => {
                    let row = g.rows.iter().find(|r| r.line == line).unwrap();
                    cells.insert((
                        g.value_at(row, id).unwrap().to_string(),
                        g.headings[ci as usize].clone(),
                        rule.clone(),
                    ));
                }
                _ => {
                    loose.insert((rule.clone(), item.desc.clone()));
                }
            }
        }
    }
    (cells, loose)
}

fn descriptor(f: &ParsedFile, heading: &str) -> (String, String) {
    let g = &f.groups["LOCA"];
    let i = g.headings.iter().position(|h| h == heading).unwrap();
    (g.units[i].clone(), g.types[i].clone())
}

/// `LOCA_NATE` and `LOCA_GL` are untyped in both inputs (and `LOCA_GL` has no
/// UNIT either), holding values the dictionary's `2DP` would reject.
/// `LOCA_LOCX` is typed `2DP` in both, with one misfit, so the union the
/// merged file must match is not empty.
#[test]
fn a_column_every_input_left_blank_is_written_blank_and_reports_only_what_they_did() {
    let a = delivery(
        "1",
        [
            ["", "m", "", "m"],
            ["ID", "", "", "2DP"],
            ["BH01", "10.5", "523000", "1.5"],
        ],
    );
    let b = delivery(
        "2",
        [
            ["", "m", "", "m"],
            ["ID", "", "", "2DP"],
            ["BH02", "11.25", "523001", "2.00"],
        ],
    );
    let merged = merge_parsed(&[a.clone(), b.clone()], &MergeOpts::default()).unwrap();
    let out = parse_str(std::str::from_utf8(&merged.bytes).unwrap()).unwrap();

    assert_eq!(descriptor(&out, "LOCA_NATE"), ("m".into(), String::new()));
    assert_eq!(descriptor(&out, "LOCA_GL"), (String::new(), String::new()));
    assert_eq!(descriptor(&out, "LOCA_LOCX"), ("m".into(), "2DP".into()));

    let (ca, la) = loca_findings(&a);
    let (cb, lb) = loca_findings(&b);
    let union_cells: BTreeSet<_> = ca.union(&cb).cloned().collect();
    let union_loose: BTreeSet<_> = la.union(&lb).cloned().collect();
    assert!(
        union_cells.contains(&(
            "BH01".into(),
            "LOCA_LOCX".into(),
            "AGS Format Rule 8".into()
        )),
        "the fixture's one input finding: {union_cells:?}"
    );
    let (co, lo) = loca_findings(&out);
    assert_eq!(
        co, union_cells,
        "merged LOCA cell findings = the inputs' union"
    );
    assert_eq!(lo, union_loose, "merged LOCA findings without a cell");
}

/// Where one input declares a UNIT or TYPE and another leaves it blank, the
/// declared one is written, whichever order the inputs come in: blank states
/// nothing, so it is not a disagreement. The blank input's values are then
/// judged against that TYPE for the first time, which can surface a Rule 8
/// finding neither input reported (here, `10.5` under `2DP`). That is the
/// behaviour #1316 found and kept; this pins it so a change to it is seen.
#[test]
fn one_input_declaring_wins_over_another_leaving_it_blank() {
    let blank = delivery(
        "1",
        [
            ["", "m", "", ""],
            ["ID", "", "", ""],
            ["BH01", "10.5", "523000", "1.50"],
        ],
    );
    let typed = delivery(
        "2",
        [
            ["", "m", "m", "m"],
            ["ID", "2DP", "2DP", "2DP"],
            ["BH02", "12.00", "523002.00", "2.00"],
        ],
    );
    for files in [
        [blank.clone(), typed.clone()],
        [typed.clone(), blank.clone()],
    ] {
        let merged = merge_parsed(&files, &MergeOpts::default()).unwrap();
        let out = parse_str(std::str::from_utf8(&merged.bytes).unwrap()).unwrap();
        for h in ["LOCA_NATE", "LOCA_GL", "LOCA_LOCX"] {
            assert_eq!(descriptor(&out, h), ("m".into(), "2DP".into()), "{h}");
        }
        let (cells, _) = loca_findings(&out);
        assert!(
            cells.contains(&(
                "BH01".into(),
                "LOCA_NATE".into(),
                "AGS Format Rule 8".into()
            )),
            "{cells:?}"
        );
    }
}
