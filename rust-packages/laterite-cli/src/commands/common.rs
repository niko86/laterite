//! Shared helpers for the command modules — encoding/edition resolution and the
//! sibling-path conventions, lifted verbatim from the pre-rework `main.rs`.

use std::path::{Path, PathBuf};
use std::process::exit;

use laterite_ags4_validator::CheckOptions;

use crate::cli::DictArgs;

/// The operand that means "read stdin" on `validate`, `read`, `fix` and
/// `certify`, as it does to most Unix tools (#1310).
pub const STDIN: &str = "-";

/// What a report calls the input it read from stdin: where a file's path would
/// go, in the angle brackets the libraries name `<bytes>` / `<text>` input
/// with. Held equal on the three launchers by `tools/xcheck/check_cli_content.py`.
pub const STDIN_LABEL: &str = "<stdin>";

/// Whether an input operand is [`STDIN`].
pub fn is_stdin(path: &Path) -> bool {
    path.as_os_str() == STDIN
}

/// What a report names the input `path` as: the path, or [`STDIN_LABEL`].
pub fn shown(path: &Path) -> &Path {
    if is_stdin(path) {
        Path::new(STDIN_LABEL)
    } else {
        path
    }
}

/// The input's bytes: stdin's when the operand is [`STDIN`], else the file's.
/// Undecoded either way, so `--encoding` reads them as it reads a file.
pub fn read_input(path: &Path) -> std::io::Result<Vec<u8>> {
    if is_stdin(path) {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::stdin().lock(), &mut bytes)?;
        Ok(bytes)
    } else {
        std::fs::read(path)
    }
}

/// Refuse a stdin read the verb cannot finish, exit 5: `why` is the sentence,
/// written out word for word by the wheel's and the Node `lat` as well.
pub fn refuse_stdin(why: &str) -> ! {
    eprintln!("error: {why}");
    exit(5);
}

/// Why a verb that does not read stdin refuses `-`, in any operand: it is a
/// file path there, and a file called `-` is one nobody means.
pub fn stdin_not_read(verb: &str) -> String {
    format!("'-' reads stdin only on validate, read, fix and certify; {verb} needs a file path")
}

/// Map an `--encoding <name>` label to an `encoding_rs` encoding.
///
/// Straight to the parse leaf — this used to be a PRIVATE table with a wider label
/// set than the leaf's (it alone accepted `latin9` / `latin-9`), so
/// `lat --encoding latin-9` worked on the binary while the Python library rejected
/// the same label. Those two aliases were promoted into the leaf; there is now one
/// table, and one label means one thing on every surface.
pub fn resolve_encoding(label: &str) -> Option<&'static encoding_rs::Encoding> {
    laterite_ags4_parse::resolve_encoding(Some(label))
}

/// An `--encoding` given to a verb that takes no other dictionary flag (`read`,
/// `excel`): the encoding, `None` when the flag is absent, or exit 5 in the
/// words `apply_dict_args` refuses an unknown label with.
pub fn encoding_flag(label: Option<&str>) -> Option<&'static encoding_rs::Encoding> {
    let label = label?;
    if let Some(enc) = resolve_encoding(label) {
        return Some(enc);
    }
    let e = laterite_ags4_hostopts::unknown_encoding("--encoding", label);
    eprintln!("error: {e}");
    exit(e.code);
}

/// The source bytes as UTF-8, decoded from `enc` when `--encoding` named one.
/// The read codec takes UTF-8, so a verb that reads through it decodes first,
/// as the library's `Read::encoding` does; left alone without the flag.
///
/// A byte `enc` does not decode exits 4 as not AGS4 rather than becoming
/// U+FFFD: naming an encoding chooses how the bytes read, it does not license
/// replacing the ones that do not (#1377), so `--encoding utf-8` refuses what
/// no flag refuses.
pub fn decoded(raw: Vec<u8>, enc: Option<&'static encoding_rs::Encoding>) -> Vec<u8> {
    let Some(enc) = enc else { return raw };
    let (text, _, had_errors) = enc.decode(&raw);
    if had_errors {
        let refusal = laterite_ags4_core::ags4_codec::ReadRefusal::NotUtf8;
        eprintln!("error: {refusal}");
        exit(refusal.exit_code());
    }
    text.into_owned().into_bytes()
}

/// Fold the shared `--dict-version` / `--dict` / `--encoding` flags onto a base
/// `CheckOptions`, exiting 5 with the pre-rework message on a bad value.
pub fn apply_dict_args(mut opts: CheckOptions, d: &DictArgs) -> CheckOptions {
    if let Some(v) = d.dict_version.as_deref() {
        // The parse (and the generated set + message) is `hostopts` (#923) —
        // one copy per workspace, not per surface.
        opts.dict_version = match laterite_ags4_hostopts::edition(Some(v)) {
            Ok(dv) => dv,
            Err(e) => {
                eprintln!("error: --dict-version: {e}");
                exit(5);
            }
        };
    }
    if let Some(label) = d.encoding.as_deref() {
        if let Some(enc) = resolve_encoding(label) {
            opts.encoding = enc;
        } else {
            // The sentence is `hostopts`', so the wheel's and the Node `lat`
            // print the same one (#1296).
            let e = laterite_ags4_hostopts::unknown_encoding("--encoding", label);
            eprintln!("error: {e}");
            exit(e.code);
        }
    }
    // Asked whenever either flag is given, not only with `--dict`: a
    // `--dict-replace` with nothing to replace with is refused there, never
    // ignored (#1416).
    if d.dict.is_some() || d.dict_replace {
        // The ladder — source arms, replace/force/auto base selection, the
        // contradiction refusal, the advisory-basename rule (laterite-dev#568
        // §2/§4) — is `hostopts` (#923). With `--dict`, `--dict-version`
        // (already folded into `opts.dict_version` above) selects the OVERLAY
        // BASE rather than a bundled edition.
        match laterite_ags4_hostopts::custom_dict(
            d.dict.as_deref(),
            None,
            d.dict_replace,
            opts.dict_version,
            opts.encoding,
            laterite_ags4_hostopts::DictFlags {
                source: "--dict",
                replace: "--dict-replace",
                version: "--dict-version",
            },
        ) {
            Ok(cd) => opts.custom_dict = cd,
            Err(e) => {
                eprintln!("error: {e}");
                exit(e.code);
            }
        }
    }
    opts
}

