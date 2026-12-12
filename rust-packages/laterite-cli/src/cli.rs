//! Command-line surface (clap derive) for `lat` — the reworked AGS4 tool.
//!
//! Follows the CLI lineage (`ags4-forge` / `ags4-corpus-qa`): `--quiet`
//! is the one **global** flag, results to **stdout**, progress to **stderr**, typed
//! exit codes in `after_help`. Each verb owns its flags, so a flag can't reach a
//! verb it doesn't belong to — which is the whole point of laterite-dev#545: `--json`/`--ndjson`
//! are declared **per-verb, only on the verbs that produce a report**, so a verb
//! that can't render JSON (`certify`, the transport verbs, …) rejects the flag
//! structurally instead of accepting it and silently rendering a table. They used to
//! be global bools honoured by 1 of 13 verbs; clap and these declarations are now the
//! gate that keeps that from recurring.
//!
//! `validate` keeps both `--json` and `--ndjson` with identical semantics, so the
//! byte-parity gate (`test_cli_*`) is unaffected. `--json` is `bool` per verb (not
//! the `OutputMode` enum the siblings use) so the report bytes match the pre-rework
//! CLI. `ndjson`↔`json` and `fix --in-place`↔`--fix-out` are the remaining
//! declared mutual exclusions.

use std::path::PathBuf;

use clap::builder::TypedValueParser; // for `.map()` on PossibleValuesParser
use clap::{Args, Parser, Subcommand};
use laterite_ags4_merge::{
    CodeCaseMode, DictRows, EmitMode, MissingTranMode, RowOrder, TypeClashMode,
};
use laterite_ags4_validator::DateMismatchMode;
use laterite_ags4_validator::fixes::FIXABLE_RULE_LABELS;

/// The known subcommand names — the `main` default-subcommand pre-scan uses this
/// to decide whether a bare `lat <file>` should have `validate` spliced in.
pub const SUBCOMMANDS: &[&str] = &[
    "validate", "read", "fix", "diff", "merge", "certify", "rules", "pack", "unpack", "lock",
    "unlock", "excel",
];

/// A flag's value name (`--out` → `PATH`), from the one table the three
/// launchers read (#1442): the wheel and Node ask `hostopts` for it through
/// their bindings, so none of the three keeps a copy. A value flag missing
/// from the table stops `Cli::command()` here, which every test builds.
fn vn(flag: &str) -> &'static str {
    laterite_ags4_hostopts::value_name(flag)
        .unwrap_or_else(|| panic!("{flag} takes a value and has no name in FLAG_VALUE_NAMES"))
}

// Every `Args` struct below is `#[group(skip)]`. clap's derive would make each
// one an argument group, and clap writes a group into a usage line as
// `<FILE|GROUP|--json|...>` once a member of it was read, which the wheel's
// and the Node `lat` cannot know (#1442). A pair of flags refused together is
// a `conflicts_with` for the same reason.

/// The verbs that read stdin when their input operand is `-` (#1310). Every
/// other verb refuses a `-` operand (see `main`'s `stdin_refused`), and the
/// surface census holds the wheel's and the Node `lat`'s lists equal to this.
pub const STDIN_VERBS: &[&str] = &["validate", "read", "fix", "certify"];

