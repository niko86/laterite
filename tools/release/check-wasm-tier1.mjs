#!/usr/bin/env node
///////////////////////////////////////////////////////////////////////////////
// check-wasm-tier1.mjs — hold the browser's TIER-1 engine to the size the
// four-tier design (#338, `ags-wiki/design/dec-engine-tiering.md`) depends on.
//
// WHAT TIER 1 IS
//   The engine minus `arrow` and `excel`: everything Validate, Fix, Export and
//   ALL of Tools need, and nothing else. Since #355 it is what the service worker
//   precaches — the artifact most visitors download, and the only one most
//   visitors ever download. Tier 2 (the full engine) is fetched on first Explore
//   or Excel open and compiled only then; tier 0 (the ~30 KB tokenizer, gated by
//   `web/scripts/check-wasm-tokenizer-size.mjs`) is what first render waits on.
//
//   This gate landed in #352, BEFORE anything imported the artifact — the figure
//   the tiering is designed around was held from the moment the artifact existed
//   rather than from whenever something came to depend on it. #355 is when
//   something did, and the ceilings did not move to accommodate it.
//
//   Its raw ceiling is now load-bearing twice over: `web/vite.config.ts`'s
//   `maximumFileSizeToCacheInBytes` sits at 3 MiB, ABOVE this gate's raw ceiling
//   and BELOW the full engine, so it can refuse a leaked tier 2. Raise this ceiling
//   past that cap and the engine stops being precached at all — a build warning,
//   not a failure, and offline validate goes with it.
//
//   The boundary is `arrow` + `excel` and nothing else because those two are
//   the only heavy gates: `certify`, `diff`, `merge` and `censor` cost +82 KiB
//   gzipped BETWEEN them, while `arrow` and `excel` account for 932 KiB of the
//   1,014 KiB gap to the full build. Buying Tools-offline and the Validate
//   tab's certificate button for 82 KiB is the whole trade.
//
// WHY IT NEEDS ITS OWN GATE
//   `check-wasm-slim.mjs` guards what NPM ships and no longer describes what
//   the app precaches — the two artifacts have different feature sets and
//   different ceilings. Without this gate nothing watches the artifact the
//   whole of #338 rests on, and it can only get heavier silently: no user-
//   visible symptom, no test failure, just a slower first visit.
//
// WHY THE RAW CEILING IS NOT DECORATION HERE
//   `wasm-artifact-gate.mjs` says what the raw axis is FOR in general. What
//   makes it load-bearing on THIS artifact: tier 1 is the precached one, so its
//   raw size is an install cost every first visit pays whether or not the
//   visitor validates anything — and it is then the compile the engine's first
//   answer waits behind. Both halves of that are raw, not gzip.
//
// FALSIFIED BEFORE TRUSTED (#352)
//   A gate nobody has seen go red is a claim, not a check, so each instrument
//   was shown to fire on its own before this was believed. The regression used
//   throughout is `arrow` switched back on — the likeliest way this artifact
//   ever regresses, since it is one word in a feature list.
//
//     surface, extra    that build fails naming `build_ags4_ipc` AND
//                       `ParsedDataset.arrow_ipc` — the member catch is the
//                       one a top-level check would have missed
//     surface, missing  the slim artifact fails here naming `certify`, `diff`,
//                       `merge`, `censor` and `MergeResult`
//     gzip ceiling      with the surface widened to ADMIT arrow's two names, so
//                       only the weight is left to judge: 1246.9 KiB, over 940
//     raw ceiling       same artifact with the gzip ceiling lifted out of the
//                       way — 3849.7 KiB over 2350, reported as the redundant-
//                       data shape. Without this run the raw axis would be an
//                       untested claim, since gzip is checked first and would
//                       always have fired before it on this input.
//
// USAGE
//   node tools/release/check-wasm-tier1.mjs <pkg-dir>
//   Exit 0 = the artifact is the tier-1 one; 1 = it is not, and why.
//   `npm run build:wasm && npm run check:wasm-tier1` from `web/` does both — and
//   since #355 the first of those is what the app itself runs on.
///////////////////////////////////////////////////////////////////////////////

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { checkWasmArtifact, pkgDirArg } from "./wasm-artifact-gate.mjs";

