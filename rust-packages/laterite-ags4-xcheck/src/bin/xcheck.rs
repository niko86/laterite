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
//! `xcheck` — the COMPARATOR of the cross-surface OUTPUT-VALUE gate (plan
//! `output/output-value-gate-plan.md` §2).
//!
//! Loads the case manifest + one observation file per leg and runs, in order:
//!   (i)   N-way equality across the legs a case declares;
//!   (ii)  LEAF AUTHORITY — the `rust-leaf` column is the reference, so a
//!         one-surface divergence still fails against it (drift #1b);
//!   (iii) absolute spec invariants: `emit_reparses` reparses each leg's
//!         emitted bytes with the SAME parse leaf every surface wraps, and
//!         `found_iff_selected` holds a `query` leg's not-found check to the
//!         rows its filter selects (#1444).
//!
//! A `refuse_*` case takes none of those paths: each leg is held to the case's
//! own `expect` through what that leg can report about a refusal (#1372).
//!
//! It does ZERO normalisation: JSON value equality, full stop. Every host-idiom
//! transform happens at the emitter edge, in that surface's own language, where
//! a reviewer can see it. A normaliser inside the comparator is where bugs hide
//! (strip a trailing CRLF "for robustness" and you have blinded the gate to the
//! very drift it exists to catch). Exits non-zero on any unexplained split.
//!
//!   xcheck --check <out-dir> [--register <file>] [--cases <dir>] [--repo-root <dir>]
//!          [--require-legs all|present | --leg-plan <file>] [--require-engines all]
//!          [--pr-subset]
//!
//! A split passes only when a row of the register of differences
//! (`surface-differences.json`, #1440) pins it, and a row whose difference is
//! gone fails the run too, so the register cannot hold a stale claim.
//!
//! The `--require-*` switches are the anti-rot set, and all are CI-only:
//! locally a missing leg or an unreported engine is a fact about your working
//! tree, but on a runner each means a surface silently dropped out of the
//! comparison while the run still printed OK. `--leg-plan` is the pull-request
//! form of `--require-legs all`: it requires the legs the plan says should have
//! run and prints each skipped leg with its reason, pass or fail.
//!
//! `--pr-subset` compares only the cases tagged `pr: true` (#1379), each held
//! to every rule a full run holds it to. It prints how many cases it skipped,
//! pass or fail, and it does not call a register row for a skipped case
//! stale, since the run never looked at that case.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[path = "../xcheck_shared.rs"]
mod shared;
use shared::{
    AUTHORITY, Case, FACADE, LegObservations, Observation, PR_SUBSET_FLAG, Refusal,
    VALUE_LIBRARY_LEGS, canonical, is_refusal_op, library_door, load_manifests, select_cases,
};

// --- refusal cases (#1372) -------------------------------------------
//
// A refusal is not an output value, and the legs cannot all say the same
// amount about one: `lat` has only its exit code. So these cases are not held
// to the authority column. Each leg is held to the case's own `expect`, through the
// part of it that leg can report — the rules #1360's owner rulings set.

/// What a leg can report about a refusal, and so what it is compared on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LegClass {
    /// Kind and exit code: the facade crate, Python, Node, and the browser
    /// engine, whose thrown errors carry both since #1298.
    Library,
    /// The exit code only: the three `lat` launchers.
    Cli,
}

/// Every leg a refusal case must account for, in `legs` or `cannot_run`.
const REFUSAL_LEGS: [&str; 7] = [
    FACADE,
    "python",
    "node",
    "wasm-engine",
    "cli-native",
    "cli-uvx",
    "cli-npx",
];

fn leg_class(leg: &str) -> Option<LegClass> {
    match leg {
        FACADE | "python" | "node" | "wasm-engine" => Some(LegClass::Library),
        "cli-native" | "cli-uvx" | "cli-npx" => Some(LegClass::Cli),
        _ => None,
    }
}

/// What is wrong with a refusal case's own declaration, before any leg is
/// read: a missing expectation, a leg dropped without a reason, a reason
/// nobody can see a use for. Each is a way for a leg to leave the comparison
/// silently, which is what the case schema exists to prevent.
fn refusal_case_problems(case: &Case) -> Vec<String> {
    let mut problems = Vec::new();
    match &case.expect {
        None => problems.push("a refusal case needs an `expect`".to_string()),
        Some(e) if !e.refused && (e.kind.is_some() || e.exit_code.is_some()) => problems.push(
            "`expect` says not refused but names a kind or exit code; a call that \
             succeeded has neither"
                .to_string(),
        ),
        Some(e) if e.refused && (e.kind.is_none() || e.exit_code.is_none()) => {
            problems.push("`expect` says refused but leaves out the kind or exit code".to_string());
        }
        Some(_) => {}
    }
    for leg in &case.legs {
        if leg_class(leg).is_none() {
            problems.push(format!("leg {leg:?} has no refusal comparison rule"));
        }
        if case.cannot_run.contains_key(leg) {
            problems.push(format!(
                "leg {leg:?} is both run and excused in `cannot_run`; drop one"
            ));
        }
    }
    for leg in REFUSAL_LEGS {
        let runs = case.legs.iter().any(|l| l == leg);
        match case.cannot_run.get(leg) {
            Some(reason) if reason.trim().is_empty() => problems.push(format!(
                "leg {leg:?} is in `cannot_run` with an empty reason"
            )),
            None if !runs => problems.push(format!(
                "leg {leg:?} neither runs this case nor says why in `cannot_run`"
            )),
            _ => {}
        }
    }
    for leg in case.cannot_run.keys() {
        if !REFUSAL_LEGS.contains(&leg.as_str()) {
            problems.push(format!(
                "`cannot_run` names {leg:?}, which is not a refusal leg"
            ));
        }
    }
    problems
}

/// What is wrong with a file-verb value case's library legs (#1440): the same
/// two ways out of the comparison a refusal case guards, for the library legs
/// alone. Its launcher legs are compared by value, as before.
fn library_case_problems(case: &Case) -> Vec<String> {
    let mut problems = Vec::new();
    let runs_library = case
        .legs
        .iter()
        .any(|l| leg_class(l) == Some(LegClass::Library));
    if runs_library && case.expect.is_none() {
        problems.push(
            "a value case run by library legs needs an `expect` for their outcome".to_string(),
        );
    }
    for leg in VALUE_LIBRARY_LEGS {
        let runs = case.legs.iter().any(|l| l == leg);
        match case.cannot_run.get(leg) {
            Some(_) if runs => problems.push(format!(
                "leg {leg:?} is both run and excused in `cannot_run`; drop one"
            )),
            Some(reason) if reason.trim().is_empty() => problems.push(format!(
                "leg {leg:?} is in `cannot_run` with an empty reason"
            )),
            None if !runs => problems.push(format!(
                "leg {leg:?} neither runs this case nor says why in `cannot_run`"
            )),
            _ => {}
        }
    }
    problems
}

