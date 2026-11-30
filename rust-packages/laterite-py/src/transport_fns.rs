//! PyO3 bindings for `laterite_ags4_core::transport` (zstd + age passphrase).
//!
//! Stage F2a-2c: exposes the lib API so `laterite.transport` can
//! drive pack/unpack/lock/unlock from Python without subprocessing
//! the binary.
//!
//! These operations are **content-agnostic** — zstd/age over raw bytes,
//! so they work on any file (`.ags`, anything). The fns were
//! renamed off a legacy prefix (#111 Facet B) that wrongly implied a
//! single file type, the same misnomer W2 fixed for the
//! Excel fns. Internal `_native.*` names (not public), so no alias —
//! `laterite.transport` calls these directly.

use std::path::Path;

use laterite_ags4_core::error::CliError;
use laterite_ags4_core::transport;
use pyo3::exceptions::PyOverflowError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyModule};
use pyo3::wrap_pyfunction;

use crate::map_cli_err;

/// A whole-number argument as the type the leaf takes, or the leaf's own
/// refusal for an integer that type cannot hold.
///
/// PyO3's conversion raises `OverflowError` for such an integer, so
/// `log_n=256` failed as a different exception from `log_n=21`, which the leaf
/// refuses, though both are outside the one range. `refusal` words it as the
/// leaf words a value it is handed; `test_transport.py` holds the two texts
/// equal. Anything that is not an integer keeps PyO3's `TypeError`.
fn whole<T>(
    py: Python<'_>,
    extracted: PyResult<T>,
    refusal: impl FnOnce() -> String,
) -> PyResult<T> {
    extracted.map_err(|e| {
        if e.is_instance_of::<PyOverflowError>(py) {
            map_cli_err(&CliError::Schema(refusal()))
        } else {
            e
        }
    })
}

/// The zstd level a caller passed.
fn level_arg(level: &Bound<'_, PyAny>) -> PyResult<i32> {
    whole(level.py(), level.extract(), || {
        let (lo, hi) = transport::level_range().into_inner();
        format!("zstd level: must be {lo}..={hi}, got {level}")
    })
}

/// The scrypt work factor a caller passed, or the default.
fn log_n_arg(log_n: Option<&Bound<'_, PyAny>>) -> PyResult<u8> {
    let Some(log_n) = log_n else {
        return Ok(transport::SCRYPT_LOG_N);
    };
    whole(log_n.py(), log_n.extract(), || {
        let (lo, hi) = transport::LOG_N_RANGE.into_inner();
        format!("age work_factor: scrypt log_n must be {lo}..={hi}, got {log_n}")
    })
}

/// zstd-compress any file to `dest`. Returns `{bytes, ratio, elapsed_s}`.
#[pyfunction]
#[pyo3(signature = (src, dest, level))]
// PyO3 boundary: owns the deserialized input
#[allow(clippy::needless_pass_by_value)]
fn transport_pack<'py>(
    py: Python<'py>,
    src: String,
    dest: String,
    level: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyDict>> {
    let stats = transport::pack(Path::new(&src), Path::new(&dest), level_arg(level)?)
        .map_err(|e| map_cli_err(&e))?;
    let d = PyDict::new(py);
    d.set_item("bytes", stats.bytes)?;
    d.set_item("ratio", stats.ratio)?;
    d.set_item("elapsed_s", stats.elapsed_s)?;
    Ok(d)
}

/// zstd-decompress a `.zst` produced by `transport_pack` back to `dest`.
/// Returns `{bytes, elapsed_s}`.
#[pyfunction]
#[pyo3(signature = (src, dest))]
// PyO3 boundary: owns the deserialized input
#[allow(clippy::needless_pass_by_value)]
fn transport_unpack(py: Python<'_>, src: String, dest: String) -> PyResult<Bound<'_, PyDict>> {
    let stats =
        transport::unpack(Path::new(&src), Path::new(&dest)).map_err(|e| map_cli_err(&e))?;
    let d = PyDict::new(py);
    d.set_item("bytes", stats.bytes)?;
    d.set_item("elapsed_s", stats.elapsed_s)?;
    Ok(d)
}

/// zstd-compress + age-passphrase-encrypt any file to `dest`. Returns
/// `{bytes, ratio, elapsed_s}`. The age envelope is interoperable
/// with `pyrage`.
#[pyfunction]
#[pyo3(signature = (src, dest, password, level, log_n = None))]
// PyO3 boundary: owns the deserialized input
#[allow(clippy::needless_pass_by_value)]
fn transport_lock<'py>(
    py: Python<'py>,
    src: String,
    dest: String,
    password: String,
    level: &Bound<'py, PyAny>,
    log_n: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyDict>> {
    let stats = transport::lock(
        Path::new(&src),
        Path::new(&dest),
        &password,
        level_arg(level)?,
        log_n_arg(log_n)?,
    )
    .map_err(|e| map_cli_err(&e))?;
    let d = PyDict::new(py);
    d.set_item("bytes", stats.bytes)?;
    d.set_item("ratio", stats.ratio)?;
    d.set_item("elapsed_s", stats.elapsed_s)?;
    Ok(d)
}

/// age-passphrase-decrypt + zstd-decompress `src` to `dest`. Returns
/// `{bytes, elapsed_s}`. Wrong passphrase / non-passphrase envelopes
/// surface as `RuntimeError`.
#[pyfunction]
#[pyo3(signature = (src, dest, password))]
// PyO3 boundary: owns the deserialized input
#[allow(clippy::needless_pass_by_value)]
fn transport_unlock(
    py: Python<'_>,
    src: String,
    dest: String,
    password: String,
) -> PyResult<Bound<'_, PyDict>> {
    let stats = transport::unlock(Path::new(&src), Path::new(&dest), &password)
        .map_err(|e| map_cli_err(&e))?;
    let d = PyDict::new(py);
    d.set_item("bytes", stats.bytes)?;
    d.set_item("elapsed_s", stats.elapsed_s)?;
    Ok(d)
}

