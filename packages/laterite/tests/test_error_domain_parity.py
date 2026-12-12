"""Value-domain gate: the error-kind → exit-code table is single-sourced in the
Rust producer ``ValidatorError::kind()/exit_code()``, and severity in
``Severity::as_str()``. Every surface delegates. This gate keeps the *downstream*
consumers (Python ``_errors.py``, the Rust bindings) honest against the canonical
table and pins that no surface carries a local kind/code/severity literal that
could drift — modelled on ``test_typed_choices.py`` + the ``allowlist-is-live``
idiom.
"""

from __future__ import annotations

import builtins
import errno
from pathlib import Path

import laterite as L
import pytest
from laterite import _errors

_ROOT = Path(__file__).resolve().parents[3]  # repo root


def _src(*parts: str) -> str:
    return _ROOT.joinpath(*parts).read_text(encoding="utf-8")


def _crate_src(crate: str) -> str:
    """Every module of a crate's `src/`, as one text to match against.

    Not `src/lib.rs`: the wasm crate is one module per verb since #381, so the
    `classify` arm and the severity call these tests look for are two different
    files. Reading the directory keeps the assertions about the SURFACE rather
    than about where in it someone last put the code.
    """
    src = _ROOT / "rust-packages" / crate / "src"
    return "\n".join(p.read_text(encoding="utf-8") for p in sorted(src.glob("*.rs")))


# The canonical PRODUCER table — the 6 `ValidatorError` variants.
# `world_check_requires_source` (5, a bad-*arguments* code): `check_files=True` asked
# of an input with no path — a question about the on-disk `FILE/` tree that a
# bytes/text read cannot answer, and must not answer with a clean Rule 20.
_PRODUCER = {
    "not_found": 3,
    "io": 3,
    "not_ags4": 4,
    "unsupported_edition": 4,
    "bad_dict": 5,
    "world_check_requires_source": 5,
}
# Kinds no `ValidatorError` variant produces — they are raised at the BINDING
# boundary, before or instead of reaching the validator. (`bad_args` and
# `stale_cert` are both emitted from Rust, in laterite-py's `validate` and
# laterite-node's `validate_inner`; what makes them consumer-only is that they
# are not variants of the shared error enum, so no other surface inherits them
# for free — each binding has to spell them itself, which is what this file is
# here to keep honest.)
#
# `not_utf8` (4): the validator decodes lossily, so it never surfaces.
# `bad_args` (5): the arg/dispatch layer.
# `stale_cert` (4): `index=` named a cert whose size / SHA-256 do not match this
#   file (#271). Emitted BEFORE the engine runs — the point of naming a cert is
#   to skip that work, so a mismatch reported afterwards would cost exactly what
#   the caller was trying to save. Shares StaleCertError's code with `read`,
#   which raises the same exception from Python for the same assertion.
_CONSUMER_ONLY = {"not_utf8": 4, "bad_args": 5, "stale_cert": 4}
# The merge leaf (`laterite-ags4-merge::MergeError`) is a SECOND Rust producer,
# distinct from `ValidatorError`: every refusal it makes is a schema-level
# rejection (exit 6). laterite-py's `merge_core` emits these five kinds and
# `_errors.py` maps all of them to `MergeConflictError`. They share the code
# and differ only in token, because a caller routing on the token needs to tell
# them apart — settle the TYPE, reconcile the UNIT, supply a transmission stamp,
# leave a code rewrite that would merge two rows (#1010) — while a shell caller
# only needs the one exit code. (A `recode` the inputs cannot honour is the
# caller's argument, so it rides `bad_args` above.)
_MERGE = {
    "type_conflict": 6,
    "unit_conflict": 6,
    "missing_tran": 6,
    "key_collision": 6,
    "emit_error": 6,
}
# The typed read (`laterite-ags4-core::typed_read::TypedReadError`) refuses a
# file with no PROJ row: the typed graph is rooted at PROJ, so there is nothing
# to return. A schema-level refusal, so it shares exit 6 with the merge kinds.
_TYPED_READ = {"no_proj": 6}
_ALL = {**_PRODUCER, **_CONSUMER_ONLY, **_MERGE, **_TYPED_READ}


