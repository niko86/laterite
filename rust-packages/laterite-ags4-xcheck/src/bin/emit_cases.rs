// The clap `#[arg]` doc comments below are BOTH rustdoc and the CLI's help
// text, and they name their placeholders the way a CLI must — `<path>`,
// `<dir>`, `<run-id>`. rustdoc reads those as unclosed HTML tags. Every
// markdown-level fix (backticks, `\<path\>`) leaks straight into `--help`,
// and this crate's help text is mirrored byte-identically into README-cli.md
// and gated, so a rustdoc warning would be paid for in user-facing output.
//
// Allowed rather than fixed because the trade is one-sided HERE and nowhere
// else: `publish = false`, so no docs.rs reader exists to be misled. The
// published crates stay strict — #748's `cargo doc` gate is workspace-wide and
// this is the only class exempted from it.
#![allow(rustdoc::invalid_html_tags)]
//! `emit-cases` — the AUTHORITY leg of the cross-surface OUTPUT-VALUE gate
//! (plan `output/output-value-gate-plan.md` §2).
//!
//! Writes one observation file, `rust-leaf.json`, by driving the SHARED emit
//! leaf (`laterite_ags4_emit`) DIRECTLY — no binding, no launcher. Its column
//! is the REFERENCE the surface legs (`python`, `node`, `wasm`, the launchers)
//! are held to by `xcheck`, not a peer in an N-way vote: a divergence a single
//! surface carries alone (a private emitter, drift #1b) still fails, because it
//! disagrees with this column even when no other surface reproduces it.
//!
//!   emit-cases --out <dir> [--cases <dir>] [--repo-root <dir>] [--pr-subset]
//!
//! Under `--pr-subset` it still writes its file when no tagged case lists this
//! leg: the comparator holds every other leg's engine to the one recorded here.

use std::collections::BTreeMap;
use std::path::PathBuf;

#[path = "../xcheck_shared.rs"]
mod shared;
use shared::{
    AUTHORITY, BuildGroup, BuildOpts, Case, InlineGroup, LegObservations, Observation,
    PR_SUBSET_FLAG, load_manifests, select_cases,
};

/// Canonical re-emit: parse a fixture and write it back through the shared
/// writer in the canonical shape (`trailing_blank_line = false`) — the exact
/// path `laterite-py`'s `Ags4File.text` and `laterite-node`'s `.text` take
/// post-#518. This is the reference those surfaces must reproduce byte-for-byte.
fn reemit_canonical(input_path: &PathBuf) -> Observation {
    let text = match std::fs::read_to_string(input_path) {
        Ok(t) => t,
        Err(e) => return Observation::Err(format!("Io: {e}")),
    };
    let parsed = match laterite_ags4_parse::parse_str(&text) {
        Ok(p) => p,
        Err(e) => return Observation::Err(format!("{e:?}")),
    };
    // The blocks come from the SAME constructor `Reading::emit` calls
    // (`canonical_matrix_blocks`, beside the shared writer). That is a
    // decision, not an accident (#847): this used to be a deliberate
    // byte-identical copy so the reference stayed independently built, but
    // #844 already moved the DATA half onto a shared helper, spending that
    // argument — what this leg still checks independently is the SURFACE
    // path itself (the binding round trip, and that each surface actually
    // takes the canonical shape and writer flag), not the block arithmetic.
    let blocks = laterite_ags4_emit::canonical_matrix_blocks(&parsed);

    let mut out = Vec::new();
    match laterite_ags4_emit::write_ags4_matrix(&mut out, &blocks, false) {
        Ok(()) => match String::from_utf8(out) {
            Ok(text) => Observation::Ok(serde_json::Value::String(text)),
            Err(e) => Observation::Err(format!("NotUtf8: {e}")),
        },
        // The shared writer's Rule-6 guard: a cell carrying an embedded CR/LF is
        // REFUSED, not torn into an illegal file. The canonical sentinel is the
        // error variant's name, single-sourced with the other legs by hand.
        Err(laterite_ags4_emit::EmitError::EmbeddedNewline { .. }) => {
            Observation::Err("EmbeddedNewline".into())
        }
        Err(e) => Observation::Err(format!("{e:?}")),
    }
}

