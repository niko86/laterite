//! `lat read <FILE> [GROUP]` — dump a group's rows (table / CSV / JSON), or list
//! the file's group codes when no group is named. Reuses core's read codec; no
//! rule engine runs. Errors carry the shared `CliError` exit codes.

use std::process::exit;

use laterite_ags4_core::ags4_codec::{
    AgsGroup, ReadOptions, read_ags4_bytes_partial, read_refusal,
};
use laterite_ags4_core::error::CliError;
use laterite_ags4_core::read_render;
use laterite_cliutil::{colour_enabled, styled_table, write_atomic};

use crate::cli::ReadArgs;
use crate::commands::common::{decoded, encoding_flag, is_stdin, read_input, shown};

pub fn run(args: &ReadArgs, json: bool) -> ! {
    // What the output names the input: its path, or `<stdin>`.
    let path = shown(&args.file);
    // Before anything is opened, as the verbs that take the dictionary flags
    // refuse an unknown label.
    let encoding = encoding_flag(args.encoding.as_deref());
    // `read_ags4` maps a missing file to a Schema error (exit 4); a genuine I/O
    // miss should be exit 3, so pre-check existence.
    if !is_stdin(&args.file) && !path.exists() {
        eprintln!("error: {}: not found", path.display());
        exit(3);
    }
    let read_opts =
        ReadOptions::from_flags(args.recover_duplicate_headings, args.truncate_excess_fields);
    // The words `read_ags4_partial` refuses a file it cannot open with, which
    // this read used to go through: the bytes are read here so they can be
    // decoded first.
    let bytes = match read_input(&args.file) {
        Ok(raw) => decoded(raw, encoding),
        Err(e) => {
            let e = CliError::Schema(format!("open AGS4 file: {e}"));
            eprintln!("error: {e}");
            exit(e.exit_code());
        }
    };
    // Group by group: a group that repeats a heading is refused when it is the
    // one asked for, and is no reason to refuse the listing or another group.
    let read = read_ags4_bytes_partial(&bytes, read_opts);
    // The codec numbers an AGS3 file and bytes that are not UTF-8 as schema
    // errors (exit 6), and reads a file with no GROUP row as no groups. `lat
    // validate` refuses all three as not AGS4, exit 4, and so does this (#1374,
    // #1376). Asked only when the read failed or found nothing.
    let nothing_read = match &read {
        Ok(p) => p.order().is_empty(),
        Err(_) => true,
    };
    if nothing_read && let Some(refusal) = read_refusal(&bytes) {
        eprintln!("error: {refusal}");
        exit(refusal.exit_code());
    }
    let read = match read {
        Ok(p) => p,
        // The codec's sentence names its own Rust option; a reader of this
        // line can only type the flag (#1418).
        Err(CliError::ExcessFields {
            group,
            line,
            found,
            declared,
        }) => {
            eprintln!(
                "error: {}",
                laterite_ags4_parse::excess_fields_refusal(
                    &group,
                    line,
                    found,
                    declared,
                    "--truncate-excess-fields"
                )
            );
            exit(6);
        }
        Err(e) => {
            eprintln!("error: {e}");
            // What is left of `Schema` here (a structure the codec cannot
            // walk, a file too large to address) is not AGS4 to read: 4, as
            // the Rust crate's `read` numbers it, not the codec's 6 (#1417).
            exit(match e {
                CliError::Schema(_) => 4,
                _ => e.exit_code(),
            });
        }
    };

    let body = match args.group.as_deref() {
        None => list_groups(read.order(), json),
        Some(code) => {
            if let Some((group, heading)) = read.refused().find(|(group, _)| *group == code) {
                eprintln!(
                    "error: {}",
                    if args.recover_duplicate_headings {
                        suffix_taken_refusal(group, heading)
                    } else {
                        repeated_heading_refusal(group, heading)
                    }
                );
                // The class the read codec gives a duplicate heading.
                exit(6);
            }
            if let Some(group) = read.sound().get(code) {
                render_group(group, json, args.csv)
            } else {
                let present = if read.order().is_empty() {
                    "none".to_string()
                } else {
                    read.order().join(", ")
                };
                eprintln!(
                    "error: group {code:?} not found in {} (present: {present})",
                    path.display()
                );
                exit(4);
            }
        }
    };

    if let Some(p) = args.out.as_deref() {
        if let Err(e) = write_atomic(p, body.as_bytes()) {
            eprintln!("error: --out {}: {e}", p.display());
            exit(3);
        }
        eprintln!("note: written to {}", p.display());
    } else {
        print!("{body}");
    }
    exit(0);
}