/// Hold one leg's observation of a refusal case to the case's `expect`,
/// through what that leg can report. `Err` is the reason it does not match.
fn judge_refusal(case: &Case, leg: &str, obs: &Observation) -> Result<(), String> {
    let Some(expect) = &case.expect else {
        return Err("the case has no `expect`".into());
    };
    let Some(class) = leg_class(leg) else {
        return Err(format!("leg {leg:?} has no refusal comparison rule"));
    };
    let got: Refusal = match obs {
        Observation::Ok(v) => serde_json::from_value(v.clone())
            .map_err(|e| format!("not a refusal observation ({e})"))?,
        other => {
            return Err(format!(
                "observed {} instead of a refusal; a leg that cannot run a case says \
                 so in the case's `cannot_run`",
                obs_json(other)
            ));
        }
    };
    if got.refused != expect.refused {
        return Err(format!(
            "refused = {} but the case expects {}",
            got.refused, expect.refused
        ));
    }
    match class {
        LegClass::Library => {
            if got.kind != expect.kind {
                return Err(format!(
                    "kind {:?} but the case expects {:?}",
                    got.kind, expect.kind
                ));
            }
            if got.exit_code != expect.exit_code {
                return Err(format!(
                    "exit code {:?} but the case expects {:?}",
                    got.exit_code, expect.exit_code
                ));
            }
        }
        LegClass::Cli => {
            if got.kind.is_some() {
                return Err(format!(
                    "a `lat` leg reported kind {:?}; it has only an exit code, so the \
                     emitter invented one",
                    got.kind
                ));
            }
            if got.exit_code != expect.exit_code {
                return Err(format!(
                    "exit code {:?} but the case expects {:?}",
                    got.exit_code, expect.exit_code
                ));
            }
        }
    }
    Ok(())
}

// --- the register of differences (surface-differences.json) ----------
//
// Surfaces agree by default, so a split is a failure unless a row records it.
// The register is shared by every gate that compares surfaces; this one reads
// only the rows it holds (`held_by: "xcheck"`), says how many it left to the
// others, and leaves the schema and the known-bug budget to
// `tools/gen_surface_differences.py --check`, which runs on every PR.

/// The gate this comparator is, in the register's `held_by` vocabulary.
const HELD_BY: &str = "xcheck";

#[derive(Deserialize, Debug, Default)]
struct Register {
    #[serde(default)]
    rows: Vec<Row>,
}

#[derive(Deserialize, Debug)]
struct Row {
    id: String,
    held_by: String,
    /// The case that reproduces the difference; `None` only on a row no gate
    /// holds yet.
    #[serde(default)]
    case: Option<String>,
    /// Leg → the FULL observation this row pins (`{"ok": …}` / `{"err": …}`),
    /// or the refusal a leg reports. The leg is still COMPARED, just to this
    /// second value instead of the reference, so a row can never hide a *new*
    /// wrong value.
    #[serde(default)]
    outcomes: BTreeMap<String, serde_json::Value>,
    verdict: String,
}

impl Register {
    fn load(path: &Path) -> Result<Self, String> {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))
    }

    /// The row of this gate that pins `leg` of `case`, as (row index, outcome).
    fn find(&self, case: &str, leg: &str) -> Option<(usize, &serde_json::Value)> {
        self.rows.iter().enumerate().find_map(|(i, r)| {
            (r.held_by == HELD_BY && r.case.as_deref() == Some(case))
                .then(|| r.outcomes.get(leg).map(|v| (i, v)))
                .flatten()
        })
    }
}

// --- which legs should have run (#1440) ------------------------------
//
// A pull request runs the legs whose own paths it changed, and every leg when
// a shared path changed (`tools/xcheck/leg_plan.py`). The plan says which, and
// why, so a leg that was not built reads as skipped-with-a-reason on every run
// rather than as a pass, and a leg that should have run and did not is a
// failure.

#[derive(Deserialize, Debug, Clone)]
struct PlannedLeg {
    run: bool,
    why: String,
}

#[derive(Deserialize, Debug, Clone, Default)]
struct LegPlan {
    legs: BTreeMap<String, PlannedLeg>,
}

/// What the run requires of a declared leg that produced no observation.
#[derive(Debug, Clone, Default)]
enum Required {
    /// Local runs: a missing leg is a fact about your working tree.
    #[default]
    Present,
    /// `--require-legs all`: every declared leg.
    All,
    /// `--leg-plan`: the legs the plan says should have run.
    Plan(LegPlan),
}

// --- failures --------------------------------------------------------

struct Failure {
    case: String,
    kind: &'static str,
    detail: String,
}

fn obs_json(o: &Observation) -> serde_json::Value {
    serde_json::to_value(o).expect("observation serialises")
}

/// The char index where two serialised observations first differ (their common
/// length when one is a prefix of the other).
fn first_divergence(a: &str, b: &str) -> usize {
    a.chars()
        .zip(b.chars())
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| a.chars().count().min(b.chars().count()))
}

/// A ~160-char window over `s` positioned so `at` is inside it, elided with `…`
/// on whichever side is cut.
///
/// Deliberately NOT a head-truncation. Two long observations that agree for their
/// first 160 chars — a `read --json` render whose only drift is a non-ASCII cell
/// halfway down — print as two IDENTICAL prefixes under a head-cut, directly
/// beneath the word "split". A failure message that shows the matching part is
/// worse than none: it reads as a false alarm and costs the reader the trust the
/// gate exists to earn.
fn window(s: &str, at: usize) -> String {
    const WIDTH: usize = 160;
    const LEAD: usize = 40; // context BEFORE the divergence; the rest trails it
    let n = s.chars().count();
    if n <= WIDTH {
        return s.to_string();
    }
    let start = at.saturating_sub(LEAD).min(n.saturating_sub(WIDTH));
    let body: String = s.chars().skip(start).take(WIDTH).collect();
    let head = if start > 0 { "…" } else { "" };
    let tail = if start + WIDTH < n { "…" } else { "" };
    format!("{head}{body}{tail}")
}

/// Render a split pair with both windows on the first differing char, so the
/// reader sees the DIFFERENCE rather than the shared prefix.
fn split_detail(leg: &str, obs: &Observation, ref_leg: &str, ref_obs: &Observation) -> String {
    let (a, b) = (obs_json(obs).to_string(), obs_json(ref_obs).to_string());
    let at = first_divergence(&a, &b);
    format!(
        "first differ at char {at}: {leg} = {} but {ref_leg} = {}",
        window(&a, at),
        window(&b, at)
    )
}

/// How a run is configured, beyond its inputs.
#[derive(Debug, Clone, Default)]
struct Opts {
    required: Required,
    require_engines: bool,
    pr_subset: bool,
    repo_root: PathBuf,
}

/// What a run found: the failures, and the lines it prints pass or fail
/// (what it skipped, and why), so a narrow run cannot read like a full one.
#[derive(Default)]
struct Verdict {
    failures: Vec<Failure>,
    notes: Vec<String>,
    cases: usize,
}