/// Verbatim serialise an inline cell matrix through the shared writer in the
/// compat shape (`trailing_blank_line = true`) — the exact path
/// `compat.dataframe_to_AGS4` takes (`emit_ags4_compat` → `write_ags4_matrix`).
/// A cell carrying an embedded CR/LF is REFUSED (the Rule-6 guard, #423); this
/// is the reference `python-compat` must reproduce — refuse when it refuses,
/// same bytes when it doesn't.
fn emit_typed_verbatim(groups: &[InlineGroup]) -> Observation {
    let blocks: Vec<(String, Vec<Vec<String>>)> = groups
        .iter()
        .map(|g| (g.code.clone(), g.rows.clone()))
        .collect();
    let mut out = Vec::new();
    match laterite_ags4_emit::write_ags4_matrix(&mut out, &blocks, true) {
        Ok(()) => match String::from_utf8(out) {
            Ok(text) => Observation::Ok(serde_json::Value::String(text)),
            Err(e) => Observation::Err(format!("NotUtf8: {e}")),
        },
        Err(laterite_ags4_emit::EmitError::EmbeddedNewline { .. }) => {
            Observation::Err("EmbeddedNewline".into())
        }
        Err(e) => Observation::Err(format!("{e:?}")),
    }
}

/// The `build_ags4` door: run typed rows through the SHARED emit orchestrator
/// (`emit_ags4`) with the surfaces' shared defaults (`AutoFix`, fallback edition).
/// Every surface's build door — `laterite.build_ags4`, node `buildAgs4`, wasm
/// `build_ags4` — routes through this same orchestrator, so this column is the
/// reference they must reproduce; a surface that re-implemented build would
/// diverge from it.
fn build_typed(groups: &[BuildGroup], build_opts: Option<&BuildOpts>) -> Observation {
    let inputs: Vec<laterite_ags4_emit::GroupInput> = groups
        .iter()
        .map(|g| laterite_ags4_emit::GroupInput {
            code: g.code.clone(),
            headings: g.headings.clone(),
            units: g.units.clone(),
            types: g.types.clone(),
            rows: g.rows.clone(),
        })
        .collect();
    // AutoFix + 4.1.1 — the resolved project defaults every surface's build door
    // uses when the caller names neither. A case may turn on synthesis and state
    // a transmission; those are the only two knobs the build legs share.
    let opts = laterite_ags4_emit::EmitOpts {
        synthesise_metadata: build_opts.is_some_and(|o| o.synthesise_metadata),
        tran: build_opts.and_then(|o| o.tran.as_ref()).map(|t| {
            laterite_ags4_emit::TranStamp::new(
                &t.issue,
                &t.date,
                &t.producer,
                &t.recipient,
                &t.status,
            )
        }),
        ..laterite_ags4_emit::EmitOpts::default()
    };
    match laterite_ags4_emit::emit_ags4(&inputs, &opts) {
        Ok(res) => match String::from_utf8(res.bytes) {
            Ok(text) => Observation::Ok(serde_json::Value::String(text)),
            Err(e) => Observation::Err(format!("NotUtf8: {e}")),
        },
        Err(e) => Observation::Err(format!("{e:?}")),
    }
}

