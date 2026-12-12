//! The host bindings' shared option normalisation — the seam nobody owned.
//!
//! Every surface binding (PyO3, napi, wasm, the facade, the CLI) takes the
//! same caller-facing knobs — an edition label, a write mode, a custom
//! dictionary, a staged file write — and until #923 each normalised them in
//! its own dialect. Four copies drifted three ways before anything noticed:
//! two `unwrap_or(V4_1_1)` survived the generated-fallback sweep, "auto" grew
//! two semantics, and one surface's "staged" write lost its exclusive create.
//! No gate compared the copies, and the two biggest hosts are excluded from
//! `cargo test --workspace`, so the logic was untestable exactly where it was
//! duplicated.
//!
//! This crate is the one copy, in a place the workspace test run reaches.
//! A binding shrinks to marshal → call → map [`OptError`] into its own error
//! type. What stays per-surface is *data*, not logic: the flag spellings a
//! surface's user actually typed ([`DictFlags`]), so an error still names the
//! knob as that surface spells it.
//!
//! Born as `laterite_ags4_emit::hostopts` — parked there because a module the
//! published facade adopts from had to live in a published crate — and
//! extracted to its own crate once that tenancy started taxing emit's release
//! train (#947).

use std::path::Path;

use laterite_ags4_emit::EmitMode;
use laterite_ags4_validator::overlay::{self, BaseSpec, CustomDict, DictFormat};
use laterite_ags4_validator::{DictVersion, dict, editions_joined};

/// A refused option, host-agnostically.
///
/// `code`/`kind` follow the `lat` exit-code contract the py and node surfaces
/// already speak (5 = `bad_dict` / bad argument); `message` is the caller-facing
/// text. Each host maps this into its own error type at the boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptError {
    pub code: i32,
    pub kind: &'static str,
    pub message: String,
}

impl OptError {
    fn bad(kind: &'static str, message: String) -> OptError {
        OptError {
            code: 5,
            kind,
            message,
        }
    }
}

impl std::fmt::Display for OptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OptError {}

/// Parse an edition label, keeping `auto` deferrable.
///
/// `None` means the caller did not choose — absent, empty, or the literal
/// `auto` — and the decision belongs to whatever resolves next (a check door
/// defers to the file's own `TRAN_AGS`; an emit door falls back — see
/// [`edition_or_fallback`]). Collapsing here is what forked the surfaces:
/// a deferring host and a collapsing host cannot share a parser that has
/// already decided.
///
/// Both the accepted set and the rejection message come from the dictionary
/// (`from_edition` + `editions_joined` are generated from `ags_dictionary.json`),
/// so a new edition reaches every surface's parser and every surface's error
/// text in the same commit.
pub fn edition(label: Option<&str>) -> Result<Option<DictVersion>, OptError> {
    match label.map(str::trim) {
        None | Some("" | "auto") => Ok(None),
        Some(other) => DictVersion::from_edition(other).map(Some).ok_or_else(|| {
            OptError::bad(
                "bad_args",
                format!(
                    "unknown edition {other:?}; expected auto|{}",
                    editions_joined("|")
                ),
            )
        }),
    }
}

/// [`edition`] for the doors with nothing to defer to: `auto` becomes the
/// dictionary's generated fallback — never a hand-written version literal,
/// which is the exact hard-coding this function retired (twice-missed by the
/// 2026-07-14 sweep, at the two node emit doors).
pub fn edition_or_fallback(label: Option<&str>) -> Result<DictVersion, OptError> {
    Ok(edition(label)?.unwrap_or(dict::FALLBACK))
}

/// Parse a write-mode label. Absent/empty means [`EmitMode::AutoFix`] — the
/// "just give me valid AGS4" default every surface documents.
pub fn write_mode(label: Option<&str>) -> Result<EmitMode, OptError> {
    match label.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        None | Some("" | "autofix") => Ok(EmitMode::AutoFix),
        Some("report") => Ok(EmitMode::Report),
        Some("strict") => Ok(EmitMode::Strict),
        Some(other) => Err(OptError::bad(
            "bad_args",
            format!("unknown mode {other:?}; expected autofix|report|strict"),
        )),
    }
}

