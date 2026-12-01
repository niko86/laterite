# Pack / encrypt for transport

**Available in:** Python · Node · CLI · [Browser](../surfaces/browser.md)

Compress an AGS4 file for storage or transfer, then restore it byte-for-byte:
no schema, no re-emit, just zstd (with optional age encryption on top).

=== "Python"

    ```python
    --8<-- "python/ex12_transport.py:code"
    ```

    ```text
    --8<-- "python/ex12_transport.out"
    ```

    `transport.pack` zstd-compresses the file as-is and writes a `.zst`
    alongside it; `transport.unpack` reverses it. AGS4 is line-oriented,
    quote-heavy text, so it squeezes hard: roughly **4x** here (the sizes the
    example prints above), and more on real deliveries with repeated headings. The round-trip
    is **byte-identical**: `pack` moves bytes, it doesn't parse or normalise
    them, so a packed-then-unpacked file matches the original down to its line
    endings and trailing whitespace. That makes it safe to pack a file you
    intend to validate later, because nothing about it changes.

    Both calls take a `dest=` to control where the output lands; omit it and
    the output sits next to the source with the `.zst` suffix added (`pack`)
    or removed (`unpack`).

    **Add encryption**: `lock` / `unlock` are the same round-trip with a
    passphrase-encrypted [age](https://age-encryption.org) envelope on top of
    the zstd pack; without the passphrase the payload is opaque:

    ```python
    --8<-- "python/ex17_lock.py:code"
    ```

    ```text
    --8<-- "python/ex17_lock.out"
    ```

    The KDF is scrypt at age's standard `log_N` 18 tier, deliberately
    expensive (~256 MiB), so a stolen envelope resists brute force. Pass
    `log_n=` to tune it, `level=` for the zstd ratio, and omit `dest=` to write
    `<src>.zst.age` alongside the source.

=== "Node"

    ```js
    --8<-- "node/ex12_transport.mjs"
    ```

    ```text
    --8<-- "node/ex12_transport.out"
    ```

    The `transport` namespace mirrors Python call-for-call
    (`transport.pack(src, dest)` / `transport.unpack(src, dest)`), and the
    outputs are the same standard zstd frames, so a file packed in Node
    unpacks in Python (or with plain `zstd -d`) and vice versa.

    **Add encryption** with the same passphrase-based envelope:

    ```js
    --8<-- "node/ex17_lock.mjs"
    ```

    ```text
    --8<-- "node/ex17_lock.out"
    ```

    `transport.lock(src, dest, password)` seals the same **standard** zstd+age
    envelope Python and the browser read; the positional `password` (with
    optional `level` / `logN` after it) is the only shape difference from
    Python's keyword args. A file sealed here opens with `transport.unlock`
    anywhere, or with stock `age` given the passphrase.

=== "CLI"

    ```bash
    --8<-- "cli/transport.sh:cmd"
    ```

    ```text
    --8<-- "cli/transport.out"
    ```

    `lat pack` / `unpack` are the shell face of the same zstd round-trip (the
    ratio + timing summary prints to stderr; here the round-trip is proved by
    reading a group back out of the restored file). `lat lock` / `unlock` add the
    age passphrase envelope. The passphrase is **never** a flag, because argv
    leaks into `ps` and shell history; the precedence is `--password-file <path>` →
    `$LAT_TRANSPORT_PASSWORD` → an interactive prompt. `--level` tunes the zstd
    ratio and `--log-n` the scrypt tier (default 18). A file sealed here opens
    anywhere, with `transport.unlock` in Python/Node or with stock `age`.

The sealed format is standard **zstd inside a standard age envelope**, not a
laterite-only container, so recipients without laterite can still recover the
file with stock `age` + `zstd` tooling given the passphrase.

See also: [Cheatsheet](../reference/cheatsheet.md) · [Certify a file](./certify.md)
