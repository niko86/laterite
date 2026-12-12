#!/usr/bin/env node
// `lat` — the Node CLI for laterite (npm package `laterite`). The third launcher
// of the one AGS4 tool, alongside the Rust binary and `uvx --from laterite lat`:
// the same verbs — validate / read / fix / diff / certify / rules / transport /
// excel — over the public API. Scriptable outputs (`--json` / `--ndjson`,
// `read --json` / `--csv`, `rules --json`) are byte-identical to the Rust binary;
// the human views are each surface's own presentation. A bare `lat <file>` is
// shorthand for `lat validate <file>`.
import {
  accessSync,
  constants,
  existsSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, extname, join } from "node:path";

import type { MergeOptions, Report, TranStamp, ValidateOptions } from "./index";
import {
  diff,
  fromExcel,
  merge,
  read,
  toExcel,
  transport,
  validate,
} from "./index";
import { loadCert } from "./cert";
import {
  Ags4Error,
  MergeConflictError,
  NotAgs4Error,
  StaleCertError,
  UnsupportedEditionError,
  fromNativeError,
} from "./errors";
import { FixResult } from "./fix-result";
import {
  ags4BytesToXlsx,
  cliEncodingRefusal,
  cliRefusal,
  cliValueNames,
  editions as nativeEditions,
  engineFingerprint,
  fallbackEdition,
  fixFile,
  listRules as rulesMetaJson,
  readGroupsRaw,
  renderReadCsv,
  renderReadJson,
  resolveEncodingLabel,
  registryDictionaryJson,
  Sidecar,
  typeClashModes,
  missingTranModes,
  dictRowsModes,
  rowOrderModes,
  codeCaseModes,
  dateMismatchModes,
  writeModes,
  transportLevelRange,
  transportLogNRange,
} from "./native";
import type { SkippedRewrite } from "./native";

// The verb table IS the dispatch table. It used to be a hand-written Set sitting
// beside a `switch` that did the real work — two lists that could disagree, and a
// census reading either one could lie about the other. Now there is one: `census()`
// dumps these keys, and `main` dispatches through them, so the npx launcher cannot
// advertise a verb it does not run, or run one it does not advertise.
//
// `merge` is the verb this table LOST: it shipped in the native binary (laterite-dev#494) and
// never arrived here, and no gate noticed — see tools/gen_census.py, which now
// diffs these keys against clap's and fails if one launcher is missing a door.
//
// Each verb now also declares the FLAGS it accepts, and that declaration is
// load-bearing three ways: it drives the value-vs-boolean parse, it is what rejects
// a flag the verb does not know, and it is what the census reports. One table.
//
// It used to be none. This launcher had a single GLOBAL set of valued flags and no
// per-verb notion of "accepted" at all — so it silently swallowed any flag on any
// verb, where clap rejects them per verb. That is not a tidiness problem, it is how
// two real bugs hid in plain sight:
//
//   * `--encoding` was accepted by every verb and honoured by none, so a legacy
//     cp1252 file was decoded as UTF-8 and the findings blamed the file.
//   * `--dict <custom.ags>` was accepted and IGNORED, so a user's project dictionary
//     was quietly dropped, the file was checked against the bundled one, and the tool
//     said "clean". `--dict` is now a real custom-dictionary overlay (laterite-dev#568), honoured
//     on every surface — an `.ags`/JSON dictionary layered over a base edition, with
//     `--dict-replace` for a full replacement.
interface Spec {
  run: (p: Parsed, json: boolean, ndjson: boolean) => number;
  /** Verb-specific long flags, without the `--`. Globals are added separately. */
  flags?: readonly string[];
  /** Which of `flags` consume the next token as their value. */
  valued?: readonly string[];
  /** The positional arguments this verb reads off `p.positionals`, in order and by
   *  the authority's names. Declared so the census can compare ARITY: a launcher
   *  that reads one path where clap requires two takes a command line the other two
   *  reject, and no amount of flag-name agreement would show it. */
  positionals?: readonly string[];
  /** The pairs of `flags` clap refuses together on this verb: its
   *  `conflicts_with` and its two-flag `ArgGroup`s in `cli.rs`. */
  conflicts?: readonly (readonly [string, string])[];
  /** The verb's operands as clap writes them in a usage line, where that is not
   *  just `positionals` in capitals: a flag the verb requires, an optional
   *  operand in square brackets, an operand that repeats. */
  operands?: readonly string[];
}

/** A flag's closed value set, where it has one. Keyed by flag long-name (without
 *  `--`), and sourced from the engine — never hand-listed. The census emits these
 *  as each arg's `values` so tools/gen_census.py can diff the modes a launcher
 *  accepts against the other two: the table that catches a surface offering a
 *  *different* set of modes, not just a different flag.
 *
 *  Computed lazily (a function, not a const) so the native addon is not called at
 *  module load — same reason `census()` calls `nativeEditions()` inline rather
 *  than baking it into a top-level table. `--dict-version` is deliberately absent:
 *  its set is the editions table, compared there, and represented differently by
 *  each parser framework (a per-arg copy would be double-reported false drift). */
function flagValueSets(): Record<string, readonly string[]> {
  return {
    "on-type-clash": typeClashModes(),
    "on-missing-tran": missingTranModes(),
    "dict-rows": dictRowsModes(),
    "row-order": rowOrderModes(),
    "on-code-case": codeCaseModes(),
    "on-date-mismatch": dateMismatchModes(),
    mode: writeModes(),
    only: fixableRules(),
    exclude: fixableRules(),
  };
}

/** The rule labels `fix --only` / `--exclude` take: the catalogue's fixable
 *  rules, which the engine gates against its own `FIXABLE_RULE_LABELS`, in its
 *  order. */
function fixableRules(): string[] {
  const { rules } = JSON.parse(rulesMetaJson()) as {
    rules: Array<{ rule: string; fixable?: boolean }>;
  };
  return rules.filter((r) => r.fixable).map((r) => r.rule);
}

/** The flags whose value is a comma-separated list, each item read and refused
 *  on its own, as clap reads a delimited value. One flag holding a list rather
 *  than a flag given once per item, because every `lat` flag is single-use
 *  (#1296). */
const LIST_FLAGS = new Set(["exclude", "groups", "only"]);

/** Accepted on every verb (a boolean). Mirrors clap's one remaining global arg —
 *  `--json`/`--ndjson` moved onto the report-producing verbs in laterite-dev#545, so a verb that
 *  can't render JSON rejects the flag (via `rejectUnknownFlags`) instead of ignoring it. */
const GLOBAL_FLAGS = ["quiet"] as const;

/** Shared by the verbs that resolve a dictionary edition + decode bytes. `dict-replace`
 *  is a boolean (no value), so it rides in `flags` but never in the `valued` lists. */
const DICT_FLAGS = [
  "dict",
  "dict-replace",
  "dict-version",
  "encoding",
] as const;

const SPECS: Record<string, Spec> = {
  validate: {
    run: (p, json, ndjson) => runValidate(p, json, ndjson),
    flags: [
      ...DICT_FLAGS,
      "check-files",
      "index",
      "json",
      "json-out",
      "max-findings-per-rule",
      "ndjson",
      "no-warnings",
      "out",
      "show-fyi",
      "warnings-as-errors",
    ],
    valued: [
      "dict",
      "dict-version",
      "encoding",
      "index",
      "json-out",
      "max-findings-per-rule",
      "out",
    ],
    positionals: ["<file>"],
    // The two severity dials contradict each other: one hides the warning
    // tier, the other makes it fatal (#321).
    conflicts: [
      ["json", "ndjson"],
      ["no-warnings", "warnings-as-errors"],
    ],
  },
  read: {
    run: (p, json) => runRead(p, json),
    flags: [
      "csv",
      "json",
      "out",
      "encoding",
      "recover-duplicate-headings",
      "truncate-excess-fields",
    ],
    valued: ["encoding", "out"],
    positionals: ["<file>", "<group>"],
    conflicts: [["json", "csv"]],
    operands: ["<FILE>", "[GROUP]"],
  },
  fix: {
    run: (p, json) => runFix(p, json),
    flags: [
      ...DICT_FLAGS,
      "exclude",
      "fix-out",
      "in-place",
      "json",
      "on-code-case",
      "on-date-mismatch",
      "only",
      "recode",
      "risky",
    ],
    valued: [
      "dict",
      "dict-version",
      "encoding",
      "exclude",
      "fix-out",
      "on-code-case",
      "on-date-mismatch",
      "only",
      "recode",
    ],
    positionals: ["<file>"],
    conflicts: [["in-place", "fix-out"]],
  },
  diff: {
    run: (p, json) => runDiff(p, json),
    flags: [
      ...DICT_FLAGS,
      "json",
      "max-rows-per-group",
      "truncate-excess-fields",
    ],
    valued: ["dict", "dict-version", "encoding", "max-rows-per-group"],
    positionals: ["<file>", "<other>"],
  },
  merge: {
    run: (p, json) => runMerge(p, json),
    flags: [
      ...DICT_FLAGS,
      "dict-rows",
      "json",
      "mode",
      "on-code-case",
      "on-missing-tran",
      "on-type-clash",
      "out",
      "recode",
      "row-order",
      "tran-date",
      "tran-description",
      "tran-issue",
      "tran-producer",
      "tran-recipient",
      "tran-remarks",
      "tran-status",
      "truncate-excess-fields",
    ],
    valued: [
      "dict",
      "dict-rows",
      "dict-version",
      "encoding",
      "mode",
      "on-code-case",
      "on-missing-tran",
      "on-type-clash",
      "out",
      "recode",
      "row-order",
      "tran-date",
      "tran-description",
      "tran-issue",
      "tran-producer",
      "tran-recipient",
      "tran-remarks",
      "tran-status",
    ],
    positionals: ["<files>"],
    operands: ["--out <PATH>", "<FILES>", "<FILES>..."],
  },
  certify: {
    run: (p) => runCertify(p),
    // `--check-files` was here (and on the binary, and on uvx). It recorded, in the
    // certificate, that Rule 20's on-disk half had run — and a later `validate
    // --check-files --index` read that record and skipped the check. Delete the FILE/
    // tree in between and the file still reported clean. A certificate is a statement
    // about bytes; the directory beside them is not one.
    flags: [...DICT_FLAGS, "out"],
    valued: ["dict", "dict-version", "encoding", "out"],
    positionals: ["<file>"],
  },
  rules: { run: (_p, json) => runRules(json), flags: ["json"] },
  pack: {
    run: (p) => runTransport("pack", p),
    flags: ["level"],
    valued: ["level"],
    positionals: ["<input>", "<output>"],
  },
  unpack: {
    run: (p) => runTransport("unpack", p),
    positionals: ["<input>", "<output>"],
  },
  lock: {
    run: (p) => runTransport("lock", p),
    flags: ["level", "log-n", "password-file"],
    valued: ["level", "log-n", "password-file"],
    positionals: ["<input>", "<output>"],
  },
  unlock: {
    run: (p) => runTransport("unlock", p),
    flags: ["password-file"],
    valued: ["password-file"],
    positionals: ["<input>", "<output>"],
  },
  excel: {
    run: (p) => runExcel(p),
    flags: [
      "encoding",
      "export",
      "groups",
      "import",
      "no-format-numeric",
      "recover-duplicate-headings",
      "truncate-excess-fields",
    ],
    valued: ["encoding", "groups"],
    positionals: ["<input>", "<output>"],
    conflicts: [["export", "import"]],
  },
};
const SUBCOMMANDS = new Set(Object.keys(SPECS));