/// The refusal of a source-encoding label nothing resolves, named behind the
/// flag the caller typed (`--encoding`).
///
/// The three `lat` launchers print this one sentence (#1296). The Rust binary
/// used to word it here and the other two passed on their bindings' shorter
/// one, so the same typo read two ways. Resolving the label stays with the
/// caller, which already asks the parse leaf; this is only what to say when
/// that returns nothing.
#[must_use]
pub fn unknown_encoding(flag: &str, label: &str) -> OptError {
    // Names the labels AGS4 files actually turn up in, then says what the real
    // rule is. The accepted set is every WHATWG label plus the parse leaf's
    // extra aliases, which is far too long to list and would rot once written.
    OptError::bad(
        "bad_args",
        format!(
            "{flag} {label:?} not recognised \
             (common: utf-8 / cp1252 / latin1 / iso-8859-1 / latin-9; \
             any WHATWG encoding label is accepted)"
        ),
    )
}

/// The value name each `lat` flag that takes a value is shown with: the
/// `PATH` in `--out <PATH>`. Keyed by the flag as typed.
///
/// One table for the three `lat` launchers (#1442). The binary's clap reads
/// its value names here, and the wheel's and the Node launchers ask for this
/// table through their bindings, so a refusal names a flag the same way on
/// each. Each launcher used to keep its own copy: Node a table, the wheel a
/// `metavar` on every flag. The empty-path refusal reads it too: an empty
/// value for a `PATH` flag is a value not supplied.
pub const FLAG_VALUE_NAMES: &[(&str, &str)] = &[
    ("--dict", "PATH"),
    ("--dict-rows", "MODE"),
    ("--dict-version", "V"),
    ("--encoding", "NAME"),
    ("--exclude", "RULES"),
    ("--fix-out", "PATH"),
    ("--groups", "CODES"),
    ("--index", "PATH"),
    ("--json-out", "PATH"),
    ("--level", "LEVEL"),
    ("--log-n", "N"),
    ("--max-findings-per-rule", "N"),
    ("--max-rows-per-group", "N"),
    ("--mode", "MODE"),
    ("--on-code-case", "MODE"),
    ("--on-date-mismatch", "SIDE"),
    ("--on-missing-tran", "MODE"),
    ("--on-type-clash", "MODE"),
    ("--only", "RULES"),
    ("--out", "PATH"),
    ("--password-file", "PATH"),
    ("--recode", "PATH"),
    ("--row-order", "ORDER"),
    ("--tran-date", "DATE"),
    ("--tran-description", "TEXT"),
    ("--tran-issue", "ISNO"),
    ("--tran-producer", "NAME"),
    ("--tran-recipient", "NAME"),
    ("--tran-remarks", "TEXT"),
    ("--tran-status", "STATUS"),
];

/// The value name of `flag` (`--out` → `PATH`), or `None` for a flag that
/// takes no value or is not `lat`'s.
#[must_use]
pub fn value_name(flag: &str) -> Option<&'static str> {
    FLAG_VALUE_NAMES
        .iter()
        .find(|(f, _)| *f == flag)
        .map(|(_, name)| *name)
}

/// The `--dict` flags as the `lat` command line spells them.
pub const CLI_DICT_FLAGS: DictFlags = DictFlags {
    source: "--dict",
    replace: "--dict-replace",
    version: "--dict-version",
};

