// `readTyped`: an AGS4 file as the generated typed-graph classes, rooted at its
// PROJ (#1443). The tree, its linkage and the drop report come from core's
// `typed_read`, which Python's `read_typed` and the Rust crate's `typed`
// feature build from too; this module only turns that tree into classes.
import { AgsGroup } from "./ags-group";
import { fromNativeError } from "./errors";
import { nativeReadTyped } from "./native";
import * as generated from "./typed-graph.generated";
import type { PROJ } from "./typed-graph.generated";

/** Options for {@link readTyped}: the source forms {@link read} takes, plus
 *  the two knobs a typed read has. */
export interface ReadTypedOptions {
  /** Read this in-memory AGS4 text instead of a file path. */
  text?: string;
  /** Source encoding label for a path or bytes (`"utf-8"` default,
   *  `"windows-1252"`, …). Text is already decoded and is untouched. */
  encoding?: string;
  /** Read a DATA row with more fields than its group has headings without
   *  the extra values, instead of refusing the file. Default `false`. */
  truncateExcessFields?: boolean;
}

/** What the typed view of one group leaves out. */
export interface GroupDrops {
  /** File headings the dictionary does not give the group, in file order.
   *  Their cells are not read. */
  headingsNotInDictionary: string[];
  /** Cells whose text does not read as their heading's type, so are `null`. */
  nulledCells: { line: number; heading: string; value: string }[];
  /** Rows identical to an earlier one, merged into it (`into` is its line). */
  mergedRows: { line: number; into: number }[];
  /** The lines of rows whose declared parent could not be found, which the
   *  class graph cannot reach. Never the rows of a group the dictionary
   *  gives no parent. */
  orphans: number[];
}

/** Per group code, what the typed view leaves out. A group that loses
 *  nothing is not listed. */
export type DropReport = Record<string, GroupDrops>;

/** The root of a typed read, what the typed view left out, and the other
 *  roots. */
export interface TypedRead {
  root: PROJ;
  report: DropReport;
  /** The roots beside PROJ: every group the dictionary gives no parent,
   *  other than PROJ and the groups that describe the file (TRAN, UNIT, TYPE,
   *  ABBR, DICT, FILE). Each code (`LBSG`, `PREM`, `STND`) maps to its rows,
   *  each with its children (an LBSG's `lbsts`), or to `[]` when the file
   *  holds none. */
  roots: Record<string, AgsGroup[]>;
}

interface NativeGroup {
  code: string;
  custom: boolean;
  parentGroup: number | null;
  headings: [string, string, string][];
  rows: unknown[][];
  parents: (number | null)[];
}

interface NativeTree {
  groups: NativeGroup[];
  rootGroup: number;
  roots: Record<string, number | null>;
  report: DropReport;
}

type GroupClass = new (init?: Record<string, unknown>) => AgsGroup;

// A custom group's class, by code and heading shape, so two reads of the same
// shape give instances of one class.
const customClasses = new Map<string, GroupClass>();

/** The class a custom group's rows are built as: an {@link AgsGroup} with a
 *  static `code` and one field per heading, as the file names it. */
function customClass(code: string, headings: string[]): GroupClass {
  const key = `${code}\u0000${headings.join("\u0000")}`;
  let cls = customClasses.get(key);
  if (cls === undefined) {
    cls = class extends AgsGroup {
      static readonly code = code;
      // The registry does not know the group, so `buildAgs4` reads its
      // headings here.
      static readonly headings: readonly string[] = headings;
      constructor(init: Record<string, unknown> = {}) {
        super();
        Object.assign(this, init);
      }
    };
    Object.defineProperty(cls, "name", { value: code });
    customClasses.set(key, cls);
  }
  return cls;
}

