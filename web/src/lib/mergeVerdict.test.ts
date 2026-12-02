import { describe, expect, it } from "vitest";
import { mergeVerdict } from "./mergeVerdict";

// #1318: a merge is called clean only when it revised nothing, warned nothing
// AND the merged file validates with no findings. The last condition is the
// one the tool used to skip, so most of these hold it.

type Counts = { errors?: number; warnings?: number; fyi?: number };

const report = ({ errors = 0, warnings = 0, fyi = 0 }: Counts = {}) => ({
  error: null,
  errors,
  warnings,
  fyi,
  finding_count: errors + warnings + fyi,
  dict_version: "4.1",
});

const quiet = { revisions: [], warnings: [] };

describe("mergeVerdict", () => {
  it("calls a merge with no revisions, no warnings and no findings clean", () => {
    const v = mergeVerdict(quiet, report());
    expect(v.clean).toBe(true);
    expect(v.tone).toBe("ok");
    expect(v.headline).toBe("Clean merge");
    expect(v.detail).toContain("no findings against AGS 4.1");
    expect(v.note).toBeNull();
  });

  it("does not call a quiet merge clean when the merged file has an error", () => {
    const v = mergeVerdict(quiet, report({ errors: 1 }));
    expect(v.clean).toBe(false);
    expect(v.tone).toBe("err");
    expect(v.headline).toBe("The merged file has 1 error and 0 warnings.");
    expect(v.detail).toBe(
      "Validated against AGS 4.1. Open it in Validate to see each finding.",
    );
  });

  it("dresses a warnings-only file as a warning", () => {
    const v = mergeVerdict(quiet, report({ warnings: 2 }));
    expect(v.clean).toBe(false);
    expect(v.tone).toBe("warn");
    expect(v.headline).toBe("The merged file has 0 errors and 2 warnings.");
  });

  it("counts informational findings apart and still withholds clean", () => {
    const v = mergeVerdict(quiet, report({ fyi: 3 }));
    expect(v.clean).toBe(false);
    expect(v.tone).toBe("info");
    expect(v.headline).toBe("The merged file has 0 errors and 0 warnings.");
    expect(v.note).toBe("It also has 3 informational findings.");
  });

  it("withholds clean while the merge revised a row, even with no findings", () => {
    const v = mergeVerdict({ revisions: [{}], warnings: [] }, report());
    expect(v.clean).toBe(false);
    expect(v.tone).toBe("ok");
    expect(v.headline).toBe("The merged file has 0 errors and 0 warnings.");
    expect(v.detail).toBe("Validated against AGS 4.1.");
  });

  it("withholds clean while the merge warned, even with no findings", () => {
    expect(
      mergeVerdict({ revisions: [], warnings: [{}] }, report()).clean,
    ).toBe(false);
  });

  it("never reads a report that could not be produced as clean", () => {
    const v = mergeVerdict(quiet, {
      ...report(),
      error: { kind: "not_ags4", exit_code: 4, message: "not an AGS4 file" },
    });
    expect(v.clean).toBe(false);
    expect(v.tone).toBe("warn");
    expect(v.headline).toBe("Could not validate the merged file");
    expect(v.detail).toBe("not an AGS4 file");
  });
});