/// A refusal `lat` words itself, rather than clap or an engine (#1442).
///
/// The one copy of each sentence. The binary prints it, and the wheel's and
/// the Node launchers ask for it through their bindings by [`Refusal::id`],
/// so no launcher types it out. Each variant carries the parts of the
/// sentence that change between calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal<'a> {
    /// `-` given to a verb that does not read stdin.
    StdinNotRead { verb: &'a str },
    /// `validate - --check-files`.
    StdinCheckFiles,
    /// `fix - --in-place`.
    StdinInPlace,
    /// `fix -` with nowhere to write the repair.
    StdinFixNoDestination,
    /// `certify -` with nowhere to write the certificate.
    StdinCertifyNoOut,
    /// `--dict-replace` with no `--dict`.
    DictReplaceNoDict,
    /// `--dict-replace` with a forced `--dict-version`.
    DictReplaceForcedBase,
    /// An `--encoding` label nothing resolves.
    UnknownEncoding { label: &'a str },
    /// `fix` asked for a code rewrite while `--only` / `--exclude` leave rule 16 out.
    FixRecodeLeftOut,
    /// `fix --on-date-mismatch unit` while `--only` / `--exclude` leave rule 8 out.
    FixUnitLeftOut,
    /// `excel` with an output whose extension names no direction.
    ExcelDirectionUnknown { output: &'a str },
    /// An export-only `excel` flag on an import.
    ExcelExportOnly { flag: &'a str },
    /// An input that is not there.
    NotFound { path: &'a str },
    /// `read` of a group naming a heading twice.
    ReadRepeatedHeading { group: &'a str, heading: &'a str },
    /// `read --recover-duplicate-headings` where the name it gives the repeat is taken.
    ReadSuffixTaken { group: &'a str, heading: &'a str },
    /// `excel` export of a group naming a heading twice.
    ExcelRepeatedHeading { group: &'a str, heading: &'a str },
    /// `excel --recover-duplicate-headings` where the name it gives the repeat is taken.
    ExcelSuffixTaken { group: &'a str, heading: &'a str },
    /// `read` of a group the file does not have. `present` is the file's
    /// groups, comma-separated, or `none`.
    ReadGroupNotFound {
        group: &'a str,
        file: &'a str,
        present: &'a str,
    },
    /// `merge` given some of the five `--tran-*` flags but not all.
    MergeTranIncomplete { missing: &'a [&'a str] },
}

impl Refusal<'static> {
    /// Every variant, with each changing part written as its name in braces
    /// (`{verb}`): what the content gate matches a launcher's line against.
    pub const ALL: &'static [Refusal<'static>] = &[
        Refusal::StdinNotRead { verb: "{verb}" },
        Refusal::StdinCheckFiles,
        Refusal::StdinInPlace,
        Refusal::StdinFixNoDestination,
        Refusal::StdinCertifyNoOut,
        Refusal::DictReplaceNoDict,
        Refusal::DictReplaceForcedBase,
        Refusal::UnknownEncoding { label: "{label}" },
        Refusal::FixRecodeLeftOut,
        Refusal::FixUnitLeftOut,
        Refusal::ExcelDirectionUnknown { output: "{output}" },
        Refusal::ExcelExportOnly { flag: "{flag}" },
        Refusal::NotFound { path: "{path}" },
        Refusal::ReadRepeatedHeading {
            group: "{group}",
            heading: "{heading}",
        },
        Refusal::ReadSuffixTaken {
            group: "{group}",
            heading: "{heading}",
        },
        Refusal::ExcelRepeatedHeading {
            group: "{group}",
            heading: "{heading}",
        },
        Refusal::ExcelSuffixTaken {
            group: "{group}",
            heading: "{heading}",
        },
        Refusal::ReadGroupNotFound {
            group: "{group}",
            file: "{file}",
            present: "{present}",
        },
        Refusal::MergeTranIncomplete {
            missing: &["{missing}"],
        },
    ];
}

impl<'a> Refusal<'a> {
    /// The variant's name across the binding boundary: `stdin_not_read`.
    #[must_use]
    pub fn id(&self) -> &'static str {
        match self {
            Refusal::StdinNotRead { .. } => "stdin_not_read",
            Refusal::StdinCheckFiles => "stdin_check_files",
            Refusal::StdinInPlace => "stdin_in_place",
            Refusal::StdinFixNoDestination => "stdin_fix_no_destination",
            Refusal::StdinCertifyNoOut => "stdin_certify_no_out",
            Refusal::DictReplaceNoDict => "dict_replace_no_dict",
            Refusal::DictReplaceForcedBase => "dict_replace_forced_base",
            Refusal::UnknownEncoding { .. } => "unknown_encoding",
            Refusal::FixRecodeLeftOut => "fix_recode_left_out",
            Refusal::FixUnitLeftOut => "fix_unit_left_out",
            Refusal::ExcelDirectionUnknown { .. } => "excel_direction_unknown",
            Refusal::ExcelExportOnly { .. } => "excel_export_only",
            Refusal::NotFound { .. } => "not_found",
            Refusal::ReadRepeatedHeading { .. } => "read_repeated_heading",
            Refusal::ReadSuffixTaken { .. } => "read_suffix_taken",
            Refusal::ExcelRepeatedHeading { .. } => "excel_repeated_heading",
            Refusal::ExcelSuffixTaken { .. } => "excel_suffix_taken",
            Refusal::ReadGroupNotFound { .. } => "read_group_not_found",
            Refusal::MergeTranIncomplete { .. } => "merge_tran_incomplete",
        }
    }

    /// The variant named `id`, its changing parts taken from `args` in the
    /// order [`Refusal::ALL`] names them. `merge_tran_incomplete` takes every
    /// argument as a missing flag. `None` for an id no variant has, or the
    /// wrong number of parts.
    #[must_use]
    pub fn from_id(id: &str, args: &'a [&'a str]) -> Option<Refusal<'a>> {
        let r = match (id, args) {
            ("stdin_not_read", [verb]) => Refusal::StdinNotRead { verb },
            ("stdin_check_files", []) => Refusal::StdinCheckFiles,
            ("stdin_in_place", []) => Refusal::StdinInPlace,
            ("stdin_fix_no_destination", []) => Refusal::StdinFixNoDestination,
            ("stdin_certify_no_out", []) => Refusal::StdinCertifyNoOut,
            ("dict_replace_no_dict", []) => Refusal::DictReplaceNoDict,
            ("dict_replace_forced_base", []) => Refusal::DictReplaceForcedBase,
            ("unknown_encoding", [label]) => Refusal::UnknownEncoding { label },
            ("fix_recode_left_out", []) => Refusal::FixRecodeLeftOut,
            ("fix_unit_left_out", []) => Refusal::FixUnitLeftOut,
            ("excel_direction_unknown", [output]) => Refusal::ExcelDirectionUnknown { output },
            ("excel_export_only", [flag]) => Refusal::ExcelExportOnly { flag },
            ("not_found", [path]) => Refusal::NotFound { path },
            ("read_repeated_heading", [group, heading]) => {
                Refusal::ReadRepeatedHeading { group, heading }
            }
            ("read_suffix_taken", [group, heading]) => Refusal::ReadSuffixTaken { group, heading },
            ("excel_repeated_heading", [group, heading]) => {
                Refusal::ExcelRepeatedHeading { group, heading }
            }
            ("excel_suffix_taken", [group, heading]) => {
                Refusal::ExcelSuffixTaken { group, heading }
            }
            ("read_group_not_found", [group, file, present]) => Refusal::ReadGroupNotFound {
                group,
                file,
                present,
            },
            ("merge_tran_incomplete", missing) if !missing.is_empty() => {
                Refusal::MergeTranIncomplete { missing }
            }
            _ => return None,
        };
        Some(r)
    }
}

