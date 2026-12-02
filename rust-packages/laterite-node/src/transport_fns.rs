//! Transport — zstd + age passphrase file envelope, the Node/napi face of the
//! shared `laterite_transport` leaf (#327). The pack/unpack/lock/unlock logic
//! lives in the leaf (ONE copy, shared with laterite-ags4-core) instead of the
//! byte-identical reimplementation that used to live here — so a transport dep
//! bump (e.g. age 0.10→0.11) is one migration, not two. This module only maps
//! the leaf to napi: `String` paths in, `BigInt` sizes out, `TransportError` →
//! `napi::Error`, camelCased (`transport_pack` → `transportPack`, `elapsed_s` →
//! `elapsedS`). The age envelope stays interoperable with the Python side
//! (`pyrage`) — same `age` crate, same on-disk format.

use std::path::Path;

use laterite_transport::TransportError;
use napi::bindgen_prelude::*;
use napi_derive::napi;

/// Result of `transportPack` / `transportLock`: output size, ratio vs source,
/// elapsed seconds.
// `--all-targets` clippy checks the `lib test` build variant, where these
// napi-exported items have no Rust caller (they're only called from JS in the
// real cdylib — see the note at the bottom of this file) — dead_code false
// positives confined to that build variant.
#[allow(dead_code)]
#[napi(object)]
pub struct PackStats {
    pub bytes: BigInt,
    pub ratio: f64,
    pub elapsed_s: f64,
}

/// Result of `transportUnpack` / `transportUnlock`: output size, elapsed seconds.
#[allow(dead_code)]
#[napi(object)]
pub struct UnpackStats {
    pub bytes: BigInt,
    pub elapsed_s: f64,
}

/// The leaf renders every failure (missing file, wrong password, corrupt
/// envelope) as a human message; surface it verbatim as a JS error.
// Internal helper (not a napi boundary) — `.to_string()` only ever needs `&self`,
// so there is nothing to own; each call site borrows the propagated error.
#[allow(dead_code)]
fn napi_err(e: &TransportError) -> Error {
    // A missing input alone takes the `kind␟code␟message` form, so the TS face
    // raises the `FileNotFoundError` (exit 3) every other door raises for it
    // (#1369). The rest stay the plain messages they were.
    if let TransportError::FileNotFound(_) = e {
        return Error::from_reason(format!("not_found{}3{}{e}", crate::SEP, crate::SEP));
    }
    Error::from_reason(e.to_string())
}

/// The lowest and highest value a transport argument takes, both inclusive.
#[allow(dead_code)]
#[napi(object)]
pub struct TransportRange {
    pub lo: i32,
    pub hi: i32,
}

/// The zstd levels the transport calls accept. Exposed so the launcher's
/// `--level` asks the crate that refuses the level rather than carry the two
/// numbers by hand, as `typeClashModes` does for its flag.
#[allow(dead_code)]
#[napi]
#[must_use]
pub fn transport_level_range() -> TransportRange {
    let (lo, hi) = laterite_transport::level_range().into_inner();
    TransportRange { lo, hi }
}

/// The scrypt work factors a lock accepts. For the launcher's `--log-n`, for
/// the same reason as `transportLevelRange`.
#[allow(dead_code)]
#[napi]
#[must_use]
pub fn transport_log_n_range() -> TransportRange {
    let (lo, hi) = laterite_transport::LOG_N_RANGE.into_inner();
    TransportRange {
        lo: i32::from(lo),
        hi: i32::from(hi),
    }
}

/// The zstd level a caller passed, or the default. A JS number is a double,
/// and the binding's own conversion to `i32` keeps the integer part of `1.5`,
/// reads `NaN` as 0 and wraps a number past 32 bits: each then packed at a
/// level nobody asked for. So the double is taken as it came and refused here
/// unless it is a whole number the leaf can be asked about.
#[allow(dead_code)]
fn level_arg(level: Option<f64>) -> Result<i32> {
    let Some(v) = level else { return Ok(9) };
    let (lo, hi) = laterite_transport::level_range().into_inner();
    let refuse = |what: &str| {
        napi_err(&TransportError::Zstd {
            op: "level",
            detail: format!("must be {what}{lo}..={hi}, got {v}"),
        })
    };
    if !v.is_finite() || v.fract() != 0.0 {
        return Err(refuse("a whole number "));
    }
    if v < f64::from(i32::MIN) || v > f64::from(i32::MAX) {
        return Err(refuse(""));
    }
    // Whole and inside `i32` by the two checks above, so the cast is exact.
    #[allow(clippy::cast_possible_truncation)]
    Ok(v as i32)
}

/// The scrypt work factor a caller passed, or the default. Taken as a double
/// and checked for the reason `level_arg` gives.
#[allow(dead_code)]
fn log_n_arg(log_n: Option<f64>) -> Result<u8> {
    let Some(v) = log_n else {
        return Ok(laterite_transport::SCRYPT_LOG_N);
    };
    let (lo, hi) = laterite_transport::LOG_N_RANGE.into_inner();
    let refuse = |what: &str| {
        napi_err(&TransportError::Age {
            op: "work_factor",
            detail: format!("scrypt log_n must be {what}{lo}..={hi}, got {v}"),
        })
    };
    if !v.is_finite() || v.fract() != 0.0 {
        return Err(refuse("a whole number "));
    }
    if v < f64::from(u8::MIN) || v > f64::from(u8::MAX) {
        return Err(refuse(""));
    }
    // Whole and inside `u8` by the two checks above, so the cast is exact.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(v as u8)
}