// dec-engine-tiering's boundary, encoded ONCE: tier 1 is the engine minus
// `arrow` and `excel`, so its surface is every export-facts row (modality.json
// `wasm_exports`, #926) whose features fit inside this set. What is absent is
// what defines the tier — `build_ags4_ipc` (arrow), `ags4_to_xlsx` /
// `xlsx_to_ags4` (excel) — and it is absent by cost, not by taste. Growing
// this SET means deciding that every first-time visitor should download that
// feature; the per-export decision lives on the table row.
const TIER_FEATURES = new Set(["censor", "certify", "diff", "merge"]);
const FACTS = JSON.parse(
  readFileSync(
    fileURLToPath(new URL("../../modality.json", import.meta.url)),
    "utf-8",
  ),
).wasm_exports.exports;
const EXPECTED_FUNCTIONS = FACTS.filter((row) =>
  row.features_required.every((f) => TIER_FEATURES.has(f)),
).map((row) => row.name);
// The subset relation the two hand lists never expressed: tier 1 must be a
// strict superset of slim (an ungated row satisfies `every` vacuously), and a
// derivation that yields nothing gated would mean the tier set no longer
// matches the table's feature vocabulary.
if (!EXPECTED_FUNCTIONS.some((n) => n === "certify")) {
  console.error(
    "check-wasm-tier1: the export-facts table yielded no tier-gated exports — " +
      "TIER_FEATURES no longer matches the table's features_required vocabulary",
  );
  process.exit(1);
}

// Two handle classes: `ParsedDataset` (ungated) and `MergeResult` (from
// `merge`). `excel`'s `ExcelResult` is the third, and its absence is half of
// what makes this tier 1.
//
// The members matter as much as the class names. `arrow`'s only door into
// `ParsedDataset` is `arrow_ipc`, a METHOD — turn that feature on and the class
// list is unchanged, so a top-level-only check would pass while the artifact
// carried the entire Arrow stack.
const EXPECTED_CLASSES = {
  MergeResult: ["bytes", "revisions_json", "warnings_json"],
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

// Measured 2026-08-16 by the shared gate's own `gzipSync(level: 9)`, on the
// artifact `npm run build:wasm` produces — which since #355 is the artifact the
// app precaches, not a build made only to be weighed:
//
//                          gzip KiB     raw KiB
//     slim (npm)             757.3      1868.9
//     TIER 1                 839.2      2093.9
//     tier 1 + arrow        1246.9      3849.7
//     tier 2 / full         1771.1      5189.8
//
// ~12% headroom on both axes over the measured figures — the same margin the
// slim gate leaves, and enough for ordinary growth in the validator's own rules
// without admitting a dependency. A breach means a heavy dependency reached an
// UNGATED path, because a flipped feature is the surface check's job and it
// runs first.
//
// Raised once, on purpose, in #1024 (an owner decision, not a leak): the Rule 16
// near-miss suggestions and the fix-side ABBR code rewrite are validator code
// every surface ships, so they sit on the ungated path by design. The raise is
// the smallest round step that clears the artifact that change produced; the
// ceilings stay below the precache cap above.
//
// Raised again, both axes, in 2026-10 (an owner decision, not a leak): after
// #1024 the round step left so little headroom that ordinary engine changes kept
// tripping it, and #1132's few-KiB sort was enough. The new step leaves a
// margin for ordinary growth that is still a fraction of what `arrow` or `excel`
// adds, and the raw ceiling stays well below the precache cap.
//
// Raised a third time, both axes, in 2026-11 (an owner decision, not a leak): a
// release's worth of validator, fix and merge work, all on the ungated path by
// design, had used the 2026-10 margin. This step is larger on purpose, so the
// gate stops being met by ordinary work. Two things it still has to do set its
// limits: the gzip ceiling stays under what the table above shows a leaked
// `arrow` weighed at its lightest, and the raw ceiling stays under the precache
// cap in `web/vite.config.ts`, by a margin now small enough that the next raise
// has to move that cap too.
const MAX_GZIP_BYTES = 1200 * 1024; // tier 1 839.2 (2026-08-16)
const MAX_RAW_BYTES = 3000 * 1024; // tier 1 2093.9 (2026-08-16)

checkWasmArtifact({
  label: "wasm-tier1",
  pkg: pkgDirArg("check-wasm-tier1.mjs <pkg-dir>"),
  functions: EXPECTED_FUNCTIONS,
  classes: EXPECTED_CLASSES,
  maxGzipBytes: MAX_GZIP_BYTES,
  maxRawBytes: MAX_RAW_BYTES,
  rebuild:
    "`npm run build:wasm` from `web/`, which is the one place the\n" +
    "  tier-1 feature list is written down (cargo flags go AFTER the `--`;\n" +
    "  wasm-pack exits 0 when they land in the wrong place).",
});