impl std::fmt::Display for Refusal<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::StdinNotRead { verb } => write!(
                f,
                "'-' reads stdin only on validate, read, fix and certify; {verb} needs a file path"
            ),
            Refusal::StdinCheckFiles => f.write_str(
                "--check-files cannot be used with '-': Rule 20 looks for a FILE folder \
                 beside the file, and stdin has none",
            ),
            Refusal::StdinInPlace => f.write_str(
                "--in-place cannot be used with '-': there is no file to overwrite; give \
                 --fix-out <PATH>",
            ),
            Refusal::StdinFixNoDestination => f.write_str(
                "fix needs --fix-out <PATH> to read '-': there is no file to write the \
                 repair beside",
            ),
            Refusal::StdinCertifyNoOut => f.write_str(
                "certify needs --out <PATH> to read '-': there is no file to write the \
                 certificate beside",
            ),
            Refusal::DictReplaceNoDict => f.write_str(&replace_needs_source(CLI_DICT_FLAGS)),
            Refusal::DictReplaceForcedBase => {
                f.write_str(&replace_contradicts_base(CLI_DICT_FLAGS))
            }
            Refusal::UnknownEncoding { label } => {
                f.write_str(&unknown_encoding("--encoding", label).message)
            }
            Refusal::FixRecodeLeftOut => f.write_str(
                "--recode / --on-code-case standard ask for an ABBR code rewrite, which is \
                 a rule \"16\" repair, but --only / --exclude leave rule \"16\" out",
            ),
            Refusal::FixUnitLeftOut => f.write_str(
                "--on-date-mismatch unit is a rule \"8\" repair, but --only / --exclude \
                 leave rule \"8\" out",
            ),
            Refusal::ExcelDirectionUnknown { output } => write!(
                f,
                "can't infer direction from output {output}; pass --export (→ .xlsx) or \
                 --import (→ .ags)"
            ),
            Refusal::ExcelExportOnly { flag } => write!(
                f,
                "{flag} applies only to an export (→ .xlsx), and this is an import (→ .ags)"
            ),
            Refusal::NotFound { path } => write!(f, "{path}: not found"),
            Refusal::ReadRepeatedHeading { group, heading } => write!(
                f,
                "group '{group}' repeats the heading '{heading}' (AGS4 Rule 7), so it \
                 cannot be read as a table: two columns would share one name. `lat fix \
                 --risky` renames the repeat, and --recover-duplicate-headings reads the \
                 group with the repeat suffixed __2; the other groups in this file read \
                 as usual."
            ),
            Refusal::ReadSuffixTaken { group, heading } => write!(
                f,
                "group '{group}' cannot be read as a table even with \
                 --recover-duplicate-headings: the name that flag gives a repeated \
                 heading, '{heading}', is already a heading of the group (AGS4 Rule 7). \
                 `lat fix --risky` renames the repeat; the other groups in this file read \
                 as usual."
            ),
            Refusal::ExcelRepeatedHeading { group, heading } => write!(
                f,
                "group '{group}' repeats the heading '{heading}' (AGS4 Rule 7), so it \
                 cannot be written as a worksheet: two columns would share one name. `lat \
                 fix --risky` renames the repeat, and --recover-duplicate-headings writes \
                 the workbook with the repeat suffixed __2."
            ),
            Refusal::ExcelSuffixTaken { group, heading } => write!(
                f,
                "group '{group}' cannot be written as a worksheet even with \
                 --recover-duplicate-headings: the name that flag gives a repeated \
                 heading, '{heading}', is already a heading of the group (AGS4 Rule 7). \
                 `lat fix --risky` renames the repeat."
            ),
            Refusal::ReadGroupNotFound {
                group,
                file,
                present,
            } => write!(
                f,
                "group {group:?} not found in {file} (present: {present})"
            ),
            // The first line is emit's own, the stamp's refusal in every
            // surface's library; the second names the flags that state it.
            Refusal::MergeTranIncomplete { missing } => write!(
                f,
                "{}\n       flags: --tran-issue --tran-date --tran-producer --tran-recipient \
                 --tran-status",
                laterite_ags4_emit::TranStampError {
                    missing: missing.iter().map(|m| (*m).to_string()).collect(),
                }
            ),
        }
    }
}