/// The `build_dated` op (#1448): the build door fed as a dataframe feeds it,
/// through the emit leaf's Arrow door, with each `dates` heading's ISO text
/// cast to a typed `Date32` (a date) or `Timestamp` (a datetime, when a value
/// carries a time). That is the only way a typed date reaches the emit leaf,
/// and the form `with_group` and every surface's build door hand it over in.
/// The case's `units` and `mode` are applied as every surface's `units=` and
/// `mode=` apply them.
fn build_dated(groups: &[BuildGroup], build_opts: Option<&BuildOpts>) -> Observation {
    use arrow::array::{ArrayRef, RecordBatch, StringArray};
    use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
    use std::sync::Arc;

    let mut inputs = Vec::with_capacity(groups.len());
    for g in groups {
        let mut fields = Vec::with_capacity(g.headings.len());
        let mut cols: Vec<ArrayRef> = Vec::with_capacity(g.headings.len());
        for (i, heading) in g.headings.iter().enumerate() {
            let mut text = Vec::with_capacity(g.rows.len());
            for row in &g.rows {
                match row.get(i) {
                    None | Some(laterite_ags4_emit::Cell::Null) => text.push(None),
                    Some(laterite_ags4_emit::Cell::Text(s)) => text.push(Some(s.as_str())),
                    Some(other) => {
                        return Observation::Err(format!(
                            "build_dated takes text cells: {other:?}"
                        ));
                    }
                }
            }
            let has_time = text.iter().flatten().any(|s| s.contains('T'));
            let col: ArrayRef = Arc::new(StringArray::from(text));
            let col = if g.dates.contains(heading) {
                let to = if has_time {
                    DataType::Timestamp(TimeUnit::Millisecond, None)
                } else {
                    DataType::Date32
                };
                match arrow::compute::cast(&col, &to) {
                    Ok(c) => c,
                    Err(e) => return Observation::Err(format!("cast {heading}: {e}")),
                }
            } else {
                col
            };
            fields.push(Field::new(heading, col.data_type().clone(), true));
            cols.push(col);
        }
        let schema = Arc::new(Schema::new(fields));
        let batch = match RecordBatch::try_new(schema.clone(), cols) {
            Ok(b) => b,
            Err(e) => return Observation::Err(format!("{e}")),
        };
        let units = build_opts
            .and_then(|o| o.units.as_ref())
            .and_then(|u| u.get(&g.code))
            .map(|m| m.clone().into_iter().collect());
        inputs.push(laterite_ags4_emit::ArrowGroup {
            code: g.code.clone(),
            schema,
            batches: vec![batch],
            units,
            types: None,
        });
    }
    let mode = match build_opts.and_then(|o| o.mode.as_deref()) {
        None | Some("autofix") => laterite_ags4_emit::EmitMode::AutoFix,
        Some("report") => laterite_ags4_emit::EmitMode::Report,
        Some("strict") => laterite_ags4_emit::EmitMode::Strict,
        Some(other) => return Observation::Err(format!("unknown mode {other:?}")),
    };
    let opts = laterite_ags4_emit::EmitOpts {
        mode,
        ..laterite_ags4_emit::EmitOpts::default()
    };
    match laterite_ags4_emit::emit_ags4_from_arrow(inputs, &opts) {
        Ok(res) => match String::from_utf8(res.bytes) {
            Ok(text) => Observation::Ok(serde_json::Value::String(text)),
            Err(e) => Observation::Err(format!("NotUtf8: {e}")),
        },
        Err(e) => Observation::Err(format!("{e:?}")),
    }
}

/// The judge-free build door (#858/#882): `emit_ags4_unchecked` — the same
/// dictionary fills and cell formatting as `build_typed`'s orchestrator,
/// MINUS the verdict. The cross-surface value question is the door's whole
/// contract (#940): every surface must emit the same bytes it does,
/// including from data the judged `AutoFix` door would have rewritten — a
/// string `"1.0"` under a 2DP heading stays `"1.0"` here, on every surface.
/// No `build_opts`: the unchecked doors refuse the judge-era knobs.
fn build_unchecked_typed(groups: &[BuildGroup]) -> Observation {
    let inputs: Vec<laterite_ags4_emit::GroupInput> = groups
        .iter()
        .map(|g| laterite_ags4_emit::GroupInput {
            code: g.code.clone(),
            headings: g.headings.clone(),
            units: g.units.clone(),
            types: g.types.clone(),
            rows: g.rows.clone(),
        })
        .collect();
    // The same resolved default edition the judged leg uses — read off
    // `EmitOpts::default()` rather than restated, so the two legs cannot
    // disagree about what "no edition named" means.
    let edition = laterite_ags4_emit::EmitOpts::default().edition;
    match laterite_ags4_emit::emit_ags4_unchecked(inputs, edition) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Observation::Ok(serde_json::Value::String(text)),
            Err(e) => Observation::Err(format!("NotUtf8: {e}")),
        },
        Err(e) => Observation::Err(format!("{e:?}")),
    }
}