// --- in-memory (bytes) forms: no filesystem, for the "read → fix → package
//     straight to an upload, never a plaintext file on disk" flow. Same
//     envelopes as the path forms (a `*_bytes` blob interops with the file
//     API and vice versa — proven in laterite-transport's tests). ---

/// zstd-compress bytes → bytes.
#[pyfunction]
#[pyo3(signature = (data, level))]
fn transport_pack_bytes<'py>(
    py: Python<'py>,
    data: &[u8],
    level: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyBytes>> {
    let out = transport::pack_bytes(data, level_arg(level)?).map_err(|e| map_cli_err(&e))?;
    Ok(PyBytes::new(py, &out))
}

/// zstd-decompress bytes → bytes.
#[pyfunction]
#[pyo3(signature = (data))]
fn transport_unpack_bytes<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyBytes>> {
    let out = transport::unpack_bytes(data).map_err(|e| map_cli_err(&e))?;
    Ok(PyBytes::new(py, &out))
}

/// zstd-compress + age-passphrase-encrypt bytes → bytes.
#[pyfunction]
#[pyo3(signature = (data, password, level, log_n = None))]
// PyO3 boundary: owns the deserialized input
#[allow(clippy::needless_pass_by_value)]
fn transport_lock_bytes<'py>(
    py: Python<'py>,
    data: &[u8],
    password: String,
    level: &Bound<'py, PyAny>,
    log_n: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyBytes>> {
    let out = transport::lock_bytes(data, &password, level_arg(level)?, log_n_arg(log_n)?)
        .map_err(|e| map_cli_err(&e))?;
    Ok(PyBytes::new(py, &out))
}

/// age-passphrase-decrypt + zstd-decompress bytes → bytes. Wrong passphrase /
/// non-passphrase envelopes surface as `RuntimeError`.
#[pyfunction]
#[pyo3(signature = (data, password))]
// PyO3 boundary: owns the deserialized input
#[allow(clippy::needless_pass_by_value)]
fn transport_unlock_bytes<'py>(
    py: Python<'py>,
    data: &[u8],
    password: String,
) -> PyResult<Bound<'py, PyBytes>> {
    let out = transport::unlock_bytes(data, &password).map_err(|e| map_cli_err(&e))?;
    Ok(PyBytes::new(py, &out))
}

/// The lowest and highest zstd level the transport calls accept, as `(lo, hi)`.
///
/// Exposed so `_cli.py`'s `--level` asks the same crate that refuses the level,
/// as its `--dict-version` choices ask the registry. The launcher carried the
/// two numbers by hand before, pinned only by a test in another crate.
#[pyfunction]
fn transport_level_range() -> (i32, i32) {
    transport::level_range().into_inner()
}

/// The lowest and highest scrypt work factor a lock accepts, as `(lo, hi)`.
/// For `--log-n`, for the same reason as [`transport_level_range`].
#[pyfunction]
fn transport_log_n_range() -> (u8, u8) {
    transport::LOG_N_RANGE.into_inner()
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(transport_level_range, m)?)?;
    m.add_function(wrap_pyfunction!(transport_log_n_range, m)?)?;
    m.add_function(wrap_pyfunction!(transport_pack, m)?)?;
    m.add_function(wrap_pyfunction!(transport_unpack, m)?)?;
    m.add_function(wrap_pyfunction!(transport_lock, m)?)?;
    m.add_function(wrap_pyfunction!(transport_unlock, m)?)?;
    m.add_function(wrap_pyfunction!(transport_pack_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(transport_unpack_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(transport_lock_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(transport_unlock_bytes, m)?)?;
    Ok(())
}