/// zstd-compress `src` → `dest`. `level` is any level zstd has (default 9, the
/// AGS sweet spot);
/// `0` is zstd's own default, a negative level is faster and compresses less. A
/// level zstd does not have is an error.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_pack(src: String, dest: String, level: Option<f64>) -> Result<PackStats> {
    let s = laterite_transport::pack(Path::new(&src), Path::new(&dest), level_arg(level)?)
        .map_err(|e| napi_err(&e))?;
    Ok(PackStats {
        bytes: BigInt::from(s.bytes),
        ratio: s.ratio,
        elapsed_s: s.elapsed_s,
    })
}

/// zstd-decompress `src` → `dest`.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_unpack(src: String, dest: String) -> Result<UnpackStats> {
    let s =
        laterite_transport::unpack(Path::new(&src), Path::new(&dest)).map_err(|e| napi_err(&e))?;
    Ok(UnpackStats {
        bytes: BigInt::from(s.bytes),
        elapsed_s: s.elapsed_s,
    })
}

/// zstd-compress, then age-encrypt with `password` → `dest`. Compress-then-
/// encrypt is load-bearing: zstd needs low-entropy input; ciphertext is random.
/// `level` as for `transport_pack`; `log_n` must be in the range
/// `transport_log_n_range()` returns.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_lock(
    src: String,
    dest: String,
    password: String,
    level: Option<f64>,
    log_n: Option<f64>,
) -> Result<PackStats> {
    let s = laterite_transport::lock(
        Path::new(&src),
        Path::new(&dest),
        &password,
        level_arg(level)?,
        log_n_arg(log_n)?,
    )
    .map_err(|e| napi_err(&e))?;
    Ok(PackStats {
        bytes: BigInt::from(s.bytes),
        ratio: s.ratio,
        elapsed_s: s.elapsed_s,
    })
}

/// age-decrypt with `password`, then zstd-decompress → `dest`. Wrong passphrase
/// / non-passphrase envelopes surface as an error.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_unlock(src: String, dest: String, password: String) -> Result<UnpackStats> {
    let s = laterite_transport::unlock(Path::new(&src), Path::new(&dest), &password)
        .map_err(|e| napi_err(&e))?;
    Ok(UnpackStats {
        bytes: BigInt::from(s.bytes),
        elapsed_s: s.elapsed_s,
    })
}

// --- in-memory (bytes) forms ------------------------------------------------
// The filesystem-free twins of pack/unpack/lock/unlock — the Node mirror of
// laterite-py's `pack_bytes`/…. They seal a value already held in memory (e.g. a
// fixed `Ags4File.bytes`) straight to an upload; crucially `transportLockBytes`
// never writes the plaintext to disk. Each produces the SAME envelope as its
// path form (both call the one shared leaf), so a `*Bytes` blob interops with
// the file API and `pyrage`/the browser. `Uint8Array` in, `Buffer` out (the
// napi bytes-in/bytes-out convention used across this crate).

/// zstd-compress `data` in memory → bytes. `level` is any level zstd has
/// (default 9); `0`, negative and out-of-range levels as for `transport_pack`.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_pack_bytes(data: Uint8Array, level: Option<f64>) -> Result<Buffer> {
    let out = laterite_transport::pack_bytes(&data, level_arg(level)?).map_err(|e| napi_err(&e))?;
    Ok(Buffer::from(out))
}

/// zstd-decompress `data` in memory → bytes (the twin of `transportPackBytes`).
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_unpack_bytes(data: Uint8Array) -> Result<Buffer> {
    let out = laterite_transport::unpack_bytes(&data).map_err(|e| napi_err(&e))?;
    Ok(Buffer::from(out))
}

/// zstd-compress, then age-encrypt `data` with `password` in memory → bytes —
/// no plaintext on disk. `level` is any level zstd has (default 9); `0`,
/// negative and out-of-range levels as for `transport_pack`. `log_n` must be in
/// the range `transport_log_n_range()` returns.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_lock_bytes(
    data: Uint8Array,
    password: String,
    level: Option<f64>,
    log_n: Option<f64>,
) -> Result<Buffer> {
    let out =
        laterite_transport::lock_bytes(&data, &password, level_arg(level)?, log_n_arg(log_n)?)
            .map_err(|e| napi_err(&e))?;
    Ok(Buffer::from(out))
}

/// age-decrypt with `password`, then zstd-decompress `data` in memory → bytes.
/// Wrong passphrase / non-passphrase envelopes surface as an error.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_unlock_bytes(data: Uint8Array, password: String) -> Result<Buffer> {
    let out = laterite_transport::unlock_bytes(&data, &password).map_err(|e| napi_err(&e))?;
    Ok(Buffer::from(out))
}

// No `#[cfg(test)]` here: napi 3's `Error::drop` references N-API symbols the
// Node host provides only at load, so `cargo test -p laterite-node` can't link
// a standalone harness (this crate is excluded from the coverage job for the
// same reason). The envelope round-trip is pinned in the leaf's own Rust tests
// (`laterite-transport`), and this napi boundary — pack/unpack/lock/unlock (+
// the `*Bytes` in-memory twins), the BigInt stats + wrong-password rejection —
// is covered end-to-end through the real `.node` addon by
// `test/p3-transport.test.ts` (vitest).
