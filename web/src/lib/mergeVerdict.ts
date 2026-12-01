// Tools → Merge's reading of its own result (#1318). The tool used to call a
// merge clean on the merge's audit alone — no revisions, no warnings — and
// never looked at the file it had written. Since #1302 `merge` writes every
// value as its file had it, so a value that broke its column's TYPE in an input
// is still broken in the output, and "clean" was a claim about a file nobody
// had checked. The verdict now needs the merged file's validation report too.
//
// Pure, so the rule for "clean" is held by a unit test rather than by reading
// the component.

import type { ValidationReport } from "./validator";

/** The shared verdict banner's kinds (`BannerKind` in `@shared/components`),
 *  spelled here so this module stays free of the component layer. */
export type MergeTone = "ok" | "err" | "warn" | "info";

export interface MergeVerdict {
  /** True only with no revisions, no warnings and no findings of any tier. */
  clean: boolean;
  tone: MergeTone;
  headline: string;
  detail: string;
  /** The informational findings the headline does not count; null when none. */
  note: string | null;
}

// The Validate tab's spelling (SummaryBanner), so the two tabs say the same
// count the same way.
const plural = (n: number, w: string) =>
  `${n.toLocaleString()} ${w}${n === 1 ? "" : "s"}`;

export function mergeVerdict(
  merge: { revisions: readonly unknown[]; warnings: readonly unknown[] },
  report: Pick<
    ValidationReport,
    "error" | "errors" | "warnings" | "fyi" | "finding_count" | "dict_version"
  >,
): MergeVerdict {
  // A report that could not be produced has no findings to count, and zero
  // findings must not read as clean.
  if (report.error)
    return {
      clean: false,
      tone: "warn",
      headline: "Could not validate the merged file",
      detail: report.error.message,
      note: null,
    };

  const found = report.finding_count > 0;
  const clean =
    !found && merge.revisions.length === 0 && merge.warnings.length === 0;
  const against = `Validated against AGS ${report.dict_version}.`;
  return {
    clean,
    tone:
      report.errors > 0
        ? "err"
        : report.warnings > 0
          ? "warn"
          : report.fyi > 0
            ? "info"
            : "ok",
    headline: clean
      ? "Clean merge"
      : `The merged file has ${plural(report.errors, "error")} and ${plural(report.warnings, "warning")}.`,
    detail: clean
      ? `Every shared row agreed and nothing needed widening. The merged file has no findings against AGS ${report.dict_version} and is ready to download.`
      : found
        ? `${against} Open it in Validate to see each finding.`
        : against,
    note:
      report.fyi > 0
        ? `It also has ${plural(report.fyi, "informational finding")}.`
        : null,
  };
}
