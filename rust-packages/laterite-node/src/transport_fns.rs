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
    Error::from_reason(e.to_string())
}

/// zstd-compress `src` → `dest`. `level` is 1–22 (default 9, the AGS sweet spot);
/// `0` is zstd's own default, a negative level is faster and compresses less.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_pack(src: String, dest: String, level: Option<i32>) -> Result<PackStats> {
    let s = laterite_transport::pack(Path::new(&src), Path::new(&dest), level.unwrap_or(9))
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
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_lock(
    src: String,
    dest: String,
    password: String,
    level: Option<i32>,
    log_n: Option<u8>,
) -> Result<PackStats> {
    let s = laterite_transport::lock(
        Path::new(&src),
        Path::new(&dest),
        &password,
        level.unwrap_or(9),
        log_n.unwrap_or(laterite_transport::SCRYPT_LOG_N),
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

/// zstd-compress `data` in memory → bytes. `level` is 1–22 (default 9); `0` and
/// negative levels as for `transport_pack`.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_pack_bytes(data: Uint8Array, level: Option<i32>) -> Result<Buffer> {
    let out =
        laterite_transport::pack_bytes(&data, level.unwrap_or(9)).map_err(|e| napi_err(&e))?;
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
/// no plaintext on disk. `level` is 1–22 (default 9); `0` and negative levels as
/// for `transport_pack`.
#[allow(dead_code)]
#[napi]
#[allow(clippy::needless_pass_by_value)] // napi boundary: owns the deserialized input
pub fn transport_lock_bytes(
    data: Uint8Array,
    password: String,
    level: Option<i32>,
    log_n: Option<u8>,
) -> Result<Buffer> {
    let out = laterite_transport::lock_bytes(
        &data,
        &password,
        level.unwrap_or(9),
        log_n.unwrap_or(laterite_transport::SCRYPT_LOG_N),
    )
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
