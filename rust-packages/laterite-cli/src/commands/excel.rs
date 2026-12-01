//! `lat excel <in> <out>` — AGS4 ↔ XLSX (laterite-ags4-excel). Direction is inferred
//! from the output extension (`.xlsx` ⇒ export, `.ags` ⇒ import); `--export` /
//! `--import` force it when the extension is ambiguous.

use std::process::exit;

use laterite_ags4_core::ags4_codec::ReadOptions;
use laterite_ags4_core::error::CliError;

use crate::cli::ExcelArgs;

/// `Some(true)` = export (AGS4 → Excel), `Some(false)` = import, `None` =
/// ambiguous. Explicit `--export` / `--import` win; otherwise the output
/// extension decides (`.xlsx` ⇒ export, `.ags` ⇒ import).
fn direction(args: &ExcelArgs) -> Option<bool> {
    if args.export {
        return Some(true);
    }
    if args.import {
        return Some(false);
    }
    match args
        .output
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("xlsx") => Some(true),
        Some("ags") => Some(false),
        _ => None,
    }
}

pub fn run(args: &ExcelArgs) -> ! {
    // The converter reports a file it cannot open as a schema error (exit 6);
    // a missing file is exit 3 on every verb, so pre-check as `read` does.
    if !args.input.exists() {
        eprintln!("error: {}: not found", args.input.display());
        exit(3);
    }
    let Some(export) = direction(args) else {
        eprintln!(
            "error: can't infer direction from output {} — pass --export (→ .xlsx) or --import (→ .ags)",
            args.output.display()
        );
        exit(5);
    };

    let result = if export {
        laterite_ags4_excel::ags4_to_excel_with(
            &args.input,
            &args.output,
            None,
            ReadOptions::from_flags(args.recover_duplicate_headings, false),
        )
    } else {
        laterite_ags4_excel::excel_to_ags4(&args.input, &args.output, !args.no_format_numeric)
    };

    match result {
        Ok(s) => {
            eprintln!(
                "{} {} → {} ({} sheet(s), {} row(s))",
                if export { "exported" } else { "imported" },
                args.input.display(),
                args.output.display(),
                s.sheets_written,
                s.rows_written
            );
            for w in &s.warnings {
                eprintln!("  warning: {w}");
            }
            exit(0);
        }
        // The codec's words for this point at "recovery mode"; the flag has a
        // name here, and so does the repair.
        Err(CliError::DuplicateHeading { group, heading }) => {
            eprintln!(
                "error: {}",
                if args.recover_duplicate_headings {
                    suffix_taken_refusal(&group, &heading)
                } else {
                    repeated_heading_refusal(&group, &heading)
                }
            );
            exit(6);
        }
        Err(e) => {
            eprintln!("error: {e}");
            exit(e.exit_code());
        }
    }
}

/// Why a file holding a group that repeats a heading is not exported. The
/// wheel's and the Node launcher's `lat excel` print the same sentence, held
/// equal by `tools/xcheck/check_cli_content.py`.
fn repeated_heading_refusal(group: &str, heading: &str) -> String {
    format!(
        "group '{group}' repeats the heading '{heading}' (AGS4 Rule 7), so it \
         cannot be written as a worksheet: two columns would share one name. `lat \
         fix --risky` renames the repeat, and --recover-duplicate-headings writes \
         the workbook with the repeat suffixed __2."
    )
}

/// Why a file is refused although the recovery flag was given: the name the
/// flag gives a repeat is a heading of the group already, so `heading` is that
/// suffixed name. The sentence above would offer the flag already in use, so
/// this one offers only the repair. Held equal across the launchers as it is.
fn suffix_taken_refusal(group: &str, heading: &str) -> String {
    format!(
        "group '{group}' cannot be written as a worksheet even with \
         --recover-duplicate-headings: the name that flag gives a repeated \
         heading, '{heading}', is already a heading of the group (AGS4 Rule 7). \
         `lat fix --risky` renames the repeat."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn args(output: &str, export: bool, import: bool) -> ExcelArgs {
        ExcelArgs {
            input: PathBuf::from("in.ags"),
            output: PathBuf::from(output),
            export,
            import,
            no_format_numeric: false,
            recover_duplicate_headings: false,
        }
    }

    #[test]
    fn direction_inferred_from_the_output_extension() {
        assert_eq!(direction(&args("out.xlsx", false, false)), Some(true));
        assert_eq!(direction(&args("out.XLSX", false, false)), Some(true)); // case-insensitive
        assert_eq!(direction(&args("out.ags", false, false)), Some(false));
        assert_eq!(direction(&args("out.dat", false, false)), None); // ambiguous → exit 5
        assert_eq!(direction(&args("noext", false, false)), None);
    }

    #[test]
    fn explicit_flags_override_the_extension() {
        assert_eq!(direction(&args("out.ags", true, false)), Some(true)); // --export wins
        assert_eq!(direction(&args("out.xlsx", false, true)), Some(false)); // --import wins
    }
}
