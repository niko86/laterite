// #1391 — a group's user-defined headings are written after its standard
// ones in the order the build's DICT lists them (Rules 9 and 18a), whatever
// order the rows give them. The same engine as Python's `test_emit.py`, so
// the same fixture and the same written order.
import { describe, expect, it } from "vitest";
import { buildAgs4, buildAgs4Unchecked, validate } from "../ts/index";

// TRET's own headings against their values, in the issue's order. SLEN, CMC
// and VSTC are user-defined; the DICT lists them in that order.
const TRET_CELLS: Array<[string, string]> = [
  ["TRET_TESN", "1"],
  ["TRET_SDIA", "38.00"],
  ["TRET_SLEN", "76.00"],
  ["TRET_IMC", "21"],
  ["TRET_FMC", "19"],
  ["TRET_CMC", "20"],
  ["TRET_VSTC", "4"],
];
// Standard headings in dictionary order, then user-defined in DICT order.
const WRITTEN = [
  "TRET_TESN",
  "TRET_SDIA",
  "TRET_IMC",
  "TRET_FMC",
  "TRET_SLEN",
  "TRET_CMC",
  "TRET_VSTC",
];

const SAMP = {
  LOCA_ID: "BH1",
  SAMP_TOP: "1.00",
  SAMP_REF: "1",
  SAMP_TYPE: "U",
  SAMP_ID: "S1",
};
const SPEC = { ...SAMP, SPEC_REF: "1", SPEC_DPTH: "1.10" };

/** A complete build whose TRET row carries its own headings in `order`, with
 *  the DICT declaring the user-defined ones LAST, after the group. */
const build = (order: Array<[string, string]>) =>
  new Map<string, Array<Record<string, unknown>>>([
    ["PROJ", [{ PROJ_ID: "P1" }]],
    ["LOCA", [{ LOCA_ID: "BH1" }]],
    ["SAMP", [SAMP]],
    ["TREG", [SPEC]],
    ["TRET", [{ ...SPEC, ...Object.fromEntries(order) }]],
    [
      "DICT",
      [
        ["TRET_SLEN", "2DP", "mm", "Specimen length after trimming"],
        ["TRET_CMC", "X", "%", "Water content after consolidation"],
        ["TRET_VSTC", "X", "", "Test cell reference"],
      ].map(([h, dtyp, unit, desc]) => ({
        DICT_TYPE: "HEADING",
        DICT_GRP: "TRET",
        DICT_HDNG: h,
        DICT_STAT: "OTHER",
        DICT_DTYP: dtyp,
        DICT_DESC: desc,
        DICT_UNIT: unit,
      })),
    ],
  ]);

const tran = {
  issue: "1",
  date: "2026-07-30",
  producer: "Acme Ground Engineering",
  recipient: "Client Ltd",
  status: "FINAL",
};

/** TRET's own headings, after its inherited keys, as `text` wrote them. */
const written = (text: string): string[] => {
  const lines = text.split("\r\n");
  const at = lines.indexOf('"GROUP","TRET"');
  return (lines[at + 1] ?? "")
    .split(",")
    .map((f) => f.replaceAll('"', ""))
    .filter((h) => h.startsWith("TRET_"));
};

const ORDERS = [
  ["the issue's order", TRET_CELLS],
  ["reversed", [...TRET_CELLS].reverse()],
] as const;

describe("user-defined headings follow the DICT (#1391)", () => {
  for (const [name, order] of ORDERS) {
    for (const mode of ["autofix", "report", "strict"] as const) {
      it(`buildAgs4 ${mode}, frame in ${name}`, () => {
        const r = buildAgs4(build([...order]), {
          mode,
          synthesiseMetadata: true,
          tran,
        });
        expect(written(r.text)).toEqual(WRITTEN);
        expect(r.findings).toEqual([]);
        expect(validate(r.bytes).isValid).toBe(true);
      });
    }

    it(`buildAgs4Unchecked, frame in ${name}`, () => {
      const groups = build([...order]);
      const raw = buildAgs4Unchecked(groups);
      expect(written(raw.toString("utf8"))).toEqual(WRITTEN);
      expect(raw.toString("utf8")).toBe(
        buildAgs4(groups, { mode: "report" }).text,
      );
    });
  }
});
