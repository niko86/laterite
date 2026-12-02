import { defineConfig } from "@playwright/test";

const BASE = process.env.VITE_BASE ?? "/";
// Overridable so two checkouts (a worktree and the main clone) can run e2e on
// one machine without reusing each other's preview server — reuseExistingServer
// makes a same-port collision silently test the OTHER checkout's build.
const PORT = Number(process.env.PW_PORT ?? 4173);
// The landing page is a separate build with its own preview (one dependency
// set, two builds — web/landing/vite.config.ts), so it gets its own port.
const LANDING_PORT = Number(process.env.PW_LANDING_PORT ?? PORT + 1);
// One name for the landing lane's spec, shared by the `landing` project's
// testMatch and the desktop project's testIgnore — so a rename cannot
// desynchronize them into running the spec twice or not at all.
const LANDING_SPEC = /landing\.spec\.ts$/;
// The dark lane's spec, named the same way for the same reason — and NOT
// ending in "landing.spec.ts", or all three light lanes would run it too.
const LANDING_DARK_SPEC = /landing\.dark\.spec\.ts$/;

// The Tools-panes phone lane's spec (#1341), named once for the same reason.
const PHONE_SPEC = /phone-tools\.spec\.ts$/;

// End-to-end tests drive the REAL app (wasm validator in a Web Worker +
// DuckDB-wasm) in headless Chromium against a local `vite preview` of the
// production build — the same artefact that deploys. This replaces the
// fragile "verify only on the deployed site" loop: a synthetic AGS4 fixture
// exercises validate → fix → explore deterministically.
//
// Requires a prior `npm run build`: the webServer below runs `vite preview`,
// which serves an existing `dist/` at the deploy base but does NOT build it
// (CI's e2e workflow runs build:wasm + build first). The base comes from the
// same VITE_BASE knob vite.config.ts reads, so previewing a non-root build
// needs no second edit here.
export default defineConfig({
  testDir: "./e2e",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  workers: process.env.CI ? 1 : undefined,
  reporter: "list",
  timeout: 60_000,
  expect: { timeout: 30_000 },
  use: {
    baseURL: `http://localhost:${PORT}`,
    trace: "on-first-retry",
  },
  projects: [
    {
      name: "chromium",
      testIgnore: [LANDING_SPEC, LANDING_DARK_SPEC, PHONE_SPEC],
      use: { browserName: "chromium", viewport: { width: 1280, height: 800 } },
    },
    {
      // Responsive/layout checks at a phone viewport. Scoped to layout.spec so
      // the full suite isn't doubled — the other specs assume desktop width.
      // layout.spec is viewport-aware and also runs under `chromium`, so the
      // same assertions are checked at 1280 and 390.
      name: "mobile",
      testMatch: /layout\.spec\.ts$/,
      use: {
        browserName: "chromium",
        viewport: { width: 390, height: 844 },
        isMobile: true,
      },
    },
    {
      // Every Tools pane at a STRICT phone viewport (#1341) — no isMobile, for
      // the same reason as the landing lane below: its zoom hides overflow.
      name: "phone",
      testMatch: PHONE_SPEC,
      use: {
        browserName: "chromium",
        viewport: { width: 390, height: 844 },
      },
    },
    {
      // The landing page at a STRICT phone viewport — no isMobile: mobile
      // emulation absorbs a too-wide layout into zoom, which is exactly how
      // the #523 overflow shipped invisibly. Strict 390 makes it measurable.
      name: "landing",
      testMatch: LANDING_SPEC,
      use: {
        browserName: "chromium",
        baseURL: `http://localhost:${LANDING_PORT}`,
        viewport: { width: 390, height: 844 },
      },
    },
    {
      // The same strict 390 with a COARSE pointer (#525): hasTouch alone flips
      // `pointer: coarse` in Chromium, so the carousel lane is testable
      // without isMobile — whose zoom absorbs overflow, the #523 blind spot.
      name: "landing-touch",
      testMatch: LANDING_SPEC,
      use: {
        browserName: "chromium",
        baseURL: `http://localhost:${LANDING_PORT}`,
        viewport: { width: 390, height: 844 },
        hasTouch: true,
      },
    },
    {
      // The same spec at a desktop width: the rail's depth scale only renders
      // above the collapse breakpoint, so its geometry (#524) is only
      // assertable here. The spec is viewport-aware, like layout.spec.ts.
      name: "landing-wide",
      testMatch: LANDING_SPEC,
      use: {
        browserName: "chromium",
        baseURL: `http://localhost:${LANDING_PORT}`,
        viewport: { width: 1280, height: 800 },
      },
    },
    {
      // The landing in DARK (#547) — the one lane that renders the `.dark`
      // tree. `colorScheme` is the real user path: index.html's bootstrap
      // converts the system preference into the class when nothing is
      // stored, so this exercises the mechanism, not a test-only shortcut.
      // Strict 390 like the phone lane: the dark tree re-runs the same
      // viewport contract.
      name: "landing-dark",
      testMatch: LANDING_DARK_SPEC,
      use: {
        browserName: "chromium",
        baseURL: `http://localhost:${LANDING_PORT}`,
        viewport: { width: 390, height: 844 },
        colorScheme: "dark",
      },
    },
  ],
  webServer: [
    {
      command: `npm run preview -- --port ${PORT} --strictPort`,
      url: `http://localhost:${PORT}${BASE}`,
      reuseExistingServer: !process.env.CI,
      timeout: 120_000,
    },
    {
      // Serves an existing landing/dist — `npm run build:landing` first, same
      // contract as the app's preview above. Always at base "/": the apex has
      // no VITE_BASE knob (see web/landing/vite.config.ts).
      command: `npm run preview:landing -- --port ${LANDING_PORT} --strictPort`,
      url: `http://localhost:${LANDING_PORT}/`,
      reuseExistingServer: !process.env.CI,
      timeout: 120_000,
    },
  ],
});