/// The standard abbreviation list, straight from the shared reference builder
/// both bindings render (#1014). A data accessor rather than an emit door, but
/// it has the failure this gate exists for: two surfaces that each parse a JSON
/// string and could each drift in what they hand back.
fn registry_abbreviations(edition: Option<&str>, shape: Option<&str>) -> Observation {
    use laterite_ags4_validator::dict::{AbbreviationShape, FALLBACK, abbreviations_dto};
    let version = match edition {
        None | Some("auto") => FALLBACK,
        Some(e) => match laterite_ags4_validator::DictVersion::from_edition(e) {
            Some(v) => v,
            None => return Observation::Err(format!("unknown edition {e:?}")),
        },
    };
    let shape = match AbbreviationShape::from_label(shape) {
        Ok(s) => s,
        Err(e) => return Observation::Err(e),
    };
    match serde_json::to_value(abbreviations_dto(version, shape)) {
        Ok(v) => Observation::Ok(v),
        Err(e) => Observation::Err(e.to_string()),
    }
}

/// The engine's typed tree, walked from its root as each surface walks its
/// own classes: the reference for the `read_typed` op (#1443). Orphans are in
/// the tree and out of the walk, as they are out of every surface's graph.
fn read_typed(path: &std::path::Path, truncate: bool) -> Observation {
    use laterite_ags4_core::typed_read::{TypedCell, TypedTree, read_typed};
    use serde_json::{Map, Value, json};

    fn node(tree: &TypedTree, g: usize, r: usize) -> Value {
        let group = &tree.groups[g];
        let cells: Map<String, Value> = group
            .headings
            .iter()
            .zip(&group.rows[r].cells)
            .map(|(h, c)| {
                let v = match c {
                    TypedCell::Null => Value::Null,
                    TypedCell::Text(s) | TypedCell::Datetime(s) => Value::from(s.as_str()),
                    TypedCell::Integer(i) => Value::from(*i),
                    TypedCell::Decimal(f) => shared::typed_number(*f),
                    TypedCell::Bool(b) => Value::from(*b),
                };
                (h.name.clone(), v)
            })
            .collect();
        let mut children = Map::new();
        for (ci, child) in tree.groups.iter().enumerate() {
            if child.parent_group != Some(g) {
                continue;
            }
            let rows: Vec<Value> = child
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row.parent == Some(r))
                .map(|(ri, _)| node(tree, ci, ri))
                .collect();
            if !rows.is_empty() {
                children.insert(child.code.clone(), Value::Array(rows));
            }
        }
        json!({"group": group.code, "cells": cells, "children": children})
    }

    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return Observation::Err(format!("Io: {e}")),
    };
    let refusal = |kind: &str, code: i32| {
        Observation::Ok(json!({"refusal": {"refused": true, "kind": kind, "exit_code": code}}))
    };
    // UTF-8, as every leg decodes a fixture no case names an encoding for.
    let utf8 = laterite_ags4_parse::resolve_encoding(None).expect("utf-8 resolves");
    let parsed = match laterite_ags4_parse::parse_bytes_lossless(&bytes, utf8) {
        Ok(p) => p,
        Err(e) => {
            let e = laterite_ags4_validator::ValidatorError::from(e);
            let kind = if e.kind() == "not_utf8" {
                "not_ags4"
            } else {
                e.kind()
            };
            return refusal(kind, e.exit_code());
        }
    };
    let tree = match read_typed(&parsed, truncate) {
        Ok(t) => t,
        Err(e) => return refusal(e.kind(), e.exit_code()),
    };
    let report: Map<String, Value> = tree
        .report
        .groups
        .iter()
        .map(|d| {
            (
                d.code.clone(),
                json!({
                    "headings_not_in_dictionary": d.headings_not_in_dictionary,
                    "nulled_cells": d.nulled_cells.iter().map(|c| json!({
                        "line": c.line, "heading": c.heading, "value": c.value,
                    })).collect::<Vec<_>>(),
                    "merged_rows": d.merged_rows.iter().map(|m| json!({
                        "line": m.line, "into": m.into,
                    })).collect::<Vec<_>>(),
                    "orphans": d.orphans,
                }),
            )
        })
        .collect();
    let mut roots = Map::new();
    for (code, g) in &tree.roots {
        let rows: Vec<Value> = (0..tree.groups[*g].rows.len())
            .map(|r| node(&tree, *g, r))
            .collect();
        if !rows.is_empty() {
            roots.insert(code.clone(), Value::Array(rows));
        }
    }
    Observation::Ok(json!({
        "tree": node(&tree, tree.root_group, 0),
        "report": report,
        "roots": roots,
    }))
}

