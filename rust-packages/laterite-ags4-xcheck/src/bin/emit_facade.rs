//! `emit-facade` — the Rust FACADE leg of the cross-surface output-value gate.
//!
//! Writes `rust-facade.json` for the `refuse_*` cases (#1372), and the
//! `group_codes` (#1441) and `read_typed` (#1443) ones, by driving the
//! published `laterite` crate, the one a stranger depends on, and never an
//! engine crate. The point is the facade's own error mapping: `emit-cases`
//! reaches the engines directly, so it would agree with them even where the
//! facade wraps one of their errors in the wrong kind.
//!
//! Its `ErrorKind` tokens are the vocabulary every other leg's refusal is
//! mapped onto (#1360's ruling), so this leg reports them as the crate does.
//!
//! `emit-facade --out <dir> [--cases <dir>] [--repo-root <dir>] [--pr-subset]`

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use laterite::ags4::{self, CodeCase, MissingTran, TypeClash};

#[path = "../xcheck_shared.rs"]
mod shared;
use shared::{
    Case, FACADE, LegObservations, Observation, PR_SUBSET_FLAG, Refusal, RefusalOpts,
    is_refusal_op, load_manifests, select_cases,
};

/// The facade's outcome in the shared refusal shape. A success carries no kind
/// and no code; a failure carries the crate's own token and exit code, read off
/// the error rather than restated.
fn outcome<T>(r: Result<T, laterite::Error>) -> Refusal {
    match r {
        Ok(_) => Refusal {
            refused: false,
            kind: None,
            exit_code: None,
        },
        Err(e) => Refusal {
            refused: true,
            kind: Some(e.kind_str().to_string()),
            exit_code: Some(e.exit_code()),
        },
    }
}

/// `ags4::read(path).run()`, then the case's `group`, as the library legs
/// read its rows. A group the read set aside answers with its
/// `Document::refusal` (#1440); a row with more fields than headings still
/// refuses the whole file here, as `surface-differences.json` records.
fn read(fixture: &Path, opts: &RefusalOpts, group: Option<&str>) -> Refusal {
    let mut r = ags4::read(fixture);
    if let Some(label) = &opts.encoding {
        r = r.encoding(label);
    }
    outcome(
        r.run()
            .and_then(|doc| match group.and_then(|code| doc.refusal(code)) {
                Some(refusal) => Err(refusal),
                None => Ok(()),
            }),
    )
}

fn validate(repo_root: &Path, fixture: &Path, opts: &RefusalOpts) -> Refusal {
    let mut v = ags4::validate(fixture);
    if let Some(label) = &opts.encoding {
        v = v.encoding(label);
    }
    if let Some(edition) = &opts.dict_version {
        v = v.edition(edition);
    }
    if let Some(dict) = &opts.dictionary {
        v = v.dictionary(repo_root.join(dict));
    }
    if opts.dict_replace {
        v = v.dictionary_replace(true);
    }
    outcome(v.run())
}

/// The case's option spellings are `lat`'s, so each maps to one variant. An
/// unknown spelling is a case-authoring mistake and stops the leg rather than
/// running the default and reporting about a different call.
fn merge(repo_root: &Path, files: &[String], opts: &RefusalOpts) -> Refusal {
    let mut m = ags4::merge(files.iter().map(|f| repo_root.join(f)));
    if let Some(mode) = &opts.on_type_clash {
        m = m.on_type_clash(match mode.as_str() {
            "error" => TypeClash::Refuse,
            "widen" => TypeClash::Widen,
            "promote" => TypeClash::Promote,
            "coerce" => TypeClash::Coerce,
            "round" => TypeClash::Round,
            other => panic!("on_type_clash {other:?} has no facade variant"),
        });
    }
    if let Some(mode) = &opts.on_missing_tran {
        m = m.on_missing_tran(match mode.as_str() {
            "reconcile" => MissingTran::Reconcile,
            "error" => MissingTran::Refuse,
            other => panic!("on_missing_tran {other:?} has no facade variant"),
        });
    }
    if let Some(mode) = &opts.on_code_case {
        m = m.on_code_case(match mode.as_str() {
            "keep" => CodeCase::Keep,
            "standard" => CodeCase::Standard,
            other => panic!("on_code_case {other:?} has no facade variant"),
        });
    }
    if let Some(edition) = &opts.dict_version {
        m = m.edition(edition);
    }
    if let Some(label) = &opts.encoding {
        m = m.encoding(label);
    }
    outcome(m.run())
}