/// A full replacement asked for with nothing to replace with, in a surface's
/// spelling of the flags.
fn replace_needs_source(flags: DictFlags) -> String {
    format!(
        "{} needs {} (a full replacement needs a dictionary to replace the edition with)",
        flags.replace, flags.source
    )
}

/// A full replacement asked for beside a forced base edition, likewise.
fn replace_contradicts_base(flags: DictFlags) -> String {
    format!(
        "{} cannot be combined with {} (a forced base contradicts a full replacement)",
        flags.replace, flags.version
    )
}

/// How a surface spells the custom-dictionary knobs, for error text only.
///
/// The logic below is one copy; what a user TYPED is not — `--dict-replace`
/// on the CLI is `dictReplace` in Node and `dict_replace` in Python — and an
/// error that names a knob the caller cannot find is worse than four copies.
/// This is deliberately data, so the spelling difference cannot grow logic.
#[derive(Debug, Clone, Copy)]
pub struct DictFlags {
    /// The dictionary-source knob (`--dict`, `dict`, `dict_bytes`, …).
    pub source: &'static str,
    /// The full-replacement knob.
    pub replace: &'static str,
    /// The forced-base-edition knob.
    pub version: &'static str,
}

/// Build the runtime custom-dictionary overlay from a path or bytes.
///
/// One ladder for all four surfaces: the source arms (a path the host reads,
/// or bytes the caller already holds — the wasm sandbox has no path arm and
/// passes `None`), the `replace`/`force`/`auto` base selection, and the two
/// refusals (a forced base and "no base" cannot both hold; a replacement needs
/// a dictionary to replace with). The
/// advisory name the cert records is the path's basename or a neutral label —
/// never a full filesystem path (laterite-dev#568 §4).
///
/// `enc` is the caller's already-resolved source encoding — the same one it
/// hands `CheckOptions` — so the label is resolved once per call.
pub fn custom_dict(
    dict_path: Option<&Path>,
    dict_bytes: Option<&[u8]>,
    dict_replace: bool,
    over: Option<DictVersion>,
    enc: &'static encoding_rs::Encoding,
    flags: DictFlags,
) -> Result<Option<CustomDict>, OptError> {
    let (bytes, name): (Vec<u8>, String) = if let Some(p) = dict_path {
        let b = std::fs::read(p).map_err(|e| {
            OptError::bad(
                "bad_dict",
                format!("cannot read {} {}: {e}", flags.source, p.display()),
            )
        })?;
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("custom-dict")
            .to_string();
        (b, name)
    } else if let Some(b) = dict_bytes {
        (b.to_vec(), "custom-dict".to_string())
    } else if dict_replace {
        // Asked to replace the bundled edition with nothing. Validating against
        // the bundled edition instead would answer a question the caller did not
        // ask, and say nothing about it (#1416).
        return Err(OptError::bad("bad_dict", replace_needs_source(flags)));
    } else {
        return Ok(None);
    };
    if dict_replace && over.is_some() {
        return Err(OptError::bad("bad_dict", replace_contradicts_base(flags)));
    }
    let base = if dict_replace {
        BaseSpec::Replace
    } else if let Some(v) = over {
        BaseSpec::Force(v)
    } else {
        BaseSpec::Auto
    };
    overlay::parse_dict(&bytes, DictFormat::Auto, enc, base, &name)
        .map(Some)
        .map_err(|e| OptError::bad("bad_dict", format!("bad {} {name}: {e}", flags.source)))
}

