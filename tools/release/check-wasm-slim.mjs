#!/usr/bin/env node
///////////////////////////////////////////////////////////////////////////////
// check-wasm-slim.mjs — hold the published slim wasm to the two promises it
// was split out to make (#330).
//
// WHY THIS EXISTS
//   `laterite-ags4-wasm` used to ship one artifact carrying everything: the
//   Excel reader/writer, Arrow IPC, the certificate stack, diff, merge, censor.
//   A page that only wanted to validate a file downloaded all of it. The cargo
//   features split that up; this asserts the split is still doing its job.
//
//   This gate guards what NPM gets, and only that. The browser app's engine is
//   no longer the same artifact — see `check-wasm-tier1.mjs`, which guards the
//   one the app precaches (#338). Both drive `wasm-artifact-gate.mjs`, whose
//   header carries the why: two instruments per artifact, because a surface
//   check and a size check catch different silent failures, and two size axes,
//   because gzip and raw disagree exactly where it matters.
//
// USAGE
//   node tools/release/check-wasm-slim.mjs <pkg-dir>
//   Exit 0 = the artifact is the slim one; 1 = it is not, and why.
///////////////////////////////////////////////////////////////////////////////

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { checkWasmArtifact, pkgDirArg } from "./wasm-artifact-gate.mjs";

// The slim surface: every export the facts table (modality.json
// `wasm_exports`, #926) says is UNGATED. Anything behind `excel` / `arrow` /
// `certify` / `diff` / `merge` / `censor` is absent on purpose. The question
// this list used to force — "should this ship to every consumer?" — is still
// answered once, deliberately: it is now the `features_required: []` cell on
// the export's table row, where registering the export happens anyway, instead
// of a second copy here that #883 showed drifts one hand-edit at a time.
const FACTS = JSON.parse(
  readFileSync(
    fileURLToPath(new URL("../../modality.json", import.meta.url)),
    "utf-8",
  ),
).wasm_exports.exports;
const EXPECTED_FUNCTIONS = FACTS.filter(
  (row) => row.features_required.length === 0,
).map((row) => row.name);
if (EXPECTED_FUNCTIONS.length === 0) {
  // A gate fed an empty expectation would "pass" any artifact at all.
  console.error(
    "check-wasm-slim: the export-facts table yielded no ungated exports",
  );
  process.exit(1);
}

// `ParsedDataset` is the only handle class the slim build hands out (the gated
// builds add `ExcelResult` and `MergeResult`), and its MEMBERS are listed for
// the reason the shared gate's header gives: `arrow`'s door into this build is
// `arrow_ipc`, a method on this class, which a top-level-only check cannot see.
const EXPECTED_CLASSES = {
  ParsedDataset: [
    "bytes",
    "content_hash_json",
    "group_codes",
    "keys_json",
    "meta",
    "nulled_cells",
    "rows_json",
    "text",
  ],
};

// A dated record, not the current artifact: measured 2026-08-16 (post-#342),
// before either raise below, by the shared gate's own `gzipSync(level: 9)` so
// the numbers were the ones it compared — node's zlib ran ~8 KB above the
// `gzip -9` binary on this artifact, which is exactly the sort of gap that makes
// a hand-copied figure wrong. Today's sizes are the ones the gate prints on
// every run. Each row is that feature alone on top of slim, as of that date:
//
//                 gzip KiB            raw KiB
//     slim         757.3              1868.9
//     certify      771.2  (+13.9)     1908.5  (+  39.7)
//     diff         775.1  (+17.9)     1922.8  (+  53.9)
//     censor       788.5  (+31.2)     1944.7  (+  75.8)
//     merge        793.5  (+36.2)     1962.8  (+  93.9)
//     arrow       1174.3 (+417.0)     3643.7  (+1774.9)
//     excel       1286.1 (+528.8)     3218.9  (+1350.0)
//     full        1771.1              5189.8
//
// Read the four cheap gates honestly: at +14 to +36 KiB gzipped, NO ceiling with
// honest headroom catches them, and these two ceilings do not pretend to. The
// SURFACE check catches a flipped gate exactly, by name, in either direction —
// that is its whole job, and it does not degrade as the gated code gets lighter.
// (Before #342 `diff`, `censor` and `merge` each crossed 850 KiB, but only
// because they dragged in the duplicate dictionary. That was the size check
// covering for the surface check by accident, and it is not a property to
// preserve.)
//
// What the ceilings are for is the failure the surface check CANNOT see: a heavy
// dependency landing on an UNGATED path, where the export list is unchanged and
// only the weight moved. When first set, both left ~12% headroom over slim for
// honest growth.
//
// Raised once, on purpose, in #1024 (an owner decision, not a leak): the fix
// engine's ABBR code rewrite reuses `merge`'s recode plan, which until then
// only the gated `merge` export reached — so slim now carries it, along with
// the Rule 16 near-miss suggestions. The raise is the smallest round step that
// clears the artifact that change produced.
//
// Raised again, the RAW ceiling only, in #1089 (also an owner decision): the
// per-rule findings cap is real engine code on the ungated validate path — the
// collector that keeps a rule's first N findings and counts the rest, the
// `truncated` map it builds, and the browser report that carries it. A `twiggy`
// diff of named builds against main confirmed that is where the growth sits, not a
// duplicated dependency. The raise is that growth plus a modest margin; gzip
// still clears its own ceiling and was left alone.
//
// Raised again, both axes, in 2026-10 (an owner decision, not a leak): each raise
// above was sized to clear one change, so the next ordinary change was always a
// few KiB from the line. This step buys breathing room
// instead. It is still well short of what any heavy dependency weighs.
//
// Raised again, both axes, in #1243 (an owner decision, not a leak): the
// concatenator hint on Rule 16 and the risky fix that declares the TRAN
// defaults are engine code on the ungated validate and fix paths. A `twiggy`
// diff of named builds against main put the growth in `compute_fixes_directed`
// and `AbbrLookup::default_split`, not in a dependency. The 2026-10 room had
// run out, so the step is the same size as that one: sized for headroom again,
// not just to clear this change.
const MAX_GZIP_BYTES = 950 * 1024;
const MAX_RAW_BYTES = 2380 * 1024;

checkWasmArtifact({
  label: "wasm-slim",
  pkg: pkgDirArg("check-wasm-slim.mjs <pkg-dir>"),
  functions: EXPECTED_FUNCTIONS,
  classes: EXPECTED_CLASSES,
  maxGzipBytes: MAX_GZIP_BYTES,
  maxRawBytes: MAX_RAW_BYTES,
  rebuild:
    "`wasm-pack build … -- --no-default-features` (cargo flags go AFTER the --;\n" +
    "  wasm-pack exits 0 when they land in the wrong place).",
});