/// `ags4::fix(path).run()`: the repair in memory, nothing written.
fn fix(fixture: &Path, opts: &RefusalOpts) -> Refusal {
    let mut f = ags4::fix(fixture);
    if let Some(edition) = &opts.dict_version {
        f = f.edition(edition);
    }
    if let Some(label) = &opts.encoding {
        f = f.encoding(label);
    }
    outcome(f.run())
}

/// `ags4::diff(baseline, revision).run()`, the case's two files in order.
fn diff(repo_root: &Path, files: &[String], opts: &RefusalOpts) -> Refusal {
    let [baseline, revision] = files else {
        panic!("a refuse_diff case names two files, not {}", files.len());
    };
    let mut d = ags4::diff(repo_root.join(baseline), repo_root.join(revision));
    if let Some(edition) = &opts.dict_version {
        d = d.edition(edition);
    }
    if let Some(label) = &opts.encoding {
        d = d.encoding(label);
    }
    outcome(d.run())
}

/// `ags4::read(path).run()?.certify()…to_bytes()`: the certificate in memory,
/// nothing written. Reading is part of the door, so a file `read` refuses is
/// refused here as it is on `lat certify`.
fn certify(repo_root: &Path, fixture: &Path, opts: &RefusalOpts) -> Refusal {
    let mut r = ags4::read(fixture);
    if let Some(label) = &opts.encoding {
        r = r.encoding(label);
    }
    outcome(r.run().and_then(|doc| {
        let mut c = doc.certify();
        if let Some(edition) = &opts.dict_version {
            c = c.edition(edition);
        }
        if let Some(dict) = &opts.dictionary {
            c = c.dictionary(repo_root.join(dict));
        }
        if opts.dict_replace {
            c = c.dictionary_replace(true);
        }
        c.to_bytes()
    }))
}

/// `ags4::read(path).run()?.codes()`: the groups a read hands back, for the
/// `group_codes` op. A group the read set aside is not among them (#1441).
fn group_codes(fixture: &Path) -> Observation {
    match ags4::read(fixture).run() {
        Ok(doc) => Observation::Ok(serde_json::json!(doc.codes())),
        Err(e) => Observation::Err(e.kind_str().to_string()),
    }
}