fn observe(case: &Case, repo_root: &std::path::Path) -> Option<Observation> {
    match case.op.as_str() {
        "reemit_canonical" => {
            let fixture = case.input.fixture.as_ref()?;
            Some(reemit_canonical(&repo_root.join(fixture)))
        }
        "emit_typed_verbatim" => {
            let groups = case.input.groups.as_ref()?;
            Some(emit_typed_verbatim(groups))
        }
        "build_typed" => {
            let groups = case.input.build.as_ref()?;
            Some(build_typed(groups, case.input.build_opts.as_ref()))
        }
        "build_unchecked_typed" => {
            let groups = case.input.build.as_ref()?;
            Some(build_unchecked_typed(groups))
        }
        "build_dated" => {
            let groups = case.input.build.as_ref()?;
            Some(build_dated(groups, case.input.build_opts.as_ref()))
        }
        "read_typed" => {
            let fixture = case.input.fixture.as_ref()?;
            Some(read_typed(
                &repo_root.join(fixture),
                case.input.truncate_excess_fields,
            ))
        }
        "registry_abbreviations" => Some(registry_abbreviations(
            case.input.edition.as_deref(),
            case.input.shape.as_deref(),
        )),
        // Unknown op: the leg records nothing; `xcheck --require-legs all` turns
        // a case the authority silently skipped into a hard failure, so a new op
        // cannot ship half-wired.
        _ => None,
    }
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
        eprintln!("{AUTHORITY}: {PR_SUBSET_FLAG}: {skipped} untagged case(s) skipped");
    }

    let mut observations: BTreeMap<String, Observation> = BTreeMap::new();
    for case in &cases {
        if !case.legs.iter().any(|l| l == AUTHORITY) {
            continue;
        }
        if let Some(obs) = observe(case, &repo_root) {
            observations.insert(case.id.clone(), obs);
        }
    }

    std::fs::create_dir_all(&out_dir).expect("create out dir");
    let payload = LegObservations {
        schema: 1,
        leg: AUTHORITY.into(),
        // The authority's engine is the reference every other leg is held to —
        // read from the linked crate, not passed in, so this leg cannot report an
        // engine it is not running.
        engine: Some(laterite_ags4_validator::ENGINE_FINGERPRINT.to_string()),
        cases: observations,
    };
    let path = out_dir.join(format!("{AUTHORITY}.json"));
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&payload).expect("serialize"),
    )
    .expect("write authority observations");
    eprintln!(
        "{}: {} cases -> {}",
        AUTHORITY,
        payload.cases.len(),
        path.display()
    );
}