let valueNames: Record<string, string> | undefined;

/** The name a value flag's value is shown with (`--out` -> `PATH`). The table
 *  is `hostopts`' (#1442), which the binary's clap reads too, so this launcher
 *  keeps no copy. Asked of the addon on first use, not at module load. */
function valueName(name: string): string {
  valueNames ??= cliValueNames();
  const found = valueNames[`--${name}`];
  if (found === undefined)
    throw new Error(`--${name} takes a value and has no name in hostopts`);
  return found;
}

/** A flag as clap names it in an error: `--level <LEVEL>`, or `--json` for one
 *  that takes no value. */
const shown = (name: string): string =>
  ANY_VALUED.has(name) ? `--${name} <${valueName(name)}>` : `--${name}`;

/** A refusal `lat` words itself, in the binary's words: the one copy is
 *  `hostopts`' `Refusal` (#1442), asked for by its id and the parts that
 *  change. */
const refusal = (id: string, ...parts: string[]): string =>
  cliRefusal(id, parts);

/** Every valued flag across every verb.
 *
 * Needed for ONE job: the pre-scan that finds which verb we are running. Until we
 * know the verb we cannot know its value-taking flags, so `--dict-version 4.2` would
 * otherwise leave `4.2` looking like a positional (and be mistaken for the verb).
 * The real parse then uses the verb's OWN set, and anything it does not declare is
 * rejected — so this union never widens what a verb accepts. */
const ANY_VALUED = new Set<string>(
  Object.values(SPECS).flatMap((s) => s.valued ?? []),
);

/** Encoding labels the surface census resolves on every launcher. Mirrors
 *  `ENCODING_PROBES` in `commands/census.rs`; a test pins the lists equal, so the
 *  launchers cannot end up answering different questions and calling it agreement. */
const ENCODING_PROBES = [
  "utf-8",
  "utf8",
  "cp1252",
  "windows-1252",
  "latin1",
  "latin-1",
  "iso-8859-1",
  "iso-8859-15",
  "latin9",
  "latin-9",
  "l9",
  "shift_jis",
  "cp1252x",
] as const;

/** This launcher's tables, as the shape `lat census` emits — the verb table
 *  reflected from HANDLERS (the dispatch itself), never a second list. Diffed
 *  against the native binary by tools/gen_census.py. */
export function census(): unknown {
  return {
    // See CENSUS_VERSION in the Rust census — bumped when a TABLE is added, so a
    // launcher built before a table existed fails loudly rather than reporting it
    // empty (which would read as "no drift").
    census_version: 8,
    surface: "cli-npx",
    authority: false,
    // The ENGINE this launcher carries, asked of the addon rather than restated
    // here — so it reports what it is actually running, not what this file was
    // written believing. Not a table and not in the census snapshot; see the note
    // at the same key in the Rust census for why.
    engine: engineFingerprint(),
    // Reflected from SPECS — the same declaration that parses argv and rejects an
    // unknown flag. Before, this reported `args: []` for every verb, because there
    // WAS no per-verb flag table: the census could only say "this launcher has no
    // opinion", which is exactly how a swallowed flag stays invisible.
    verbs: [...SUBCOMMANDS].sort().map((verb) => {
      const valueSets = flagValueSets();
      return {
        verb,
        args: [
          ...[...(SPECS[verb]?.flags ?? [])].sort().map((f) => ({
            name: `--${f}`,
            takes_value: (SPECS[verb]?.valued ?? []).includes(f),
            // The closed value set this flag accepts, where it has one. Empty
            // otherwise — matching the other launchers, which report `[]` for a
            // free-form or boolean flag. This is what laterite-dev#555 part 3b added: before,
            // the census had no per-arg value column, so a launcher accepting a
            // DIFFERENT set of `--on-type-clash` modes was invisible to the diff.
            values: [...(valueSets[f] ?? [])].sort(),
            // The name the flag's value is shown with, from the shared table
            // (#1442); none for a switch.
            value_name: (SPECS[verb]?.valued ?? []).includes(f)
              ? valueName(f)
              : null,
          })),
          // Positionals report as `<name>`, as clap does — so the census compares the
          // ARITY of each verb, not just its flags.
          ...(SPECS[verb]?.positionals ?? []).map((n) => ({
            name: n,
            takes_value: true,
            values: [] as string[],
            value_name: null,
          })),
        ].sort((a, b) => a.name.localeCompare(b.name)),
      };
    }),
    global_args: [...GLOBAL_FLAGS].sort().map((f) => ({
      name: `--${f}`,
      takes_value: false,
      values: [] as string[],
      value_name: null,
    })),
    documented_verbs: [...SUBCOMMANDS].sort(),
    // This launcher keeps NO edition table: `--dict-version` goes straight to the
    // engine, which validates it against the generated `DictVersion::ALL`. That is
    // the ideal state — nothing to drift — so the census reports the engine's list,
    // which is what this launcher actually accepts.
    editions: nativeEditions(),
    fallback_edition: fallbackEdition(),
    // What THIS surface makes of each label — via napi's `resolveEncodingLabel`,
    // which goes through the Rust crate's OWN wrapper, not the parse leaf. That is
    // the point: the leaf was always right, and the bug lived in the wrapper, which
    // turned every unknown label into a silent UTF-8 decode. `cp1252x` MUST be null.
    encodings: Object.fromEntries(
      ENCODING_PROBES.map((l) => [l, resolveEncodingLabel(l) ?? null]),
    ),
    // The verbs that read stdin as `-`: the set `rejectStdin` refuses `-` by
    // on every other verb (#1310).
    stdin_verbs: [...STDIN_VERBS],
  };
}

interface Parsed {
  positionals: string[];
  /** Where in argv each of `positionals` was written, in step with it. */
  ats: number[];
  /** Each short flag (`-x`) as written and where: `lat` declares none, so
   *  every one is refused, never read as an operand. */
  shorts: { word: string; at: number }[];
  flags: Record<string, string | boolean>;
  /** Every flag as written, in order and with its repeats: `flags` keeps only
   *  the last of a flag given twice, and neither that nor the order the usage
   *  line under a refused pair lists them in can be read back off it. */
  given: string[];
  /** How many of `given` were written before the first operand. */
  lead: number;
  /** How each of `given` was written, in step with it: where in argv, the
   *  value after its `=`, and whether it took the next word as its value. */
  forms: { at: number; joined?: string; spaced: boolean }[];
  /** How many operands each run between two flags holds, in order: clap
   *  takes `merge`'s files run by run, each two or more. */
  runs: number[];
}

function parseArgs(argv: string[], valued: Set<string>): Parsed {
  const positionals: string[] = [];
  const ats: number[] = [];
  const shorts: Parsed["shorts"] = [];
  const flags: Record<string, string | boolean> = {};
  const given: string[] = [];
  const forms: Parsed["forms"] = [];
  const runs: number[] = [];
  let after = true;
  let lead = 0;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === undefined) continue;
    if (a === "--") {
      positionals.push(...argv.slice(i + 1));
      for (let j = i + 1; j < argv.length; j++) ats.push(j);
      runs.push(argv.length - i - 1);
      break;
    }
    if (a.startsWith("--")) {
      after = true;
      const eq = a.indexOf("=");
      if (eq >= 0) {
        flags[a.slice(2, eq)] = a.slice(eq + 1);
        given.push(a.slice(2, eq));
        forms.push({ at: i, joined: a.slice(eq + 1), spaced: false });
        continue;
      }
      const key = a.slice(2);
      const next = argv[i + 1];
      given.push(key);
      const spaced =
        valued.has(key) && next !== undefined && !next.startsWith("--");
      forms.push({ at: i, spaced });
      if (spaced) {
        flags[key] = next;
        i++;
      } else {
        flags[key] = true;
      }
    } else if (a.startsWith("-") && a !== STDIN) {
      shorts.push({ word: a, at: i });
      after = true;
    } else {
      if (positionals.length === 0) lead = given.length;
      positionals.push(a);
      ats.push(i);
      if (after) runs.push(1);
      else runs.push((runs.pop() ?? 0) + 1);
      after = false;
    }
  }
  return { positionals, ats, shorts, flags, given, lead, forms, runs };
}

/** Which verb is this argv running, and was it written? Decided BEFORE the
 *  real parse, because the verb is what tells us its value-taking flags. An
 *  unrecognised first token means `lat <file>` ≡ `lat validate <file>`.
 *
 *  Every leading flag is stepped over as one without a value, as the binary's
 *  argv pre-scan does. Stepping over a valued flag's value instead read `lat
 *  --out x validate f` as the verb `validate` behind a refused `--out`, where
 *  the binary reads `x` as the first operand, so validate with `--out x`, and
 *  refuses `f` as one operand too many (#1417). */
function pickVerb(argv: string[]): { verb: string; explicit: boolean } {
  for (const a of argv) {
    if (a === "--") break;
    if (a.startsWith("-") && a !== STDIN) continue;
    if (SUBCOMMANDS.has(a) || a === "census")
      return { verb: a, explicit: true };
    return { verb: "validate", explicit: false };
  }
  return { verb: "validate", explicit: false };
}

/** Refuse a flag ahead of a written verb unless it is a global one, in clap's
 *  words: `lat --json validate f` ran here as `validate --json` (#1418). */
function rejectLeadingFlags(
  ahead: string[],
  forms: Parsed["forms"],
  verb: string,
  spec: Spec,
): void {
  const globals = new Set<string>(GLOBAL_FLAGS);
  let quiet = false;
  for (const [i, key] of ahead.entries()) {
    const joined = forms[i]?.joined;
    if (globals.has(key) && joined !== undefined) rootValue(joined);
    if (globals.has(key)) {
      quiet = true;
      continue;
    }
    usageError(
      `unexpected argument '--${key}' found`,
      quiet ? "lat --quiet <COMMAND>" : "lat [OPTIONS] <COMMAND>",
      spec.flags?.includes(key) ? `'${verb} --${key}' exists` : undefined,
    );
  }
}

/** Refuse `--quiet=1` ahead of any verb, in clap's words. */
function rootValue(joined: string): never {
  usageError(
    `unexpected value '${joined}' for '--quiet' found; no more were expected`,
    "lat --quiet <COMMAND>",
  );
}

/** A command line of flags alone, read as clap's root command reads it.
 *
 *  The binary splices in `validate` only before an operand, so with none
 *  these are the root's flags: `--quiet` once, and nothing else. `pickVerb`
 *  chose `validate` for them, which the binary never does. */
function rejectRootFlags(argv: string[]): void {
  let quiet = false;
  for (const a of argv) {
    if (a === "--quiet") {
      if (quiet)
        usageError(
          "the argument '--quiet' cannot be used multiple times",
          "lat [OPTIONS] <COMMAND>",
        );
      quiet = true;
      continue;
    }
    if (a.startsWith("--quiet=")) rootValue(a.slice("--quiet=".length));
    usageError(
      `unexpected argument '${a.split("=")[0]}' found`,
      quiet && a.startsWith("--")
        ? "lat --quiet <COMMAND>"
        : "lat [OPTIONS] <COMMAND>",
    );
  }
  // Each verb clap lists, in its order: `census` is the hidden door `main`
  // answers before SPECS, and `help` is clap's own.
  const names = [...SUBCOMMANDS];
  names.splice(names.indexOf("rules") + 1, 0, "census");
  usageError(
    "'lat' requires a subcommand but one was not provided",
    "lat [OPTIONS] <COMMAND>",
    undefined,
    [`[subcommands: ${[...names, "help"].join(", ")}]`],
  );
}