/// Why a group that repeats a heading is not printed, in the libraries' words
/// for it but for what follows: the two things this launcher offers. The
/// wheel's and the Node launcher's `lat read` print the same sentence, held
/// equal by `tools/xcheck/check_cli_content.py`.
fn repeated_heading_refusal(group: &str, heading: &str) -> String {
    format!(
        "group '{group}' repeats the heading '{heading}' (AGS4 Rule 7), so it \
         cannot be read as a table: two columns would share one name. `lat fix \
         --risky` renames the repeat, and --recover-duplicate-headings reads the \
         group with the repeat suffixed __2; the other groups in this file read \
         as usual."
    )
}

/// Why a group is refused although the recovery flag was given: the name the
/// flag gives a repeat is a heading of the group already, so `heading` is that
/// suffixed name. The sentence above would offer the flag already in use, so
/// this one offers only the repair. Held equal across the launchers as it is.
fn suffix_taken_refusal(group: &str, heading: &str) -> String {
    format!(
        "group '{group}' cannot be read as a table even with \
         --recover-duplicate-headings: the name that flag gives a repeated \
         heading, '{heading}', is already a heading of the group (AGS4 Rule 7). \
         `lat fix --risky` renames the repeat; the other groups in this file read \
         as usual."
    )
}

/// No group named → the file's group codes in source order (one per line, or a
/// JSON array with `--json`).
fn list_groups(order: &[String], json: bool) -> String {
    if json {
        serde_json::to_string_pretty(order).unwrap_or_default() + "\n"
    } else {
        let mut s = String::new();
        for code in order {
            s.push_str(code);
            s.push('\n');
        }
        s
    }
}

/// One group's rows, projected positionally off the span-backed accessors
/// (#900) — ONE group's owned copy, which the #893 diagnosis measured as
/// co-peak shadow (the whole-file slab was the prize, and it is gone).
fn render_group(group: &AgsGroup, json: bool, csv: bool) -> String {
    let rows: Vec<Vec<String>> = (0..group.n_rows()).map(|i| group.padded_row(i)).collect();
    if json {
        // JSON + CSV come from core's `read_render` — the same writers Node and
        // Python now call, so `read --json`/`--csv` is one format, not three
        // hand-synced ones (laterite-dev#530). The table stays local: it renders through
        // `laterite-cliutil`'s styled grid, a CLI-only concern.
        read_render::render_rows_json(group.headings(), &rows)
    } else if csv {
        read_render::render_rows_csv(group.headings(), &rows)
    } else {
        let headers: Vec<&str> = group.headings().iter().map(String::as_str).collect();
        styled_table(&headers, rows, colour_enabled(false)).to_string() + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn group() -> AgsGroup {
        AgsGroup::from_owned_rows(
            "LOCA".to_string(),
            vec!["LOCA_ID".to_string(), "LOCA_REM".to_string()],
            vec![],
            vec![],
            vec![vec!["BH01".to_string(), "has, a \"comma\"".to_string()]],
        )
    }

    #[test]
    fn csv_quotes_and_doubles_and_keeps_heading_order() {
        // A cell with a comma + quotes → RFC-4180 quoting; columns in heading order.
        let csv = render_group(&group(), false, true);
        assert_eq!(csv, "LOCA_ID,LOCA_REM\nBH01,\"has, a \"\"comma\"\"\"\n");
    }

    #[test]
    fn json_is_an_array_of_objects_with_raw_string_cells() {
        let v: Value = serde_json::from_str(&render_group(&group(), true, false)).unwrap();
        assert_eq!(v[0]["LOCA_ID"], "BH01");
        // Raw cells: a value stays a string even when it looks numeric elsewhere.
        assert!(v[0]["LOCA_REM"].is_string());
    }

    #[test]
    fn missing_cell_becomes_empty_not_absent() {
        // A short row renders "" for the missing tail (never a dropped column) —
        // `from_owned_rows` pads to the heading count by construction.
        let g = AgsGroup::from_owned_rows(
            "X".into(),
            vec!["A".into(), "B".into()],
            vec![],
            vec![],
            vec![vec!["1".to_string()]],
        );
        assert_eq!(render_group(&g, false, true), "A,B\n1,\n");
    }
}
