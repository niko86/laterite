// The `--dict` custom-dictionary overlay (laterite-dev#568) on the Node surface — the library
// (`validate({ dictionary })`, `Report.revalidateReason`, `certify({ dictionary })`) and
// the `lat` CLI. These assert the OUTPUT — the count of `XTRA` findings, `certified`, and
// the `revalidateReason` token — never that the flag merely parses: a flag that is
// accepted and dropped looks identical to one that works until the findings differ.
//
// Referenced, not copied: the dictionary + delivery fixtures are the same ones the Rust
// E2E test (`custom_dict.rs`) and the Python test (`test_custom_dict.py`) exercise.
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { BadDictError, diff, fix, merge, read, validate } from "../ts/index";

const pkgDir = resolve(fileURLToPath(new URL("..", import.meta.url)));
const BIN = join(pkgDir, "bin.mjs");
const fixtures = resolve(pkgDir, "../laterite-ags4-validator/tests/fixtures");
const custom = join(fixtures, "custom_dict");
const DELIVERY = join(custom, "delivery_with_xtra.ags");
const DICT_JSON = join(custom, "xtra.dict.json");
const DICT_AGS = join(custom, "xtra.dict.ags");
// TRAN_AGS 4.2, validates error-clean — the file the cert round-trip mints over.
const CLEAN = join(fixtures, "clean_minimal.ags");
// The delivery with its one XTRA row written twice. Only the custom dictionary
// gives XTRA a KEY, so only with it is the repeat a Rule 10a duplicate to remove.
const TWICE = join(custom, "delivery_with_xtra_twice.ags");

const xtra = (report: ReturnType<typeof validate>): number =>
  report.findings.filter((f) => f.group === "XTRA").length;

const cli = (...args: string[]) =>
  spawnSync("node", [BIN, ...args], { encoding: "utf8" });

describe("lat node — custom-dictionary overlay (laterite-dev#568)", () => {
  it("the bundled dictionary flags the unknown XTRA group", () => {
    expect(xtra(validate(DELIVERY))).toBeGreaterThan(0);
  });

  it("a JSON dictionary overlay makes XTRA a first-class group", () => {
    const r = validate(DELIVERY, { dictionary: DICT_JSON });
    expect(xtra(r)).toBe(0);
    // A purely-additive dict overlays the latest edition, not a replacement.
    expect(r.dictVersion).toBe("4.2");
  });

  it("the .ags, JSON, and raw-bytes spellings of the dictionary agree", () => {
    const nJson = validate(DELIVERY, { dictionary: DICT_JSON }).count;
    const nAgs = validate(DELIVERY, { dictionary: DICT_AGS }).count;
    const nBytes = validate(DELIVERY, {
      dictionary: readFileSync(DICT_JSON),
    }).count;
    expect(nAgs).toBe(nJson);
    expect(nBytes).toBe(nJson);
    // And the overlay strictly reduces findings vs the bundled dictionary.
    expect(nJson).toBeLessThan(validate(DELIVERY).count);
  });

  it("dictReplace cannot be combined with dictVersion", () => {
    expect(() =>
      validate(DELIVERY, {
        dictionary: DICT_JSON,
        dictReplace: true,
        dictVersion: "4.1",
      }),
    ).toThrow(BadDictError);
  });

  // A replacement with nothing to replace with was ignored, and the file
  // judged against the bundled edition with no word said (#1416).
  it("dictReplace without a dictionary throws BadDictError", () => {
    const handle = read(DELIVERY);
    for (const call of [
      () => validate(DELIVERY, { dictReplace: true }),
      () => fix(DELIVERY, { dictReplace: true }),
      () => diff(DELIVERY, DELIVERY, { dictReplace: true }),
      () => merge([DELIVERY, DELIVERY], { dictReplace: true }),
      () => handle.validate({ dictReplace: true }),
      () => handle.fix({ dictReplace: true }),
      () => handle.certifyBytes({ dictReplace: true }),
    ]) {
      expect(call).toThrow(BadDictError);
      expect(call).toThrow("dictReplace needs --dict");
    }
  });

  it("a bad dictionary throws BadDictError", () => {
    expect(() =>
      validate(DELIVERY, { dictionary: join(custom, "nope.json") }),
    ).toThrow(BadDictError);
  });

  // `xtra.dict.ags` with a degree sign written in windows-1252: one byte that
  // is not UTF-8. It was read as U+FFFD, and the file judged against a
  // definition the dictionary never held (#1385).
  const DICT_CP1252 = resolve(
    pkgDir,
    "../laterite-ags4-xcheck/cases/inputs/refuse_dict_cp1252.ags",
  );

  it("a dictionary that is not UTF-8 throws BadDictError, utf-8 named or not", () => {
    for (const encoding of [undefined, "utf-8"]) {
      for (const call of [
        () => validate(DELIVERY, { dictionary: DICT_CP1252, encoding }),
        () => fix(DELIVERY, { dictionary: DICT_CP1252, encoding }),
      ]) {
        expect(call).toThrow(BadDictError);
        expect(call).toThrow(/not valid UTF-8/);
      }
    }
    const r = cli("validate", DELIVERY, "--dict", DICT_CP1252);
    expect(r.status).toBe(5);
    expect(r.stderr).toMatch(/not valid UTF-8/);
  });

  it("the call's encoding reads the dictionary in the encoding it names", () => {
    const r = validate(DELIVERY, {
      dictionary: DICT_CP1252,
      encoding: "windows-1252",
    });
    expect(xtra(r)).toBe(0);
    const out = cli(
      "validate",
      DELIVERY,
      "--dict",
      DICT_CP1252,
      "--encoding",
      "windows-1252",
    );
    expect([0, 1]).toContain(out.status);
  });

  it("revalidateReason is undefined without a certificate", () => {
    expect(
      validate(DELIVERY, { dictionary: DICT_JSON }).revalidateReason,
    ).toBeUndefined();
  });
});

