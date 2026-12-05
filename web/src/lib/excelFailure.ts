// The engine refuses to export a group whose HEADING row names one heading
// twice, in words written for a wasm caller: they name `compute_fixes()`, a
// function an app user never sees. This says the same thing in the app's
// words, pointing at the Fix tab, as Explore does for the same group.
//
// Read off the message because an op-level failure crosses the worker as a
// bare message (`String(err)`, so prefixed `Error: `) and the Excel tool has
// no schema to ask. That match is held against the built engine's own refusal
// in `repeated-heading.test.ts`, so a reworded refusal fails there rather than
// reaching the user untranslated.
import { failureDetail } from "./engineFailure";

const REPEATED_HEADING =
  /^(?:Error: )?group '([^']+)' repeats the heading '([^']+)' \(AGS4 Rule 7\)/;

/** The app's own line for an export the engine refused over a repeated
 *  heading, or undefined for any other failure. */
export function repeatedHeadingExportFailure(e: unknown): string | undefined {
  const m = e instanceof Error ? REPEATED_HEADING.exec(e.message) : null;
  if (!m) return undefined;
  return `Conversion failed: the HEADING row of ${m[1]} names ${m[2]} twice (AGS4 Rule 7), so it cannot be written as a worksheet. The Fix tab offers a rename as a risky fix. Apply it, then export again.`;
}

/** The converter's line for any failure that is not the engine being
 *  unavailable. A plain Error is unwrapped as the shared engine-failure line
 *  unwraps it, so the line does not read "Conversion failed: Error: …"
 *  (#1420). */
export function conversionFailure(e: unknown): string {
  return (
    repeatedHeadingExportFailure(e) ?? `Conversion failed: ${failureDetail(e)}`
  );
}