#[derive(Parser)]
#[command(name = "lat", about = "AGS4 validate / read / fix / diff / certify", version, after_help = HELP_EPILOG)]
pub struct Cli {
    /// Suppress the progress spinner. Genuinely cross-cutting (every verb has a
    /// spinner to quiet), so unlike `--json`/`--ndjson` it stays global.
    #[arg(long, global = true)]
    pub quiet: bool,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Validate an AGS4 file against the numbered rules (the default verb: a
    /// bare `lat <file>` runs this).
    Validate(ValidateArgs),
    /// Read a group's rows as a table / CSV / JSON — or list the file's group
    /// codes when no group is named.
    Read(ReadArgs),
    /// Mechanically repair an AGS4 file — safe fixes by default, `--risky` adds
    /// the intent-guessing ones. Non-destructive (writes a sibling).
    Fix(FixArgs),
    /// Compare two revisions — the KEY-aware / type-aware delta.
    Diff(DiffArgs),
    /// Merge N deliveries of one project into a single file — KEY-aware,
    /// argument-order recency, union-not-intersection. Every value is written
    /// as its file had it; `lat fix` on the merged file is the repair.
    Merge(MergeArgs),
    /// Mint the `.ags.idx` validity certificate for an error-clean file.
    Certify(CertifyArgs),
    /// Print the AGS4 rule catalogue (no input file needed).
    Rules(RulesArgs),
    /// Dump this binary's own parser as JSON — the AUTHORITY the surface census
    /// diffs the uvx / npx launchers against (`tools/gen_census.py`). Hidden: a
    /// machine door, not a user command.
    #[command(hide = true)]
    Census,
    /// Package a file for transport — zstd-compress (any file type).
    #[cfg(feature = "transport")]
    Pack(PackArgs),
    /// Restore a `pack`ed file — zstd-decompress.
    #[cfg(feature = "transport")]
    Unpack(UnpackArgs),
    /// Encrypt + compress a file with an age passphrase (zstd + age).
    #[cfg(feature = "transport")]
    Lock(LockArgs),
    /// Decrypt + decompress a `lock`ed file.
    #[cfg(feature = "transport")]
    Unlock(UnlockArgs),
    /// Convert AGS4 ↔ Excel — direction inferred from the output extension
    /// (`.xlsx` ⇒ export, `.ags` ⇒ import; override with `--export` / `--import`).
    #[cfg(feature = "excel")]
    Excel(ExcelArgs),
}

/// The passphrase source shared by `lock` / `unlock`. We never take a `--password`
/// flag — argv leaks into `ps` and shell history; precedence is `--password-file`
/// → `$LAT_TRANSPORT_PASSWORD` → an interactive TTY prompt.
#[cfg(feature = "transport")]
#[derive(Args)]
#[group(skip)]
pub struct PasswordArgs {
    /// Read the passphrase from <path> (a trailing newline is stripped).
    #[arg(long, value_name = vn("--password-file"))]
    pub password_file: Option<PathBuf>,
}

#[cfg(feature = "transport")]
#[derive(Args)]
#[group(skip)]
pub struct PackArgs {
    /// The file to package (any type — `.ags`, anything).
    pub input: PathBuf,
    /// The `.zst` output path.
    pub output: PathBuf,
    /// zstd level: 1 (fastest) – 22 (highest ratio). 9 is the AGS sweet spot.
    /// 0 is zstd's own default; a negative level is faster and compresses less.
    // The range is enforced, not just documented: zstd clamps a level outside
    // it, so `--level 999` used to succeed at a level nobody asked for.
    // `allow_negative_numbers` because `--level -1` is a level, and clap would
    // otherwise read it as an unknown flag.
    #[arg(
        long,
        value_name = vn("--level"),
        default_value_t = 9,
        allow_negative_numbers = true,
        value_parser = clap::value_parser!(i32).range(zstd_levels())
    )]
    pub level: i32,
}

/// The `--level` values `pack` and `lock` accept: every level zstd itself does,
/// its negative (fast) levels and 0 (its default) included.
// Asked of the transport crate, which asks zstd, so this parser and the library
// call behind it cannot disagree about what a level is. `i64` because that is
// what clap's ranged parser compares in.
#[cfg(feature = "transport")]
fn zstd_levels() -> std::ops::RangeInclusive<i64> {
    let levels = laterite_ags4_core::transport::level_range();
    i64::from(*levels.start())..=i64::from(*levels.end())
}

/// The `--log-n` values `lock` accepts: the work factors the library will use.
// The library refuses the rest too, but as a schema error (exit 6). Refusing
// them here makes every bad `--log-n` the same invalid value (exit 5), where a
// `u8` alone let 0 and 21 to 255 through to the other exit code.
#[cfg(feature = "transport")]
fn log_n_values() -> std::ops::RangeInclusive<i64> {
    let factors = laterite_ags4_core::transport::LOG_N_RANGE;
    i64::from(*factors.start())..=i64::from(*factors.end())
}

