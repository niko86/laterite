//! `lat diff <a> <b>` — the KEY-aware / type-aware revision delta (was `--diff`),
//! ported verbatim from the pre-rework `run_diff`.

use std::path::Path;
use std::process::exit;

use laterite_ags4_parse::parse_bytes_lossless;
use laterite_ags4_validator::dict::{Dictionary, FALLBACK};
use laterite_ags4_validator::{CheckOptions, ValidatorError, resolve_dict_version, tran_ags_of};
use laterite_cliutil::Spinner;

use crate::cli::DiffArgs;
use crate::commands::common::{apply_dict_args, custom_delta, refuse_excess_fields};

/// `a` (baseline) vs `b` (revision). `json` emits the full `RevisionDelta`;
/// otherwise a per-group summary. KEY headings come from the dictionary: the
/// `--dict` overlay when one is given, else the edition picked from the
/// revision's `TRAN_AGS` (forced by `--dict-version`).
pub fn run(args: &DiffArgs, json: bool, quiet: bool) -> ! {
    let opts = apply_dict_args(CheckOptions::default(), &args.dict);
    let (a, b) = (args.file.as_path(), args.other.as_path());
    let spinner = Spinner::start("diffing...", quiet);
    let read = |p: &Path| match std::fs::read(p) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("error: {}: {e}", p.display());
            exit(3);
        }
    };
    let raw_a = read(a);
    let raw_b = read(b);
    // Lossless, as `lat read` is: a byte the encoding does not decode exits 4
    // as not AGS4 rather than being compared as U+FFFD (#1382).
    let parse = |raw: &[u8], p: &Path| match parse_bytes_lossless(raw, opts.encoding) {
        Ok(pf) => pf,
        Err(e) => {
            eprintln!("error: {}: {}", p.display(), ValidatorError::from(e));
            exit(4);
        }
    };
    let pa = parse(&raw_a, a);
    let pb = parse(&raw_b, b);
    drop(spinner);
    refuse_excess_fields(&[&pa, &pb], args.truncate_excess_fields);

    // A custom dictionary fixes its own base (`--dict-version` chose it, if
    // anything did), so `TRAN_AGS` is not consulted — as `validate --dict`.
    let custom = custom_delta(&opts);
    let dict = match &custom {
        Some(overlay) => Dictionary::layered(overlay),
        None => Dictionary::bundled(
            resolve_dict_version(opts.dict_version, tran_ags_of(&pb).as_deref())
                .map_or(FALLBACK, |(dv, _)| dv),
        ),
    };
    // The cap bounds the rows listed in `--json`; the counts stay true totals.
    let delta = laterite_ags4_diff::diff_parsed(&pa, &pb, &dict, args.max_rows_per_group);

    if json {
        // The shared render, printed verbatim — the same string the other two
        // launchers print, so `--json` is byte-exact by construction (#542).
        println!("{}", laterite_ags4_diff::delta_json(&delta));
    } else {
        println!("{} → {}", a.display(), b.display());
        for g in &delta.groups {
            println!("  {:<6} +{} -{} ~{}", g.code, g.added, g.removed, g.changed);
        }
        if !delta.groups_added.is_empty() {
            println!("  groups added:   {}", delta.groups_added.join(", "));
        }
        if !delta.groups_removed.is_empty() {
            println!("  groups removed: {}", delta.groups_removed.join(", "));
        }
        println!(
            "  total: +{} added · −{} removed · ~{} changed",
            delta.total_added, delta.total_removed, delta.total_changed
        );
    }
    exit(0);
}
