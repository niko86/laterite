// The engine's own refusal is pinned against the built engine in
// repeated-heading.test.ts; this holds the translation where no wasm is built.
import { describe, expect, it } from "vitest";
import {
  conversionFailure,
  repeatedHeadingExportFailure,
} from "./excelFailure";

const REFUSAL =
  "group 'SAMP' repeats the heading 'SAMP_ID' (AGS4 Rule 7), so it cannot " +
  "be read as a table: two columns would share one name. Applying the risky " +
  "fix from compute_fixes() renames the repeat; the other groups in this " +
  "file read as usual.";

describe("repeatedHeadingExportFailure", () => {
  it("says the refusal in the app's words, naming no function", () => {
    for (const message of [REFUSAL, `Error: ${REFUSAL}`]) {
      const shown = repeatedHeadingExportFailure(new Error(message));
      expect(shown).toBe(
        "Conversion failed: the HEADING row of SAMP names SAMP_ID twice (AGS4 Rule 7), so it cannot be written as a worksheet. The Fix tab offers a rename as a risky fix. Apply it, then export again.",
      );
      expect(shown).not.toMatch(/compute_fixes|—/);
    }
  });

  it("leaves every other failure to the caller", () => {
    expect(
      repeatedHeadingExportFailure(new Error("Error: no AGS4 groups")),
    ).toBeUndefined();
    expect(repeatedHeadingExportFailure(REFUSAL)).toBeUndefined();
  });
});

describe("conversionFailure", () => {
  it("unwraps a plain Error, so the line has no doubled prefix (#1420)", () => {
    expect(conversionFailure(new Error("no AGS4 groups"))).toBe(
      "Conversion failed: no AGS4 groups",
    );
  });

  it("keeps a named error's name, and translates a repeated heading", () => {
    expect(conversionFailure(new TypeError("bad sheet"))).toBe(
      "Conversion failed: TypeError: bad sheet",
    );
    expect(conversionFailure(new Error(REFUSAL))).toMatch(
      /^Conversion failed: the HEADING row of SAMP/,
    );
  });
});
