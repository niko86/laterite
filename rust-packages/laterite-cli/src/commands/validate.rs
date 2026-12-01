//! `lat validate <file>` — run the numbered rules and report (the default verb).
//! Ported from the pre-rework validate path. `--index <cert>` consumes a
//! certificate to skip the engine (the cert logic lives in `cert`); minting
//! moved to `lat certify`.

use std::io::Read as _;
use std::process::exit;

use laterite_ags4_trust::{ReaderError, ReaderRequest, Request, check, check_reader};
use laterite_ags4_validator::{CheckOptions, WorldScope, verdict::Verdict};
use laterite_cliutil::{Spinner, write_atomic};

use crate::cli::ValidateArgs;
use crate::commands::cert;
use crate::commands::common::{apply_dict_args, is_stdin, read_input, refuse_stdin, shown};
use crate::render;

/// Build `CheckOptions` from the verb's flags (WARNINGs on by default, like the
/// pre-rework binding; `--no-warnings` drops to errors-only, `--show-fyi` adds
/// the low-signal tier).
fn options(args: &ValidateArgs) -> CheckOptions {
    let mut opts = apply_dict_args(
        {
            let mut o = CheckOptions::default();
            o.include_warnings = true;
            o
        },
        &args.dict,
    );
    if args.no_warnings {
        opts.include_warnings = false;
    }
    if args.show_fyi {
        opts.include_fyi = true;
    }
    if args.check_files {
        opts.check_files = true;
    }
    opts.max_findings_per_rule = args.max_findings_per_rule;
    opts
}

/// Why `--check-files` is refused on stdin. The wheel's and the Node `lat`
/// print the same sentence, held equal by `tools/xcheck/check_cli_content.py`.
const CHECK_FILES_STDIN: &str = "--check-files cannot be used with '-': Rule 20 looks \
     for a FILE folder beside the file, and stdin has none";

/// Where the bytes come from: a file, opened and not yet read, or stdin, read.
enum Input {
    File(std::fs::File),
    Stdin(Vec<u8>),
}