def test_python_kind_table_matches_canonical():
    """`_errors.py`'s kind → exception → exit_code equals the canonical table.
    `not_found`/`io` are routed inline by `raise_for` to FileNotFoundError (3)."""
    not_found = _errors.FileNotFoundError.exit_code
    got = {"not_found": not_found, "io": not_found}
    for kind, exc in _errors._KIND_TO_EXC.items():
        got[kind] = exc.exit_code
    assert got == _ALL


def test_python_error_probes_hit_the_right_exit_codes():
    """Behavioural probes — reach the runtime sniff `inspect` can't see."""
    with pytest.raises(FileNotFoundError):
        L.read("/no/such/file.ags").validate()
    with pytest.raises(_errors.Ags4Error) as bad_dict:
        L.validate(text='"GROUP","PROJ"\r\n', dict_version="9.9")
    assert bad_dict.value.exit_code == 5  # bad_dict, rejected before parse
    with pytest.raises(_errors.Ags4Error) as not_ags4:
        L.validate(text="this is not an ags4 file at all\r\n")
    assert not_ags4.value.exit_code == 4  # not_ags4 / unsupported


_PROJ_ONLY = '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n"DATA","P1"\r\n'


def _certify_a_deleted_source(d: Path) -> object:
    """A handle re-reads its source path to certify it; that path is gone."""
    src = d / "gone.ags"
    src.write_text(_PROJ_ONLY, encoding="utf-8")
    handle = L.read(src)
    src.unlink()
    return handle.certify(d / "gone.ags.idx")


def _missing_path_doors(d: Path) -> dict[str, object]:
    """Every door of the wheel's own API that reads an input path, aimed at one
    that is not there. Some reach the engine, which reports `not_found`; diff,
    merge and certify read the path in Python first."""
    from laterite.ags4 import read_typed

    missing = d / "missing.ags"
    present = d / "present.ags"
    present.write_text(_PROJ_ONLY, encoding="utf-8")
    return {
        "read": lambda: L.read(missing),
        "validate": lambda: L.validate(missing),
        "dict_for": lambda: L.dict_for(missing),
        "fix": lambda: L.fix(path=missing),
        "diff": lambda: L.diff(missing, present),
        "merge": lambda: L.merge(missing, present),
        "to_excel": lambda: L.to_excel(path=missing, output=d / "out.xlsx"),
        "to_duckdb": lambda: L.to_duckdb(path=missing, output=d / "out.duckdb"),
        "from_excel": lambda: L.from_excel(d / "missing.xlsx"),
        "ags4.read_typed": lambda: read_typed(path=missing),
        "read(index=)": lambda: L.read(present, index=d / "missing.ags.idx"),
        "certify": lambda: _certify_a_deleted_source(d),
    }


_DOORS = (
    "read",
    "validate",
    "dict_for",
    "fix",
    "diff",
    "merge",
    "to_excel",
    "to_duckdb",
    "from_excel",
    "ags4.read_typed",
    "read(index=)",
    "certify",
)


@pytest.mark.parametrize("door", _DOORS)
def test_a_missing_path_is_laterites_file_not_found_error(door, tmp_path):
    """A missing input path raises `laterite.FileNotFoundError` from every door
    (#1361): an `Ags4Error` with exit code 3, as `lat` and Node give, that is
    still the builtin, so `except FileNotFoundError` written before still
    catches it."""
    call = _missing_path_doors(tmp_path)[door]
    try:
        call()
    # The builtin, spelled out: this is the handler existing code has.
    except builtins.FileNotFoundError as caught:
        err = caught
    else:
        pytest.fail(f"{door}: a missing path raised nothing")
    assert isinstance(err, L.FileNotFoundError), f"{door}: {type(err)!r}"
    assert isinstance(err, L.Ags4Error)
    assert err.exit_code == 3


def test_file_not_found_error_keeps_the_builtins_shape():
    """Constructed as the builtin is, it reads as the builtin does: an `OSError`
    handler that looks at `errno` / `filename` sees what it saw before."""
    err = L.FileNotFoundError(errno.ENOENT, "No such file or directory", "x.ags")
    assert (err.errno, err.filename) == (errno.ENOENT, "x.ags")
    assert str(err) == str(
        builtins.FileNotFoundError(errno.ENOENT, "No such file or directory", "x.ags")
    )
    assert L.FileNotFoundError("gone", exit_code=7).exit_code == 7