/** The flags a verb requires, which its `operands` lead with. */
const requiredFlags = (spec: Spec): string[] =>
  (spec.operands ?? [])
    .filter((o) => o.startsWith("--"))
    .map((o) => o.slice(2).split(" ", 1)[0] ?? o);

/** A verb's operands as clap lists them: one each, and `merge`'s files, which
 *  clap declares as two or more, as one. */
function operandNames(spec: Spec): string[] {
  const ops = operands(spec).filter((o) => !o.startsWith("--"));
  return ops.some((o) => o.endsWith("...")) ? [ops.join(" ")] : ops;
}

/** The usage line clap prints under a missing operand or a value given to a
 *  flag that takes none: the flags the verb requires, then the flags `used`
 *  in the order written, each once, then the operands. */
function readUsage(verb: string, spec: Spec, used: string[]): string {
  const flags = [...new Set([...requiredFlags(spec), ...used])];
  return ["lat", verb, ...flags.map(shown), ...operandNames(spec)].join(" ");
}

/** Refuse a value given to a flag that takes none, as clap does: `read f
 *  --json=1` read as `--json` and ran the verb here, the value dropped.
 *  clap's usage line lists the flags read so far and this one, less a flag
 *  whose value was the word just before: clap has not yet counted that one. */
function rejectSwitchValues(p: Parsed, verb: string, spec: Spec): void {
  const valued = new Set(spec.valued ?? []);
  for (const [i, name] of p.given.entries()) {
    const form = p.forms[i];
    if (form?.joined === undefined || valued.has(name)) continue;
    const before = p.forms[i - 1];
    const pending = before?.spaced === true && before.at + 2 === form.at;
    const used = p.given.slice(0, pending ? i - 1 : i);
    usageError(
      `unexpected value '${form.joined}' for '--${name}' found; no more were expected`,
      readUsage(verb, spec, [...used, name]),
    );
  }
}

/** Refuse a run of one file to `merge`, as clap refuses it. */
function rejectTooFewFiles(p: Parsed, verb: string, spec: Spec): void {
  const [files] = operandNames(spec);
  if (!files?.endsWith("...") || p.runs.every((n) => n >= 2)) return;
  usageError(
    `2 values required by '${files}'; only 1 was provided`,
    ["lat", verb, "[OPTIONS]", ...operands(spec)].join(" "),
  );
}

/** The flags the verb requires and the operands it takes that the line does
 *  not give, as clap lists them. */
function missingArguments(p: Parsed, spec: Spec): string[] {
  return [
    ...requiredFlags(spec)
      .filter((f) => p.flags[f] === undefined)
      .map(shown),
    ...operandNames(spec).filter(
      (o, i) => !o.startsWith("[") && p.positionals[i] === undefined,
    ),
  ];
}

/** Refuse a missing operand, or `merge` without `--out`, as clap does: once
 *  the whole line is read, and after two flags that cannot be used together. */
function rejectMissing(p: Parsed, verb: string, spec: Spec): void {
  const listed = missingArguments(p, spec);
  if (listed.length > 0)
    usageError(
      "the following required arguments were not provided:",
      readUsage(verb, spec, p.given),
      undefined,
      listed,
    );
}

/** Refuse a flag the verb does not declare — what clap does, and what this launcher
 *  never did. A swallowed flag is worse than a rejected one: the user believes it took
 *  effect. `--encoding`, `--dict` and `--index` were all silently ignored this way,
 *  and so was any typo — `--no-warnigs` left the caller sure warnings were off. */
function rejectUnknownFlags(p: Parsed, verb: string, spec: Spec): void {
  const known = new Set<string>([...GLOBAL_FLAGS, ...(spec.flags ?? [])]);
  // On a line missing an operand or a required flag, clap's whole refusal,
  // as the wheel words it there too (#1440).
  const missing = missingArguments(p, spec).length > 0;
  const unknown = [
    ...Object.keys(p.flags)
      .filter((key) => !known.has(key))
      .map((key) => ({
        word: `--${key}`,
        at: p.forms[p.given.indexOf(key)]?.at ?? Infinity,
      })),
    ...p.shorts,
  ].sort((a, b) => a.at - b.at)[0];
  if (unknown === undefined) return;
  if (missing) rejectUnknownFlag(p, verb, spec, unknown, [...known]);
  fail(`\`${verb}\` does not accept ${unknown.word}`, 5);
}

/** Refuse `word`, a flag the verb does not know, as clap does. clap suggests
 *  the most similar long flag the verb has, `--help` among them. Its usage
 *  line is the verb's general form under a short flag, or if it read nothing
 *  before the flag, and otherwise what it read, the suggestion counted as
 *  given. */
function rejectUnknownFlag(
  p: Parsed,
  verb: string,
  spec: Spec,
  { word, at }: { word: string; at: number },
  known: string[],
): never {
  const long = word.startsWith("--");
  const used = [
    ...new Set(p.given.filter((_, i) => (p.forms[i]?.at ?? Infinity) < at)),
  ];
  const operand = p.ats.some((a) => a < at);
  const near = long ? similar(word.slice(2), [...known, "help"]) : undefined;
  if (near !== undefined && !used.includes(near)) used.push(near);
  usageError(
    `unexpected argument '${word}' found`,
    long && (used.length > 0 || operand)
      ? readUsage(verb, spec, used)
      : ["lat", verb, "[OPTIONS]", ...operands(spec)].join(" "),
    near === undefined
      ? `to pass '${word}' as a value, use '-- ${word}'`
      : `a similar argument exists: '--${near}'`,
  );
}

/** Refuse an operand past the ones the verb takes, in clap's words, as the
 *  binary does. This launcher read the ones it wanted and dropped the rest,
 *  so `lat validate a.ags b.ags` checked `a.ags` alone and passed (#1417).
 *  `merge` takes any number. */
function rejectExtraOperands(p: Parsed, verb: string, spec: Spec): void {
  if (operands(spec).some((o) => o.endsWith("..."))) return;
  const extra = p.positionals[(spec.positionals ?? []).length];
  if (extra !== undefined)
    usageError(
      `unexpected argument '${extra}' found`,
      ["lat", verb, "[OPTIONS]", ...operands(spec)].join(" "),
    );
}

function fail(msg: string, code: number): never {
  process.stderr.write(`error: ${msg}\n`);
  process.exit(code);
}

/** Refuse the command line in the Rust binary's words, exit 5.
 *
 *  The three launchers agreed these cases are exit 5 and each said so in its own
 *  parser's voice (#1288). clap is the reference, so its line, the usage line it
 *  prints under some refusals and its closing tip are written out here. */
function usageError(
  firstLine: string,
  usage?: string,
  tip?: string,
  listed: string[] = [],
): never {
  const items = listed.map((item) => `\n  ${item}`).join("");
  const hint = tip === undefined ? "" : `\n\n  tip: ${tip}`;
  const under = usage === undefined ? "" : `\n\nUsage: ${usage}`;
  fail(
    `${firstLine}${items}${hint}${under}\n\nFor more information, try '--help'.`,
    5,
  );
}

/** A verb's operands as clap writes them in a usage line. An optional one is in
 *  angle brackets once `positionals` holds it, as under a refused pair of flags. */
function operands(spec: Spec, positionals?: string[]): string[] {
  const written =
    spec.operands ?? (spec.positionals ?? []).map((n) => n.toUpperCase());
  return written.map((o, i) =>
    positionals?.[i] === undefined ? o : o.replace(/^\[(.*)\]$/, "<$1>"),
  );
}

/** Refuse a flag given a second time, as clap does (#1296).
 *
 *  `parseArgs` keeps the last and says nothing, so `--out a.json --out b.json`
 *  wrote `b.json` and a script could not tell. Every flag `lat` has is
 *  single-use on the binary; none appends or counts. */
function rejectRepeatedFlags(given: string[], usage: string): void {
  const seen = new Set<string>();
  for (const name of given) {
    if (seen.has(name))
      usageError(
        `the argument '${shown(name)}' cannot be used multiple times`,
        usage,
      );
    seen.add(name);
  }
}

/** Refuse two flags clap will not take together, in clap's words (#1296).
 *
 *  The first flag written that has its partner on the line is the one named,
 *  and the usage line under it is the command line as written, less the
 *  partner: both as on the binary. Each pair had its own check and its own
 *  sentence, or none: `read --json --csv` printed JSON, `fix --in-place
 *  --fix-out` overwrote the source, and `excel --export --import` exported. */
function rejectConflicts(p: Parsed, verb: string, spec: Spec): void {
  for (const name of p.given) {
    const pair = (spec.conflicts ?? []).find((c) => c.includes(name));
    const other = pair?.find((n) => n !== name && p.given.includes(n));
    if (other === undefined) continue;
    const kept = p.given.filter((n) => n !== other).map(shown);
    usageError(
      `the argument '${shown(name)}' cannot be used with '${shown(other)}'`,
      ["lat", verb, ...kept, ...operands(spec, p.positionals)].join(" "),
    );
  }
}

/** A value flag given no value is refused, as clap refuses it.
 *
 *  `parseArgs` reads one as a bare boolean, and every reader of a value drops a
 *  non-string (`str`), so `--out` with nothing after it printed to stdout and
 *  exited 0, and so did every other value flag but `--level` and `--log-n`. */
function rejectMissingValues(p: Parsed, spec: Spec): void {
  for (const name of spec.valued ?? []) {
    if (p.flags[name] !== true) continue;
    // clap lists a closed set under the line, where the flag has one.
    const set = flagValueSets()[name];
    const possible = set ? `\n  [possible values: ${set.join(", ")}]` : "";
    usageError(
      `a value is required for '${shown(name)}' but none was supplied${possible}`,
    );
  }
}

/** Jaro similarity, computed as the `strsim` crate computes it.
 *
 *  clap suggests a mode by this measure, so the tip has to appear for exactly
 *  the values it appears for on the binary. The arithmetic is kept in strsim's
 *  order for that reason: a value sitting on the threshold must land on the
 *  same side of it. */
function jaro(left: string, right: string): number {
  // By code point, as Rust's `chars()` walks a string.
  const a = Array.from(left);
  const b = Array.from(right);
  if (a.length === 0 || b.length === 0) return a.length === b.length ? 1 : 0;
  const reach = Math.max(Math.floor(Math.max(a.length, b.length) / 2) - 1, 0);
  const aHit = a.map(() => false);
  const bHit = b.map(() => false);
  let matches = 0;
  for (let i = 0; i < a.length; i++) {
    const end = Math.min(b.length, i + reach + 1);
    for (let j = Math.max(i - reach, 0); j < end; j++) {
      if (b[j] === a[i] && !bHit[j]) {
        aHit[i] = bHit[j] = true;
        matches++;
        break;
      }
    }
  }
  if (matches === 0) return 0;
  const matchedB = b.filter((_, j) => bHit[j]);
  const moved = a
    .filter((_, i) => aHit[i])
    .filter((ch, k) => ch !== matchedB[k]).length;
  return (
    (matches / a.length +
      matches / b.length +
      (matches - Math.floor(moved / 2)) / matches) /
    3
  );
}

