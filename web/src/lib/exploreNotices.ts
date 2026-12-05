// Explore reads a file with the engine's truncation on, so a DATA row wider
// than its headings loads without its extra values instead of costing the
// tab the whole group. That must not be silent (#1416): the grid shows the
// row as if it were whole. The engine counts the rows it cut per group, and
// this turns the count into the line Explore shows above the tables.
import type { GroupMeta } from "./duckTypes";

/** Explore's line for a group whose rows lost values to truncation, or
 *  undefined when none did. */
export function truncatedRowsNotice(
  meta: Pick<GroupMeta, "code" | "excessRowsTruncated">,
): string | undefined {
  const n = meta.excessRowsTruncated;
  if (!(n > 0)) return undefined;
  const rows = n === 1 ? "1 row" : `${n} rows`;
  const them = n === 1 ? "it" : "them";
  return `${meta.code}: ${rows} had more values than the group has headings. The extra values are not shown here. The Validate tab reports ${them}.`;
}