/// Compare every leg's observations of the selected cases, holding each split
/// to the register. Pure over its inputs, so the gate's failure modes can be
/// planted in a test.
#[allow(clippy::too_many_lines)]
fn judge(
    every_case: &[Case],
    legs: &BTreeMap<String, LegObservations>,
    register: &Register,
    opts: &Opts,
) -> Verdict {
    let (cases, skipped_cases) = select_cases(every_case.to_vec(), opts.pr_subset);
    let selected: BTreeSet<&str> = cases.iter().map(|c| c.id.as_str()).collect();
    // The cases this run did not look at. Only a case that exists and was left
    // out is here: a row naming a case nobody has stays staleness-checked in
    // either mode, since no run could ever use it.
    let skipped_ids: BTreeSet<&str> = every_case
        .iter()
        .map(|c| c.id.as_str())
        .filter(|id| !selected.contains(id))
        .collect();

    let mut v = Verdict {
        cases: cases.len(),
        ..Verdict::default()
    };
    let failures = &mut v.failures;
    // (row index, leg) of every pinned outcome a split actually used.
    let mut used: BTreeSet<(usize, String)> = BTreeSet::new();

    // --- were these legs even comparable? --------------------------------
    //
    // Runs BEFORE any case comparison, because it changes what a pass means. A
    // leg running a different engine can agree on every case and still be
    // reporting about software nobody shipped — half these legs read a built
    // artefact (`wasm-engine` a wasm-pack output, `cli-npx` a tsup dist, `python`
    // an installed wheel), and a stale one usually agrees. The identity is what
    // separates "the surfaces agree" from "the surfaces were rebuilt".
    //
    // A MISMATCH is a hard failure and is never a register row: there is no
    // finding to triage, because the comparison it would appear in did not
    // happen between the things it claims.
    let reference_engine = legs.get(AUTHORITY).and_then(|o| o.engine.clone());
    let mut silent_legs: Vec<&str> = Vec::new();
    match &reference_engine {
        None => {
            // The authority not reporting is a wiring failure, not a gap: it reads
            // the constant out of the crate it links.
            if legs.contains_key(AUTHORITY) {
                failures.push(Failure {
                    case: "(engine)".into(),
                    kind: "engine-unknown",
                    detail: format!(
                        "the {AUTHORITY} leg reported no engine fingerprint — every other \
                         leg is compared against it, so there is nothing to compare to"
                    ),
                });
            } else if opts.require_engines {
                // A full run would also report the authority's cases missing,
                // but a PR subset lists none of them, so this is the only line
                // that says no leg's engine was checked.
                failures.push(Failure {
                    case: "(engine)".into(),
                    kind: "engine-unknown",
                    detail: format!(
                        "no {AUTHORITY} observations, so no leg's engine could be checked \
                         against it — run emit-cases into this directory"
                    ),
                });
            }
        }
        Some(reference) => {
            for (name, obs) in legs {
                match &obs.engine {
                    Some(got) if got == reference => {}
                    Some(got) => failures.push(Failure {
                        case: "(engine)".into(),
                        kind: "engine-mismatch",
                        detail: format!(
                            "leg {name:?} is running engine {got} but {AUTHORITY} is running \
                             {reference} — every case this leg agreed on was compared against \
                             a different build. Rebuild the leg's artefact; do NOT add a \
                             register row, it would record agreement that was never tested"
                        ),
                    }),
                    None => silent_legs.push(name.as_str()),
                }
            }
        }
    }
    if !silent_legs.is_empty() {
        // Named, not swallowed. A gate that quietly checked five of eight legs
        // looks exactly like one that checked all eight.
        v.notes.push(format!(
            "{} leg(s) reported no engine fingerprint and were NOT identity-checked: {}",
            silent_legs.len(),
            silent_legs.join(", ")
        ));
        // ...and in CI, naming it is not enough. `--require-engines all` is the
        // same anti-rot switch as `--require-legs all`, one level down: locally a
        // leg that cannot answer is a fact about your working tree, but on a runner
        // it means a surface stopped reporting and every case it "agreed" on was
        // never actually held to the authority's build. Silence there is the exact
        // shape of a gate disarming itself, which is what the warning above is for
        // and what this makes fatal.
        if opts.require_engines {
            for name in &silent_legs {
                failures.push(Failure {
                    case: "(engine)".into(),
                    kind: "engine-unreported",
                    detail: format!(
                        "leg {name:?} reported no engine fingerprint — its cases were \
                         compared but never identity-checked, so this run cannot say \
                         they were compared against the same build. Give the leg a door \
                         to report through; do NOT add a register row, it would record \
                         agreement that was never tested"
                    ),
                });
            }
        }
    }

    // The legs the plan skipped, printed pass or fail: a leg that was not
    // built must read as skipped, never as agreeing.
    if let Required::Plan(plan) = &opts.required {
        for (leg, p) in &plan.legs {
            if !p.run {
                v.notes.push(format!("leg {leg} skipped: {}", p.why));
            }
        }
    }

    // Each case's reference observation, kept for the cross-path equivalence pass
    // (`equivalent_to`): two DIFFERENT ops that should produce the same bytes
    // (e.g. `build_ags4` vs an Excel round-trip).
    let mut case_ref: BTreeMap<String, Observation> = BTreeMap::new();

    for case in &cases {
        // Gather each declared leg's observation (if the leg's file is present
        // and it recorded this case).
        let mut present: BTreeMap<&str, &Observation> = BTreeMap::new();
        for leg in &case.legs {
            if let Some(obs) = legs.get(leg).and_then(|o| o.cases.get(&case.id)) {
                present.insert(leg.as_str(), obs);
                continue;
            }
            // A declared leg that should have produced an observation and did
            // not is a HARD failure — that is what stops a leg silently
            // self-skipping in CI (the ags4-perf fate).
            let missing = match &opts.required {
                Required::Present => None,
                Required::All => Some(format!("leg {leg:?} produced no observation")),
                Required::Plan(plan) => match plan.legs.get(leg) {
                    Some(p) if p.run => Some(format!(
                        "leg {leg:?} should have run ({}) and produced no observation",
                        p.why
                    )),
                    Some(_) => None,
                    None => Some(format!(
                        "the leg plan does not say whether leg {leg:?} runs, so its \
                         absence cannot be told from a skip"
                    )),
                },
            };
            if let Some(detail) = missing {
                failures.push(Failure {
                    case: case.id.clone(),
                    kind: "missing-leg",
                    detail,
                });
            }
        }
        if is_refusal_op(&case.op) {
            for problem in refusal_case_problems(case) {
                failures.push(Failure {
                    case: case.id.clone(),
                    kind: "refusal-case",
                    detail: problem,
                });
            }
            for leg in case.cannot_run.keys() {
                if legs
                    .get(leg)
                    .is_some_and(|o| o.cases.contains_key(&case.id))
                {
                    failures.push(Failure {
                        case: case.id.clone(),
                        kind: "refusal-case",
                        detail: format!(
                            "leg {leg:?} ran this case although `cannot_run` says it cannot; \
                             drop the stale reason and list the leg"
                        ),
                    });
                }
            }
            for (leg, obs) in &present {
                let Err(why) = judge_refusal(case, leg, obs) else {
                    continue;
                };
                match register.find(&case.id, leg) {
                    Some((i, pinned)) if *pinned == obs_json(obs) => {
                        used.insert((i, (*leg).to_string()));
                    }
                    _ => failures.push(Failure {
                        case: case.id.clone(),
                        kind: "refusal",
                        detail: format!(
                            "{leg}: {why} — observed {}; no register row records it",
                            obs_json(obs)
                        ),
                    }),
                }
            }
            continue;
        }

        // A file verb's value case: its library legs are held to the case's
        // `expect` through what they report (kind and exit code), and only its
        // launcher legs go on to the value comparison below.
        if library_door(&case.op).is_some() {
            for problem in library_case_problems(case) {
                failures.push(Failure {
                    case: case.id.clone(),
                    kind: "library-case",
                    detail: problem,
                });
            }
            present.retain(|leg, obs| {
                if leg_class(leg) != Some(LegClass::Library) {
                    return true;
                }
                if let Err(why) = judge_refusal(case, leg, obs) {
                    match register.find(&case.id, leg) {
                        Some((i, pinned)) if *pinned == obs_json(obs) => {
                            used.insert((i, (*leg).to_string()));
                        }
                        _ => failures.push(Failure {
                            case: case.id.clone(),
                            kind: "library",
                            detail: format!(
                                "{leg}: {why} — observed {}; no register row records it",
                                obs_json(obs)
                            ),
                        }),
                    }
                }
                false
            });
        }

        if present.is_empty() {
            continue;
        }

        // (i)+(ii) leaf authority (subsumes N-way when the authority is present:
        // every leg == rust-leaf ⇒ every leg == every leg). If the authority
        // didn't run, the reference is the first present leg that no register
        // row names for this case. A leg a row names differs by design from
        // the legs that agree, so it cannot stand for them, and since the leg
        // plan (`tools/xcheck/leg_plan.py`, #1440) a PR runs only the legs it
        // touched, so the legs that agree may all be skipped (#1472). In a full
        // run this is the first present leg: a row on that leg never reproduces.
        let reference = present.get(AUTHORITY).map(|o| (AUTHORITY, *o)).or_else(|| {
            present
                .iter()
                .find(|(leg, _)| register.find(&case.id, leg).is_none())
                .map(|(l, o)| (*l, *o))
        });
        // With no such leg, every leg that ran carries a row and each is held
        // to the value its row pins.
        let (_, first) = present.iter().next().unwrap();
        case_ref.insert(
            case.id.clone(),
            reference.map_or(*first, |(_, o)| o).clone(),
        );
        for (leg, obs) in &present {
            if let Some((ref_leg, ref_obs)) = reference
                && (*leg == ref_leg || *obs == ref_obs)
            {
                continue;
            }
            // A split. Does a register row record it?
            match register.find(&case.id, leg) {
                Some((i, pinned)) if *pinned == obs_json(obs) => {
                    used.insert((i, (*leg).to_string()));
                }
                _ => failures.push(Failure {
                    case: case.id.clone(),
                    kind: "split",
                    detail: match reference {
                        Some((ref_leg, ref_obs)) => format!(
                            "{}; no register row records it",
                            split_detail(leg, obs, ref_leg, ref_obs)
                        ),
                        None => format!(
                            "{leg} = {} but its register row pins another value, and no leg \
                             without a row ran to tell a gone difference from a new one",
                            obs_json(obs)
                        ),
                    },
                }),
            }
        }

        // (iii) absolute invariants. Never a register row.
        for inv in &case.invariants {
            // `at()`'s not-found check reads the file's cells in Rust; the
            // filter is SQL the engine runs. The two statements of one rule
            // are held together here, on every leg: a value warns as not
            // found exactly when a filter on it alone selects no row (#1444).
            if inv == "found_iff_selected" {
                for (leg, obs) in &present {
                    let Observation::Ok(v) = obs else { continue };
                    let problem = match found_disagreements(v) {
                        None => "records no `found` list".to_string(),
                        Some(at) if at.is_empty() => continue,
                        Some(at) => format!(
                            "warned of a value it selected rows for, or selected none for a \
                             value it found, at values {at:?}"
                        ),
                    };
                    failures.push(Failure {
                        case: case.id.clone(),
                        kind: "invariant",
                        detail: format!("found_iff_selected: {leg} {problem}"),
                    });
                }
            }
            if inv == "emit_reparses" {
                let Some(fixture) = case.input.fixture.as_ref() else {
                    continue;
                };
                let input_bytes = std::fs::read(opts.repo_root.join(fixture)).unwrap_or_default();
                let input_text = String::from_utf8_lossy(&input_bytes);
                let expected = match canonical(&input_text) {
                    Ok(c) => c,
                    Err(e) => {
                        failures.push(Failure {
                            case: case.id.clone(),
                            kind: "invariant",
                            detail: format!("emit_reparses: input {fixture} did not parse: {e}"),
                        });
                        continue;
                    }
                };
                for (leg, obs) in &present {
                    let Observation::Ok(serde_json::Value::String(emitted)) = obs else {
                        continue; // err/absent/non-string: nothing to re-parse
                    };
                    match canonical(emitted) {
                        Ok(got) if got == expected => {}
                        Ok(_) => failures.push(Failure {
                            case: case.id.clone(),
                            kind: "invariant",
                            detail: format!(
                                "emit_reparses: {leg}'s output re-parses to a different group/row shape than the input"
                            ),
                        }),
                        Err(e) => failures.push(Failure {
                            case: case.id.clone(),
                            kind: "invariant",
                            detail: format!("emit_reparses: {leg}'s output did not re-parse: {e}"),
                        }),
                    }
                }
            }
        }
    }

    // (iv) declared cross-path equivalence. A case may assert its bytes equal a
    // SIBLING case's — two different ops that should agree (`build_ags4` bytes vs
    // an Excel round-trip). This is the one bug class N-way surface equality is
    // structurally blind to: each formatter is one shared Rust fn called
    // identically by every surface, so every leg agrees with itself forever while
    // the two PATHS disagree. A divergence is pinned with the sentinel leg
    // `@equivalent_to` (verdict `by-design` — the Excel round-trip's lossy 3SF
    // formatting is accepted, gated at the formatter level by laterite-dev#517).
    for case in &cases {
        let Some(target) = &case.equivalent_to else {
            continue;
        };
        if skipped_ids.contains(target.as_str()) {
            // The subset left the sibling out, so the equivalence would pass
            // by never being compared.
            failures.push(Failure {
                case: case.id.clone(),
                kind: "equivalence",
                detail: format!(
                    "declared equivalent to `{target}`, which is not tagged `pr: true`; \
                     tag both or neither"
                ),
            });
            continue;
        }
        let (Some(b), Some(a)) = (case_ref.get(&case.id), case_ref.get(target)) else {
            // A side is absent; the missing-leg check already accounts for it.
            continue;
        };
        if a == b {
            continue;
        }
        match register.find(&case.id, "@equivalent_to") {
            Some((i, pinned)) if *pinned == obs_json(b) => {
                used.insert((i, "@equivalent_to".to_string()));
            }
            _ => failures.push(Failure {
                case: case.id.clone(),
                kind: "equivalence",
                detail: format!(
                    "output differs from `{target}` (declared equivalent): {}; no register \
                     row records it",
                    split_detail("this", b, target, a)
                ),
            }),
        }
    }

    // Staleness: a row whose difference is gone is dead weight, and a false
    // statement on the docs page if it is user-facing — so a fix PR is FORCED to
    // delete its own row (a visible burn-down). An outcome for a case this run
    // skipped, or for a leg the plan skipped, had no chance to pin anything, so
    // it is left to a run that took it rather than called stale here.
    let mut unjudged = 0usize;
    let mut elsewhere: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, row) in register.rows.iter().enumerate() {
        if row.held_by != HELD_BY {
            *elsewhere.entry(row.held_by.as_str()).or_default() += 1;
            continue;
        }
        let Some(case) = row.case.as_deref() else {
            failures.push(Failure {
                case: format!("(row {})", row.id),
                kind: "stale-row",
                detail: "an xcheck row names no case, so nothing can reproduce it".into(),
            });
            continue;
        };
        for leg in row.outcomes.keys() {
            let leg_skipped = matches!(
                &opts.required,
                Required::Plan(plan) if plan.legs.get(leg).is_some_and(|p| !p.run)
            );
            if skipped_ids.contains(case) || leg_skipped {
                unjudged += 1;
                continue;
            }
            if !used.contains(&(i, leg.clone())) {
                failures.push(Failure {
                    case: case.to_string(),
                    kind: "stale-row",
                    detail: format!(
                        "register row {:?} (leg {leg:?}, verdict {:?}) did not reproduce — \
                         the difference is gone: delete the row, or fix its outcome",
                        row.id, row.verdict
                    ),
                });
            }
        }
    }
    // Printed pass or fail: the rows this gate does not read are held by
    // another gate, or by none.
    let others: Vec<String> = elsewhere.iter().map(|(g, n)| format!("{g} {n}")).collect();
    v.notes.push(format!(
        "register: {} row outcome(s) held here not judged this run (case or leg skipped); \
         rows held elsewhere, not read here: {}",
        unjudged,
        if others.is_empty() {
            "none".to_string()
        } else {
            others.join(", ")
        }
    ));

    if opts.pr_subset {
        // Printed pass or fail: a subset run that hid how much it left out
        // would read exactly like a full one.
        v.notes.push(format!(
            "{PR_SUBSET_FLAG}: {} tagged case(s) checked, {skipped_cases} untagged case(s) skipped",
            cases.len()
        ));
    }
    v
}