#[cfg(feature = "transport")]
#[derive(Args)]
#[group(skip)]
pub struct UnpackArgs {
    /// The `pack`ed (`.zst`) file.
    pub input: PathBuf,
    /// The restored output path.
    pub output: PathBuf,
}

#[cfg(feature = "transport")]
#[derive(Args)]
#[group(skip)]
pub struct LockArgs {
    /// The file to encrypt (any type).
    pub input: PathBuf,
    /// The `.age` output path.
    pub output: PathBuf,
    /// zstd level applied before encryption: 1 – 22 (default 9); 0 and
    /// negative levels as for `pack`.
    #[arg(
        long,
        value_name = vn("--level"),
        default_value_t = 9,
        allow_negative_numbers = true,
        value_parser = clap::value_parser!(i32).range(zstd_levels())
    )]
    pub level: i32,
    /// scrypt work factor `log2(N)` for the passphrase KDF, 1 – 20 (default
    /// 18 — the interop-pinned value the browser + library use).
    // `allow_negative_numbers` although no negative is a work factor: without
    // it clap reads `--log-n -1` as an unknown flag `-1`, and the refusal names
    // the wrong thing. With it the value reaches the range and is refused there.
    #[arg(
        long,
        value_name = vn("--log-n"),
        allow_negative_numbers = true,
        value_parser = clap::value_parser!(u8).range(log_n_values())
    )]
    pub log_n: Option<u8>,
    #[command(flatten)]
    pub password: PasswordArgs,
}

#[cfg(feature = "transport")]
#[derive(Args)]
#[group(skip)]
pub struct UnlockArgs {
    /// The `lock`ed (`.age`) file.
    pub input: PathBuf,
    /// The decrypted output path.
    pub output: PathBuf,
    #[command(flatten)]
    pub password: PasswordArgs,
}

#[cfg(feature = "excel")]
#[derive(Args)]
#[group(skip)]
pub struct ExcelArgs {
    /// The input file (`.ags` to export, `.xlsx` to import).
    pub input: PathBuf,
    /// The output file: `.xlsx` ⇒ export (AGS4 → Excel), `.ags` ⇒ import.
    pub output: PathBuf,
    /// Force AGS4 → Excel (else the direction is inferred from `output`).
    #[arg(long, conflicts_with = "import")]
    pub export: bool,
    /// Force Excel → AGS4 (else the direction is inferred from `output`).
    #[arg(long)]
    pub import: bool,
    /// (import only) leave numeric-looking columns as text, don't reformat them.
    #[arg(long)]
    pub no_format_numeric: bool,
    /// (export only) write a file with duplicate headings (AGS4 Rule 7) instead
    /// of refusing it, suffixing the repeats `__2`, `__3`, … so no column is
    /// lost, as `lat read`'s flag of the same name reads it. The workbook is
    /// deliberately NOT one that imports back to valid AGS4 — this recovers
    /// data, it does not repair the file. To repair it, use `lat fix --risky`.
    #[arg(long)]
    pub recover_duplicate_headings: bool,
    /// (export only) write a DATA row that has more fields than its group
    /// declares headings (AGS4 Rules 4/5) without the extra values, instead of
    /// refusing the file, as `lat read`'s flag of the same name reads it.
    /// Nothing can say which heading they belonged to, so the row is written
    /// deliberately SHORTENED. This salvages data; it does not repair the file.
    #[arg(long)]
    pub truncate_excess_fields: bool,
    /// (export only) write only these groups, one worksheet each, in this
    /// order: a comma-separated list of group codes, e.g. `LOCA,SAMP`. A group
    /// the file does not have is skipped with a warning.
    // One flag holding a list, not a flag given once per group: every `lat`
    // flag is single-use, on all three launchers (#1296).
    #[arg(
        long,
        value_name = vn("--groups"),
        value_delimiter = ',',
        action = clap::ArgAction::Set,
        value_parser = clap::builder::NonEmptyStringValueParser::new(),
    )]
    pub groups: Option<Vec<String>>,
    /// (export only) source file encoding (default utf-8): utf-8 | cp1252 |
    /// latin1 | iso-8859-1 | iso-8859-15.
    #[arg(long, value_name = vn("--encoding"))]
    pub encoding: Option<String>,
}