describe("lat node — cert records which dictionary judged (O-48)", () => {
  const mkSrc = (): string => {
    const dir = mkdtempSync(join(tmpdir(), "laterite-dict-"));
    const src = join(dir, "clean.ags");
    copyFileSync(CLEAN, src);
    return src;
  };

  it("a matching config uses the certificate", () => {
    const src = mkSrc();
    const idx = read(src).certify();
    const r = read(src, { index: idx }).validate().report!;
    expect(r.certified).toBe(true);
    expect(r.revalidateReason).toBeUndefined();
  });

  it("adding a dictionary to a bare cert revalidates (dictionary_changed)", () => {
    const src = mkSrc();
    const idx = read(src).certify(); // minted WITHOUT a custom dict
    const r = read(src, { index: idx }).validate({
      dictionary: DICT_JSON,
    }).report!;
    expect(r.certified).toBe(false);
    expect(r.revalidateReason).toBe("dictionary_changed");
  });

  it("certify stamps the dict; a matching read is certified, a bare read revalidates", () => {
    const src = mkSrc();
    const idx = read(src).certify(undefined, { dictionary: DICT_JSON });
    const same = read(src, { index: idx }).validate({
      dictionary: DICT_JSON,
    }).report!;
    expect(same.certified).toBe(true);
    const bare = read(src, { index: idx }).validate().report!;
    expect(bare.certified).toBe(false);
    expect(bare.revalidateReason).toBe("dictionary_changed");
  });

  it("a dictionary held in memory works on the handle: validate, certify, re-read", () => {
    // A caller with the dictionary in memory (fetched, or read once and reused)
    // passes bytes, not a path. On the HANDLE that is a different argument to
    // the engine from the path spelling, on both `validate` and `certify` —
    // and an overlay that is accepted and dropped looks like one that works
    // until the findings are counted.
    const bytes = readFileSync(DICT_JSON);

    const viaBytes = read(DELIVERY).validate({ dictionary: bytes }).report!;
    expect(xtra(viaBytes)).toBe(0);
    expect(viaBytes.count).toBe(
      validate(DELIVERY, { dictionary: DICT_JSON }).count,
    );

    // The same lifecycle the path spelling gets above: the mint stamps the
    // dictionary, a read under that dictionary is answered by the certificate,
    // and a bare read is not.
    const src = mkSrc();
    const idx = read(src).certify(undefined, { dictionary: bytes });
    const same = read(src, { index: idx }).validate({
      dictionary: bytes,
    }).report!;
    expect(same.certified).toBe(true);
    expect(same.revalidateReason).toBeUndefined();
    const bare = read(src, { index: idx }).validate().report!;
    expect(bare.certified).toBe(false);
    expect(bare.revalidateReason).toBe("dictionary_changed");
  });
});