pub fn run(args: &ValidateArgs, json: bool, ndjson: bool, quiet: bool) -> ! {
    let opts = options(args);
    let stdin = is_stdin(&args.file);
    if stdin && args.check_files {
        refuse_stdin(CHECK_FILES_STDIN);
    }
    // What the report names the input: its path, or `<stdin>`.
    let path = shown(&args.file);
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("file");

    let read_failed = |e: &std::io::Error| -> ! {
        eprintln!("error: read {}: {e}", path.display());
        exit(3);
    };
    let input = if stdin {
        Input::Stdin(read_input(&args.file).unwrap_or_else(|e| read_failed(&e)))
    } else {
        Input::File(std::fs::File::open(path).unwrap_or_else(|e| read_failed(&e)))
    };

    // `--index <cert>` is OPT-IN and never auto-discovered: an `.ags.idx` lying beside a
    // file is not consent to trust it. A cert that cannot be read is not fatal — it just
    // doesn't help, and you pay for the validation you would have paid for anyway.
    let sidecar = match args.index.as_deref() {
        Some(cert_path) => match cert::load(cert_path) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("note: --index not used ({e}); running the full check");
                None
            }
        },
        None => None,
    };

    let spinner = Spinner::start(&format!("validating {name}..."), quiet);
    // The world is OnDisk because we have a real path — but `check` only looks at it if
    // `--check-files` actually asked. Handing over a path is not the same as asking.
    // Stdin has no path, and `--check-files` was refused for it above.
    let world = if stdin {
        WorldScope::None
    } else {
        WorldScope::OnDisk(path.to_path_buf())
    };
    let outcome = match (input, sidecar.as_ref()) {
        // A cert goes through the door that reads the file itself (#1131): a cert of
        // another size is settled before a byte is read, and one that vouches is checked
        // against a hash taken as the file streams, so the file is never held. Not
        // `named`: a stale cert here is a note, and the full check runs.
        (Input::File(file), Some(c)) => check_reader(ReaderRequest {
            file,
            opts: &opts,
            cert: Some(c),
            world,
            compat: None,
            named: false,
        }),
        // Stdin cannot be measured by seeking, so its bytes, already read, are
        // checked against a cert the way a file's are without one.
        (input, cert) => {
            let bytes = match input {
                Input::Stdin(bytes) => bytes,
                Input::File(mut file) => {
                    let mut bytes = Vec::new();
                    if let Err(e) = file.read_to_end(&mut bytes) {
                        read_failed(&e);
                    }
                    bytes
                }
            };
            check(Request {
                bytes: &bytes,
                opts: &opts,
                cert,
                world,
                compat: None,
            })
            .map_err(ReaderError::Validate)
        }
    };
    drop(spinner);

    let result = outcome.map(|o| {
        if o.certified {
            // The rule ENGINE was skipped. If --check-files was on, its on-disk half
            // still ran — say so, so nobody reads "certified" as "unexamined".
            cert::report_certified_skip(
                sidecar.as_ref().expect("certified implies a cert"),
                opts.check_files,
            );
        } else if let Some(reason) = o.revalidate_reason {
            eprintln!(
                "note: --index not used ({}); running the full check",
                cert::why(reason)
            );
        }
        (o.findings, o.truncated, o.dict_version, o.resolution)
    });

    match result {
        Ok((found, cut, dv, resolution)) => {
            // `n` is what the report SHOWS (every tier the caller asked for);
            // `verdict` is what it CONCLUDES. They stopped being the same
            // question in #321 — a warning prints and does not fail. Both count
            // every finding, including any `--max-findings-per-rule` did not keep.
            let verdict = Verdict::of(&found, &cut, args.warnings_as_errors);
            let n = verdict.total();

            #[cfg(feature = "tui")]
            if args.tui {
                use std::io::IsTerminal;
                let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
                if interactive {
                    if json {
                        eprintln!(
                            "note: --tui is active; --json is ignored on an interactive terminal"
                        );
                    }
                    if let Err(e) = crate::tui::run(&found, name, opts.dict_version) {
                        eprintln!("error: tui: {e}");
                    }
                    exit(verdict.exit_code());
                }
                eprintln!(
                    "note: --tui requires an interactive terminal; using {} output",
                    if json { "JSON" } else { "plain" }
                );
            }

            let code = verdict.exit_code();

            // `--json-out`: always tee a JSON artifact, independent of stdout.
            if let Some(p) = args.json_out.as_deref() {
                if let Err(e) = write_atomic(p, render::json_string(path, &found, &cut).as_bytes())
                {
                    eprintln!("error: --json-out {}: {e}", p.display());
                    exit(3);
                }
                eprintln!("note: JSON written to {}", p.display());
            }

            // `--out`: redirect the active format to a file; one confirmation line.
            if let Some(p) = args.out.as_deref() {
                let body = if json {
                    render::json_string(path, &found, &cut)
                } else if ndjson {
                    render::ndjson_string(&found, &cut)
                } else {
                    render::plain_string(path, &found, &cut, n, dv.as_str(), resolution.as_str())
                };
                if let Err(e) = write_atomic(p, body.as_bytes()) {
                    eprintln!("error: --out {}: {e}", p.display());
                    exit(3);
                }
                println!("wrote {n} finding(s) to {}", p.display());
                exit(code);
            }

            if json {
                render::emit_json(path, &found, &cut);
            } else if ndjson {
                print!("{}", render::ndjson_string(&found, &cut));
            } else if n == 0 {
                // The dictionary that judged the file, and how it was chosen,
                // is a FACT of the verdict — the launcher contract binds facts
                // across launchers (npx already stated it; #542). One clean-line
                // shape, owned by render::plain_string, not a second copy here.
                print!(
                    "{}",
                    render::plain_string(path, &found, &cut, 0, dv.as_str(), resolution.as_str())
                );
            } else {
                render::report_table(path, &found, &cut, n, dv.as_str(), resolution.as_str());
            }
            exit(code);
        }
        Err(ReaderError::Io(e)) => read_failed(&e),
        Err(ReaderError::Validate(e)) => {
            eprintln!("error: {e}");
            exit(e.exit_code());
        }
        // Only a `named` request is refused as stale, and this one is not.
        Err(e @ ReaderError::StaleCert) => {
            eprintln!("error: {e}");
            exit(4);
        }
    }
}