/// Dictionary + encoding flags shared by every file-consuming verb.
#[derive(Args)]
#[group(skip)]
pub struct DictArgs {
    /// Force a bundled edition: `auto` (default — from the file's `TRAN_AGS`) |
    /// 4.0.3 | 4.0.4 | 4.1 | 4.1.1 | 4.2. With `--dict`, selects the overlay BASE.
    #[arg(long, value_name = vn("--dict-version"))]
    pub dict_version: Option<String>,
    /// Custom dictionary override (laterite-dev#568): an `.ags` or JSON dictionary layered over
    /// a base edition detected from the dictionary itself. Overrides of standard
    /// definitions are honoured with a warning.
    #[arg(long, value_name = vn("--dict"))]
    pub dict: Option<PathBuf>,
    /// (with `--dict`) treat the custom dictionary as a FULL REPLACEMENT — no base
    /// edition contributes. Cannot be combined with `--dict-version`.
    #[arg(long)]
    pub dict_replace: bool,
    /// Source file encoding (default utf-8): utf-8 | cp1252 | latin1 |
    /// iso-8859-1 | iso-8859-15.
    #[arg(long, value_name = vn("--encoding"))]
    pub encoding: Option<String>,
}

#[derive(Args)]
#[group(skip)]
pub struct ValidateArgs {
    /// The .ags file to validate.
    pub file: PathBuf,
    #[command(flatten)]
    pub dict: DictArgs,
    /// Machine-readable findings (pretty JSON).
    #[arg(long)]
    pub json: bool,
    /// One flat JSON object per finding per line.
    #[arg(long, conflicts_with = "json")]
    pub ndjson: bool,
    /// Errors only — suppress the WARNING tier (shown by default).
    #[arg(long)]
    pub no_warnings: bool,
    /// Fail on warnings too (like a compiler's `-Werror`). Warnings are shown
    /// by default but do not affect the exit code; this opts into that.
    /// Contradicts `--no-warnings`, which suppresses the tier entirely.
    #[arg(long, conflicts_with = "no_warnings")]
    pub warnings_as_errors: bool,
    /// Include FYI-severity findings (e.g. Rule 1).
    #[arg(long)]
    pub show_fyi: bool,
    /// Also run Rule 20's on-disk check (the sibling FILE/ tree must exist).
    #[arg(long)]
    pub check_files: bool,
    /// Write the active format to <path> instead of stdout.
    #[arg(long, value_name = vn("--out"))]
    pub out: Option<PathBuf>,
    /// Also tee the JSON report to <path> while the normal report still prints.
    #[arg(long, value_name = vn("--json-out"))]
    pub json_out: Option<PathBuf>,
    /// Consume an `.ags.idx` certificate: if fresh + same-engine + profile-
    /// covering, skip the rule engine and report the certified verdict.
    #[arg(long, value_name = vn("--index"))]
    pub index: Option<PathBuf>,
    /// Keep at most N findings per rule; past N a rule is only counted. The
    /// verdict, exit code and counts still cover every finding, and the report
    /// names the rules that were cut. 0 reports the counts alone.
    // `allow_negative_numbers` for the reason `--log-n` has it: so a `-1`
    // after a space is refused as this flag's value, not as an unknown flag.
    #[arg(long, value_name = vn("--max-findings-per-rule"), allow_negative_numbers = true)]
    pub max_findings_per_rule: Option<usize>,
    /// Interactive findings browser (needs the `tui` build feature + a terminal).
    /// It browses every finding, so it takes no cap.
    #[cfg(feature = "tui")]
    #[arg(long, conflicts_with = "max_findings_per_rule")]
    pub tui: bool,
}

