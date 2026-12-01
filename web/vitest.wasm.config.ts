import { defineConfig } from "vitest/config";

// The tokenizer-dependent tests — the agsline GROUP-block/alignment display
// helpers and the fix-preview geometry — call the wasm-backed
// `splitAgsFields`/`quoteAgsField` (laterite-dev#533). They run in THIS lane, which inits
// the tiny tokenizer wasm from disk in a setup file, rather than the fast
// pure-node `unit` lane (vitest.config.ts). CI runs this in the e2e job, after
// building the wasm; locally, `npm run build:wasm:all` first, then
// `npm run test:wasm`.
//
// The built-ENGINE suites (content-hash, repeated-heading, excess-fields,
// diff-numeric-key, browser-doors) run here as
// well as in the `unit` lane. There they self-skip, because that lane builds
// no wasm, and a suite that skips in every lane a PR runs has tested nothing.
// This lane is the one that has the engines, so `LATERITE_REQUIRE_BUILT_WASM`
// turns their skip into a failure here: an absent engine is a broken job.
//
// No coverage gate here: the tokenizer's own invariants are pinned
// authoritatively in Rust (laterite-ags4-parse's `display_spans.rs` proptest),
// and the fast `unit` lane keeps the lines floor for the pure modules.
export default defineConfig({
  test: {
    environment: "node",
    include: [
      "src/lib/agsline.test.ts",
      "src/lib/fixpreview.test.ts",
      "src/lib/content-hash.test.ts",
      "src/lib/repeated-heading.test.ts",
      "src/lib/excess-fields.test.ts",
      "src/lib/diff-numeric-key.test.ts",
      "src/lib/browser-doors.test.ts",
      "src/lib/month-first-dates.test.ts",
    ],
    env: { LATERITE_REQUIRE_BUILT_WASM: "1" },
    setupFiles: ["./vitest.wasm.setup.ts"],
  },
});