fn main() {
    let mut out_dir = PathBuf::from("output/xcheck");
    let mut register_path = PathBuf::from("surface-differences.json");
    let mut cases_dir = PathBuf::from("rust-packages/laterite-ags4-xcheck/cases");
    let mut opts = Opts {
        repo_root: PathBuf::from("."),
        ..Opts::default()
    };
    let mut plan_path: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--check" => out_dir = args.next().map(PathBuf::from).expect("--check <dir>"),
            "--register" => {
                register_path = args.next().map(PathBuf::from).expect("--register <file>");
            }
            "--cases" => cases_dir = args.next().map(PathBuf::from).expect("--cases <dir>"),
            "--repo-root" => {
                opts.repo_root = args.next().map(PathBuf::from).expect("--repo-root <dir>");
            }
            "--require-legs" => {
                if args.next().as_deref() == Some("all") {
                    opts.required = Required::All;
                }
            }
            "--leg-plan" => plan_path = args.next().map(PathBuf::from),
            "--require-engines" => {
                opts.require_engines = args.next().as_deref() == Some("all");
            }
            PR_SUBSET_FLAG => opts.pr_subset = true,
            other => {
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
        }
    }

    let fail = |msg: String| -> ! {
        eprintln!("xcheck: {msg}");
        std::process::exit(2);
    };
    if let Some(p) = plan_path {
        if matches!(opts.required, Required::All) {
            fail("--leg-plan and --require-legs all name two different requirements".into());
        }
        let text = std::fs::read_to_string(&p)
            .unwrap_or_else(|e| fail(format!("read {}: {e}", p.display())));
        let plan: LegPlan = serde_json::from_str(&text)
            .unwrap_or_else(|e| fail(format!("parse {}: {e}", p.display())));
        opts.required = Required::Plan(plan);
    }
    let every_case = load_manifests(&cases_dir).unwrap_or_else(|e| fail(e));
    let register = Register::load(&register_path).unwrap_or_else(|e| fail(e));

    // Load every leg's observation file that exists. A leg's file is looked up
    // once, by the set of leg names any case declares — plus the authority,
    // always: every leg's engine is held to its fingerprint, and no tagged
    // case lists it, so a PR run would otherwise lose that check without a word.
    let mut all_legs: BTreeSet<String> = every_case
        .iter()
        .flat_map(|c| c.legs.iter().cloned())
        .collect();
    all_legs.insert(AUTHORITY.to_string());
    let mut legs: BTreeMap<String, LegObservations> = BTreeMap::new();
    for leg in &all_legs {
        let p = out_dir.join(format!("{leg}.json"));
        if let Ok(text) = std::fs::read_to_string(&p) {
            match serde_json::from_str::<LegObservations>(&text) {
                Ok(o) => {
                    legs.insert(leg.clone(), o);
                }
                Err(e) => fail(format!("parse {}: {e}", p.display())),
            }
        } // an absent file is judged per case
    }

    let verdict = judge(&every_case, &legs, &register, &opts);
    for note in &verdict.notes {
        eprintln!("xcheck: {note}");
    }
    if verdict.failures.is_empty() {
        eprintln!(
            "xcheck: OK — {} case(s) across {} leg(s), no unexplained split",
            verdict.cases,
            legs.len()
        );
        return;
    }
    eprintln!("xcheck: {} FAILURE(S)", verdict.failures.len());
    for f in &verdict.failures {
        eprintln!("  [{}] {}: {}", f.kind, f.case, f.detail);
    }
    std::process::exit(1);
}

