// The count itself is pinned against the engine in the wasm crate's own tests
// (`meta_counts_the_rows_a_truncating_read_cut_down`); this holds the line
// Explore shows for it.
import { describe, expect, it } from "vitest";
import { truncatedRowsNotice } from "./exploreNotices";

describe("truncatedRowsNotice", () => {
  it("tells the reader a group lost values, in plain words", () => {
    const one = truncatedRowsNotice({ code: "LOCA", excessRowsTruncated: 1 });
    expect(one).toBe(
      "LOCA: 1 row had more values than the group has headings. The extra values are not shown here. The Validate tab reports it.",
    );
    const three = truncatedRowsNotice({
      code: "SAMP",
      excessRowsTruncated: 3,
    });
    expect(three).toBe(
      "SAMP: 3 rows had more values than the group has headings. The extra values are not shown here. The Validate tab reports them.",
    );
    // No API name and no em dash reach the reader.
    for (const line of [one, three])
      expect(line).not.toMatch(/truncat|excessRows|—/i);
  });

  it("says nothing for a group that lost nothing", () => {
    expect(
      truncatedRowsNotice({ code: "PROJ", excessRowsTruncated: 0 }),
    ).toBeUndefined();
  });
});
