//! `lat merge <files...> --out <merged.ags>` — reconcile N deliveries of one
//! project into a single file (KEY-aware, argument-order recency, type-clash lattice).

use std::path::Path;
use std::process::exit;

use laterite_ags4_hostopts::Refusal;
use laterite_ags4_merge::{MergeError, MergeOpts, TranStamp, merge_parsed_in};
use laterite_ags4_parse::parse_bytes_lossless;
use laterite_ags4_validator::dict::{Dictionary, FALLBACK};
use laterite_ags4_validator::{CheckOptions, ValidatorError, resolve_dict_version, tran_ags_of};
use laterite_cliutil::Spinner;

use crate::cli::MergeArgs;
use crate::commands::common::{apply_dict_args, custom_delta, read_recode, refuse_excess_fields};

/// Merge `args.files` in order (last wins a KEY conflict) → `args.out`. The
/// dictionary is the `--dict` overlay when one is given, else the edition picked
/// from the newest file's `TRAN_AGS` (forced by `--dict-version`). `--json`
/// emits a `{warnings, revisions}` summary; otherwise a human summary. The merged
/// bytes always go to `--out`, so stdout stays clean.
pub fn run(args: &MergeArgs, json: bool, quiet: bool) -> ! {
    let opts = apply_dict_args(CheckOptions::default(), &args.dict);

    let recode = read_recode(args.recode.as_deref());

    let spinner = Spinner::start("merging...", quiet);
    let read = |p: &Path| match std::fs::read(p) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("error: {}: {e}", p.display());
            exit(3);
        }
    };
    // Lossless, as `lat read` is: a byte the encoding does not decode exits 4
    // as not AGS4 rather than being merged into the output as U+FFFD (#1382).
    let parsed: Vec<_> = args
        .files
        .iter()
        .map(|p| match parse_bytes_lossless(&read(p), opts.encoding) {
            Ok(pf) => pf,
            Err(e) => {
                eprintln!("error: {}: {}", p.display(), ValidatorError::from(e));
                exit(4);
            }
        })
        .collect();
    drop(spinner);
    refuse_excess_fields(
        &parsed.iter().collect::<Vec<_>>(),
        args.truncate_excess_fields,
    );

    // Edition from the LAST (newest) file's TRAN_AGS, forced by --dict-version —
    // unless --dict is given, whose overlay fixes its own base, as on `validate`.
    let custom = custom_delta(&opts);
    let dict = match &custom {
        Some(overlay) => Dictionary::layered(overlay),
        None => Dictionary::bundled(
            resolve_dict_version(
                opts.dict_version,
                parsed.last().and_then(tran_ags_of).as_deref(),
            )
            .map_or(FALLBACK, |(dv, _)| dv),
        ),
    };

    // All five `--tran-*` flags or none: the shared rule, in the shared place.
    // This was a hand-rolled issue+date match that let producer/recipient/status
    // default to empty — three REQUIRED headings, silently blank. Four-of-five is
    // now a usage error naming the missing flags, not a quietly incomplete file.
    // `ags` is left to merge, which knows the edition it resolved.
    let tran = match TranStamp::from_parts(
        args.tran_issue.clone(),
        args.tran_date.clone(),
        args.tran_producer.clone(),
        args.tran_recipient.clone(),
        args.tran_status.clone(),
        args.tran_description.clone(),
        args.tran_remarks.clone(),
    ) {
        Ok(t) => t,
        Err(e) => {
            // The sentence is `hostopts`', which the wheel's and the Node
            // `lat` print too; its first line is the stamp's own refusal.
            let missing: Vec<&str> = e.missing.iter().map(String::as_str).collect();
            eprintln!(
                "error: {}",
                Refusal::MergeTranIncomplete { missing: &missing }
            );
            // Usage, not data: the class every other bad argument takes, which
            // the other two launchers give it too (#1417). It was 2, outside
            // the documented 3 to 6.
            exit(5);
        }
    };

    let merge_opts = MergeOpts {
        on_type_clash: args.on_type_clash,
        on_missing_tran: args.on_missing_tran,
        edition: dict.version(),
        tran,
        dict_rows: args.dict_rows,
        row_order: args.row_order,
        on_code_case: args.on_code_case,
        recode,
        emit_mode: args.mode,
    };

    match merge_parsed_in(&parsed, &merge_opts, &dict) {
        Ok(res) => {
            if let Err(e) = std::fs::write(&args.out, &res.bytes) {
                eprintln!("error: writing {}: {e}", args.out.display());
                exit(3);
            }
            if json {
                // The two-key `{out, bytes}` wrapper is CLI-local (the engine is
                // never told the output path); the arrays serialise straight off
                // the engine structs, whose derive owns the wire shape (#542).
                let summary = serde_json::json!({
                    "out": args.out.display().to_string(),
                    "bytes": res.bytes.len(),
                    "warnings": res.warnings,
                    "revisions": res.revisions,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&summary).unwrap_or_default()
                );
            } else {
                println!(
                    "merged {} files → {} ({} bytes)",
                    parsed.len(),
                    args.out.display(),
                    res.bytes.len()
                );
                for w in &res.warnings {
                    println!("  warning [{}]: {}", w.kind, w.message);
                }
                if !res.revisions.is_empty() {
                    println!("  {} row revision(s):", res.revisions.len());
                    for r in &res.revisions {
                        println!(
                            "    {} {:?}: changed {:?} (from file[{}])",
                            r.group, r.key, r.changed, r.winner_file
                        );
                    }
                }
            }
            exit(0);
        }
        Err(MergeError::TypeConflict {
            group,
            heading,
            types,
        }) => {
            eprintln!("error: TYPE conflict in {group}.{heading}: files declared {types:?}");
            // Every way out, in ladder order — the ones that KEEP a number first.
            // Offering only the lossy ones would push every clash toward text,
            // which is exactly what laterite-dev#500 set out to stop.
            eprintln!(
                "hint: --on-type-clash promote  keeps the greatest precision when every code is \
                 nDP (e.g. 2DP + 5DP -> 5DP, coarser values zero-padded; no digit is changed)"
            );
            eprintln!(
                "hint: --on-type-clash coerce   promote, and a column declared X joins the typed \
                 column"
            );
            eprintln!(
                "hint: --on-type-clash widen    always finishes: U when every code is a number \
                 type, X (free text) otherwise; no value is rewritten"
            );
            eprintln!(
                "hint: --on-type-clash round    takes the coarsest precision when every code is \
                 nDP and rounds the finer values"
            );
            exit(6);
        }
        Err(MergeError::TypeUnsettled { mode, columns }) => {
            eprintln!(
                "error: --on-type-clash {} could not settle {} column(s); nothing was written \
                 and no column was turned to text",
                mode.as_str(),
                columns.len()
            );
            for c in &columns {
                eprintln!(
                    "  TYPE conflict in {}.{}: files declared {:?} ({})",
                    c.group, c.heading, c.types, c.reason
                );
            }
            eprintln!(
                "hint: --on-type-clash widen    always finishes: U when every code is a number \
                 type, X (free text) otherwise; no value is rewritten"
            );
            exit(6);
        }
        Err(MergeError::UnitConflict {
            group,
            heading,
            units,
        }) => {
            eprintln!("error: UNIT conflict in {group}.{heading}: files declared {units:?}");
            // Deliberately NO mode hint here: no mode absorbs a unit clash.
            // Offering one here would send the user in a circle (see laterite-dev#501).
            eprintln!(
                "hint: merge will not convert units, and no mode can absorb this; picking one \
                 would silently mislabel the other file's values. Reconcile the UNIT row in the \
                 source files, then merge."
            );
            exit(6);
        }
        Err(MergeError::MissingTran) => {
            eprintln!(
                "error: no transmission stamp supplied and --on-missing-tran error: the merged \
                 file is a new transmission and needs its own TRAN row"
            );
            // The remedy first, the escape hatch second — same order as the type
            // clash above, and for the same reason: the mode that keeps the file
            // valid should be the one a reader reaches for.
            eprintln!(
                "hint: --tran-issue/--tran-date/--tran-producer/--tran-recipient/--tran-status  \
                 write one merge TRAN describing this transmission (the inputs' ISNOs and dates \
                 are recorded in TRAN_REM)"
            );
            eprintln!(
                "hint: --on-missing-tran reconcile  merge TRAN like any other group and warn; \
                 each delivery's TRAN row survives, which is more than Rule 14 permits"
            );
            exit(6);
        }
        Err(e @ MergeError::Recode(_)) => {
            // The caller's argument, not the files: the usage-class code an
            // unknown mode token gets on the bindings.
            eprintln!("error: {e}");
            exit(5);
        }
        Err(e @ MergeError::KeyCollision { .. }) => {
            eprintln!("error: {e}");
            exit(6);
        }
        Err(MergeError::Emit(e)) => {
            eprintln!("error: emitting merged file: {e}");
            exit(6);
        }
    }
}