/// `ags4::read_typed(path).run()`, walked from its root through the structs'
/// `TypedGroup`, for the `read_typed` op (#1443). The shape is the one
/// `xcheck_shared.rs` describes.
fn read_typed(fixture: &Path, truncate: bool) -> Observation {
    use laterite::ags4::typed::{TypedGroup, TypedValue};
    use serde_json::{Map, Value, json};

    fn node(g: &dyn TypedGroup) -> Value {
        let cells: Map<String, Value> = g
            .cells()
            .into_iter()
            .map(|(h, v)| {
                let v = match v {
                    None => Value::Null,
                    Some(TypedValue::Text(s) | TypedValue::Datetime(s)) => Value::from(s),
                    Some(TypedValue::Integer(i)) => Value::from(i),
                    Some(TypedValue::Decimal(f)) => shared::typed_number(f),
                    Some(TypedValue::Bool(b)) => Value::from(b),
                    Some(other) => panic!("a typed value this leg does not know: {other:?}"),
                };
                (h.to_string(), v)
            })
            .collect();
        let mut children: Map<String, Value> = Map::new();
        for child in g.children() {
            let rows = children
                .entry(child.code().to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(rows) = rows {
                rows.push(node(child));
            }
        }
        json!({"group": g.code(), "cells": cells, "children": children})
    }

    let read = match ags4::read_typed(fixture)
        .truncate_excess_fields(truncate)
        .run()
    {
        Ok(read) => read,
        Err(e) => {
            return Observation::Ok(json!({"refusal": {
                "refused": true, "kind": e.kind_str(), "exit_code": e.exit_code(),
            }}));
        }
    };
    let report: Map<String, Value> = read
        .report()
        .groups()
        .iter()
        .map(|d| {
            (
                d.code().to_string(),
                json!({
                    "headings_not_in_dictionary": d.headings_not_in_dictionary(),
                    "nulled_cells": d.nulled_cells().iter().map(|c| json!({
                        "line": c.line(), "heading": c.heading(), "value": c.value(),
                    })).collect::<Vec<_>>(),
                    "merged_rows": d.merged_rows().iter().map(|m| json!({
                        "line": m.line(), "into": m.into(),
                    })).collect::<Vec<_>>(),
                    "orphans": d.orphans(),
                }),
            )
        })
        .collect();
    let r = read.roots();
    let mut roots = Map::new();
    let lists: [(&str, Vec<&dyn TypedGroup>); 3] = [
        (
            "LBSG",
            r.lbsg.iter().map(|g| g as &dyn TypedGroup).collect(),
        ),
        (
            "PREM",
            r.prem.iter().map(|g| g as &dyn TypedGroup).collect(),
        ),
        (
            "STND",
            r.stnd.iter().map(|g| g as &dyn TypedGroup).collect(),
        ),
    ];
    for (code, rows) in lists {
        if !rows.is_empty() {
            roots.insert(
                code.to_string(),
                Value::Array(rows.into_iter().map(node).collect()),
            );
        }
    }
    Observation::Ok(json!({
        "tree": node(read.root()),
        "report": report,
        "roots": roots,
    }))
}

fn observe(case: &Case, repo_root: &Path) -> Option<Observation> {
    if case.op == "read_typed" {
        return Some(read_typed(
            &repo_root.join(case.input.fixture.as_ref()?),
            case.input.truncate_excess_fields,
        ));
    }
    if case.op == "group_codes" {
        return Some(group_codes(&repo_root.join(case.input.fixture.as_ref()?)));
    }
    if !is_refusal_op(&case.op) {
        return None;
    }
    let opts = case.input.opts.clone().unwrap_or_default();
    let fixture = case.input.fixture.as_ref().map(|f| repo_root.join(f));
    let refusal = match case.op.as_str() {
        "refuse_read" => read(&fixture?, &opts, case.input.group.as_deref()),
        "refuse_validate" => validate(repo_root, &fixture?, &opts),
        "refuse_merge" => merge(repo_root, case.input.files.as_ref()?, &opts),
        "refuse_fix" => fix(&fixture?, &opts),
        "refuse_diff" => diff(repo_root, case.input.files.as_ref()?, &opts),
        "refuse_certify" => certify(repo_root, &fixture?, &opts),
        // An op this leg does not know records nothing, and `--require-legs
        // all` turns that into a failure naming the case.
        _ => return None,
    };
    Some(Observation::Ok(
        serde_json::to_value(refusal).expect("a refusal serialises"),
    ))
}

fn main() {
    let mut out_dir = PathBuf::from("output/xcheck");
    let mut cases_dir = PathBuf::from("rust-packages/laterite-ags4-xcheck/cases");
    let mut repo_root = PathBuf::from(".");
    let mut pr_subset = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--out" => out_dir = args.next().map(PathBuf::from).expect("--out <dir>"),
            "--cases" => cases_dir = args.next().map(PathBuf::from).expect("--cases <dir>"),
            "--repo-root" => repo_root = args.next().map(PathBuf::from).expect("--repo-root <dir>"),
            PR_SUBSET_FLAG => pr_subset = true,
            other => {
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
        }
    }

    let cases = load_manifests(&cases_dir).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let (cases, skipped) = select_cases(cases, pr_subset);
    if pr_subset {
        eprintln!("{FACADE}: {PR_SUBSET_FLAG}: {skipped} untagged case(s) skipped");
    }

    let mut observations: BTreeMap<String, Observation> = BTreeMap::new();
    for case in &cases {
        if !case.legs.iter().any(|l| l == FACADE) {
            continue;
        }
        if let Some(obs) = observe(case, &repo_root) {
            observations.insert(case.id.clone(), obs);
        }
    }

    std::fs::create_dir_all(&out_dir).expect("create out dir");
    let payload = LegObservations {
        schema: 1,
        leg: FACADE.into(),
        // Asked of the facade, not of the validator crate it wraps: the claim is
        // about the engine a facade consumer is running.
        engine: Some(ags4::engine_fingerprint().to_string()),
        cases: observations,
    };
    let path = out_dir.join(format!("{FACADE}.json"));
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&payload).expect("serialize"),
    )
    .expect("write facade observations");
    eprintln!(
        "{FACADE}: {} cases -> {}",
        payload.cases.len(),
        path.display()
    );
}
