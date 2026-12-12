//! PyO3 wrappers over the `laterite_ags4_core::registry` module.
//!
//! Read-only at this stage (D2 of
//! the static Rust registry to Python as JSON-shaped data so a thin
//! Python facade (`laterite/registry.py`) can produce equivalent
//! msgspec.Struct objects without re-parsing the on-disk JSON. D4a
//! later routed the Python-side registry facade through this same
//! path, collapsing the duplicate-parse.
//!
//! Mutation (`register` / passthrough auto-registration) stays Python-
//! side as an overlay merged with this base — see D4a in the plan.

use laterite_ags4_core::registry::{ancestor_chain, inherited_key_names, registry};
use laterite_ags4_merge::{CodeCaseMode, DictRows, MissingTranMode, RowOrder, TypeClashMode};
use laterite_ags4_validator::dict::DictVersion;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// All groups serialised as a JSON array, in declaration order. The
/// per-group field order matches the dictionary's declaration order
/// thanks to `serde_json::preserve_order` (the same feature flag every
/// producing crate sets) + the `GroupDescriptor` struct field order.
///
/// Returning a JSON string rather than a list-of-dicts avoids walking
/// every nested heading through PyO3's per-call type conversion — one
/// large UTF-8 buffer crosses the boundary, then Python's msgspec
/// decodes into typed structs in C.
#[pyfunction]
fn registry_groups_json() -> String {
    registry().to_groups_json()
}

/// Parent chain from `code` up to the registry root (`[code, parent,
/// ..., root]`). Matches Python's `_ddl._ancestor_chain` direction.
/// Raises `ValueError` if `code` isn't in the registry — distinguishes
/// "no parent" (root group, returns `[code]`) from "unknown code".
#[pyfunction]
fn registry_ancestor_chain(code: &str) -> PyResult<Vec<String>> {
    let reg = registry();
    if reg.get(code).is_none() {
        return Err(PyValueError::new_err(format!(
            "unknown group code: {code:?}"
        )));
    }
    Ok(ancestor_chain(reg, code)
        .into_iter()
        .map(|g| g.code.clone())
        .collect())
}

/// KEY heading names a group inherits from its parent (Python's
/// `_ddl._inherited_key_names`). Returns a sorted list for determinism;
/// callers that want set semantics can wrap in `set()`.
#[pyfunction]
fn registry_inherited_key_names(code: &str) -> PyResult<Vec<String>> {
    let reg = registry();
    let g = reg
        .get(code)
        .ok_or_else(|| PyValueError::new_err(format!("unknown group code: {code:?}")))?;
    let mut names: Vec<String> = inherited_key_names(reg, g).into_iter().collect();
    names.sort();
    Ok(names)
}

/// The bundled standard dictionary for `edition`, serialised as JSON — the
/// `{ags_edition, groups:[{code, contents, parent, headings:[…]}]}` shape the
/// browser and Node's `registry.dictionary()` also render, from the ONE shared
/// `dict::dictionary_dto` builder (#294 F#6). `edition` `None`/`"auto"` → the
/// fallback edition; else `4.0.3|4.0.4|4.1|4.1.1|4.2`. Raises `ValueError` on an
/// unknown edition. (The union `GROUPS` stays the default registry; this is the
/// per-edition, standard-dictionary view.)
#[pyfunction]
#[pyo3(signature = (edition=None))]
// PyO3 boundary: owns the deserialized input
#[allow(clippy::needless_pass_by_value)]
fn registry_dictionary_json(edition: Option<String>) -> PyResult<String> {
    let version = crate::parse_dv(edition.as_deref())
        .map_err(PyValueError::new_err)?
        .unwrap_or(laterite_ags4_validator::dict::FALLBACK);
    let dto = laterite_ags4_validator::dict::dictionary_dto(version);
    Ok(serde_json::to_string(&dto).expect("dictionary serialises"))
}