describe("lat node CLI — --dict / --dict-replace", () => {
  it("--dict overlay removes the XTRA findings", () => {
    const r = cli("validate", DELIVERY, "--dict", DICT_JSON, "--json");
    const findings = JSON.parse(r.stdout).findings as Record<
      string,
      { group: string }[]
    >;
    const n = Object.values(findings)
      .flat()
      .filter((f) => f.group === "XTRA").length;
    expect(n).toBe(0);
    expect([0, 1]).toContain(r.status); // residual findings, not a parse failure
  });

  it("--dict-replace without --dict is exit 5 (#1416)", () => {
    const r = cli("validate", DELIVERY, "--dict-replace");
    expect(r.status).toBe(5);
    expect(r.stderr).toContain("needs --dict");
  });

  it("--dict-replace contradicts --dict-version (exit 5)", () => {
    const r = cli(
      "validate",
      DELIVERY,
      "--dict",
      DICT_JSON,
      "--dict-replace",
      "--dict-version",
      "4.1",
    );
    expect(r.status).toBe(5);
    expect(r.stderr.toLowerCase()).toContain("replace");
  });

  it("a bad --dict is exit 5", () => {
    expect(
      cli("validate", DELIVERY, "--dict", join(custom, "nope.json")).status,
    ).toBe(5);
  });

  it("fix accepts --dict and writes a file", () => {
    const dir = mkdtempSync(join(tmpdir(), "laterite-dict-fix-"));
    const out = join(dir, "fixed.ags");
    const r = cli("fix", DELIVERY, "--dict", DICT_JSON, "--fix-out", out);
    expect([0, 1]).toContain(r.status);
    expect(readFileSync(out).length).toBeGreaterThan(0);
  });
});

describe("lat node — fix is judged against the same dictionary as validate (#1306)", () => {
  const removed = (
    r: ReturnType<typeof fix> | undefined,
  ): (number | undefined)[] =>
    (r?.applied ?? [])
      .filter((a) => a.kind === "remove_duplicate_row")
      .map((a) => a.line);

  it("fix takes the dictionary validate takes", () => {
    expect(removed(fix(TWICE))).toEqual([]);
    expect(removed(fix(TWICE, { dictionary: DICT_AGS }))).toEqual([26]);
    expect(
      removed(fix(TWICE, { dictionary: readFileSync(DICT_JSON) })),
    ).toEqual([26]);
  });

  it("dictReplace cannot be combined with dictVersion on fix", () => {
    expect(() =>
      fix(TWICE, {
        dictionary: DICT_JSON,
        dictReplace: true,
        dictVersion: "4.1",
      }),
    ).toThrow(BadDictError);
  });

  it("Ags4File.fix takes the dictionary", () => {
    const ags = read(TWICE);
    expect(removed(ags.fix().fixReport)).toEqual([]);
    expect(removed(ags.fix({ dictionary: DICT_AGS }).fixReport)).toEqual([26]);
  });

  // `fix` took the last validate's edition only when that run had a
  // dictionary too. `certify` takes it either way, and so does `fix` (#1416).
  it("Ags4File.fix uses the edition a plain validate used", () => {
    const ags = read(CLEAN);
    expect(ags.fix().fixReport!.dictVersion).toBe("4.2"); // the file's TRAN_AGS
    ags.validate({ dictVersion: "4.1" });
    expect(ags.fix().fixReport!.dictVersion).toBe("4.1");
    // An explicit edition still wins.
    expect(ags.fix({ dictVersion: "4.0.4" }).fixReport!.dictVersion).toBe(
      "4.0.4",
    );
  });

  it("Ags4File.fix uses the dictionary the handle was validated against", () => {
    const ags = read(TWICE).validate({ dictionary: DICT_AGS });
    expect(removed(ags.fix().fixReport)).toEqual([26]);
    // A later validate without one is what the handle then carries.
    expect(removed(ags.validate().fix().fixReport)).toEqual([]);
  });

  it("lat fix --dict changes the fixes", () => {
    const dir = mkdtempSync(join(tmpdir(), "laterite-dict-fix-"));
    const applied = (...extra: string[]) => {
      const r = cli(
        "fix",
        TWICE,
        ...extra,
        "--json",
        "--fix-out",
        join(dir, "fixed.ags"),
      );
      const report = JSON.parse(r.stdout) as {
        applied: { kind: string; line: number | null }[];
      };
      return report.applied.map((a) => [a.kind, a.line]);
    };
    expect(applied()).toEqual([]);
    expect(applied("--dict", DICT_AGS)).toEqual([["remove_duplicate_row", 26]]);
  });
});