/**
 * Read AGS4 as the generated typed-graph classes, rooted at the file's PROJ:
 * `readTyped("site.ags").locas[0].samps`. Takes its source as {@link read}
 * does: a file path, raw bytes, or `opts.text`.
 *
 * Cells are cast by the **dictionary** type of their heading, not by the
 * file's TYPE row: a `SAMP_TOP` is a number whatever the file declares, and a
 * cell whose text does not read as that type is `null`. {@link read} follows
 * the TYPE row instead. A `DT` cell is a `Date`, its value read as UTC.
 *
 * Each group hangs off its parent under a `<child code lower>s` array, found
 * through the KEY headings the two share. Rows identical in every dictionary
 * heading are one instance (the first). A row whose parent cannot be found is
 * left out of the graph. A group the dictionary does not know comes back as an
 * {@link AgsGroup} with one field per heading, typed by the file's TYPE row,
 * under its LOCA. Python's `read_typed` builds the same tree.
 *
 * Pass `{ withReport: true }` for a {@link TypedRead} of the root, a
 * {@link DropReport} of what the typed view left out, and the roots beside
 * PROJ (LBSG, PREM, STND).
 *
 * @throws {FileNotFoundError} The path could not be opened.
 * @throws {NotAgs4Error} The input is not AGS4, or holds a byte `encoding`
 *   does not decode.
 * @throws {NoProjError} The file has no PROJ row, so no root.
 * @throws {Ags4Error} A HEADING row names a heading twice, or a DATA row has
 *   more fields than headings and `truncateExcessFields` is not set (exit
 *   code 6).
 */
export function readTyped(
  source?: string | Uint8Array,
  opts?: ReadTypedOptions & { withReport?: false },
): PROJ;
export function readTyped(
  source: string | Uint8Array | undefined,
  opts: ReadTypedOptions & { withReport: true },
): TypedRead;
export function readTyped(
  source?: string | Uint8Array,
  opts: ReadTypedOptions & { withReport?: boolean } = {},
): PROJ | TypedRead {
  const path = typeof source === "string" ? source : undefined;
  const data =
    typeof source === "string" || source == null ? undefined : source;
  let tree: NativeTree;
  try {
    tree = JSON.parse(
      nativeReadTyped(
        path,
        opts.text,
        data,
        opts.encoding,
        opts.truncateExcessFields,
      ),
    ) as NativeTree;
  } catch (e) {
    throw fromNativeError(e);
  }

  const classes = generated as unknown as Record<string, GroupClass>;
  const built: AgsGroup[][] = [];
  for (const group of tree.groups) {
    const names = group.headings.map(([name]) => name);
    const dates = group.headings.map(([, , ts]) => ts === "Date");
    const cls = group.custom
      ? customClass(group.code, names)
      : classes[group.code];
    if (cls === undefined) {
      throw new Error(`readTyped: no generated class for ${group.code}`);
    }
    const instances = group.rows.map((row) => {
      const init: Record<string, unknown> = {};
      names.forEach((name, i) => {
        const cell = row[i];
        init[name] =
          dates[i] && typeof cell === "string" ? new Date(`${cell}Z`) : cell;
      });
      return new cls(init);
    });
    built.push(instances);
    if (group.parentGroup === null) continue;
    // The native tree lists parents before children, so this is built.
    const parents = built[group.parentGroup] ?? [];
    const field = `${group.code.toLowerCase()}s`;
    instances.forEach((instance, i) => {
      const at = group.parents[i];
      if (at === null || at === undefined) return;
      const parent = parents[at] as unknown as Record<string, unknown>;
      const list = parent[field];
      if (Array.isArray(list)) list.push(instance);
      else parent[field] = [instance];
    });
  }
  // The native read refuses a file with no PROJ row, so the root is there.
  const root = built[tree.rootGroup]?.[0] as PROJ;
  if (!opts.withReport) return root;
  const roots: Record<string, AgsGroup[]> = {};
  for (const [code, at] of Object.entries(tree.roots)) {
    roots[code] = at === null ? [] : (built[at] ?? []);
  }
  return { root, report: tree.report, roots };
}
