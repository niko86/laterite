// P3 — laterite.transport: zstd pack/unpack + age lock/unlock round-trips.
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { Ags4Error, FileNotFoundError, transport } from "../ts/index";

const dir = mkdtempSync(join(tmpdir(), "laterite-transport-"));
const p = (name: string) => join(dir, name);
const PAYLOAD = '"GROUP","PROJ"\r\n'.repeat(500); // compressible AGS-ish text

afterAll(() => {
  // best-effort temp cleanup
  try {
    rmSync(dir, { recursive: true, force: true });
  } catch {
    /* ignore */
  }
});

describe("pack / unpack (zstd)", () => {
  it("round-trips a file and reports stats", () => {
    const src = p("in.ags");
    writeFileSync(src, PAYLOAD);
    const packed = transport.pack(src, p("out.zst"));
    expect(packed.bytes).toBeGreaterThan(0n);
    expect(packed.ratio).toBeLessThan(1); // compressible payload shrank
    expect(typeof packed.elapsedS).toBe("number");

    const stats = transport.unpack(p("out.zst"), p("back.ags"));
    expect(readFileSync(p("back.ags"), "utf8")).toBe(PAYLOAD);
    expect(stats.bytes).toBe(BigInt(Buffer.byteLength(PAYLOAD)));
  });
});

// The passphrase path pins scrypt log_N 18 (laterite-transport SCRYPT_LOG_N,
// for age-ecosystem interop). That's a deliberately expensive KDF — ~256 MiB /
// sub-second on a normal box, but many seconds on a memory-starved CI container
// (the 256 MiB scrypt buffer thrashes). So exactly ONE test below runs at the
// default: the first round-trip, which is also what proves the binding
// marshals an OMITTED logN to the Rust default. Every other test passes
// TEST_LOG_N — the properties they check (error paths, form interop) are
// factor-independent, the envelope carrying its factor in the header — and
// runs in milliseconds under vitest's stock timeout. Same pattern as
// laterite-py's test_transport.py and the facade's tests/transport.rs.
const SCRYPT_TIMEOUT_MS = 90_000; // the one default-tier test only
const TEST_LOG_N = 10;

describe("lock / unlock (zstd + age passphrase)", () => {
  it(
    // Deliberately at the shipped factor: an OMITTED logN must reach the Rust
    // default (18) through the napi boundary — the one full-price test here.
    "round-trips with the right passphrase",
    () => {
      const src = p("secret.ags");
      writeFileSync(src, PAYLOAD);
      transport.lock(src, p("secret.zst.age"), "correct horse");
      transport.unlock(
        p("secret.zst.age"),
        p("secret.back.ags"),
        "correct horse",
      );
      expect(readFileSync(p("secret.back.ags"), "utf8")).toBe(PAYLOAD);
    },
    SCRYPT_TIMEOUT_MS,
  );

  it("fails to unlock with the wrong passphrase", () => {
    const src = p("secret2.ags");
    writeFileSync(src, PAYLOAD);
    transport.lock(src, p("secret2.zst.age"), "right", undefined, TEST_LOG_N);
    expect(() =>
      transport.unlock(p("secret2.zst.age"), p("nope.ags"), "wrong"),
    ).toThrow();
  });
});

describe("a missing input", () => {
  // FileNotFoundError, exit 3, as every other door throws for it; it was a
  // plain Error with no exit code (#1369). Any other failure stays plain.
  it("throws FileNotFoundError from each file form", () => {
    const missing = p("absent.ags");
    for (const call of [
      () => transport.pack(missing, p("m.zst")),
      () => transport.unpack(missing, p("m.ags")),
      () => transport.lock(missing, p("m.age"), "pw", undefined, TEST_LOG_N),
      () => transport.unlock(missing, p("m.ags"), "pw"),
    ]) {
      let caught: unknown;
      try {
        call();
      } catch (e) {
        caught = e;
      }
      expect(caught).toBeInstanceOf(FileNotFoundError);
      expect((caught as FileNotFoundError).exitCode).toBe(3);
      expect((caught as Error).message).toBe(`file not found: ${missing}`);
    }
  });

  it("leaves a different failure the plain Error it was", () => {
    const src = p("secret3.ags");
    writeFileSync(src, PAYLOAD);
    transport.lock(src, p("secret3.zst.age"), "right", undefined, TEST_LOG_N);
    let caught: unknown;
    try {
      transport.unlock(p("secret3.zst.age"), p("nope3.ags"), "wrong");
    } catch (e) {
      caught = e;
    }
    expect(caught).toBeInstanceOf(Error);
    expect(caught).not.toBeInstanceOf(Ags4Error);
  });
});

