//! `lat fix <file>` — mechanically repair via the shared `fix_document`, ported
//! from the pre-rework `run_fix`. Destination: the source (`--in-place`), an
//! explicit `--fix-out`, or a sibling `<file>.fixed.ags`. The old imperative
//! `--in-place`↔`--fix-out` check is now the clap `fixdest` `ArgGroup`.

use std::process::exit;

use laterite_ags4_validator::{
    CheckOptions, CodeRewrite, DateMismatchMode, FixError, SkippedRewrite, findings,
    fix_document_directed,
};
use laterite_cliutil::{Spinner, write_atomic};
use serde_json::json;

use crate::cli::FixArgs;
use crate::commands::common::{
    apply_dict_args, is_stdin, read_input, read_recode, refuse_stdin, shown, sibling_fixed_path,
};

/// Why a code rewrite is refused under a rule selection that leaves its rule
/// out. The libraries refuse it in their own registers; the wheel's and the
/// Node launcher's `lat fix` print this one, held equal by
/// `tools/xcheck/check_cli_content.py`.
const RECODE_LEFT_OUT: &str = "--recode / --on-code-case standard ask for an ABBR code \
     rewrite, which is a rule \"16\" repair, but --only / --exclude leave rule \"16\" out";

/// Why `--on-date-mismatch unit` is refused under a selection that leaves its
/// rule out. Held equal across the launchers as the sentence above is.
const UNIT_LEFT_OUT: &str = "--on-date-mismatch unit is a rule \"8\" repair, but --only / \
     --exclude leave rule \"8\" out";

/// Why `fix -` is refused with `--in-place`, and without `--fix-out`. Held
/// equal across the launchers as the sentences above are.
const IN_PLACE_STDIN: &str =
    "--in-place cannot be used with '-': there is no file to overwrite; give --fix-out <PATH>";
const NO_DEST_STDIN: &str =
    "fix needs --fix-out <PATH> to read '-': there is no file to write the repair beside";

/// One applied fix as the `--json` report carries it: the whole `Fix` serialised
/// (`{kind, label, rule, line, risk}`, serde `snake_case` — the shape the Node
/// `AppliedFix` and wasm fix payloads already use) minus the internal `edits` span
/// list, which a report consumer never needs. Built from `serde_json` so the CLI
/// crate needs no serde-derive dependency of its own.
fn applied_fix_json(f: &laterite_ags4_validator::fixes::Fix) -> serde_json::Value {
    let mut v = serde_json::to_value(f).unwrap_or(serde_json::Value::Null);
    if let Some(obj) = v.as_object_mut() {
        obj.remove("edits");
    }
    v
}

