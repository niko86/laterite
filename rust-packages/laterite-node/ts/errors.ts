// Exception hierarchy + the two native-failure mappers — the Node port of
// laterite-py's `_errors.py`. The engine never raises for un-validatable input;
// it reports a `kind` + `exit_code` that these map to the right error class
// (byte-faithful to the `lat-check` exit codes), so callers can branch on the
// type, not a brittle message match.
//
// Two protocols feed `makeError` (see the error-protocol note in `lib.rs`):
//   • `runCheck` returns a `{ok:false, errorKind, error, exitCode}` report
//     → `raiseFor` (the direct analog of Python's `raise_for`);
//   • `parseArrow` returns a *handle*, so it THROWS a `kind␟code␟message`
//     string → `fromNativeError` recovers and re-throws the mapped class.
import type { ValidationReport } from "./native";

export class Ags4Error extends Error {
  /** The validator exit code this failure carries (mirrors `lat-check`). */
  readonly exitCode: number;
  constructor(message: string, exitCode = 1) {
    super(message);
    this.name = "Ags4Error";
    this.exitCode = exitCode;
  }
}

/** Input the OS couldn't open (the Node analog of Python's `FileNotFoundError`). */
export class FileNotFoundError extends Ags4Error {
  constructor(message: string, exitCode = 3) {
    super(message, exitCode);
    this.name = "FileNotFoundError";
  }
}

/** Input has no GROUP rows — not a parseable AGS4 file. */
export class NotAgs4Error extends Ags4Error {
  constructor(message: string, exitCode = 4) {
    super(message, exitCode);
    this.name = "NotAgs4Error";
  }
}

/** A recognised but unsupported edition (AGS3) — refused, not silently
 * validated against an AGS4 schema (O-30). */
export class UnsupportedEditionError extends Ags4Error {
  constructor(message: string, exitCode = 4) {
    super(message, exitCode);
    this.name = "UnsupportedEditionError";
  }
}

/** Bad `dictVersion` / unimplemented external dictionary (O-28). */
export class BadDictError extends Ags4Error {
  constructor(message: string, exitCode = 5) {
    super(message, exitCode);
    this.name = "BadDictError";
  }
}

/** A passed `index` certificate (`.ags.idx`) does not match the file it was named
 * for — its size / SHA-256 differ, so its byte offsets and clean verdict are now
 * lies. Thrown by **both** doors that take `index` — `read` and `validate` —
 * because naming one asserts "this cert is for this file", and a false assertion
 * is an error rather than a silent fall-back. Rebuild it
 * (`read(p).validate().certify()`). (#294 Batch E / #14)
 *
 * NOT thrown for a cert genuinely for these bytes that cannot answer *this*
 * question — a different rule engine, an unmeasured severity tier, `checkFiles`.
 * That is not a caller error: the rules run and `report.revalidateReason` says
 * why the cert did not stand in. A handle carrying a cert from
 * `read(file, {index})` is in the same position — nothing was asserted at
 * `.validate()`, so nothing is thrown there. (#271) */
export class StaleCertError extends Ags4Error {
  constructor(message: string, exitCode = 4) {
    super(message, exitCode);
    this.name = "StaleCertError";
  }
}

/** `checkFiles: true` was asked of an input with no path — a `read` of a `Buffer` or
 * a string, where there is no directory for the sibling `FILE/` tree to be in.
 *
 * Rule 20's on-disk half is the one check that reads state the AGS4 bytes do not
 * contain, so it is the one check that cannot be answered from content alone. The
 * engine used to answer it anyway, by dropping the request and reporting Rule 20
 * clean. Pass a path (`read("delivery.ags")`) to make the question answerable, or
 * drop `checkFiles` to leave it unasked. */
export class WorldCheckRequiresSourceError extends Ags4Error {
  constructor(message: string, exitCode = 5) {
    super(message, exitCode);
    this.name = "WorldCheckRequiresSourceError";
  }
}

/** `readTyped` was given a file with no PROJ row, so its typed tree has no
 * root: every AGS4 transfer has exactly one. Exit code `6`, the class a file
 * unusable as read takes. Python raises its own `NoProjError`, and the Rust
 * crate's `ErrorKind::NoProj` is the same `no_proj` token (#1443). */
export class NoProjError extends Ags4Error {
  constructor(message: string, exitCode = 6) {
    super(message, exitCode);
    this.name = "NoProjError";
  }
}