#[derive(Args)]
#[group(skip)]
pub struct ReadArgs {
    /// The .ags file to read.
    pub file: PathBuf,
    /// The group code to dump (e.g. `LOCA`). Omit to list the file's group codes.
    pub group: Option<String>,
    /// Machine-readable output (JSON).
    #[arg(long)]
    pub json: bool,
    /// Output CSV (quote-doubling) instead of the aligned table.
    #[arg(long, conflicts_with = "json")]
    pub csv: bool,
    /// Write the output to <path> instead of stdout.
    #[arg(long, value_name = vn("--out"))]
    pub out: Option<PathBuf>,
    /// Read a file with duplicate headings (AGS4 Rule 7) instead of refusing it,
    /// suffixing the repeats `__2`, `__3`, … so no column is lost. The output is
    /// deliberately NOT valid AGS4 — this recovers data, it does not repair the
    /// file. To repair it, use `lat fix --risky`.
    #[arg(long)]
    pub recover_duplicate_headings: bool,
    /// Read a file whose DATA row has more fields than its group declares
    /// headings (AGS4 Rules 4/5) instead of refusing it, discarding the extra
    /// values. Nothing can say which heading they belonged to, so the row comes
    /// back deliberately SHORTENED — this salvages data, it does not repair the
    /// file, and the result must not be certified.
    #[arg(long)]
    pub truncate_excess_fields: bool,
    /// Source file encoding (default utf-8): utf-8 | cp1252 | latin1 |
    /// iso-8859-1 | iso-8859-15.
    #[arg(long, value_name = vn("--encoding"))]
    pub encoding: Option<String>,
}

#[derive(Args)]
#[group(skip)]
pub struct FixArgs {
    /// The .ags file to repair.
    pub file: PathBuf,
    #[command(flatten)]
    pub dict: DictArgs,
    /// Machine-readable report of what was repaired (JSON).
    #[arg(long)]
    pub json: bool,
    /// Also apply the intent-guessing fixes (duplicate-heading rename, date
    /// rewrites that need a guess, smart-quote→ASCII).
    #[arg(long)]
    pub risky: bool,
    /// Overwrite the source file in place.
    #[arg(long, conflicts_with = "fix_out")]
    pub in_place: bool,
    /// Write the repaired file to <path>.
    #[arg(long, value_name = vn("--fix-out"))]
    pub fix_out: Option<PathBuf>,
    /// ABBR codes under one heading that differ only by letter case
    /// ("Undisturbed" / "UNDISTURBED"):
    ///
    ///   keep     — leave every spelling as written (default)
    ///   standard — rewrite a set to the edition's standard code when exactly
    ///              one matches it ignoring case, in ABBR and every PA cell
    ///              under that heading; a set with none, or several, is left
    ///              as written.
    ///
    /// A rewrite that would give two rows the same KEY is never made: that
    /// set is left as written and named in a "left … as written" line (and in
    /// --json under "skipped", present only when something was skipped), not
    /// counted as a residual finding. The allowed values are projected from
    /// `CodeCaseMode::ALL`, as `lat merge --on-code-case` is.
    #[arg(
        long,
        value_name = vn("--on-code-case"),
        default_value = "keep",
        value_parser = clap::builder::PossibleValuesParser::new(CodeCaseMode::ALL.map(|m| m.as_str()))
            .map(|s| s.parse::<CodeCaseMode>().expect("clap restricted the value")),
    )]
    pub on_code_case: CodeCaseMode,
    /// A JSON file naming code rewrites, `{"HEADING": {"FROM": "TO"}}` — e.g.
    /// `{"TRIG_COND": {"Undisturbed": "UNDISTURBED"}}`. Applied like
    /// --on-code-case standard and before it. A heading the file does not
    /// type PA, or a code it does not use, is refused.
    #[arg(long, value_name = vn("--recode"))]
    pub recode: Option<PathBuf>,
    /// A DT column whose values do not follow the UNIT it declares:
    ///
    ///   values — rewrite the values into the declared format (default). One
    ///            fix for the column when every value shares one other form:
    ///            safe when each reads with certainty, --risky when day and
    ///            month cannot be told apart. When only some values are off,
    ///            --risky converts each readable one on its own.
    ///   unit   — rewrite the UNIT to declare the values as they stand, and
    ///            list the new unit in the UNIT group when it is missing.
    ///            Needs --risky, and a column whose every value shares one
    ///            form; nothing is offered on any other column.
    ///
    /// A value that is no real date is never changed. The allowed values are
    /// projected from `DateMismatchMode::ALL`.
    #[arg(
        long,
        value_name = vn("--on-date-mismatch"),
        default_value = "values",
        value_parser = clap::builder::PossibleValuesParser::new(DateMismatchMode::ALL.map(|m| m.as_str()))
            .map(|s| s.parse::<DateMismatchMode>().expect("clap restricted the value")),
    )]
    pub on_date_mismatch: DateMismatchMode,
    /// Apply only the fixes for these rules: a comma-separated list of rule
    /// labels, e.g. `8,4`. `--risky` still decides whether a risky fix among
    /// them is applied. The labels are the fixable rules `lat rules` marks,
    /// projected from the engine's own list.
    #[arg(
        long,
        value_name = vn("--only"),
        value_delimiter = ',',
        action = clap::ArgAction::Set,
        value_parser = clap::builder::PossibleValuesParser::new(FIXABLE_RULE_LABELS),
    )]
    pub only: Option<Vec<String>>,
    /// Apply every fix but those for these rules: a comma-separated list of
    /// rule labels, as for --only.
    #[arg(
        long,
        value_name = vn("--exclude"),
        value_delimiter = ',',
        action = clap::ArgAction::Set,
        value_parser = clap::builder::PossibleValuesParser::new(FIXABLE_RULE_LABELS),
    )]
    pub exclude: Option<Vec<String>>,
}