/// Safe fixes always; `--risky` also applies the intent-guessing ones. Exit 0 if
/// the repaired file is clean, 1 if findings remain that aren't mechanically
/// fixable (3/4/5 on read/parse/dict errors).
pub fn run(args: &FixArgs, json: bool, quiet: bool) -> ! {
    let opts = apply_dict_args(
        {
            let mut o = CheckOptions::default();
            o.include_warnings = true;
            o
        },
        &args.dict,
    );
    let rewrite = CodeRewrite {
        recode: read_recode(args.recode.as_deref()),
        on_code_case: args.on_code_case,
    };
    // A rule left out by --only / --exclude.
    let leaves_out = |rule: &str| {
        args.only
            .as_ref()
            .is_some_and(|only| !only.iter().any(|r| r == rule))
            || args.exclude.iter().flatten().any(|r| r == rule)
    };
    // Usage errors, before the file is read, in the order the libraries
    // refuse them: each asks for a repair the run itself rules out, which
    // would hand back the file untouched with no word why.
    if rewrite.is_requested() && leaves_out("16") {
        eprintln!("error: {RECODE_LEFT_OUT}");
        exit(5);
    }
    // The unit direction offers only risky fixes, so without --risky it could
    // do nothing.
    if let Some(why) = args.on_date_mismatch.refusal(args.risky) {
        eprintln!("error: {why}");
        exit(5);
    }
    if args.on_date_mismatch == DateMismatchMode::Unit && leaves_out("8") {
        eprintln!("error: {UNIT_LEFT_OUT}");
        exit(5);
    }
    // Stdin has no file to write beside or over, so the repair needs a
    // destination named. After the refusals above, before anything is read.
    let stdin = is_stdin(&args.file);
    if stdin && args.in_place {
        refuse_stdin(IN_PLACE_STDIN);
    }
    if stdin && args.fix_out.is_none() {
        refuse_stdin(NO_DEST_STDIN);
    }
    // What the report names the input: its path, or `<stdin>`.
    let path = shown(&args.file);
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");
    let spinner = Spinner::start(&format!("fixing {name}..."), quiet);

    let raw = match read_input(&args.file) {
        Ok(b) => b,
        Err(e) => {
            drop(spinner);
            eprintln!("error: {}: {e}", path.display());
            exit(3);
        }
    };
    let outcome = match fix_document_directed(
        &raw,
        &opts,
        args.risky,
        args.only.as_deref(),
        args.exclude.as_deref().unwrap_or_default(),
        &rewrite,
        args.on_date_mismatch,
    ) {
        Ok(o) => o,
        Err(FixError::Validator(e)) => {
            drop(spinner);
            eprintln!("error: {e}");
            exit(e.exit_code());
        }
        // A recode naming what the file does not have is the caller's
        // argument: the usage-class code `lat merge` gives it.
        Err(e @ FixError::Recode(_)) => {
            drop(spinner);
            eprintln!("error: {e}");
            exit(5);
        }
    };
    drop(spinner);

    let dest = if args.in_place {
        path.to_path_buf()
    } else if let Some(o) = args.fix_out.as_deref() {
        o.to_path_buf()
    } else {
        sibling_fixed_path(path)
    };
    if let Err(e) = write_atomic(&dest, &outcome.fixed) {
        eprintln!("error: writing {}: {e}", dest.display());
        exit(3);
    }

    let n_residual = findings::count(&outcome.residual);

    // --json: the machine-readable report replaces the human summary on stdout (the
    // file is written either way). Exit code is unchanged — 0 clean, 1 residual.
    if json {
        let applied: Vec<serde_json::Value> =
            outcome.applied.iter().map(applied_fix_json).collect();
        // `risky_available` is a human-only hint here: the Node `FixReport` has no
        // risky-count field to mirror, so keeping it out of the machine report is what
        // keeps `fix --json` byte-identical across the three launchers (laterite-dev#545).
        let mut report = json!({
            "file": path.display().to_string(),
            "dest": dest.display().to_string(),
            "applied": applied,
            "residual": n_residual,
        });
        // Only when a requested rewrite was left undone, so a run that asked
        // for none reports exactly what it always did.
        if !outcome.skipped.is_empty() {
            report["skipped"] = serde_json::to_value(&outcome.skipped).unwrap_or_default();
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
        exit(i32::from(n_residual != 0));
    }

    // Distinct fix kinds (serde snake_case names) for a one-line summary.
    let mut kinds: Vec<String> = outcome
        .applied
        .iter()
        .filter_map(|f| {
            serde_json::to_value(f.kind)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
        })
        .collect();
    kinds.sort();
    kinds.dedup();
    let n_applied = outcome.applied.len();
    if n_applied == 0 {
        println!("no fixes applicable → {}", dest.display());
    } else {
        println!(
            "applied {n_applied} fix(es) [{}] → {}",
            kinds.join(", "),
            dest.display()
        );
    }
    for s in &outcome.skipped {
        println!("{}", skipped_line(s));
    }
    if !args.risky && outcome.risky_available > 0 {
        println!(
            "{} more fixable with --risky (intent-guessing fixes withheld)",
            outcome.risky_available
        );
    }
    if n_residual == 0 {
        println!("{}: clean (0 findings)", dest.display());
        exit(0);
    }
    println!(
        "{}: {n_residual} finding(s) remain (not mechanically fixable)",
        dest.display()
    );
    exit(1);
}

/// One requested rewrite `fix` left undone, as the three launchers print it.
fn skipped_line(s: &SkippedRewrite) -> String {
    let codes: Vec<String> = s.codes.iter().map(|c| format!("{c:?}")).collect();
    format!(
        "left {} under {} as written: rewriting to {:?} would give two {} rows the KEY {:?}",
        codes.join(", "),
        s.heading,
        s.target,
        s.group,
        s.key.join("|")
    )
}