/// Write `bytes` to `dest` via a temporary file in the destination's own
/// directory + rename — atomic on one filesystem, so `dest` never holds a
/// partial write. The build doors' `out=` contract on every surface
/// (`std::fs::rename` replaces an existing file on Unix and Windows alike;
/// `create_new` makes a name collision an error rather than a silent
/// overwrite of whatever was squatting on it).
pub fn staged_write(dest: &Path, bytes: &[u8]) -> Result<(), OptError> {
    staged_write_io(dest, bytes).map_err(|e| OptError {
        code: 3,
        kind: "io",
        message: format!("cannot write {}: {e}", dest.display()),
    })
}

/// [`staged_write`]'s dance with the raw [`std::io::Error`] kept: a host
/// binding whose error contract carries the OS shape (Python's `OSError`
/// subclasses via PyO3's `io::Error` mapping, #938) needs the kind, which
/// the `OptError` squash above throws away.
pub fn staged_write_io(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = staging_dir(dest);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = dir.join(format!(
        ".laterite-build-{}-{nanos}.tmp",
        std::process::id()
    ));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| std::io::Write::write_all(&mut f, bytes))
        .and_then(|()| std::fs::rename(&tmp, dest))
        .inspect_err(|_| {
            // Best-effort cleanup: the temp file is ours alone (create_new),
            // and leaving it behind litters the caller's output directory.
            let _ = std::fs::remove_file(&tmp);
        })
}