/** The mode clap would suggest for `value`: the most similar one above its
 *  threshold, the later of two equally similar. */
function similar(value: string, modes: readonly string[]): string | undefined {
  let best = 0.7;
  let found: string | undefined;
  for (const mode of modes) {
    const score = jaro(value, mode);
    if (score > 0.7 && score >= best) [best, found] = [score, mode];
  }
  return found;
}

/** A flag's value is refused where clap refuses it, in clap's words (#1296).
 *
 *  Each verb used to check its own mode flags and word the refusal itself
 *  (`--on-type-clash: unknown mode 'x'`). And an empty value went through
 *  `str` as a string like any other, where clap refuses an empty path or mode
 *  as a value not supplied: `--index=` ran the full check, `--out=` printed to
 *  stdout. In the order the flags were written, as clap reads them. */
function rejectRefusedValues(p: Parsed): void {
  const sets = flagValueSets();
  for (const [name, v] of Object.entries(p.flags)) {
    if (typeof v !== "string") continue;
    const set = sets[name];
    const possible = set ? `\n  [possible values: ${set.join(", ")}]` : "";
    if (LIST_FLAGS.has(name)) {
      // Each item in the order written, the first bad one refused.
      for (const item of v.split(",")) {
        if (item === "")
          usageError(
            `a value is required for '${shown(name)}' but none was supplied${possible}`,
          );
        if (set && !set.includes(item)) {
          const near = similar(item, set);
          const tip = near
            ? `\n\n  tip: a similar value exists: '${near}'`
            : "";
          usageError(
            `invalid value '${item}' for '${shown(name)}'${possible}${tip}`,
          );
        }
      }
      continue;
    }
    if (v === "" && (set || valueName(name) === "PATH")) {
      usageError(
        `a value is required for '${shown(name)}' but none was supplied${possible}`,
      );
    }
    if (set && !set.includes(v)) {
      const near = similar(v, set);
      const tip = near ? `\n\n  tip: a similar value exists: '${near}'` : "";
      usageError(`invalid value '${v}' for '${shown(name)}'${possible}${tip}`);
    }
    // `--dict-version` is text to clap and the engine refuses one it does not
    // know. Asked here so every verb names the flag and exits 5 for it, as the
    // binary does: `certify` let the engine's error through as a 6.
    const label = v.trim();
    if (
      name === "dict-version" &&
      !["", "auto", ...nativeEditions()].includes(label)
    ) {
      try {
        // Asked for nothing but its refusal, which is the engine's sentence.
        registryDictionaryJson(v);
      } catch (e) {
        fail(`--dict-version: ${(e as Error).message}`, 5);
      }
    }
  }
  // After every other value, as the binary orders it, and before anything is
  // opened. The sentence is the one the binary prints; each verb used to pass
  // on the binding's shorter one.
  const label = str(p.flags["encoding"]);
  const why = label === undefined ? null : cliEncodingRefusal(label);
  if (why !== null) fail(why, 5);
}

/** The library refuses these in its own spelling (`dictReplace`), which is
 *  not what was typed here. Asked where the binary's ladder asks them: before
 *  the input is opened, and the pair once the dictionary has read (#1418). */
function rejectReplaceWithForcedBase(p: Parsed): void {
  const dict = str(p.flags["dict"]);
  if (p.flags["dict-replace"] && dict === undefined)
    fail(refusal("dict_replace_no_dict"), 5);
  if (
    p.flags["dict-replace"] &&
    dict !== undefined &&
    readable(dict) &&
    pin(p) !== undefined
  ) {
    fail(refusal("dict_replace_forced_base"), 5);
  }
}

/** Whether `path` is a file this process can read, as the ladder needs before
 *  it gets as far as the contradiction. */
function readable(path: string): boolean {
  try {
    accessSync(path, constants.R_OK);
    return statSync(path).isFile();
  } catch {
    return false;
  }
}

const note = (msg: string): void => void process.stderr.write(`${msg}\n`);

// ---- stdin (#1310) ----------------------------------------------------
// `-` reads stdin on the verbs below, and a report names that input `<stdin>`.
// Both are the binary's (`commands/common.rs`), and the refusals are
// `hostopts`'; `tools/xcheck/check_cli_content.py` holds them equal.
const STDIN = "-";
const STDIN_LABEL = "<stdin>";
const STDIN_VERBS = new Set(["validate", "read", "fix", "certify"]);

/** Everything on stdin, undecoded, so `--encoding` reads it as a file. */
const stdinBytes = (): Buffer => readFileSync(0);

/** A findings document for stdin input, named as the binary names it. The
 *  engine names bytes it was handed `<bytes>`, as the library reports them;
 *  `file` is the document's first key, so the label is the head of the text. */
