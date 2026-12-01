import { test, expect, type Page } from "@playwright/test";
import { readFileSync } from "node:fs";
import { fixture, ready, tab } from "./helpers";

// Tools → Merge, end-to-end in a real browser: reconcile two AGS4 deliveries of
// one project through the wasm engine (the same laterite-ags4-merge leaf the CLI
// + laterite + laterite-node use), and assert the real merged output + the
// per-row revision audit — not just "the tab renders".

test("Tools → Merge reconciles two deliveries: revision audit + downloadable union", async ({
  page,
}) => {
  await ready(page);

  // Load the base delivery in Validate — it seeds the Merge tool's "Base (a)".
  await page
    .locator('input[type="file"]')
    .setInputFiles(fixture("merge_base.ags"));
  await tab(page, "Tools").click();
  await page.getByRole("button", { name: /^Merge$/ }).click();

  // Upload the incoming delivery into the second picker → the merge runs.
  await page
    .locator('label:has-text("Incoming") input[type="file"]')
    .setInputFiles(fixture("merge_incoming.ags"));

  // The incoming file revised BH1's LOCA_GL (10.00 → 11.50) — surfaced as a
  // typed row revision (a formatting-only change would NOT appear here).
  const audit = page.getByText(/Rows the incoming file revised/);
  await expect(audit).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText(/BH1/)).toBeVisible();
  await expect(page.getByText(/changed LOCA_GL/)).toBeVisible();

  // Download the merged file and assert the union + the winning value.
  const [dl] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: /Download merged/ }).click(),
  ]);
  expect(dl.suggestedFilename()).toMatch(/\.merged\.ags$/);
  const out = readFileSync(await dl.path(), "utf8");

  // Union of both deliveries: BH1 + BH2 (base only) + BH3 (incoming only).
  for (const bh of ['"BH1"', '"BH2"', '"BH3"']) expect(out).toContain(bh);
  // The incoming file wins the BH1 key conflict: GL is 11.50, not the base's 10.00.
  expect(out).toContain('"11.50"');
  expect(out).not.toContain('"10.00"');
});

// #1318: the tool validates the file it merged. Both cases below stamp the
// merge-TRAN, so the merge itself revises nothing and warns nothing: whether it
// is called clean then rests on the merged file's findings alone, which is the
// condition the tool used to skip.

async function mergeStamped(page: Page, incoming: string) {
  await ready(page);
  await page
    .locator('input[type="file"]')
    .setInputFiles(fixture("merge_stamped_base.ags"));
  await tab(page, "Tools").click();
  await page.getByRole("button", { name: /^Merge$/ }).click();
  await page.getByPlaceholder("issue").fill("3");
  await page.getByPlaceholder("yyyy-mm-dd").fill("2020-09-01");
  await page.getByPlaceholder("producer").fill("Producer");
  await page.getByPlaceholder("recipient").fill("Recipient");
  await page.getByPlaceholder("status").fill("Final");
  await page
    .locator('label:has-text("Incoming") input[type="file"]')
    .setInputFiles(fixture(incoming));
  await expect(page.getByText("0 row revisions · 0 warnings")).toBeVisible({
    timeout: 30_000,
  });
}

test("Tools → Merge validates the merged file: a carried finding is not called clean", async ({
  page,
}) => {
  // The incoming delivery's LOCA_GL "12.5" breaks its 2DP column (Rule 8);
  // merge writes it as written, so the merged file carries the finding.
  await mergeStamped(page, "merge_stamped_rule8.ags");

  await expect(
    page.getByText("The merged file has 1 error and 0 warnings."),
  ).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText(/Clean merge/)).toHaveCount(0);

  // Open in Validate loads the merged file there, and that tab counts the same.
  await page.getByRole("button", { name: "Open in Validate" }).click();
  await expect(tab(page, "Validate")).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText(/merge_stamped_base\.merged\.ags/)).toBeVisible();
  // The headline runs straight into the detail line in textContent, so the
  // count is anchored on what follows it rather than on a word boundary.
  const banner = page.getByRole("alert").filter({ hasText: /\b1 error(?!s)/ });
  await expect(banner).toBeVisible({ timeout: 30_000 });
  await expect(banner).not.toContainText("warning");
  await expect(
    page.getByText(/does not match its declared TYPE/).first(),
  ).toBeVisible();
});

test("Tools → Merge still calls a merge clean when the merged file has no findings", async ({
  page,
}) => {
  await mergeStamped(page, "merge_stamped_clean.ags");

  await expect(page.getByText("Clean merge")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByText(/no findings against AGS 4\.1/)).toBeVisible();
  await expect(page.getByText(/The merged file has \d/)).toHaveCount(0);
});