/// The directory the staging file goes in: the DESTINATION's own, never the
/// system temp dir — rename is only atomic within one filesystem, and that
/// atomicity is the door's whole promise. A bare filename has no parent (or an
/// empty one), and both mean the current directory.
///
/// Its own function because the property is invisible to the integration
/// tests: on one filesystem a mis-chosen directory still passes every
/// end-to-end assertion, so the choice is pinned here, where a unit test can
/// see it.
fn staging_dir(dest: &Path) -> &Path {
    match dest.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

// The README's example is a doctest, not a second copy of one. `cfg(doctest)`
// means this module exists only while rustdoc collects doctests: it is absent
// from a normal build and from the rendered docs.rs page. The README is the
// single source, and `cargo test --workspace` already compiles it.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
mod readme_doctests {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_empty_and_absent_all_defer() {
        for label in [None, Some(""), Some("auto"), Some("  auto  ")] {
            assert_eq!(edition(label).unwrap(), None, "{label:?}");
        }
    }

    #[test]
    fn a_real_label_resolves_and_a_bad_one_names_the_set() {
        assert_eq!(
            edition(Some("4.1.1")).unwrap(),
            Some(DictVersion::from_edition("4.1.1").unwrap())
        );
        let err = edition(Some("4.9")).unwrap_err();
        assert!(err.message.contains("unknown edition"), "{}", err.message);
        assert!(err.message.contains("\"4.9\""), "{}", err.message);
        // The set AND the word `auto` are in the message — the caller is told
        // every spelling that would have worked.
        assert!(err.message.contains("auto|"), "{}", err.message);
        assert!(err.message.contains("4.1.1"), "{}", err.message);
    }

    /// The defect class this crate exists for: the fallback is the
    /// dictionary's, by construction — there is no version literal here to
    /// go stale when the fallback moves.
    #[test]
    fn the_fallback_is_the_dictionarys_own() {
        assert_eq!(edition_or_fallback(None).unwrap(), dict::FALLBACK);
        assert_eq!(edition_or_fallback(Some("auto")).unwrap(), dict::FALLBACK);
    }

    #[test]
    fn write_mode_accepts_the_three_and_defaults_to_autofix() {
        assert_eq!(write_mode(None).unwrap(), EmitMode::AutoFix);
        assert_eq!(write_mode(Some("")).unwrap(), EmitMode::AutoFix);
        assert_eq!(write_mode(Some("AutoFix")).unwrap(), EmitMode::AutoFix);
        assert_eq!(write_mode(Some("report")).unwrap(), EmitMode::Report);
        assert_eq!(write_mode(Some(" STRICT ")).unwrap(), EmitMode::Strict);
        let err = write_mode(Some("nope")).unwrap_err();
        assert!(err.message.contains("unknown mode"), "{}", err.message);
        assert!(
            err.message.contains("autofix|report|strict"),
            "{}",
            err.message
        );
    }

    /// The whole sentence, because the launchers print it as it stands and a
    /// label is quoted so a stray space or an empty one can be seen.
    #[test]
    fn an_unknown_encoding_is_refused_behind_the_flag_it_was_given_to() {
        let err = unknown_encoding("--encoding", "cp1252x");
        assert_eq!((err.code, err.kind), (5, "bad_args"));
        assert_eq!(
            err.message,
            "--encoding \"cp1252x\" not recognised (common: utf-8 / cp1252 / latin1 / \
             iso-8859-1 / latin-9; any WHATWG encoding label is accepted)"
        );
    }

    const FLAGS: DictFlags = DictFlags {
        source: "--dict",
        replace: "--dict-replace",
        version: "--dict-version",
    };

    #[test]
    fn no_source_is_no_dict() {
        let got = custom_dict(None, None, false, None, encoding_rs::UTF_8, FLAGS).unwrap();
        assert!(got.is_none());
    }

    /// A replacement with nothing to replace with is refused, never read as no
    /// dictionary at all (#1416): the flag would otherwise be silently ignored.
    #[test]
    fn replace_without_a_source_is_refused_in_the_surfaces_spelling() {
        let err = custom_dict(None, None, true, None, encoding_rs::UTF_8, FLAGS).unwrap_err();
        assert_eq!((err.code, err.kind), (5, "bad_dict"));
        assert_eq!(
            err.message,
            "--dict-replace needs --dict (a full replacement needs a dictionary to replace \
             the edition with)"
        );
    }

    /// The contradiction refusal names the knobs as THIS surface spells them —
    /// the one per-surface difference, and it is data, not logic.
    #[test]
    fn replace_and_forced_base_contradict_in_the_surfaces_spelling() {
        let err = custom_dict(
            None,
            Some(b"anything"),
            true,
            Some(dict::FALLBACK),
            encoding_rs::UTF_8,
            FLAGS,
        )
        .unwrap_err();
        assert_eq!(err.kind, "bad_dict");
        assert!(err.message.contains("--dict-replace"), "{}", err.message);
        assert!(err.message.contains("--dict-version"), "{}", err.message);
    }

    /// The CLI prints errors through `{e}` — Display IS the message, not a
    /// derived or truncated view of it.
    #[test]
    fn opt_error_displays_its_message() {
        let err = edition(Some("9.9")).unwrap_err();
        assert_eq!(err.to_string(), err.message);
    }

    /// The refusal is the CONJUNCTION: `replace` with no forced base must
    /// reach the ladder's Replace arm, not trip the contradiction message.
    #[test]
    fn replace_alone_is_legal_not_a_contradiction() {
        let err = custom_dict(
            None,
            Some(b"\x00not a dictionary"),
            true,
            None,
            encoding_rs::UTF_8,
            FLAGS,
        )
        .unwrap_err();
        assert!(err.message.contains("bad --dict"), "{}", err.message);
        assert!(
            !err.message.contains("cannot be combined"),
            "{}",
            err.message
        );
    }

    #[test]
    fn an_unreadable_path_and_garbage_bytes_each_name_the_source_flag() {
        let err = custom_dict(
            Some(Path::new("/nonexistent/dict.json")),
            None,
            false,
            None,
            encoding_rs::UTF_8,
            FLAGS,
        )
        .unwrap_err();
        assert!(
            err.message.contains("cannot read --dict"),
            "{}",
            err.message
        );

        let err = custom_dict(
            None,
            Some(b"\x00not a dictionary"),
            false,
            None,
            encoding_rs::UTF_8,
            FLAGS,
        )
        .unwrap_err();
        assert!(err.message.contains("bad --dict"), "{}", err.message);
        // In-memory bytes get the neutral advisory label, never a path.
        assert!(err.message.contains("custom-dict"), "{}", err.message);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("laterite-hostopts-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn staged_write_replaces_and_leaves_no_litter() {
        let dir = scratch("staged");
        let dest = dir.join("out.ags");
        std::fs::write(&dest, b"stale").unwrap();
        staged_write(&dest, b"fresh").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"fresh");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "only the destination may remain"
        );
    }

    #[test]
    fn a_failed_staging_reports_the_destination_not_the_temp() {
        let err = staged_write(Path::new("/nonexistent/dir/out.ags"), b"x").unwrap_err();
        assert_eq!(err.kind, "io");
        assert!(err.message.contains("out.ags"), "{}", err.message);
    }

    /// See `staging_dir` — the same-filesystem property cannot fail an
    /// integration test on a single-filesystem machine, so the choice itself
    /// is the thing asserted.
    #[test]
    fn the_staging_dir_is_the_destinations_own() {
        assert_eq!(
            staging_dir(Path::new("/a/b/out.ags")),
            Path::new("/a/b"),
            "staging anywhere else forfeits rename atomicity"
        );
        assert_eq!(staging_dir(Path::new("out.ags")), Path::new("."));
        assert_eq!(staging_dir(Path::new("./out.ags")), Path::new("."));
    }
}