const stdinJson = (doc: string): string =>
  doc.replace(/^\{\n {2}"file": "<bytes>"/, `{\n  "file": "${STDIN_LABEL}"`);

/** A `-` given to a verb that does not read stdin: a file path there, and
 *  refused before the verb opens anything, as the binary refuses it. */
function rejectStdin(p: Parsed, verb: string): void {
  if (STDIN_VERBS.has(verb) || !p.positionals.includes(STDIN)) return;
  fail(refusal("stdin_not_read", verb), 5);
}
const str = (v: string | boolean | undefined): string | undefined =>
  typeof v === "string" ? v : undefined;
/** A list flag's items. `rejectRefusedValues` has already refused an empty or
 *  unknown one. */
const list = (p: Parsed, name: string): string[] | undefined =>
  str(p.flags[name])?.split(",");

/** The edition pin as the LIBRARY spells it: an edition, or `undefined` for none.
 *
 * `--dict-version auto` is the CLI's sentinel for "no pin" (the Rust `parse_dv` maps
 * it to `None`), and the library has no such value. Handing `"auto"` through does not
 * fail loudly — it makes the request look like a FORCED edition, so a certificate
 * minted without one stops covering it and the `--index` skip quietly disarms. The
 * uvx launcher had exactly that bug the first time its `--index` ran. */
const pin = (p: Parsed): string | undefined => {
  const dv = str(p.flags["dict-version"]);
  return dv === "auto" ? undefined : dv;
};

// Map a thrown engine error to the shared exit code (3 io, 4 not-ags4/bad-input,
// 5 bad-dict, 6 schema) — the Rust binary's scheme.
function exitCodeFor(e: unknown): number {
  // A thrown value really can be null/undefined, so keep the type nullable —
  // that's what justifies the `?.` guards below (a bare cast would assert
  // non-null and make them look redundant).
  const err = e as
    { kind?: string; name?: string; message?: string } | null | undefined;
  if (err?.kind === "not_found" || /ENOENT/.test(err?.message ?? "")) return 3;
  if (
    err?.name === "BadDictError" ||
    err?.kind === "bad_dict" ||
    // An on-disk check with nothing on disk to check: an incoherent request, the
    // same class of mistake as a bogus --dict-version, so the same exit code.
    err?.name === "WorldCheckRequiresSourceError" ||
    err?.kind === "world_check_requires_source"
  ) {
    return 5;
  }
  if (
    err?.name === "NotAgs4Error" ||
    err?.name === "UnsupportedEditionError" ||
    err?.kind === "not_ags4" ||
    err?.kind === "unsupported_edition"
  ) {
    return 4;
  }
  return 6;
}

// Write to `--out <path>` (with the note the other two launchers print) or stdout.
function emit(body: string, out: string | undefined): void {
  if (out) {
    writeFileSync(out, body);
    note(`note: written to ${out}`);
  } else {
    process.stdout.write(body);
  }
}

// ---- read: byte-parity with the Rust `read` (raw file cells) ----------
// The CSV/JSON bodies are rendered by the ENGINE (`renderReadCsv`/`renderReadJson`
// → core's single writers), not here. This file used to hand-port RFC-4180
// quoting and build the JSON with `JSON.stringify(x, null, 2)` while the binary
// used serde_json and Python used json.dumps — three libraries held
// byte-identical by discipline, with no gate on `read` output (laterite-dev#530).

function runRead(p: Parsed, json: boolean): number {
  const file = p.positionals[0];
  if (!file) fail("read needs a file", 5);
  const stdin = file === STDIN;
  if (!stdin && !existsSync(file)) fail(refusal("not_found", file), 3);
  let raw: {
    order: string[];
    groups: Record<string, { headings: string[]; rows: string[][] }>;
    refused: Record<string, string>;
  };
  try {
    raw = JSON.parse(
      readGroupsRaw(
        stdin ? undefined : file,
        Boolean(p.flags["recover-duplicate-headings"]),
        Boolean(p.flags["truncate-excess-fields"]),
        str(p.flags["encoding"]),
        stdin ? stdinBytes() : undefined,
      ),
    ) as typeof raw;
  } catch (e) {
    // Bytes that are not AGS4 to read at all come back classified, as the
    // library's `read` raises them; anything else is the codec's own words.
    const err = fromNativeError(e);
    fail(err.message, exitCodeFor(err));
  }
  const group = p.positionals[1];
  const out = str(p.flags["out"]);
  if (!group) {
    emit(
      json
        ? `${JSON.stringify(raw.order, null, 2)}\n`
        : `${raw.order.join("\n")}\n`,
      out,
    );
    return 0;
  }
  const repeated = raw.refused[group];
  if (repeated !== undefined && p.flags["recover-duplicate-headings"])
    // The flag is in use and the name it gives the repeat is taken, so the
    // sentence below would offer what the caller already did.
    fail(refusal("read_suffix_taken", group, repeated), 6);
  if (repeated !== undefined)
    fail(refusal("read_repeated_heading", group, repeated), 6);
  const g = raw.groups[group];
  if (!g) {
    const present = raw.order.length ? raw.order.join(", ") : "none";
    fail(
      refusal(
        "read_group_not_found",
        group,
        stdin ? STDIN_LABEL : file,
        present,
      ),
      4,
    );
  }
  let body: string;
  if (json) {
    body = renderReadJson(g.headings, g.rows);
  } else if (p.flags["csv"]) {
    body = renderReadCsv(g.headings, g.rows);
  } else {
    // The table stays local — a presentation choice, not a data format.
    body = readTable(g.headings, g.rows);
  }
  emit(body, out);
  return 0;
}

function readTable(headings: string[], rows: string[][]): string {
  const w = headings.map((h, i) =>
    Math.max(h.length, ...rows.map((r) => (r[i] ?? "").length)),
  );
  const line = (cells: string[]) =>
    cells
      .map((c, i) => c.padEnd(w[i] ?? 0))
      .join(" | ")
      .replace(/\s+$/, "");
  const out = [line(headings), w.map((n) => "-".repeat(n)).join("-+-")];
  for (const r of rows) out.push(line(r));
  return `${out.join("\n")}\n`;
}

// ---- validate --------------------------------------------------------
/** `--index <cert>`: consume the `.ags.idx` certificate, then validate.
 *
 * This flag was accepted and silently DROPPED before the flags census: the free
 * `validate()` takes `index` only because `ValidateOptions extends ReadOptions`,
 * and it never reads it — so `tsc` was happy while the cert went nowhere. Passing
 * a cert for an entirely different file changed nothing at all.
 *
 * The cert policy is the LIBRARY's (`validate(file, {index})` freshness-checks it
 * and decides whether it may stand in for an engine run) — not a second
 * hand-written copy here. The CLI adds only the binary's own recovery posture: a
 * cert that cannot be trusted is a NOTE, not an error. Re-validating is always
 * safe; refusing to run because the cert went stale would not be.
 *
 * The verdict door, not `read(file, {index}).validate()` (#1131): a handle must
 * parse the file, and `read` hashes it before `validate` hashes it again. This
 * door hashes it once, as it streams, and parses it only if the rules must run.
 */
/** The binary's two certificate notes (`laterite-cli`'s `commands/cert.rs`),
 *  held equal across the launchers by `tools/xcheck/check_cli_content.py`. */
const STALE_CERT =
  "the certificate is stale: the file changed since it was minted";
const CERT_WORLD_CHECKED =
  " (the on-disk FILE/ check still ran: a certificate cannot vouch for it)";
/** Why a certificate that loaded could not answer, by the library's
 *  `revalidateReason` token: the binary's `why`, in its words. This launcher
 *  said nothing for any of these but staleness (#1417). */
const CERT_WHY: Record<string, string> = {
  format_version:
    "the certificate is an older format: rebuild it with `lat certify`",
  size_changed: STALE_CERT,
  content_changed: STALE_CERT,
  different_validator:
    "the certificate was minted by a different validator (or the python-ags4 " +
    "compat shim), whose verdict this one cannot inherit",
  different_engine:
    "the certificate was minted by a different rule engine: the rules or the " +
    "dictionary have changed since, so its verdict may no longer hold",
  edition_differs:
    "the certificate judged the file against a different dictionary than this " +
    "request asks for (--dict-version)",
  dictionary_changed:
    "the certificate was minted with a different custom dictionary than this " +
    "request supplies (--dict): the effective dictionary changed, so its " +
    "verdict may no longer hold",
  encoding_differs:
    "the certificate read the file through a different decoder than this request " +
    "asks for (--encoding): the bytes are the same, but the text they become is " +
    "not, and the rules judge the text",
  tier_not_measured_errors: "the certificate never measured errors",
  tier_not_measured_warnings: "the certificate never measured warnings",
  tier_not_measured_fyi: "the certificate never measured FYI findings",
  tier_not_clean_errors: "the certificate recorded errors",
  tier_not_clean_warnings:
    "the certificate recorded warnings: it counted them but does not carry " +
    "their text, so they must be re-derived",
  tier_not_clean_fyi:
    "the certificate recorded FYI findings: it counted them but does not carry " +
    "their text, so they must be re-derived",
};

function validateWithCert(
  file: string | Uint8Array,
  index: string,
  opts: Omit<ValidateOptions, "text">,
): Report {
  try {
    return validate(file, { ...opts, index });
  } catch (e) {
    // A stale certificate in the binary's words, not the library's: the error
    // names the path and the hash, where the note says what the user can act on.
    const why =
      e instanceof StaleCertError ? STALE_CERT : unusableCert(index)?.message;
    if (why === undefined) throw e;
    note(`note: --index not used (${why}); running the full check`);
    return validate(file, opts);
  }
}

/** Why the certificate at `index` cannot be loaded, or `undefined` if it can.
 *
 * Asked only AFTER `validate` has thrown, and of the certificate alone, because
 * the error's class cannot say whose fault it was: a missing certificate and a
 * missing source are both `FileNotFoundError`. Blaming the certificate for a
 * failure in the file would print a note and then fail anyway on the re-run. */
function unusableCert(index: string): Error | undefined {
  try {
    loadCert(index);
  } catch (e) {
    return e as Error;
  }
  return undefined;
}

/** The whole numbers the binary's `i64` and `usize` hold: clap parses a ranged
 *  flag into the first and `--max-findings-per-rule` into the second. */
const I64 = { lo: -(2n ** 63n), hi: 2n ** 63n - 1n };
const USIZE = { lo: 0n, hi: 2n ** 64n - 1n };

/** A whole-number flag (`--level`, `--log-n`, `--max-findings-per-rule`),
 *  refused (exit 5) in clap's words when it is not one.
 *
 *  Read as Rust's `str::parse` reads it into a type holding `held`, so the
 *  reason is the one `parse` gives, or that the number is outside the range
 *  `within` the flag takes. These went through `Number(...)` unchecked, so
 *  `--level abc` packed at the default and exited 0. */
function intFlag(
  p: Parsed,
  name: string,
  held: { lo: bigint; hi: bigint },
  within?: { lo: number; hi: number },
): number | undefined {
  const v = str(p.flags[name]);
  if (v === undefined) return undefined;
  const refuse = (why: string): never =>
    usageError(`invalid value '${v}' for '${shown(name)}': ${why}`);
  if (v === "") refuse("cannot parse integer from empty string");
  if (!(held.lo < 0n ? /^[+-]?\d+$/ : /^\+?\d+$/).test(v))
    refuse("invalid digit found in string");
  const n = BigInt(v);
  if (n > held.hi) refuse("number too large to fit in target type");
  if (n < held.lo) refuse("number too small to fit in target type");
  if (within && (n < within.lo || n > within.hi))
    refuse(`${n} is not in ${within.lo}..=${within.hi}`);
  return Number(n);
}

function runValidate(p: Parsed, json: boolean, ndjson: boolean): number {
  const file = p.positionals[0];
  if (!file) fail("validate needs a file", 5);
  const stdin = file === STDIN;
  // Settled before the file is looked at, as the binary's parser refuses a
  // bad value before it opens anything (#1418).
  const maxFindingsPerRule = intFlag(p, "max-findings-per-rule", USIZE);
  if (stdin && p.flags["check-files"]) fail(refusal("stdin_check_files"), 5);
  if (!stdin && !existsSync(file)) fail(refusal("not_found", file), 3);
  const source = stdin ? stdinBytes() : file;
  // What the report names the input: its path, or `<stdin>`.
  const label = stdin ? STDIN_LABEL : file;
  const opts: ValidateOptions = {
    warnings: !p.flags["no-warnings"],
    fyi: !!p.flags["show-fyi"],
    warningsAsErrors: !!p.flags["warnings-as-errors"],
    dictVersion: pin(p),
    encoding: str(p.flags["encoding"]),
    checkFiles: !!p.flags["check-files"],
    dictionary: str(p.flags["dict"]),
    dictReplace: !!p.flags["dict-replace"],
    maxFindingsPerRule,
  };
  const index = str(p.flags["index"]);
  let report;
  try {
    report =
      index === undefined
        ? validate(source, opts)
        : validateWithCert(source, index, opts);
  } catch (e) {
    fail((e as Error).message, exitCodeFor(e));
  }
  const reason = report.revalidateReason;
  if (!report.certified && reason) {
    // A token this table lacks is printed as the token: a note naming the
    // cause badly beats none.
    note(
      `note: --index not used (${CERT_WHY[reason] ?? reason}); running the full check`,
    );
  }
  if (report.certified) {
    // The rule ENGINE was skipped — not "the file was not checked". If `--check-files`
    // was on, its on-disk half still ran (a certificate can never vouch for a directory),
    // so the wording must not imply otherwise. The same note, on the same stream, as the
    // binary and uvx: this is one tool behind three launchers. Who minted it and
    // when come from the certificate, which has just loaded.
    const v = loadCert(index as string);
    const world = opts.checkFiles ? CERT_WORLD_CHECKED : "";
    note(
      `note: certified clean by ${v.validator} at ${v.checkedAt}: rule engine skipped${world}`,
    );
  }
  const out = str(p.flags["out"]);
  const jsonOut = str(p.flags["json-out"]);
  const doc = stdin ? stdinJson(report.toJson()) : report.toJson();
  if (jsonOut) {
    writeFileSync(jsonOut, doc);
    note(`note: JSON written to ${jsonOut}`);
  }
  // `--out`: the active format goes to the file, and the one line the other
  // two launchers confirm it with goes to stdout. It is the total, as theirs
  // is, whatever `--max-findings-per-rule` kept.
  const put = (body: string): void => {
    if (!out) return void process.stdout.write(body);
    writeFileSync(out, body);
    process.stdout.write(`wrote ${report.count} finding(s) to ${out}\n`);
  };
  if (json) {
    // The report's `toJson()` omits the trailing newline the Rust binary prints;
    // add it so `lat validate --json` is byte-identical across surfaces.
    put(`${doc}\n`);
  } else if (ndjson) {
    put(report.toNdjson());
  } else {
    const head = `${label}: ${report.dictVersion} (${report.resolution})`;
    // What the report SHOWS is a question about findings, not about the verdict
    // — since #321 a file can pass with warnings on it, and printing
    // "clean: no findings" over a listed warning would be a lie. The verdict
    // leaves by `report.exitCode` alone.
    const lines = [
      head,
      report.count === 0
        ? "  clean: no findings"
        : `  ${report.count} finding(s)`,
    ];
    if (report.findings.length !== 0) {
      for (const line of report.toNdjson().trimEnd().split("\n")) {
        // NDJSON is our own `lat-check --ndjson` output (one flat finding per
        // line), so the shape is known — assert it rather than reading `any`.
        const f = JSON.parse(line) as {
          rule?: string;
          line: number;
          group: string;
          desc: string;
        };
        // The one record without a `rule` is a capped run's `truncated` summary,
        // stated below in words.
        if (f.rule === undefined) continue;
        lines.push(`    ${f.rule} (line ${f.line}, ${f.group}): ${f.desc}`);
      }
    }
    for (const [rule, t] of Object.entries(report.truncated))
      lines.push(`  truncated: ${rule} (${t.shown} of ${t.total} shown)`);
    put(`${lines.join("\n")}\n`);
  }
  return report.exitCode;
}

// `delivery.ags` → `delivery.fixed.ags`; `data.txt` → `data.fixed.txt`; an
// extension-less `foo` → `foo.fixed`. The default fix destination — MUST match
// the Rust binary's `sibling_fixed_path` (common.rs) and uvx's
// `src.with_name(f"{src.stem}.fixed{src.suffix}")` (_cli.py), so the three
// launchers write the SAME filename. The old `file.replace(/(\.ags)?$/i, ".fixed.ags")`
// matched `(\.ags)?` ZERO-WIDTH at end-of-string, so `data.txt` became
// `data.txt.fixed.ags` and `data` became `data.fixed.ags` — npx alone.
function siblingFixedPath(file: string): string {
  const ext = extname(file); // ".txt" / ".ags" / "" — case preserved
  const stem = basename(file, ext);
  return join(dirname(file), ext ? `${stem}.fixed${ext}` : `${stem}.fixed`);
}

/** A mode flag's value, or its default. `rejectRefusedValues` has already
 *  checked it against the engine's own modes, which is what makes the cast to
 *  the option's literal union true: a list from the native binding cannot
 *  narrow a string the way a chain of literals did. */
const mode = <T extends string>(p: Parsed, name: string, absent: T): T =>
  (str(p.flags[name]) ?? absent) as T;

// `--recode` is a JSON file, as `--dict` is: codes may hold any character,
// so a file beats a flag syntax that would need escaping of its own. Shared by
// `merge` and `fix`, so the two read and refuse it the same way.
function readRecode(p: Parsed): MergeOptions["recode"] {
  const recodePath = str(p.flags["recode"]);
  if (recodePath === undefined) return undefined;
  let text = "";
  try {
    text = readFileSync(recodePath, "utf8");
  } catch (e) {
    fail(`${recodePath}: ${(e as Error).message}`, 3);
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch (e) {
    fail(`--recode ${recodePath}: ${(e as Error).message}`, 5);
  }
  const isMap = (v: unknown): v is Record<string, unknown> =>
    typeof v === "object" && v !== null && !Array.isArray(v);
  if (
    !isMap(parsed) ||
    !Object.values(parsed).every(
      (m) => isMap(m) && Object.values(m).every((t) => typeof t === "string"),
    )
  ) {
    fail(
      `--recode ${recodePath}: expected a JSON object {heading: {from_code: to_code}}`,
      5,
    );
  }
  return parsed as NonNullable<MergeOptions["recode"]>;
}

// One requested rewrite `fix` left undone, as the three launchers print it.
function skippedLine(s: SkippedRewrite): string {
  const codes = s.codes.map((c) => JSON.stringify(c)).join(", ");
  return (
    `left ${codes} under ${s.heading} as written: rewriting to ` +
    `${JSON.stringify(s.target)} would give two ${s.group} rows the KEY ` +
    JSON.stringify(s.key.join("|"))
  );
}

// ---- fix -------------------------------------------------------------
function runFix(p: Parsed, json: boolean): number {
  const file = p.positionals[0];
  if (!file) fail("fix needs a file", 5);
  const stdin = file === STDIN;
  if (!stdin && !existsSync(file)) fail(refusal("not_found", file), 3);
  const onCodeCase = mode<Required<MergeOptions>["onCodeCase"]>(
    p,
    "on-code-case",
    "keep",
  );
  const recode = readRecode(p);
  const dateSide = mode<string>(p, "on-date-mismatch", "values");
  const only = list(p, "only");
  const exclude = list(p, "exclude");
  // A rule left out by `--only` / `--exclude`.
  const leavesOut = (rule: string): boolean =>
    (only !== undefined && !only.includes(rule)) ||
    (exclude ?? []).includes(rule);
  // Usage errors, before the file is read, in the order the binary refuses
  // them: each asks for a repair the run itself rules out. The refusal of
  // `--on-date-mismatch unit` without `--risky` is the engine's and comes
  // between the two, so the second waits for `--risky`.
  if (
    (Object.keys(recode ?? {}).length > 0 || onCodeCase === "standard") &&
    leavesOut("16")
  )
    fail(refusal("fix_recode_left_out"), 5);
  if (dateSide === "unit" && p.flags["risky"] && leavesOut("8"))
    fail(refusal("fix_unit_left_out"), 5);
  // Stdin has no file to write beside or over, so the repair needs a
  // destination named: refused after the two above, before anything is read.
  if (stdin && p.flags["in-place"]) fail(refusal("stdin_in_place"), 5);
  if (stdin && str(p.flags["fix-out"]) === undefined)
    fail(refusal("stdin_fix_no_destination"), 5);
  // Native `fixFile` directly (not the library `fix()`), as the uvx launcher reaches
  // `_native.fix_file(dict_path=…)` past its library `fix()`. That was once the only
  // way to the `--dict` overlay (laterite-dev#568); `FixOptions` carries it since #1306.
  const r = fixFile(
    stdin ? undefined : file,
    undefined,
    stdin ? stdinBytes() : undefined,
    str(p.flags["dict-version"]),
    str(p.flags["encoding"]),
    !!p.flags["risky"],
    only,
    exclude,
    str(p.flags["dict"]),
    undefined,
    !!p.flags["dict-replace"],
    onCodeCase,
    recode,
    dateSide,
  );
  if (!r.ok) fail(r.error ?? "unknown error", r.exitCode);
  // Reuse `FixResult` so the one-line note is byte-identical to the library path.
  const result = new FixResult(
    r.fixed,
    r.residual,
    r.applied,
    r.dictVersion,
    r.skipped,
  );
  const dest = p.flags["in-place"]
    ? file
    : (str(p.flags["fix-out"]) ?? siblingFixedPath(file));
  result.save(dest);
  const residual = result.findings.length;
  // --json: the machine-readable report replaces the human note (laterite-dev#545). Same shape
  // and key order as the native `lat fix --json` / uvx — `applied` is the native
  // `fixFile` `{kind, label, rule, line, risk}` ledger; `residual` is the count.
  // (`risky_available` is human-only: `FixReport` has no risky-count to mirror.)
  if (json) {
    // Rebuild each entry explicitly: a whole-file fix has no `line`, and napi maps
    // that `Option<u32>::None` to `undefined`, which `JSON.stringify` DROPS — so the
    // key would vanish here while the Rust/Python `null` stays. `?? null` pins the
    // field present, keeping the three launchers' bytes identical.
    const applied = result.applied.map((f) => ({
      kind: f.kind,
      label: f.label,
      rule: f.rule,
      line: f.line ?? null,
      risk: f.risk,
    }));
    // `skipped` only when a requested rewrite was left undone, as the binary
    // does, so a run that asked for none reports exactly what it always did.
    const named = stdin ? STDIN_LABEL : file;
    const report = result.skipped.length
      ? { file: named, dest, applied, residual, skipped: result.skipped }
      : { file: named, dest, applied, residual };
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
    return residual === 0 ? 0 : 1;
  }
  // STDOUT, not note(): the applied/residual line is the RESULT, and the
  // agent-first contract routes resolved-mode results to stdout — the other
  // two launchers already print theirs there, so this was a content-reaching
  // stream divergence, not layout (#542). The distinct fix KINDS ride along
  // because they are a fact the other two state (the content gate found this
  // launcher omitting them) — sorted, so the set can't reorder per run.
  const kinds = [...new Set(result.applied.map((a) => a.kind))].sort();
  const kindNote = kinds.length ? ` [${kinds.join(", ")}]` : "";
  process.stdout.write(`${result.toString()}${kindNote} → ${dest}\n`);
  for (const s of result.skipped) process.stdout.write(`${skippedLine(s)}\n`);
  return residual === 0 ? 0 : 1;
}

// ---- diff ------------------------------------------------------------
/** A library refusal of a row with more fields than headings, naming the flag
 *  a launcher user types rather than the option the library takes: the
 *  sentence is the parse leaf's, and only that remedy differs (#1423). The
 *  engine's own door, which `lat excel` reaches for its flags, names the read
 *  codec's Rust option instead (#1417). */
function flagRemedy(message: string): string {
  return message
    .replace("{ truncateExcessFields: true }", "--truncate-excess-fields")
    .replace("ExcessFields::Truncate", "--truncate-excess-fields");
}

function runDiff(p: Parsed, json: boolean): number {
  const [a, b] = p.positionals;
  if (!a || !b) fail("diff needs two files", 5);
  // Settled before a file is looked at: the binary's argument parser refuses
  // a bad value before it opens anything.
  const maxRowsPerGroup = intFlag(p, "max-rows-per-group", USIZE);
  for (const f of [a, b]) if (!existsSync(f)) fail(refusal("not_found", f), 3);
  let delta;
  try {
    delta = diff(a, b, {
      dictVersion: str(p.flags["dict-version"]),
      encoding: str(p.flags["encoding"]),
      dictionary: str(p.flags["dict"]),
      dictReplace: !!p.flags["dict-replace"],
      maxRowsPerGroup,
      truncateExcessFields: Boolean(p.flags["truncate-excess-fields"]),
    });
  } catch (e) {
    fail(flagRemedy((e as Error).message), exitCodeFor(e));
  }
  if (json) {
    // The engine's own render, verbatim — the same bytes the other two
    // launchers print (#542) — not a re-stringify of the parsed object.
    process.stdout.write(`${delta.toJson()}\n`);
    return 0;
  }
  // Layout is this launcher's own; the FACTS are the contract's (#542). The
  // other two state the a → b header, every delta group (a heading-only change
  // is a delta — the old `added || removed || changed` filter dropped those),
  // the group add/remove lines and the totals, so this launcher must too.
  const lines = [`${a} → ${b}`];
  for (const g of delta.groups) {
    lines.push(`${g.code}: +${g.added} -${g.removed} ~${g.changed}`);
  }
  if (delta.groups_added.length) {
    lines.push(`groups added: ${delta.groups_added.join(", ")}`);
  }
  if (delta.groups_removed.length) {
    lines.push(`groups removed: ${delta.groups_removed.join(", ")}`);
  }
  lines.push(
    `total: +${delta.total_added} -${delta.total_removed} ~${delta.total_changed}`,
  );
  process.stdout.write(`${lines.join("\n")}\n`);
  return 0;
}

// ---- merge -----------------------------------------------------------
// `lat merge <files...> --out <merged.ags>` — reconcile N deliveries of one project
// into a single file. Argument order IS the authority (the last file wins a KEY
// conflict), and `--out` is required rather than defaulted: writing over one of the
// inputs by default would make a destructive merge the easy path.

/** Fold the five `--tran-*` flags into the one object the library takes.
 *
 * CLI flags are irreducibly five independent optionals, so the flattening has to
 * happen somewhere. A flag set to the empty string counts as unset, matching
 * `from_parts`. */
function tranFromFlags(
  flags: Record<string, string | boolean>,
): TranStamp | undefined {
  const issue = str(flags["tran-issue"]);
  const date = str(flags["tran-date"]);
  const producer = str(flags["tran-producer"]);
  const recipient = str(flags["tran-recipient"]);
  const status = str(flags["tran-status"]);
  // OTHER headings, so outside the all-five-or-none rule: stating one alone is
  // not a partial stamp, it is a stamp with no ISNO — which the library still
  // refuses, in its own words.
  const description = str(flags["tran-description"]);
  const remarks = str(flags["tran-remarks"]);
  if (
    !issue &&
    !date &&
    !producer &&
    !recipient &&
    !status &&
    !description &&
    !remarks
  )
    return undefined;
  // Refused here, exit 5 with the binary's two lines, as the other launchers
  // refuse it (#1417): passed through, the library's refusal exited 6, the
  // class of a merge it could not make rather than of a bad argument. The
  // rule mirrors `from_parts`, and the content gate holds the words equal.
  const missing = Object.entries({ issue, date, producer, recipient, status })
    .filter(([, v]) => !v?.trim())
    .map(([k]) => k);
  const optionalStated = Boolean(description?.trim() || remarks?.trim());
  if (missing.length === 5 && !optionalStated) return undefined;
  if (missing.length) fail(refusal("merge_tran_incomplete", ...missing), 5);
  return {
    issue,
    date,
    producer,
    recipient,
    status,
    description,
    remarks,
  } as TranStamp;
}

function runMerge(p: Parsed, json: boolean): number {
  const files = p.positionals;
  if (files.length < 2) fail("merge needs at least two files", 5);
  for (const f of files) if (!existsSync(f)) fail(refusal("not_found", f), 3);
  const out = str(p.flags["out"]);
  if (!out) fail("merge needs --out <path>", 5);

  // An unknown mode never reaches here as `undefined`, which would silently
  // mean the default: a typo'd `--on-type-clash promot` would then refuse the
  // merge and look like a real type clash. `rejectRefusedValues` refuses it
  // against the engine's own sets (`TypeClashMode::ALL` and its siblings), so
  // there is no copy of the modes here for a new one to miss.
  type Modes = Required<MergeOptions>;
  const onTypeClash = mode<Modes["onTypeClash"]>(p, "on-type-clash", "error");
  const onMissingTran = mode<Modes["onMissingTran"]>(
    p,
    "on-missing-tran",
    "reconcile",
  );
  const dictRows = mode<Modes["dictRows"]>(p, "dict-rows", "keep");
  const rowOrder = mode<Modes["rowOrder"]>(p, "row-order", "input");
  const onCodeCase = mode<Modes["onCodeCase"]>(p, "on-code-case", "keep");
  // The library's `mode`, with its default (#1419).
  const writeMode = mode<Modes["mode"]>(p, "mode", "report");
  const recode = readRecode(p);
  const tran = tranFromFlags(p.flags);

  let res;
  try {
    res = merge(files, {
      onTypeClash,
      onMissingTran,
      dictRows,
      rowOrder,
      onCodeCase,
      recode,
      dictVersion: str(p.flags["dict-version"]),
      encoding: str(p.flags["encoding"]),
      dictionary: str(p.flags["dict"]),
      dictReplace: !!p.flags["dict-replace"],
      tran,
      truncateExcessFields: Boolean(p.flags["truncate-excess-fields"]),
      mode: writeMode,
    });
  } catch (e) {
    // A merged file the write refused, which `--mode strict` asks for: the
    // binary's words around the emitter's sentence (#1419).
    if (e instanceof MergeConflictError && e.kind === "emit_error")
      fail(
        `emitting merged file: ${e.message.replace(/^emit failed: /, "")}`,
        6,
      );
    fail(flagRemedy((e as Error).message), exitCodeFor(e));
  }

  try {
    writeFileSync(out, res.bytes);
  } catch (e) {
    fail(`writing ${out}: ${(e as Error).message}`, 3);
  }

  if (json) {
    // The TS library exposes `winnerFile` (camelCase is right for a TS API), but
    // `--json` is a WIRE contract shared with the Rust binary and the uvx launcher,
    // and there it is `winner_file`. Translate at the CLI boundary rather than
    // letting the language's naming convention leak into the format — a script
    // reading `.revisions[].winner_file` must not care which launcher ran.
    const revisions = res.revisions.map((r) => ({
      group: r.group,
      key: r.key,
      changed: r.changed,
      winner_file: r.winnerFile,
    }));
    process.stdout.write(
      `${JSON.stringify({ out, bytes: res.bytes.length, warnings: res.warnings, revisions }, null, 2)}\n`,
    );
    return 0;
  }
  process.stdout.write(
    `merged ${files.length} files → ${out} (${res.bytes.length} bytes)\n`,
  );
  for (const w of res.warnings)
    process.stdout.write(`  warning [${w.kind}]: ${w.message}\n`);
  if (res.revisions.length > 0) {
    process.stdout.write(`  ${res.revisions.length} row revision(s):\n`);
    for (const r of res.revisions) {
      process.stdout.write(
        `    ${r.group} ${auditList(r.key)}: changed ${auditList(r.changed)} (from file[${r.winnerFile}])\n`,
      );
    }
  }
  return 0;
}

/** A list as the binary's `{:?}` prints it, `["A", "B"]`, and as the wheel's
 *  `_audit_list` does: `JSON.stringify` of the whole array leaves out the
 *  space after each comma (#1418). Per-item JSON quoting agrees with Rust's
 *  `Debug` for everything a cell of a parsed file can hold. */
const auditList = (items: string[]): string =>
  `[${items.map((x) => JSON.stringify(x)).join(", ")}]`;

// ---- certify ---------------------------------------------------------
function runCertify(p: Parsed): number {
  const file = p.positionals[0];
  if (!file) fail("certify needs a file", 5);
  const stdin = file === STDIN;
  if (stdin && str(p.flags["out"]) === undefined)
    fail(refusal("stdin_certify_no_out"), 5);
  if (!stdin && !existsSync(file)) fail(refusal("not_found", file), 3);
  try {
    // The encoding belongs on `read` — that is where the bytes are decoded. It used
    // to be dropped here, so `lat certify --encoding cp1252` silently decoded the
    // file as UTF-8 and refused to certify it over findings that were artefacts of
    // the wrong decoder.
    // No pre-validation here. `certify()` runs the rules itself, with every tier on, and
    // records what they actually returned — this launcher used to validate first and
    // hand the verdict over, which made the certificate's contents an assertion by the
    // caller rather than a measurement by the engine.
    const src = stdin ? stdinBytes() : file;
    const encoding = str(p.flags["encoding"]);
    const opts = {
      dictVersion: str(p.flags["dict-version"]),
      dictionary: str(p.flags["dict"]),
      dictReplace: !!p.flags["dict-replace"],
    };
    const handle = (() => {
      try {
        return read(src, { encoding });
      } catch (e) {
        if (e instanceof NotAgs4Error) mintRefusal(src, encoding, opts);
        throw e;
      }
    })();
    const dest = handle.certify(str(p.flags["out"]), opts);
    // STDOUT, like the binary and uvx. This line is the verb's RESULT, not a progress
    // note — `CERT=$(lat certify f.ags)` is the obvious way to use it, and this
    // launcher alone wrote it to stderr, handing every such script an empty string.
    // A stream is not something a knob-name gate can compare, and none of ours did.
    process.stdout.write(`certificate written to ${dest}\n`);
    return 0;
  } catch (e) {
    const msg = (e as Error).message;
    if (/cannot certify/i.test(msg)) {
      // The binary's line, with its hint naming the file (#1418).
      fail(`${msg} (run \`lat validate ${basename(file)}\` to see them)`, 1);
    }
    fail(msg, exitCodeFor(e));
  }
}

/** Throw the mint's own refusal of `src` where it has one, else return.
 *  `read` refuses a byte its encoding does not decode (#1377), but the mint
 *  validates, decoding lossily as `validate` does, and refuses such a file over
 *  its Rule 1 errors: `cannot certify`, exit 1, as the binary says. Asked only
 *  once `read` has refused, so the launchers keep exiting alike; any other
 *  refusal of the mint's leaves `read`'s standing. */
function mintRefusal(
  src: string | Uint8Array,
  encoding: string | undefined,
  opts: { dictVersion?: string; dictionary?: string; dictReplace: boolean },
): void {
  const raw = typeof src === "string" ? readFileSync(src) : src;
  try {
    Sidecar.mint(
      raw,
      new Date().toISOString(),
      opts.dictVersion,
      encoding,
      undefined,
      opts.dictionary,
      undefined,
      opts.dictReplace,
    );
  } catch (e) {
    if (/cannot certify/i.test((e as Error).message)) throw e;
  }
}

// ---- rules -----------------------------------------------------------
function runRules(json: boolean): number {
  if (json) {
    process.stdout.write(`${rulesMetaJson()}\n`);
    return 0;
  }
  // `rules_meta.json` is an OBJECT — `{schema_version, rules: [...]}` — not a bare
  // array. This used to annotate the parse as `Array<...>` and iterate it directly,
  // which TypeScript accepted (JSON.parse returns `any`, so the annotation was an
  // unchecked assertion) and which threw `rules is not iterable` at runtime: the
  // human `lat rules` crashed on this launcher alone, while `--json` — the only path
  // the tests covered — was fine.
  const { rules } = JSON.parse(rulesMetaJson()) as {
    rules: Array<{
      rule: string;
      title: string;
      severity: string;
      fixable: boolean;
    }>;
  };
  for (const r of rules) {
    process.stdout.write(
      `Rule ${r.rule}\t${r.severity}${r.fixable ? "\tfixable" : ""}\t${r.title}\n`,
    );
  }
  return 0;
}

// ---- transport -------------------------------------------------------
function resolvePassword(p: Parsed, prompt: string): string {
  const file = str(p.flags["password-file"]);
  if (file) {
    try {
      return readFileSync(file, "utf8").replace(/[\r\n]+$/, "");
    } catch (e) {
      // The binary's own line, exit 3 (#1426): its `{e}` is libc's text plus the
      // errno, which Node spells as a code, so the common ones are written out.
      const err = e as NodeJS.ErrnoException;
      const libc: Record<string, string> = {
        ENOENT: "No such file or directory",
        EACCES: "Permission denied",
        EISDIR: "Is a directory",
        ENOTDIR: "Not a directory",
        EPERM: "Operation not permitted",
      };
      const why = libc[err.code ?? ""] ?? err.message;
      const n = err.errno === undefined ? "" : ` (os error ${-err.errno})`;
      fail(`--password-file ${file}: ${why}${n}`, 3);
    }
  }
  const env = process.env.LAT_TRANSPORT_PASSWORD;
  if (env) return env;
  // No TTY prompt library in the Node package; require a file/env so we never
  // read a passphrase from argv.
  fail(
    `${prompt}: set $LAT_TRANSPORT_PASSWORD or pass --password-file <path>`,
    5,
  );
}

function runTransport(verb: string, p: Parsed): number {
  const [input, output] = p.positionals;
  if (!input || !output) fail(`${verb} needs <in> <out>`, 5);
  // Both values are settled here, ahead of the missing-input check and outside
  // the `try` below: the binary's argument parser refuses a bad one before it
  // opens anything, and that `catch` would re-map the exit 5 to a 6.
  // zstd's own range, its negative (fast) levels and 0 (its default) included.
  // Asked of the transport crate, which asks zstd and is what refuses a level
  // in the library call, so the flag and the call cannot disagree.
  const levels = transportLevelRange();
  const level = intFlag(p, "level", I64, levels);
  // The usable scrypt range, from the same crate. The library refuses the rest
  // too, but that `catch` makes it a 6; here every bad `--log-n` is a 5.
  const factors = transportLogNRange();
  const logN = intFlag(p, "log-n", I64, factors);
  if (!existsSync(input)) fail(refusal("not_found", input), 3);
  // Outside the `try`: its `catch` would turn the unreadable file's exit 3 into
  // a schema error, 6 (#1426).
  const password =
    verb === "lock"
      ? resolvePassword(p, "passphrase to lock with")
      : verb === "unlock"
        ? resolvePassword(p, "passphrase to unlock")
        : "";
  try {
    if (verb === "pack") {
      transport.pack(input, output, level);
    } else if (verb === "unpack") {
      transport.unpack(input, output);
    } else if (verb === "lock") {
      transport.lock(input, output, password, level, logN);
    } else {
      transport.unlock(input, output, password);
    }
  } catch (e) {
    // The binary words every transport failure but a missing input, which is
    // settled above, as a schema error; the library's message is the sentence
    // after that label, which this launcher printed alone (#1417).
    fail(`schema error: ${(e as Error).message}`, 6);
  }
  // The binary's verb for each, as the wheel's: unpack and unlock said
  // "restored" here (#1418).
  note(`${verb}ed ${input} → ${output}`);
  return 0;
}

// ---- excel -----------------------------------------------------------
/** The first group of the file that repeats a heading, with the heading, or
 *  `undefined` where no group does or the file does not read. Under `recover`
 *  it is the first group the recovery flag cannot read either, with the
 *  suffixed name that is taken. Asked only once an export has failed, so a
 *  file that exports is read once. */
/** The error `lat read` refuses `file` with when it is not AGS4 to read at
 *  all, or undefined. Asked only once an export has failed, so a file that
 *  exports is read once. */
function unreadable(
  file: string,
  encoding: string | undefined,
): Ags4Error | undefined {
  try {
    readGroupsRaw(file, false, undefined, encoding);
  } catch (e) {
    const err = fromNativeError(e);
    if (err instanceof NotAgs4Error || err instanceof UnsupportedEditionError)
      return err;
  }
  return undefined;
}

function firstRepeatedHeading(
  file: string,
  recover: boolean,
  groups: string[] | undefined,
  encoding: string | undefined,
): [string, string] | undefined {
  try {
    const raw = JSON.parse(
      readGroupsRaw(file, recover, undefined, encoding),
    ) as {
      refused: Record<string, string>;
    };
    // Under `--groups`, the first of those in their order: the converter
    // refuses only a group it was asked for.
    const order = groups ?? Object.keys(raw.refused);
    const code = order.find((g) => raw.refused[g] !== undefined);
    return code === undefined ? undefined : [code, raw.refused[code] ?? ""];
  } catch {
    return undefined;
  }
}

function runExcel(p: Parsed): number {
  const [input, output] = p.positionals;
  if (!input || !output) fail("excel needs <in> <out>", 5);
  if (!existsSync(input)) fail(refusal("not_found", input), 3);
  let exp: boolean;
  if (p.flags["export"]) exp = true;
  else if (p.flags["import"]) exp = false;
  else if (output.toLowerCase().endsWith(".xlsx")) exp = true;
  else if (output.toLowerCase().endsWith(".ags")) exp = false;
  else fail(refusal("excel_direction_unknown", output), 5);
  const recover = Boolean(p.flags["recover-duplicate-headings"]);
  const truncate = Boolean(p.flags["truncate-excess-fields"]);
  const groups = list(p, "groups");
  const encoding = str(p.flags["encoding"]);
  // A workbook has no encoding and is imported whole, and the recovery names
  // headings a file is read under, so on an import these would be dropped
  // without a word. The binary's sentence, and its order (#1418).
  if (!exp)
    for (const flag of [
      "groups",
      "encoding",
      "recover-duplicate-headings",
      "truncate-excess-fields",
    ])
      if (p.flags[flag] !== undefined)
        fail(refusal("excel_export_only", `--${flag}`), 5);
  let done: { sheetsWritten: number; rowsWritten: number; warnings: string[] };
  try {
    if (
      exp &&
      (recover || truncate || groups !== undefined || encoding !== undefined)
    ) {
      // The library's `toExcel` has no recovery or encoding option; the
      // engine's bytes door has both, and is what the binary's flags reach.
      const book = ags4BytesToXlsx(
        readFileSync(input),
        groups,
        recover,
        truncate,
        encoding,
      );
      writeFileSync(output, book.bytes);
      done = book;
    } else if (exp) done = toExcel(input, output);
    else
      done = fromExcel(input, output, {
        formatNumericColumns: !p.flags["no-format-numeric"],
      });
  } catch (e) {
    // Not AGS4 to read at all: refused as `lat read` refuses it, exit 4, where
    // the converter's own failure is a schema error (#1374).
    const notAgs4 = exp ? unreadable(input, encoding) : undefined;
    if (notAgs4 !== undefined) fail(notAgs4.message, notAgs4.exitCode);
    const refused = exp
      ? firstRepeatedHeading(input, recover, groups, encoding)
      : undefined;
    if (refused !== undefined && recover)
      // The flag is in use and the name it gives the repeat is taken, so the
      // sentence below would offer what the caller already did.
      fail(refusal("excel_suffix_taken", ...refused), 6);
    if (refused !== undefined)
      // The library says this in its own words and points at its own
      // `fix({ risky: true })`; a shell is owed the flags, as the binary gives.
      fail(refusal("excel_repeated_heading", ...refused), 6);
    fail(flagRemedy((e as Error).message), 6);
  }
  // The converter's own counts and warnings, as the binary prints them: a
  // column the import dropped is named here and nowhere else.
  note(
    `${exp ? "exported" : "imported"} ${input} → ${output} ` +
      `(${done.sheetsWritten} sheet(s), ${done.rowsWritten} row(s))`,
  );
  for (const w of done.warnings) note(`  warning: ${w}`);
  return 0;
}

// ---- the shipped guide ----------------------------------------------
//
// `lat --readme` and `lat <verb> --help` (#509). This launcher had neither: the
// flag fell through to `rejectUnknownFlags` and exited 5, so there was no working
// help path at all, while `README-cli.md`'s own Usage block promises one.
//
// The text is the guide the OTHER two launchers print — `gen_cli_readme.py`
// mirrors the one authority into this package and `tests/test_cli_readme_mirrors.py`
// holds them byte-identical. Writing Node its own help would have been a fourth
// description of the same flags, which is the class of defect #509 is about.
//
// `../README-cli.md` resolves the same in all three places this module runs from:
// the published package (`dist/cli.mjs` → package root), a repo build (same), and
// vitest importing `ts/cli.ts` directly (→ the package dir). One path, no probing.
const README_URL = new URL("../README-cli.md", import.meta.url);

/** A `## ` heading and the block under it, keyed by heading. */
function readmeSections(): Map<string, string> {
  const text = readFileSync(README_URL, "utf8");
  const out = new Map<string, string>();
  const re = /^## (.+?)\n([\s\S]*?)(?=^## |$(?![\s\S]))/gm;
  for (const m of text.matchAll(re)) {
    if (m[1] !== undefined) out.set(m[1], m[0].replace(/\s+$/, ""));
  }
  return out;
}

/** The section documenting one verb, or undefined.
 *
 *  Matched against the WORDS of a heading, not its first token: `## transport —
 *  pack / unpack / lock / unlock` documents four verbs at once, and a first-token
 *  rule drops all four back to the full guide — silently, which is the shape of
 *  the defect being fixed. `_readme_section` in `_cli.py` is the same rule. */
function verbHelp(verb: string): string | undefined {
  const sections = readmeSections();
  for (const [heading, block] of sections) {
    const words: string[] =
      heading.toLowerCase().match(/[a-z][a-z0-9-]*/g) ?? [];
    if (words.includes(verb)) {
      // Appended for the same reason clap lists them under every verb: `--quiet`
      // and the dictionary flags belong to no single verb, and a scoped help that
      // hid them sends the reader back to the document they were avoiding.
      const globals = sections.get("Global options");
      return globals ? `${block}\n\n${globals}`.replace(/\s+$/, "") : block;
    }
  }
  return undefined;
}

/** Which verb is this argv asking for help about, or undefined for the whole guide.
 *
 *  Deliberately NOT plain `pickVerb`, which answers `validate` for an argv with no
 *  verb AND no file — that would scope a bare `lat --help` to validate and hide
 *  the rest of the guide.
 *
 *  But `lat <file> --help` DOES scope, to validate: that is the same shorthand the
 *  dispatch applies, and what the binary answers, since its argv pre-scan splices
 *  the default verb in before clap sees the flag. So the rule is pickVerb's, with
 *  "there is nothing here to work on" carved out. */
function helpVerb(argv: string[]): string | undefined {
  const explicit = argv.find((a) => SUBCOMMANDS.has(a));
  if (explicit !== undefined) return explicit;
  // The help flags come out first: `parseArgs` only knows `--`-prefixed flags, so
  // a bare `-h` reads as a POSITIONAL and `lat -h` would scope itself to validate
  // — which it did, until the whole-guide case caught it.
  const rest = argv.filter((a) => a !== "--help" && a !== "-h");
  return parseArgs(rest, ANY_VALUED).positionals.length > 0
    ? "validate"
    : undefined;
}

// ---- entrypoint ------------------------------------------------------
export function main(argv: string[] = process.argv.slice(2)): number {
  // Before the verb dispatch and before any parsing, so `--help` beats a missing
  // required argument the way clap orders it: `lat certify --help` must print help
  // rather than "a subcommand or input file is required".
  if (argv.includes("--readme")) {
    process.stdout.write(`${readFileSync(README_URL, "utf8")}\n`);
    return 0;
  }
  if (argv.includes("--help") || argv.includes("-h")) {
    const verb = helpVerb(argv);
    const section = verb === undefined ? undefined : verbHelp(verb);
    // A verb with no section is a documentation gap, not a reason to print an
    // empty page. `cli-help.test.ts` fails on it; a reader meanwhile gets the
    // document that does answer them.
    process.stdout.write(`${section ?? readFileSync(README_URL, "utf8")}\n`);
    return 0;
  }

  // The verb first — it is what determines which flags take a value, and which are
  // accepted at all. (A single global flag table is what let `--encoding` and
  // `--dict` be swallowed by verbs that never used them.)
  const { verb, explicit } = pickVerb(argv);

  // The census is a hidden machine door: not in SPECS, so it is not a user verb and
  // never gets `validate` spliced in front of it.
  if (verb === "census") {
    process.stdout.write(`${JSON.stringify(census(), null, 2)}\n`);
    return 0;
  }

  const spec = SPECS[verb];
  if (!spec) fail(`unknown command ${verb}`, 5);
  // Flags alone, with no operand to splice `validate` in before, are the
  // root command's to clap. Nothing at all is the one line it answers with
  // its help, which this launcher does not carry.
  if (
    !explicit &&
    !argv.includes("--") &&
    argv.every((a) => a.startsWith("-") && a !== STDIN)
  ) {
    if (argv.length === 0) fail("a subcommand or input file is required", 5);
    if (!argv.includes("--version")) rejectRootFlags(argv);
  }

  const p = parseArgs(argv, new Set(spec.valued ?? []));
  // A short flag ahead of the first operand is the root command's to clap,
  // which refuses it under its general usage.
  const leading = p.shorts.find((s) => s.at < (p.ats[0] ?? Infinity));
  if (leading !== undefined)
    usageError(
      `unexpected argument '${leading.word}' found`,
      "lat [OPTIONS] <COMMAND>",
    );
  // Drop the verb itself from the positionals when it was written out explicitly;
  // a bare `lat <file>` never put one there, and neither did a line whose
  // first operand only happens to spell a verb.
  let ahead: string[] = [];
  if (explicit) {
    // A valued flag ahead of the verb may have taken it as its value; that
    // flag is refused below whatever it took.
    if (p.positionals[0] === verb) {
      p.positionals.shift();
      p.ats.shift();
      // The verb opened the first run of operands, and is not one.
      const first = (p.runs.shift() ?? 1) - 1;
      if (first > 0) p.runs.unshift(first);
    }
    // Flags ahead of a written verb are the root command's to clap, counted
    // apart from the verb's: `lat --quiet validate f --quiet` is each once.
    ahead = p.given.splice(0, p.lead);
    rejectLeadingFlags(ahead, p.forms.splice(0, p.lead), verb, spec);
  }

  const json = !!p.flags["json"];
  const ndjson = !!p.flags["ndjson"];
  rejectUnknownFlags(p, verb, spec);
  rejectSwitchValues(p, verb, spec);
  rejectExtraOperands(p, verb, spec);
  rejectMissingValues(p, spec);
  rejectRepeatedFlags(ahead, "lat [OPTIONS] <COMMAND>");
  rejectRepeatedFlags(
    p.given,
    ["lat", verb, "[OPTIONS]", ...operands(spec)].join(" "),
  );
  rejectRefusedValues(p);
  rejectTooFewFiles(p, verb, spec);
  rejectConflicts(p, verb, spec);
  rejectMissing(p, verb, spec);
  rejectStdin(p, verb);
  rejectReplaceWithForcedBase(p);
  return spec.run(p, json, ndjson);
}