/** Which refusal a {@link MergeConflictError} is, as its `kind`:
 *
 * - `"type_conflict"` — two files typed a heading differently and
 *   `onTypeClash` did not settle it.
 * - `"unit_conflict"` — two files gave a heading different UNITs, fatal in
 *   every mode.
 * - `"missing_tran"` — no `tran` and `onMissingTran: "error"`.
 * - `"key_collision"` — a code rewrite would give two rows one KEY.
 * - `"emit_error"` — the merged file could not be written, which includes
 *   `mode: "strict"` refusing it.
 *
 * The same tokens Python's `MergeConflictError.kind` carries. */
export type MergeConflictKind =
  | "type_conflict"
  | "unit_conflict"
  | "missing_tran"
  | "key_collision"
  | "emit_error";

/** A `merge()` could not be reconciled: two files typed the same heading
 * differently and `onTypeClash` was `"error"` (the default) or a value that
 * could not settle it, or the merged output failed to emit. `"widen"` always
 * finishes. A conflicting UNIT is fatal in every mode.
 *
 * `kind` says which refusal it was (see {@link MergeConflictKind}), so a
 * caller can route on it without matching the message. It is `undefined` only
 * on an instance built by hand. Every kind is this one class with exit code
 * `6`, so `instanceof MergeConflictError` catches them all. */
export class MergeConflictError extends Ags4Error {
  readonly kind: MergeConflictKind | undefined;
  constructor(message: string, exitCode = 6, kind?: MergeConflictKind) {
    super(message, exitCode);
    this.name = "MergeConflictError";
    this.kind = kind;
  }
}

/** Build the exception for a `(kind, exitCode, message)` failure — the data-
 * driven map (mirrors `_errors.py::_KIND_TO_EXC`), never message-matching. */
export function makeError(
  kind: string,
  exitCode: number,
  message: string,
): Ags4Error {
  switch (kind) {
    case "not_found":
    case "io":
      return new FileNotFoundError(message, exitCode);
    case "not_ags4":
    case "not_utf8":
      return new NotAgs4Error(message, exitCode);
    case "unsupported_edition":
      return new UnsupportedEditionError(message, exitCode);
    case "bad_dict":
    case "bad_args":
      return new BadDictError(message, exitCode);
    case "world_check_requires_source":
      return new WorldCheckRequiresSourceError(message, exitCode);
    // Raised BEFORE the engine runs — the point of naming a cert is to skip that
    // work, so a mismatch found afterwards would cost what the caller was saving.
    case "stale_cert":
      return new StaleCertError(message, exitCode);
    // Each merge refusal's own token rides as `kind` on the one class; the
    // bare `merge_conflict` the native layer threw before #1309 has none.
    case "type_conflict":
    case "unit_conflict":
    case "missing_tran":
    case "key_collision":
    case "emit_error":
      return new MergeConflictError(message, exitCode, kind);
    case "merge_conflict":
      return new MergeConflictError(message, exitCode);
    // A DATA row with more fields than headings, refused by `diff` and `merge`
    // as `read` refuses it (#1416). `read` throws the base class for that row
    // (`Ags4File._excessRefusal`), so this does too: one refusal, one class.
    // A group that names a heading twice is refused by `readTyped` as `read`
    // refuses the group, with the base class `read` gives it (#1443).
    case "excess_fields":
    case "repeated_heading":
      return new Ags4Error(message, exitCode);
    // The typed read's own refusal: the file holds no PROJ row (#1443).
    case "no_proj":
      return new NoProjError(message, exitCode);
    default:
      return new Ags4Error(message, exitCode);
  }
}

/** Pass a successful report through; throw the mapped exception for an
 * `{ok:false}` failure report (the analog of Python's `raise_for`). */
export function raiseFor(report: ValidationReport): ValidationReport {
  if (report.ok) return report;
  throw makeError(
    report.errorKind ?? "",
    report.exitCode,
    report.error ?? "unknown error",
  );
}

/** Recover the mapped exception from a thrown native error whose message is the
 * `kind␟code␟message` the handle-returning `parseArrow` emits; fall back to a
 * generic `Ags4Error` for any other throw. */
export function fromNativeError(e: unknown): Ags4Error {
  const message = e instanceof Error ? e.message : String(e);
  // "\u001f" (unit separator) — the delimiter `lib.rs::thrown` joins on.
  const parts = message.split("\u001f");
  if (parts.length === 3) {
    const [kind, code, msg] = parts as [string, string, string];
    return makeError(kind, Number.parseInt(code, 10) || 1, msg);
  }
  return new Ags4Error(message);
}
