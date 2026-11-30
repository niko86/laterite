// Loading a named `.ags.idx` certificate, for the two doors that take `index`
// (`read`, `validate`) and for the CLI's `--index`.
//
// One loader because the failure has to be TYPED the same way everywhere: both
// doors used to call `Sidecar.fromJson(readFileSync(path))` bare, so a missing
// certificate escaped as Node's own `ENOENT` and a file that was not one as a
// plain `Error` — neither an `Ags4Error`, so `catch (e) { if (e instanceof
// Ags4Error) … }` missed exactly the failures a caller of `index` should expect.
import { readFileSync } from "node:fs";

import { Ags4Error, FileNotFoundError } from "./errors";
import { Sidecar } from "./native";

/** Read and parse the certificate at `path`.
 *
 * @throws {FileNotFoundError} the certificate could not be read (exit code 3).
 * @throws {Ags4Error} the file is not a certificate (exit code 6, a schema error).
 */
export function loadCert(path: string): Sidecar {
  let bytes: Buffer;
  try {
    bytes = readFileSync(path);
  } catch (e) {
    // A missing certificate is named in words, not Node's: `lat validate
    // --index` prints this in its note, and the three launchers' runtimes each
    // phrase that one error differently.
    const why =
      (e as NodeJS.ErrnoException).code === "ENOENT"
        ? "not found"
        : (e as Error).message;
    throw new FileNotFoundError(`cannot read certificate ${path}: ${why}`);
  }
  try {
    return Sidecar.fromJson(bytes);
  } catch (e) {
    throw new Ags4Error(
      `${path} is not a valid .ags.idx certificate: ${(e as Error).message}`,
      6,
    );
  }
}