/// The overlay a `--dict` folded onto `opts` stands for, for the verbs that
/// hand the engine a `Dictionary` themselves (`diff`, `merge`) rather than
/// `CheckOptions`. `None` without `--dict`; a dictionary that will not build
/// exits 5, as `validate` refuses it.
pub fn custom_delta(opts: &CheckOptions) -> Option<laterite_ags4_validator::overlay::OwnedDelta> {
    let custom = opts.custom_dict.as_ref()?;
    match custom.build_delta() {
        Ok(delta) => Some(delta),
        Err(e) => {
            let e = laterite_ags4_validator::ValidatorError::BadDict {
                path: PathBuf::from(&custom.name),
                reason: e.to_string(),
            };
            eprintln!("error: {e}");
            exit(e.exit_code());
        }
    }
}

/// Refuse the first DATA row, across `files`, with more fields than its group
/// declares headings, exit 6 in `lat read`'s sentence, unless
/// `--truncate-excess-fields`. `diff` and `merge` bind cells by heading as
/// `read` does, so without this they compared or merged such a row without its
/// extra values and said nothing (#1423).
pub fn refuse_excess_fields(files: &[&laterite_ags4_parse::ParsedFile], truncate: bool) {
    if truncate {
        return;
    }
    if let Some(refusal) = files.iter().find_map(|pf| {
        laterite_ags4_parse::first_excess_fields_refusal(pf, "--truncate-excess-fields")
    }) {
        eprintln!("error: {refusal}");
        exit(6);
    }
}

/// `<source>.ags.idx` — append `.idx` to the full filename, so
/// `delivery.ags` → `delivery.ags.idx` (matching Python `.certify()`).
pub fn default_index_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(".idx");
    PathBuf::from(s)
}

/// `delivery.ags` → `delivery.fixed.ags` (insert `.fixed` before the extension);
/// an extension-less `foo` → `foo.fixed`.
pub fn sibling_fixed_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("out");
    let fname = match path.extension().and_then(|s| s.to_str()) {
        Some(ext) => format!("{stem}.fixed.{ext}"),
        None => format!("{stem}.fixed"),
    };
    path.with_file_name(fname)
}

/// Read a `--recode` file, `{heading: {from_code: to_code}}`, exiting 3 when it
/// cannot be read and 5 when it is not that shape. A JSON file, as `--dict` is:
/// codes may hold any character, so a file beats a flag syntax that would need
/// escaping of its own. Shared by `merge` and `fix`, so the two read and refuse
/// it the same way.
pub fn read_recode(path: Option<&Path>) -> laterite_ags4_merge::Recode {
    let Some(p) = path else {
        return laterite_ags4_merge::Recode::new();
    };
    let text = match std::fs::read_to_string(p) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {}: {e}", p.display());
            exit(3);
        }
    };
    match serde_json::from_str(&text) {
        Ok(r) => r,
        Err(e) => {
            eprintln!(
                "error: --recode {}: expected a JSON object {{heading: {{from_code: \
                 to_code}}}}: {e}",
                p.display()
            );
            exit(5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use laterite_ags4_validator::DictVersion;

    /// Every edition the DICTIONARY defines must be accepted by `--dict-version`.
    ///
    /// This is the assertion a hand-written match cannot survive. The old code listed
    /// the editions by hand while deriving its *rejection message* from
    /// `DictVersion::ALL` — so bundling a new edition would have produced a CLI that
    /// rejects `4.3` and, in the same breath, tells you `4.3` is one of the values it
    /// expects. Nothing failed, because nothing compared the two.
    ///
    /// It passes trivially today. It is written for the day `ALL` grows: if anyone
    /// reintroduces a hand-list, this goes red the moment the dictionary moves past it.
    #[test]
    fn every_bundled_edition_is_accepted() {
        for dv in DictVersion::ALL {
            let args = DictArgs {
                dict_version: Some(dv.as_str().to_string()),
                dict: None,
                dict_replace: false,
                encoding: None,
            };
            let opts = apply_dict_args(CheckOptions::default(), &args);
            assert_eq!(
                opts.dict_version,
                Some(*dv),
                "--dict-version {} was not accepted, but the dictionary bundles it",
                dv.as_str()
            );
        }
    }

    /// `auto` means "decide from `TRAN_AGS`", i.e. force nothing.
    #[test]
    fn auto_forces_no_edition() {
        let args = DictArgs {
            dict_version: Some("auto".to_string()),
            dict: None,
            dict_replace: false,
            encoding: None,
        };
        assert_eq!(
            apply_dict_args(CheckOptions::default(), &args).dict_version,
            None
        );
    }

    #[test]
    fn default_index_path_appends_ags_idx() {
        // `delivery.ags` → `delivery.ags.idx` (append, matching Python .certify()).
        assert_eq!(
            default_index_path(Path::new("/data/delivery.ags")),
            PathBuf::from("/data/delivery.ags.idx")
        );
    }
}