def test_file_not_found_error_stays_out_of_star_imports():
    """Reachable as `laterite.FileNotFoundError`, never through `import *`: in
    `__all__` it would shadow the builtin in the importing module, and that
    module's `except FileNotFoundError` would stop catching `open()`'s."""
    assert L.FileNotFoundError is _errors.FileNotFoundError
    assert "FileNotFoundError" not in L.__all__
    star: dict[str, object] = {}
    exec("from laterite import *", star)
    assert "FileNotFoundError" not in star


def test_file_not_found_error_is_named_and_numbered_as_nodes():
    """Node's class of the same name carries the same exit code. Read from its
    source, as the other surface checks here are."""
    node = _src("rust-packages", "laterite-node", "ts", "errors.ts")
    body = node.split("export class FileNotFoundError extends Ags4Error")[1]
    ctor = body.split("}")[0]
    assert f"exitCode = {L.FileNotFoundError.exit_code}" in ctor
    assert 'this.name = "FileNotFoundError"' in ctor
    assert L.FileNotFoundError.__name__ == "FileNotFoundError"


def test_compat_keeps_python_ags4s_builtin_file_not_found_error(tmp_path):
    """`laterite.compat` raises the builtin, and only the builtin, for a missing
    path. python-ags4's `AGS4Error` is not a `FileNotFoundError`, so a drop-in
    script may catch `AGS4Error` first; an error that was both would land there."""
    from laterite import compat as AGS4

    missing = tmp_path / "missing.ags"
    for door in (AGS4.AGS4_to_dataframe, AGS4.check_file):
        with pytest.raises(builtins.FileNotFoundError) as caught:
            door(missing)
        assert type(caught.value) is builtins.FileNotFoundError, door.__name__


def test_the_error_domain_lives_only_in_the_validator_producer():
    """The `(variant → kind/code)` literal table exists ONLY in the validator's
    `error.rs`; the Node/Python Rust bindings delegate via `.kind()`/`.exit_code()`
    (the deleted local tuples must not reappear)."""
    err = _src("rust-packages", "laterite-ags4-validator", "src", "error.rs")
    assert 'ValidatorError::NotFound(_) => "not_found"' in err  # the one producer
    for surface in ("laterite-node", "laterite-py"):
        s = _src("rust-packages", surface, "src", "lib.rs")
        assert ".exit_code()" in s and ".kind()" in s, f"{surface} must delegate"
        assert '=> (3, "not_found")' not in s, f"{surface} still has a local table"


def test_wasm_io_collapse_is_an_allowlisted_live_divergence():
    """wasm deliberately collapses NotFound/Io → "io" (no filesystem). Keep the
    allowlist LIVE: the collapse must still be in wasm source AND the producer
    must still say "not_found" for NotFound — else the divergence is gone and this
    allowlist should shrink. The collapse is the facade's too, so the browser
    and the Rust crate agree on `io`."""
    wasm = _crate_src("laterite-ags4-wasm")
    err = _src("rust-packages", "laterite-ags4-validator", "src", "error.rs")
    assert "ValidatorError::NotFound(_) | ValidatorError::Io { .. } => Kind::Io" in wasm
    assert 'ValidatorError::NotFound(_) => "not_found"' in err
    # Since #1298 the browser's report error carries the exit code beside the
    # kind, as its thrown errors do.
    val_err = wasm.split("struct ValErr")[1].split("}")[0]
    assert "exit_code" in val_err, "wasm ValErr carries the exit code (#1298)"


def test_severity_is_single_sourced_not_debug_derived():
    """Node/wasm stop deriving the severity token from `format!("{:?}")`; the
    emitted tokens are the three canonical ones."""
    for surface in ("laterite-node", "laterite-ags4-wasm"):
        s = _crate_src(surface)
        assert 'format!("{s:?}").to_lowercase()' not in s, (
            f"{surface} still Debug-derives severity"
        )
        assert ".as_str()" in s
    dirty = (
        '"GROUP","PROJ"\r\n"HEADING","PROJ_ID"\r\n"UNIT",""\r\n"TYPE","ID"\r\n"DATA","P1"\r\n'
        '"GROUP","LOCA"\r\n"HEADING","LOCA_ID","LOCA_CUSTOM"\r\n"UNIT","",""\r\n'
        '"TYPE","ID","X"\r\n"DATA","BH1","x"\r\n'
    )
    rep = L.validate(text=dirty, fyi=True)
    sevs = {
        f.get("severity", "error") for items in rep.by_rule().values() for f in items
    }
    assert sevs, "expected some findings"
    assert sevs <= {"error", "warning", "fyi"}