/// The bundled standard abbreviation list for `edition`, serialised as JSON in
/// the requested `shape` (`"flat"` → `[{heading, code, description}]`,
/// `"nested"` → `{heading: [{code, description}]}`), from the ONE shared
/// `dict::abbreviations_dto` builder Node's `registry.abbreviations()` also
/// renders. `edition` resolves exactly as [`registry_dictionary_json`]'s does.
/// Raises `ValueError` on an unknown edition or shape. `shape` is required here
/// (the Python wrapper owns the `"flat"` default) and taken as any object, so
/// `None` or a non-string is refused with the same `ValueError` as a misspelt
/// shape rather than slipping through as the default or surfacing as a
/// `TypeError` from argument extraction.
#[pyfunction]
#[pyo3(signature = (edition, shape))]
// PyO3 boundary: owns the deserialized input
#[allow(clippy::needless_pass_by_value)]
fn registry_abbreviations_json(
    edition: Option<String>,
    shape: &Bound<'_, PyAny>,
) -> PyResult<String> {
    use laterite_ags4_validator::dict::{AbbreviationShape, abbreviations_dto};
    let version = crate::parse_dv(edition.as_deref())
        .map_err(PyValueError::new_err)?
        .unwrap_or(laterite_ags4_validator::dict::FALLBACK);
    let label = match shape.extract::<String>() {
        Ok(s) => s,
        Err(_) => shape.repr()?.to_string(),
    };
    let shape = AbbreviationShape::from_label(Some(&label)).map_err(PyValueError::new_err)?;
    let dto = abbreviations_dto(version, shape);
    Ok(serde_json::to_string(&dto).expect("abbreviations serialise"))
}

/// What THIS SURFACE resolves an encoding label to — the canonical `encoding_rs`
/// name (`"UTF-8"`, `"windows-1252"`, `"ISO-8859-15"`), or `None` if it refuses.
///
/// The wheel's read/validate/fix paths call `laterite_ags4_parse::resolve_encoding`
/// and raise on `None`; this reports the same answer without needing a file. The
/// surface census diffs it against the other launchers, which is how a surface that
/// quietly re-adds a UTF-8 fallback for unknown labels (Node had exactly that) shows
/// up as `"cp1252x" -> "UTF-8"` instead of `None`.
#[pyfunction]
fn resolve_encoding_label(label: Option<&str>) -> Option<String> {
    laterite_ags4_parse::resolve_encoding(label).map(|e| e.name().to_string())
}

/// What the wheel's `lat` says to an `--encoding` label, or `None` for one it
/// takes: the sentence the Rust binary prints, from the one place it is
/// written (`hostopts`), asked of the same resolver as the function above.
#[pyfunction]
fn cli_encoding_refusal(label: &str) -> Option<String> {
    match laterite_ags4_parse::resolve_encoding(Some(label)) {
        Some(_) => None,
        None => Some(laterite_ags4_hostopts::unknown_encoding("--encoding", label).message),
    }
}

/// A refusal the wheel's `lat` prints, by its id (`stdin_not_read`) and the
/// parts of it that change, in the Rust binary's words: the one copy is
/// `hostopts`' `Refusal` (#1442), so the launcher types none of them out.
/// `ValueError` for an id no refusal has, or the wrong number of parts.
#[pyfunction]
#[allow(clippy::needless_pass_by_value)] // PyO3 boundary: owns the extracted list
fn cli_refusal(id: &str, args: Vec<String>) -> PyResult<String> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    laterite_ags4_hostopts::Refusal::from_id(id, &args)
        .map(|r| r.to_string())
        .ok_or_else(|| {
            pyo3::exceptions::PyValueError::new_err(format!(
                "no refusal {id:?} takes {} part(s)",
                args.len()
            ))
        })
}

/// Each `lat` flag that takes a value, and the name its value is shown with
/// (`--out` → `PATH`): `hostopts`' table, which the binary's clap reads too
/// (#1442). The wheel's parser takes its value names from here.
#[pyfunction]
fn cli_value_names() -> Vec<(&'static str, &'static str)> {
    laterite_ags4_hostopts::FLAG_VALUE_NAMES.to_vec()
}

/// The bundled AGS4 editions, oldest first — `["4.0.3", … "4.2"]`.
///
/// GENERATED, all the way down: `DictVersion::ALL` is emitted by the reference
/// leaf's `build.rs` from `ags_dictionary.json`. Exposed so Python does not keep a
/// hand-written copy of a set the dictionary already defines — it had three
/// (`_cli.py`'s `--dict-version` choices, the `Edition` type, `registry.py`), and a
/// new edition would have reached none of them.
#[pyfunction]
fn registry_editions() -> Vec<String> {
    DictVersion::ALL.iter().map(|v| v.as_str().into()).collect()
}

/// The edition `auto` resolves to when a file's `TRAN_AGS` is missing or
/// unrecognised (the union's `fallback_edition`, generated). Exposed for the same
/// reason as [`registry_editions`]: so no surface hard-codes it.
#[pyfunction]
fn registry_fallback_edition() -> String {
    laterite_ags4_validator::dict::FALLBACK.as_str().into()
}