/// The positions in a `query` observation's `found` list where the not-found
/// check and the filter disagree: a value that warned yet selected rows, or
/// selected none yet did not warn. `None` where there is no such list.
fn found_disagreements(obs: &serde_json::Value) -> Option<Vec<usize>> {
    let found = obs["found"].as_array()?;
    Some(
        found
            .iter()
            .enumerate()
            .filter(|(_, f)| f["warned"].as_bool() != Some(f["rows"] == 0))
            .map(|(i, _)| i)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_iff_selected_names_each_value_the_check_and_the_filter_split_on() {
        let agree = serde_json::json!({"found": [
            {"warned": false, "rows": 2}, {"warned": true, "rows": 0}
        ]});
        assert_eq!(found_disagreements(&agree), Some(vec![]));
        // Planted: warned yet selected, and found yet selected nothing.
        let split = serde_json::json!({"found": [
            {"warned": true, "rows": 1}, {"warned": false, "rows": 0},
            {"warned": false, "rows": 3}
        ]});
        assert_eq!(found_disagreements(&split), Some(vec![0, 1]));
        assert_eq!(found_disagreements(&serde_json::json!({"rows": []})), None);
    }

    #[test]
    fn first_divergence_finds_the_differing_char_and_the_prefix_boundary() {
        assert_eq!(first_divergence("abcX", "abcY"), 3);
        // One a prefix of the other: the divergence is where the shorter ends.
        assert_eq!(first_divergence("abc", "abcdef"), 3);
        assert_eq!(first_divergence("same", "same"), 4);
    }

    #[test]
    fn a_split_beyond_the_window_still_shows_the_difference() {
        // The regression this guards: two renders agreeing for 300 chars and
        // differing after. A head-truncation printed two IDENTICAL excerpts.
        let a = format!("{}CAFÉ{}", "x".repeat(300), "y".repeat(300));
        let b = format!("{}CAF?{}", "x".repeat(300), "y".repeat(300));
        let at = first_divergence(&a, &b);
        let (wa, wb) = (window(&a, at), window(&b, at));
        assert_ne!(wa, wb, "the two windows must not print identically");
        assert!(wa.contains('É') && wb.contains('?'));
    }

    #[test]
    fn a_short_observation_is_shown_whole_and_unelided() {
        let s = "{\"ok\":\"BH01\"}";
        assert_eq!(window(s, 0), s);
    }

    /// A refusal case that runs every refusal leg.
    fn refusal_case(extra: &serde_json::Value) -> Case {
        let mut v = serde_json::json!({
            "id": "refuse.read.x",
            "op": "refuse_read",
            "input": {"fixture": "x.ags"},
            "legs": REFUSAL_LEGS,
            "expect": {"refused": true, "kind": "not_ags4", "exit_code": 4}
        });
        if let (Some(base), Some(add)) = (v.as_object_mut(), extra.as_object()) {
            for (k, val) in add {
                base.insert(k.clone(), val.clone());
            }
        }
        serde_json::from_value(v).expect("a case")
    }

    fn said(refused: bool, kind: Option<&str>, exit_code: Option<i32>) -> Observation {
        Observation::Ok(serde_json::json!({
            "refused": refused, "kind": kind, "exit_code": exit_code
        }))
    }

    #[test]
    fn a_library_leg_is_held_to_kind_and_exit_code() {
        let case = refusal_case(&serde_json::json!({}));
        assert!(judge_refusal(&case, "python", &said(true, Some("not_ags4"), Some(4))).is_ok());
        let wrong_kind = judge_refusal(&case, "python", &said(true, Some("bad_dict"), Some(4)));
        assert!(wrong_kind.unwrap_err().contains("kind"));
        let wrong_code = judge_refusal(&case, FACADE, &said(true, Some("not_ags4"), Some(6)));
        assert!(wrong_code.unwrap_err().contains("exit code"));
        let accepted = judge_refusal(&case, "node", &said(false, None, None));
        assert!(accepted.unwrap_err().contains("refused"));
    }

    #[test]
    fn a_cli_leg_is_held_to_its_exit_code_and_may_not_claim_a_kind() {
        let case = refusal_case(&serde_json::json!({}));
        assert!(judge_refusal(&case, "cli-npx", &said(true, None, Some(4))).is_ok());
        assert!(judge_refusal(&case, "cli-native", &said(true, None, Some(6))).is_err());
        let invented = judge_refusal(&case, "cli-uvx", &said(true, Some("not_ags4"), Some(4)));
        assert!(invented.unwrap_err().contains("only an exit code"));
    }

    /// The browser engine's errors carry a kind and an exit code (#1298), so it
    /// is held to both, as the library legs are: a refusal without either fails.
    #[test]
    fn the_browser_is_held_to_kind_and_exit_code() {
        let case = refusal_case(&serde_json::json!({}));
        let ok = said(true, Some("not_ags4"), Some(4));
        assert!(judge_refusal(&case, "wasm-engine", &ok).is_ok());
        assert!(judge_refusal(&case, "wasm-engine", &said(false, None, None)).is_err());
        let silent = judge_refusal(&case, "wasm-engine", &said(true, None, Some(4)));
        assert!(silent.unwrap_err().contains("kind"));
        let no_code = judge_refusal(&case, "wasm-engine", &said(true, Some("not_ags4"), None));
        assert!(no_code.unwrap_err().contains("exit code"));
        let wrong = judge_refusal(
            &case,
            "wasm-engine",
            &said(true, Some("invalid_argument"), Some(5)),
        );
        assert!(wrong.unwrap_err().contains("kind"));
    }

    #[test]
    fn a_leg_that_reports_absent_instead_of_a_refusal_fails() {
        let case = refusal_case(&serde_json::json!({}));
        let absent = Observation::Absent("no such verb".into());
        assert!(
            judge_refusal(&case, "node", &absent)
                .unwrap_err()
                .contains("cannot_run")
        );
    }

    #[test]
    fn a_leg_left_off_a_refusal_case_must_say_why() {
        let legs: Vec<&str> = REFUSAL_LEGS
            .iter()
            .copied()
            .filter(|l| *l != "wasm-engine")
            .collect();
        let silent = refusal_case(&serde_json::json!({"legs": legs}));
        let problems = refusal_case_problems(&silent);
        assert!(
            problems
                .iter()
                .any(|p| p.contains("\"wasm-engine\" neither runs")),
            "{problems:?}"
        );
        let excused = refusal_case(&serde_json::json!({
            "legs": legs, "cannot_run": {"wasm-engine": "no paths"}
        }));
        assert!(refusal_case_problems(&excused).is_empty());
        let blank = refusal_case(&serde_json::json!({
            "legs": legs, "cannot_run": {"wasm-engine": " "}
        }));
        assert!(refusal_case_problems(&blank)[0].contains("empty reason"));
    }

    #[test]
    fn a_refusal_case_without_an_expectation_or_with_a_misplaced_excuse_is_refused() {
        let mut no_expect = refusal_case(&serde_json::json!({}));
        no_expect.expect = None;
        assert!(refusal_case_problems(&no_expect)[0].contains("needs an `expect`"));
        let both = refusal_case(&serde_json::json!({"cannot_run": {"python": "why"}}));
        assert!(refusal_case_problems(&both)[0].contains("both run and excused"));
    }

    // --- the register gate, planted (#1440) --------------------------------

    /// One value case over two CLI legs, and the legs' observation files. Its
    /// op is not a file verb's, so no library leg is owed.
    fn value_case() -> Vec<Case> {
        vec![
            serde_json::from_value(serde_json::json!({
                "id": "read.json.x", "op": "rules_json", "input": {},
                "legs": ["cli-native", "cli-npx"]
            }))
            .expect("a case"),
        ]
    }

    fn observed(pairs: &[(&str, &str)]) -> BTreeMap<String, LegObservations> {
        pairs
            .iter()
            .map(|(leg, value)| {
                let obs: LegObservations = serde_json::from_value(serde_json::json!({
                    "schema": 1, "leg": leg,
                    "cases": {"read.json.x": {"ok": value}}
                }))
                .expect("observations");
                ((*leg).to_string(), obs)
            })
            .collect()
    }

    fn register(rows: &serde_json::Value) -> Register {
        serde_json::from_value(serde_json::json!({"rows": rows})).expect("a register")
    }

    fn kinds(v: &Verdict) -> Vec<&str> {
        v.failures.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn a_difference_with_no_row_fails() {
        let legs = observed(&[("cli-native", "A"), ("cli-npx", "B")]);
        let v = judge(
            &value_case(),
            &legs,
            &register(&serde_json::json!([])),
            &Opts::default(),
        );
        assert_eq!(kinds(&v), ["split"]);
        assert!(v.failures[0].detail.contains("no register row"));
    }

    #[test]
    fn a_row_that_pins_the_difference_passes_and_one_whose_difference_is_gone_fails() {
        let row = serde_json::json!([{
            "id": "npx-says-b", "held_by": "xcheck", "case": "read.json.x",
            "outcomes": {"cli-npx": {"ok": "B"}}, "verdict": "by-design"
        }]);
        let split = observed(&[("cli-native", "A"), ("cli-npx", "B")]);
        let held = judge(&value_case(), &split, &register(&row), &Opts::default());
        assert!(held.failures.is_empty(), "{:?}", kinds(&held));
        // The surfaces now agree: the row's difference is gone.
        let agreed = observed(&[("cli-native", "A"), ("cli-npx", "A")]);
        let stale = judge(&value_case(), &agreed, &register(&row), &Opts::default());
        assert_eq!(kinds(&stale), ["stale-row"]);
        // A row pinning a different wrong value does not hide a new one.
        let other = observed(&[("cli-native", "A"), ("cli-npx", "C")]);
        let new_wrong = judge(&value_case(), &other, &register(&row), &Opts::default());
        assert_eq!(kinds(&new_wrong), ["split", "stale-row"]);
    }

    #[test]
    fn rows_held_by_another_gate_are_counted_not_read() {
        let rows = serde_json::json!([
            {"id": "a", "held_by": "census", "case": "cli-verbs:x",
             "outcomes": {"cli-npx": "d"}, "verdict": "by-design"},
            {"id": "b", "held_by": "none", "case": null, "verdict": "by-design"}
        ]);
        let legs = observed(&[("cli-native", "A"), ("cli-npx", "A")]);
        let v = judge(&value_case(), &legs, &register(&rows), &Opts::default());
        assert!(v.failures.is_empty(), "{:?}", kinds(&v));
        assert!(
            v.notes.iter().any(|n| n.contains("census 1, none 1")),
            "{:?}",
            v.notes
        );
    }

    fn plan(legs: &serde_json::Value) -> Opts {
        Opts {
            required: Required::Plan(
                serde_json::from_value(serde_json::json!({"legs": legs})).expect("a plan"),
            ),
            ..Opts::default()
        }
    }

    #[test]
    fn a_leg_the_plan_runs_must_report_and_a_skipped_one_says_why() {
        let only_native = observed(&[("cli-native", "A")]);
        let reg = register(&serde_json::json!([]));
        let skipped = plan(&serde_json::json!({
            "cli-native": {"run": true, "why": "every leg: rust-packages/laterite-cli changed"},
            "cli-npx": {"run": false, "why": "nothing under rust-packages/laterite-node changed"}
        }));
        let v = judge(&value_case(), &only_native, &reg, &skipped);
        assert!(v.failures.is_empty(), "{:?}", kinds(&v));
        assert!(
            v.notes
                .iter()
                .any(|n| n
                    == "leg cli-npx skipped: nothing under rust-packages/laterite-node changed"),
            "{:?}",
            v.notes
        );
        let required = plan(&serde_json::json!({
            "cli-native": {"run": true, "why": "w"},
            "cli-npx": {"run": true, "why": "rust-packages/laterite-node/ts/cli.ts changed"}
        }));
        let v = judge(&value_case(), &only_native, &reg, &required);
        assert_eq!(kinds(&v), ["missing-leg"]);
        assert!(v.failures[0].detail.contains("should have run"));
        let unplanned = plan(&serde_json::json!({"cli-native": {"run": true, "why": "w"}}));
        let v = judge(&value_case(), &only_native, &reg, &unplanned);
        assert_eq!(kinds(&v), ["missing-leg"]);
        assert!(v.failures[0].detail.contains("does not say"));
    }

    #[test]
    fn a_row_for_a_leg_the_plan_skipped_is_not_called_stale() {
        let row = serde_json::json!([{
            "id": "npx-says-b", "held_by": "xcheck", "case": "read.json.x",
            "outcomes": {"cli-npx": {"ok": "B"}}, "verdict": "by-design"
        }]);
        let only_native = observed(&[("cli-native", "A")]);
        let skipped = plan(&serde_json::json!({
            "cli-native": {"run": true, "why": "w"},
            "cli-npx": {"run": false, "why": "not built"}
        }));
        let v = judge(&value_case(), &only_native, &register(&row), &skipped);
        assert!(v.failures.is_empty(), "{:?}", kinds(&v));
    }

    // --- the reference leg when the authority did not run (#1472) ----------

    fn group_codes_case() -> Vec<Case> {
        vec![
            serde_json::from_value(serde_json::json!({
                "id": "read.json.x", "op": "group_codes", "input": {},
                "legs": ["node", "python", "rust-facade", "wasm-engine"]
            }))
            .expect("a case"),
        ]
    }

    fn details(v: &Verdict) -> Vec<&str> {
        v.failures.iter().map(|f| f.detail.as_str()).collect()
    }

    fn facade_row() -> serde_json::Value {
        serde_json::json!([{
            "id": "facade-sets-aside", "held_by": "xcheck", "case": "read.json.x",
            "outcomes": {"rust-facade": {"ok": "PROJ,SAMP"}}, "verdict": "by-design"
        }])
    }

    #[test]
    fn a_leg_with_a_row_is_not_the_reference_when_the_plan_skipped_the_legs_before_it() {
        // #1471's first run: a PR under laterite-ags4-wasm/ skipped node and
        // python, which left the facade, whose by-design difference the row
        // records, as the first leg present.
        let legs = observed(&[
            ("rust-facade", "PROJ,SAMP"),
            ("wasm-engine", "PROJ,LOCA,SAMP"),
        ]);
        let wasm_only = plan(&serde_json::json!({
            "node": {"run": false, "why": "nothing under rust-packages/laterite-node/ changed"},
            "python": {"run": false, "why": "nothing under rust-packages/laterite-py/ changed"},
            "rust-facade": {"run": true, "why": "every PR"},
            "wasm-engine": {"run": true, "why": "rust-packages/laterite-ags4-wasm/ changed"}
        }));
        let v = judge(
            &group_codes_case(),
            &legs,
            &register(&facade_row()),
            &wasm_only,
        );
        assert!(v.failures.is_empty(), "{:?}", details(&v));
    }

    #[test]
    fn a_full_run_still_takes_the_first_leg_present_as_the_reference() {
        let legs = observed(&[
            ("node", "PROJ,LOCA,SAMP"),
            ("python", "PROJ,LOCA,SAMP"),
            ("rust-facade", "PROJ,SAMP"),
            ("wasm-engine", "PROJ,LOCA,SAMP"),
        ]);
        let v = judge(
            &group_codes_case(),
            &legs,
            &register(&facade_row()),
            &Opts::default(),
        );
        assert!(v.failures.is_empty(), "{:?}", details(&v));
        // The facade now agrees: its row's difference is gone.
        let agreed = observed(&[
            ("node", "PROJ,LOCA,SAMP"),
            ("python", "PROJ,LOCA,SAMP"),
            ("rust-facade", "PROJ,LOCA,SAMP"),
            ("wasm-engine", "PROJ,LOCA,SAMP"),
        ]);
        let stale = judge(
            &group_codes_case(),
            &agreed,
            &register(&facade_row()),
            &Opts::default(),
        );
        assert_eq!(kinds(&stale), ["stale-row"]);
    }

    #[test]
    fn a_leg_whose_row_is_all_that_ran_is_held_to_the_value_its_row_pins() {
        // #1473: a PR under packages/laterite/ ran python alone on a case whose
        // other legs were skipped, and python's row was called stale.
        let case = vec![
            serde_json::from_value(serde_json::json!({
                "id": "read.json.x", "op": "sql_rows", "input": {},
                "legs": ["node", "python"]
            }))
            .expect("a case"),
        ];
        let row = serde_json::json!([{
            "id": "python-runs-the-last", "held_by": "xcheck", "case": "read.json.x",
            "outcomes": {"python": {"ok": "b=2"}}, "verdict": "by-design"
        }]);
        let python_only = plan(&serde_json::json!({
            "node": {"run": false, "why": "nothing under rust-packages/laterite-node/ changed"},
            "python": {"run": true, "why": "packages/laterite/ changed"}
        }));
        let held = judge(
            &case,
            &observed(&[("python", "b=2")]),
            &register(&row),
            &python_only,
        );
        assert!(held.failures.is_empty(), "{:?}", details(&held));
        // Python's value moved: the row no longer pins it, with no other leg
        // there to say whether the difference is gone or new.
        let moved = judge(
            &case,
            &observed(&[("python", "a=1")]),
            &register(&row),
            &python_only,
        );
        assert_eq!(kinds(&moved), ["split", "stale-row"]);
    }

    // --- library legs on the file verbs' value cases (#1440) ----------------

    fn library_value_case(expect: &serde_json::Value) -> Vec<Case> {
        vec![
            serde_json::from_value(serde_json::json!({
                "id": "read.json.x", "op": "read_json", "input": {"fixture": "x.ags"},
                "legs": ["cli-native", "cli-npx", "python", "node", "wasm-engine"],
                "expect": expect
            }))
            .expect("a case"),
        ]
    }

    fn with_library(
        mut legs: BTreeMap<String, LegObservations>,
        python: &Observation,
    ) -> BTreeMap<String, LegObservations> {
        let ok = said(false, None, None);
        for (leg, obs) in [("python", python), ("node", &ok), ("wasm-engine", &ok)] {
            let mut o: LegObservations =
                serde_json::from_value(serde_json::json!({"schema": 1, "leg": leg, "cases": {}}))
                    .expect("observations");
            o.cases.insert("read.json.x".into(), obs.clone());
            legs.insert(leg.to_string(), o);
        }
        legs
    }

    #[test]
    fn a_library_leg_on_a_value_case_is_held_to_its_outcome_not_the_bytes() {
        let accepted = serde_json::json!({"refused": false, "kind": null, "exit_code": null});
        let cli = observed(&[("cli-native", "A"), ("cli-npx", "A")]);
        let reg = register(&serde_json::json!([]));
        let agree = with_library(cli.clone(), &said(false, None, None));
        let v = judge(
            &library_value_case(&accepted),
            &agree,
            &reg,
            &Opts::default(),
        );
        assert!(
            v.failures.is_empty(),
            "{:?}",
            v.failures.iter().map(|f| &f.detail).collect::<Vec<_>>()
        );
        // The Python binding refuses a file every launcher reads.
        let refused = with_library(cli, &said(true, Some("not_ags4"), Some(4)));
        let v = judge(
            &library_value_case(&accepted),
            &refused,
            &reg,
            &Opts::default(),
        );
        assert_eq!(kinds(&v), ["library"]);
        assert!(v.failures[0].detail.starts_with("python:"));
    }

    #[test]
    fn a_value_case_with_library_legs_needs_an_expectation_and_every_library_leg() {
        let mut no_expect = library_value_case(&serde_json::json!(null));
        no_expect[0].expect = None;
        let legs = with_library(observed(&[("cli-native", "A")]), &said(false, None, None));
        let v = judge(
            &no_expect,
            &legs,
            &register(&serde_json::json!([])),
            &Opts::default(),
        );
        assert!(kinds(&v).contains(&"library-case"), "{:?}", kinds(&v));
        let mut dropped = library_value_case(
            &serde_json::json!({"refused": false, "kind": null, "exit_code": null}),
        );
        dropped[0].legs.retain(|l| l != "wasm-engine");
        let v = judge(
            &dropped,
            &legs,
            &register(&serde_json::json!([])),
            &Opts::default(),
        );
        assert!(
            v.failures
                .iter()
                .any(|f| f.detail.contains("\"wasm-engine\" neither runs")),
            "{:?}",
            v.failures.iter().map(|f| &f.detail).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_divergence_at_the_very_end_is_not_windowed_off_the_edge() {
        // `start` is clamped so the window never runs past the string: a drift in
        // the LAST char (a missing trailing newline) must still be visible.
        let a = format!("{}A", "x".repeat(400));
        let b = format!("{}B", "x".repeat(400));
        let at = first_divergence(&a, &b);
        assert!(window(&a, at).contains('A') && window(&b, at).contains('B'));
    }
}