// The in-memory twins (#389) — the Node mirror of laterite-py's `pack_bytes`/….
// The point isn't just a self-round-trip: the `*Bytes` envelope must be the SAME
// as the file form (both call the one shared leaf), so a blob sealed in memory
// opens via the file API and vice versa — that cross-form interop is what lets a
// web backend seal `read().fix().bytes` without ever touching disk.
const BYTES = Buffer.from(PAYLOAD, "utf8");

describe("packBytes / unpackBytes (zstd, in-memory)", () => {
  it("round-trips bytes → bytes with no filesystem", () => {
    const packed = transport.packBytes(BYTES);
    expect(packed.length).toBeGreaterThan(0);
    expect(packed.length).toBeLessThan(BYTES.length); // compressible payload shrank
    expect(Buffer.from(transport.unpackBytes(packed)).equals(BYTES)).toBe(true);
  });

  it("produces a frame the file `unpack` can open (cross-form interop)", () => {
    const packed = transport.packBytes(BYTES);
    writeFileSync(p("frombytes.zst"), packed);
    transport.unpack(p("frombytes.zst"), p("frombytes.ags"));
    expect(readFileSync(p("frombytes.ags"), "utf8")).toBe(PAYLOAD);
  });
});

describe("lockBytes / unlockBytes (zstd + age passphrase, in-memory)", () => {
  it("round-trips bytes → bytes without writing plaintext", () => {
    const sealed = transport.lockBytes(
      BYTES,
      "correct horse",
      undefined,
      TEST_LOG_N,
    );
    expect(sealed.length).toBeGreaterThan(0);
    const opened = Buffer.from(transport.unlockBytes(sealed, "correct horse"));
    expect(opened.equals(BYTES)).toBe(true);
  });

  it("seals a blob the file `unlock` can open (cross-form interop)", () => {
    const sealed = transport.lockBytes(
      BYTES,
      "correct horse",
      undefined,
      TEST_LOG_N,
    );
    writeFileSync(p("frombytes.zst.age"), sealed);
    transport.unlock(
      p("frombytes.zst.age"),
      p("frombytes.unlocked.ags"),
      "correct horse",
    );
    expect(readFileSync(p("frombytes.unlocked.ags"), "utf8")).toBe(PAYLOAD);
  });

  it("rejects the wrong passphrase", () => {
    const sealed = transport.lockBytes(BYTES, "right", undefined, TEST_LOG_N);
    expect(() => transport.unlockBytes(sealed, "wrong")).toThrow();
  });

  it("honours a low logN (fast) and still round-trips", () => {
    // The logN knob (parity with Python transport.lock_bytes log_n) sets the
    // scrypt work factor in the age header. A low factor is cheap — no big
    // timeout needed — but the header must declare it and the envelope must
    // still open with our unlock.
    const sealed = transport.lockBytes(BYTES, "correct horse", undefined, 12);
    const header = sealed.subarray(0, 200).toString("latin1");
    const stanza = header.split("\n").find((l) => l.startsWith("-> scrypt "));
    expect(stanza?.trim().split(" ").pop()).toBe("12");
    expect(
      Buffer.from(transport.unlockBytes(sealed, "correct horse")).equals(BYTES),
    ).toBe(true);
  });

  it("rejects an out-of-range logN", () => {
    // >20 makes a file the browser age decoder refuses; 0 is invalid. Guard lives
    // once in Rust (encrypt_with_passphrase), inherited by both surfaces.
    expect(() => transport.lockBytes(BYTES, "pw", undefined, 25)).toThrow();
    expect(() => transport.lockBytes(BYTES, "pw", undefined, 0)).toThrow();
  });

  it.each([23, 999, -131073])(
    "rejects level %d, which zstd does not have",
    (level) => {
      // zstd clamps a level outside its range, so 999 packed at 22 and returned
      // normally. Guard lives once in Rust (pack_bytes); all four calls with a
      // `level` inherit it.
      const src = p(`level-${level}.ags`);
      writeFileSync(src, PAYLOAD);
      const out = p(`never-${level}`);
      expect(() => transport.packBytes(BYTES, level)).toThrow(
        new RegExp(`zstd level: .*got ${level}`),
      );
      expect(() => transport.lockBytes(BYTES, "pw", level, TEST_LOG_N)).toThrow(
        /zstd level/,
      );
      expect(() => transport.pack(src, out, level)).toThrow(/zstd level/);
      expect(() => transport.lock(src, out, "pw", level, TEST_LOG_N)).toThrow(
        /zstd level/,
      );
      expect(existsSync(out)).toBe(false);
    },
  );

  it.each([1.5, Number.NaN, Number.POSITIVE_INFINITY, -0.5])(
    "rejects level %d, which is not a whole number",
    (level) => {
      // The binding used to hand zstd the integer part (and 0 for NaN), so the
      // call succeeded at a level nobody asked for.
      const src = p(`fraction-${level}.ags`);
      writeFileSync(src, PAYLOAD);
      const out = p(`never-fraction-${level}`);
      const refusal = /zstd level: must be a whole number/;
      expect(() => transport.packBytes(BYTES, level)).toThrow(refusal);
      expect(() => transport.lockBytes(BYTES, "pw", level, TEST_LOG_N)).toThrow(
        refusal,
      );
      expect(() => transport.pack(src, out, level)).toThrow(refusal);
      expect(() => transport.lock(src, out, "pw", level, TEST_LOG_N)).toThrow(
        refusal,
      );
      expect(existsSync(out)).toBe(false);
    },
  );

  it("rejects a whole-number level too large for the binding to carry", () => {
    // Past 32 bits the binding used to wrap the number round, to a level zstd
    // has, and pack at that.
    expect(() => transport.packBytes(BYTES, 2 ** 40)).toThrow(
      /zstd level: .*got 1099511627776/,
    );
  });

  it.each([1.5, Number.NaN, 10.5])(
    "rejects logN %d, which is not a whole number",
    (logN) => {
      const src = p(`logn-${logN}.ags`);
      writeFileSync(src, PAYLOAD);
      const out = p(`never-logn-${logN}`);
      const refusal = /scrypt log_n must be a whole number/;
      expect(() => transport.lockBytes(BYTES, "pw", 9, logN)).toThrow(refusal);
      expect(() => transport.lock(src, out, "pw", 9, logN)).toThrow(refusal);
      expect(existsSync(out)).toBe(false);
    },
  );

  it.each([-1, 300])("rejects logN %d in the range's own words", (logN) => {
    expect(() => transport.lockBytes(BYTES, "pw", 9, logN)).toThrow(
      new RegExp(`scrypt log_n must be .*got ${logN}`),
    );
  });

  it("still takes a whole number written as a float", () => {
    // 9.0 and 9 are one JS number.
    const packed = transport.packBytes(BYTES, 9.0);
    expect(Buffer.from(transport.unpackBytes(packed)).equals(BYTES)).toBe(true);
    transport.lockBytes(BYTES, "pw", 9.0, 10.0);
  });

  it.each([22, 0, -1, -131072])("level %d still packs", (level) => {
    const packed = transport.packBytes(BYTES, level);
    expect(Buffer.from(transport.unpackBytes(packed)).equals(BYTES)).toBe(true);
  });
});