/// The `--on-type-clash` modes merge accepts, in declaration order —
/// `["error", "promote", "coerce", "widen", "round"]`.
///
/// Same reason as [`registry_editions`]: the set is defined once, by
/// [`TypeClashMode::ALL`] in `laterite-ags4-merge`, and Python kept a hand-typed
/// copy (`_cli.py`'s `_CLASH_CHOICES`) sitting one line below `_DICT_CHOICES`,
/// which already asks the registry. A fourth mode added to the Rust enum would
/// have reached the copy through no path — the exact drift shape laterite-dev#549 is about.
/// Ordered because `ALL` is (Error/default first), and `--help` prints it.
#[pyfunction]
fn registry_type_clash_modes() -> Vec<String> {
    TypeClashMode::ALL
        .iter()
        .map(|m| m.as_str().into())
        .collect()
}

/// The `--on-missing-tran` modes merge accepts, in declaration order —
/// `["reconcile", "error"]`.
///
/// Exposed for the same reason as [`registry_type_clash_modes`], and taught by
/// that enum's history: its set was hand-copied into `_cli.py` and nothing
/// compared the copies back. This one starts with an authority rather than
/// acquiring one after a drift. Ordered because `ALL` is (default first), and
/// `--help` prints it.
#[pyfunction]
fn registry_missing_tran_modes() -> Vec<String> {
    MissingTranMode::ALL
        .iter()
        .map(|m| m.as_str().into())
        .collect()
}

/// The `dict_rows` values build and merge accept, in declaration order —
/// `["keep", "prune"]` (#1011). Exposed so `_cli.py`'s `--dict-rows` choices
/// derive from `DictRows::ALL` rather than copy it, as the two mode lists
/// above do.
#[pyfunction]
fn registry_dict_rows_modes() -> Vec<String> {
    DictRows::ALL.iter().map(|m| m.as_str().into()).collect()
}

/// The `row_order` values build and merge accept, in declaration order —
/// `["input", "key"]` (#1008), from `RowOrder::ALL` for the same reason.
#[pyfunction]
fn registry_row_order_modes() -> Vec<String> {
    RowOrder::ALL.iter().map(|m| m.as_str().into()).collect()
}

/// The `on_code_case` values merge accepts, in declaration order —
/// `["keep", "standard"]` (#1010), from `CodeCaseMode::ALL` for the same reason.
#[pyfunction]
fn registry_code_case_modes() -> Vec<String> {
    CodeCaseMode::ALL
        .iter()
        .map(|m| m.as_str().into())
        .collect()
}

/// The `on_date_mismatch` values fix accepts, in declaration order —
/// `["values", "unit"]` (#1241), from `DateMismatchMode::ALL` for the same reason.
#[pyfunction]
fn registry_date_mismatch_modes() -> Vec<String> {
    laterite_ags4_validator::DateMismatchMode::ALL
        .iter()
        .map(|m| m.as_str().into())
        .collect()
}

/// The write `mode` values build and merge accept, default first —
/// `["autofix", "report", "strict"]` (#1419), from `EmitMode::ALL` for the
/// same reason, so `lat merge --mode` checks the set the binary does.
#[pyfunction]
fn registry_write_modes() -> Vec<String> {
    laterite_ags4_emit::EmitMode::ALL
        .iter()
        .map(|m| m.as_str().into())
        .collect()
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(registry_groups_json, m)?)?;
    m.add_function(wrap_pyfunction!(registry_ancestor_chain, m)?)?;
    m.add_function(wrap_pyfunction!(registry_inherited_key_names, m)?)?;
    m.add_function(wrap_pyfunction!(registry_dictionary_json, m)?)?;
    m.add_function(wrap_pyfunction!(registry_abbreviations_json, m)?)?;
    m.add_function(wrap_pyfunction!(registry_editions, m)?)?;
    m.add_function(wrap_pyfunction!(resolve_encoding_label, m)?)?;
    m.add_function(wrap_pyfunction!(cli_encoding_refusal, m)?)?;
    m.add_function(wrap_pyfunction!(cli_refusal, m)?)?;
    m.add_function(wrap_pyfunction!(cli_value_names, m)?)?;
    m.add_function(wrap_pyfunction!(registry_fallback_edition, m)?)?;
    m.add_function(wrap_pyfunction!(registry_type_clash_modes, m)?)?;
    m.add_function(wrap_pyfunction!(registry_missing_tran_modes, m)?)?;
    m.add_function(wrap_pyfunction!(registry_dict_rows_modes, m)?)?;
    m.add_function(wrap_pyfunction!(registry_row_order_modes, m)?)?;
    m.add_function(wrap_pyfunction!(registry_code_case_modes, m)?)?;
    m.add_function(wrap_pyfunction!(registry_date_mismatch_modes, m)?)?;
    m.add_function(wrap_pyfunction!(registry_write_modes, m)?)?;
    Ok(())
}
