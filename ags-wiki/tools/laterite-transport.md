---
type: tool
title: laterite-transport
status: drafted
tags: [tool, internal]
tool_kind: crate
language: rust
artifact: laterite-transport
ags_editions: []
repo_refs:
  root: "repo:rust-packages/laterite-transport"
  lib: "repo:rust-packages/laterite-transport/src/lib.rs"
related: [crate-map, crate-dependency-graph, laterite-ags4-core, laterite-node, laterite-py]
sources: []
---
# laterite-transport

<!-- BEGIN GENERATED: crate-card — DO NOT EDIT BY HAND. Regenerate: uv run --no-project python tools/gen_crate_graph.py -->
> [!note] **Cleared for crates.io** — `laterite-transport` declares `publish = true`, so it is a public API under semver, not an internal detail. It is versioned on its own line.
> **Used by** — [[laterite-ags4-core]], [[laterite-node]].
<!-- END GENERATED: crate-card -->

> [!note] Its operations reach users through `lat
> pack`/`unpack`/`lock`/`unlock` ([[laterite-cli]]) and the wheel's
> `transport` surface ([[laterite]]), never as a crate a consumer names
> directly.

## What it is

The shared **file envelope**: zstd compression and age passphrase encryption over
raw file bytes. It was extracted (#327) from `laterite-ags4-core::transport` for
one concrete reason — the age + zstd logic previously lived as **two byte-identical
copies** (core and [[laterite-node]]), and the age `0.10 → 0.11` migration had to
touch both. One crate, one copy, one place the next crypto-dep bump lands.

The operations are deliberately **content-agnostic**: zstd/age over raw bytes, so
they work on any file (`.ags` or otherwise) — transport knows nothing about AGS4.
The `age` envelope is **interoperable with the Python-side `pyrage` library**:
same on-disk format, both linking the same Rust `age` crate underneath, so a file
locked here unlocks there and vice-versa.

## Inputs / outputs

Four verb pairs, each with a bytes-level and a path-level form:

- **`pack` / `unpack`** — zstd only. `pack` defaults to **level 9**, the AGS
  sweet spot (AGS4 is highly compressible text). Returns `PackStats` /
  `UnpackStats` (in/out sizes).
- **`lock` / `unlock`** — age passphrase (scrypt mode) *plus* zstd: compress then
  encrypt on the way in, decrypt then decompress on the way out.
- **`pack_bytes` / `unpack_bytes` / `lock_bytes` / `unlock_bytes`** — the same
  four over in-memory `Vec<u8>`, for callers that never touch the filesystem
  (the Node binding, the wheel).
- **`encrypt_with_passphrase` / `decrypt_with_passphrase`** — the bare age leg,
  exposed for callers that want encryption without the zstd step.

Errors are one `TransportError` enum; consumers map it to their own type
(`From<TransportError> for CliError` in core, `napi::Error` in the Node binding).

Two arguments are range-checked here, so every surface inherits one check: a
zstd level outside `level_range()` (which asks zstd, rather than restating its
range) and a scrypt work factor outside `LOG_N_RANGE`. Both are errors, never a
clamp. The three `lat` launchers read the same two items for `--level` and
`--log-n`, so a flag and the library call behind it cannot disagree (#1287).

## Where it lives

`repo:rust-packages/laterite-transport`. Deps are `zstd`, `age`, and `thiserror`
only. The `age` envelope pulls `getrandom`, so this crate is **not wasm-clean** —
which is exactly why [[laterite-ags4-core]] gates it behind its `transport`
feature. That feature is **default-ON** (the host consumers get pack/unpack
transparently); a wasm-safe or size-sensitive consumer opts out with
`default-features = false` rather than every consumer carrying the crypto
unconditionally. Direct
consumers are core (re-exporting these behind `transport`) and [[laterite-node]];
the wheel ([[laterite-py]]) reaches it by enabling core's `transport` feature.

## Relationship to other components

The full workspace graph is in [[crate-map]] (dependency form in
[[crate-dependency-graph]]):

```mermaid
flowchart LR
  transport[laterite-transport] --> core["laterite-ags4-core<br/>(transport feature)"]
  transport --> node[laterite-node]
  core --> py[laterite-py]
```

## Related

[[crate-map]] · [[crate-dependency-graph]] · [[laterite-ags4-core]] · [[laterite-node]] · [[laterite-py]]
