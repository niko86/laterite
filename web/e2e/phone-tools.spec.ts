import { test } from "@playwright/test";
import { ready, tab } from "./helpers";
import { expectViewportWide } from "./viewport";

// Every Tools pane at a STRICT phone viewport (the `phone` project: 390, no
// isMobile, whose zoom would absorb the overflow — the #523 blind spot). A
// pane with a non-wrapping row of fixed-width inputs outgrows the page before
// anything is run (#1341), so each is opened empty and measured. The labels
// mirror TOOLS in ToolsPane.tsx; a new tool belongs in this list.
const TOOLS = [
  "Dictionary",
  "Rules",
  "Template",
  "Anonymiser",
  "Formatter",
  "Coordinates",
  "Excel",
  "Transport",
  "Revision diff",
  "Merge",
];

for (const name of TOOLS) {
  test(`Tools → ${name} fits a phone viewport`, async ({ page }) => {
    await ready(page);
    await tab(page, "Tools").click();
    await page.getByRole("button", { name, exact: true }).click();
    await expectViewportWide(page);
  });
}