#[derive(Args)]
#[group(skip)]
pub struct DiffArgs {
    /// The baseline .ags file.
    pub file: PathBuf,
    /// The revision .ags file to compare against.
    pub other: PathBuf,
    #[command(flatten)]
    pub dict: DictArgs,
    /// Machine-readable delta (JSON).
    #[arg(long)]
    pub json: bool,
    /// List at most N changed, added or removed rows per group in --json; the
    /// counts still cover every row. 0 lists none.
    // `allow_negative_numbers` for the reason `--log-n` has it: so a `-1`
    // after a space is refused as this flag's value, not as an unknown flag.
    #[arg(long, value_name = vn("--max-rows-per-group"), allow_negative_numbers = true)]
    pub max_rows_per_group: Option<usize>,
    /// Compare a DATA row that has more fields than its group declares
    /// headings (AGS4 Rules 4/5) without the extra values, instead of refusing
    /// the file. Nothing can say which heading they belonged to, so the row is
    /// compared deliberately SHORTENED, as `lat read --truncate-excess-fields`
    /// reads it.
    #[arg(long)]
    pub truncate_excess_fields: bool,
}

#[derive(Args)]
#[group(skip)]
pub struct MergeArgs {
    /// The .ags deliveries to merge, earliest first — the LAST file wins a KEY
    /// conflict (argument order is authority). At least two.
    #[arg(required = true, num_args = 2..)]
    pub files: Vec<PathBuf>,
    /// Where to write the merged .ags. A deliberate choice, so required — never a
    /// silent default over one of the inputs.
    #[arg(long, value_name = vn("--out"))]
    pub out: PathBuf,
    /// How to settle a heading two deliveries typed differently:
    ///
    ///   error   — refuse (default; reconciling two producers' types is high-stakes)
    ///   promote — keep the greatest precision when every code is nDP (e.g. 2DP + 5DP
    ///             -> 5DP) and zero-pad the coarser values
    ///   coerce  — promote, and a column one delivery declared X joins the typed
    ///             column; values are zero-padded, and one that cannot be is kept as
    ///             written and warned
    ///   widen   — always finishes: U (any number) when every code is a number type,
    ///             X (free text) otherwise; no value is rewritten
    ///   round   — take the coarsest precision when every code is nDP and round half
    ///             away from zero; refuses a KEY heading
    ///
    /// promote, coerce and round stop, naming every column they could not settle,
    /// rather than turn a column to text.
    ///
    /// The allowed values are projected from `TypeClashMode::ALL`, so the CLI cannot
    /// drift from the library's vocabulary.
    #[arg(
        long,
        value_name = vn("--on-type-clash"),
        default_value = "error",
        value_parser = clap::builder::PossibleValuesParser::new(TypeClashMode::ALL.map(|m| m.as_str()))
            .map(|s| s.parse::<TypeClashMode>().expect("clap restricted the value")),
    )]
    pub on_type_clash: TypeClashMode,
    /// What to do when none of the --tran-* flags is given and the deliveries
    /// carry TRAN rows of their own:
    ///
    ///   reconcile — merge TRAN like any other group and warn (default). Each
    ///               delivery's TRAN row survives, because `TRAN_ISNO` is a KEY
    ///               heading and issue numbers differ — and Rule 14 allows one.
    ///   error     — refuse, before anything is written to --out
    ///
    /// The allowed values are projected from `MissingTranMode::ALL`, so the CLI
    /// cannot drift from the library's vocabulary.
    #[arg(
        long,
        value_name = vn("--on-missing-tran"),
        default_value = "reconcile",
        value_parser = clap::builder::PossibleValuesParser::new(MissingTranMode::ALL.map(|m| m.as_str()))
            .map(|s| s.parse::<MissingTranMode>().expect("clap restricted the value")),
    )]
    pub on_missing_tran: MissingTranMode,
    /// What to do with the deliveries' unioned DICT rows:
    ///
    ///   keep  — write them as reconciled (default)
    ///   prune — drop each row that restates a standard group or heading, or
    ///           defines one the merged file lacks; the DICT moves after the
    ///           other groups, and is left out if no row remains. Never adds
    ///           a finding.
    ///
    /// The allowed values are projected from `DictRows::ALL`, so the CLI cannot
    /// drift from the library's vocabulary.
    #[arg(
        long,
        value_name = vn("--dict-rows"),
        default_value = "keep",
        value_parser = clap::builder::PossibleValuesParser::new(DictRows::ALL.map(|m| m.as_str()))
            .map(|s| s.parse::<DictRows>().expect("clap restricted the value")),
    )]
    pub dict_rows: DictRows,
    /// The order the merged rows are written in:
    ///
    ///   input — first-seen order across the deliveries (default)
    ///   key   — each group sorted by its KEY headings: numeric TYPEs by
    ///           value, others in natural order (BH2 before BH10), blanks
    ///           last. TRAN/TYPE/UNIT/ABBR/DICT stay as given. Applied after
    ///           reconciliation, so it never changes which row wins.
    ///
    /// The allowed values are projected from `RowOrder::ALL`, as `--dict-rows`'
    /// are from `DictRows::ALL`.
    #[arg(
        long,
        value_name = vn("--row-order"),
        default_value = "input",
        value_parser = clap::builder::PossibleValuesParser::new(RowOrder::ALL.map(|m| m.as_str()))
            .map(|s| s.parse::<RowOrder>().expect("clap restricted the value")),
    )]
    pub row_order: RowOrder,
    /// ABBR codes under one heading that differ only by letter case
    /// ("Undisturbed" / "UNDISTURBED") are always warned (`abbr_code_case`):
    ///
    ///   keep     — leave every spelling as written (default)
    ///   standard — rewrite a set to the edition's standard code when exactly
    ///              one matches it ignoring case, in ABBR and every PA cell
    ///              under that heading; a set with none, or several, is left
    ///              as written. Applied before reconciliation, so a settled
    ///              case difference is not a revision.
    ///
    /// A rewrite that would give two rows the same KEY is refused. The allowed
    /// values are projected from `CodeCaseMode::ALL`.
    #[arg(
        long,
        value_name = vn("--on-code-case"),
        default_value = "keep",
        value_parser = clap::builder::PossibleValuesParser::new(CodeCaseMode::ALL.map(|m| m.as_str()))
            .map(|s| s.parse::<CodeCaseMode>().expect("clap restricted the value")),
    )]
    pub on_code_case: CodeCaseMode,
    /// A JSON file naming code rewrites, `{"HEADING": {"FROM": "TO"}}` — e.g.
    /// `{"TRIG_COND": {"Undisturbed": "UNDISTURBED"}}`. Applied like
    /// --on-code-case standard and before it, so it wins for the sets it names.
    /// A heading no delivery types PA, or a code none uses, is refused.
    #[arg(long, value_name = vn("--recode"))]
    pub recode: Option<PathBuf>,
    /// Issue reference (`TRAN_ISNO`) for the merged file's own synthesised TRAN.
    /// With the other four --tran-* flags, a fresh merge-transmission TRAN is
    /// written (recording the inputs' ISNOs/dates in `TRAN_REM`); with none of
    /// them, TRAN is reconciled and a warning notes no stamp was supplied.
    #[arg(long, value_name = vn("--tran-issue"))]
    pub tran_issue: Option<String>,
    /// Production date (`TRAN_DATE`, yyyy-mm-dd) for the merged file's TRAN.
    #[arg(long, value_name = vn("--tran-date"))]
    pub tran_date: Option<String>,
    /// Producer / recipient / status for the merged TRAN. REQUIRED with the
    /// other two: all five are REQUIRED headings, so it is all five or none.
    /// (This line used to say "optional", which was true of an older
    /// issue-plus-date rule and has not been since.)
    #[arg(long, value_name = vn("--tran-producer"))]
    pub tran_producer: Option<String>,
    #[arg(long, value_name = vn("--tran-recipient"))]
    pub tran_recipient: Option<String>,
    #[arg(long, value_name = vn("--tran-status"))]
    pub tran_status: Option<String>,
    /// What was transferred (`TRAN_DESC`). Genuinely optional — an OTHER
    /// heading, so it stands outside the all-five rule.
    #[arg(long, value_name = vn("--tran-description"))]
    pub tran_description: Option<String>,
    /// Free remarks (`TRAN_REM`). Optional, and APPENDED to merge's own
    /// provenance note rather than replacing it — both are true of the result.
    #[arg(long, value_name = vn("--tran-remarks"))]
    pub tran_remarks: Option<String>,
    /// Merge a DATA row that has more fields than its group declares headings
    /// (AGS4 Rules 4/5) without the extra values, instead of refusing the
    /// file. Nothing can say which heading they belonged to, so the merged row
    /// is deliberately SHORTENED, as `lat read --truncate-excess-fields` reads
    /// it.
    #[arg(long)]
    pub truncate_excess_fields: bool,
    /// What the write that ends the merge does about findings on the merged
    /// file:
    ///
    ///   report   write every value as merge left it (default)
    ///   autofix  also apply the validator's safe repairs; nothing in the
    ///            merge report lists what they changed (`lat fix` on the
    ///            merged file does)
    ///   strict   refuse a merged file with an error-severity finding,
    ///            writing nothing
    ///
    /// The values and the default are Python's and Node's `merge(mode=)`. The
    /// allowed values are projected from `EmitMode::ALL`.
    #[arg(
        long,
        value_name = vn("--mode"),
        default_value = "report",
        value_parser = clap::builder::PossibleValuesParser::new(EmitMode::ALL.map(|m| m.as_str()))
            .map(|s| {
                EmitMode::ALL
                    .into_iter()
                    .find(|m| m.as_str() == s)
                    .expect("clap restricted the value")
            }),
    )]
    pub mode: EmitMode,
    #[command(flatten)]
    pub dict: DictArgs,
    /// Machine-readable merge report (JSON).
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
#[group(skip)]
pub struct RulesArgs {
    /// Machine-readable catalogue (JSON).
    #[arg(long)]
    pub json: bool,
}

#[derive(Args)]
#[group(skip)]
pub struct CertifyArgs {
    /// The .ags file to certify (must validate error-clean).
    pub file: PathBuf,
    #[command(flatten)]
    pub dict: DictArgs,
    // `--check-files` was here. It recorded, in the certificate, that Rule 20's on-disk
    // half had run — and a later `lat validate --check-files --index` read that record
    // and skipped the check. Delete the FILE/ tree in between and the file still
    // reported clean: the .ags bytes had not moved, so the certificate was still
    // "valid". A certificate is a statement about bytes; the directory beside them is
    // not one, and there is now nowhere in the format to pretend otherwise. Use
    // `lat validate --check-files`, which runs it live, every time.
    /// Write the certificate to <path> instead of <file>.ags.idx.
    #[arg(long, value_name = vn("--out"))]
    pub out: Option<PathBuf>,
}

const HELP_EPILOG: &str = "\
exit codes:
  0  clean            1  findings          3  not found / unreadable
  4  not AGS4         5  bad arguments     6  schema violation

A bare `lat <file.ags>` is shorthand for `lat validate <file.ags>`.";
