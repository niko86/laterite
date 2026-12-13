#!/usr/bin/env node
// The JS legs of the cross-surface OUTPUT-VALUE gate (plan
// output/output-value-gate-plan.md §2): the node binding and the wasm ENGINE.
//
//   * node — the laterite-node addon (`read(...).text`, `buildAgs4(...)`).
//   * wasm-engine — laterite-ags4-wasm, the browser cdylib, driven under node by
//     handing the glue the .wasm BYTES (no fetch) — the IDENTICAL artifact the
//     browser loads, post-wasm-opt. Named `wasm-engine`, never "browser": the
//     ~40 KB of TypeScript above it (validatorClient, fixpreview) is NOT gated
//     here (plan §4). It has no byte-faithful re-emit door, so it joins only the
//     build direction.
//
// For each case's `op` a leg drives ONE public expression — no adapter logic;
// the observation is the three-variant envelope {"ok"|"err"|"absent"}. The
// comparator does zero normalisation, so host-idiom transforms live HERE. Each
// leg self-skips when its artifact is absent (in CI --require-legs all fails it).
//
//   node tools/xcheck/emit_js.mjs --out <dir> [--cases <dir>] [--repo-root <dir>]
//                                 [--pr-subset] [--leg node|wasm-engine ...]
//
// `--pr-subset` keeps only the cases tagged `pr: true` (#1379), the same filter
// every other emitter and the comparator apply. `--leg` runs only the named legs,
// for a CI job that has built one artifact and not the other; a named leg that
// cannot load fails the run instead of skipping.

import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function loadCases(casesDir, prSubset) {
  const cases = readdirSync(casesDir)
    .filter((f) => f.endsWith(".json"))
    .sort()
    .flatMap((f) => JSON.parse(readFileSync(join(casesDir, f), "utf8")).cases);
  if (!prSubset) return cases;
  const tagged = cases.filter((c) => c.pr === true);
  console.error(
    `emit_js: --pr-subset: ${cases.length - tagged.length} untagged case(s) skipped`,
  );
  return tagged;
}

/** Typed inline `build` groups → node `buildAgs4`'s `[[code, rowObjects]]` shape:
 *  each row's positional values zipped back onto the headings. With `dated`
 *  (the `build_dated` op, #1448) a group's `dates` headings become `Date`s,
 *  their ISO text read as UTC, the way `readTyped` hands a DT cell back. */
function toNodeGroups(build, dated = false) {
  const cell = (g, h, v) => {
    if (!dated || v == null || !(g.dates ?? []).includes(h)) return v;
    return new Date(v.includes("T") ? `${v}Z` : v);
  };
  return build.map((g) => [
    g.code,
    g.rows.map((r) =>
      Object.fromEntries(g.headings.map((h, i) => [h, cell(g, h, r[i])])),
    ),
  ]);
}

// The parts of a query sentence each surface spells its own way, Node's
// spelling first and the neutral one the comparator sees second (#1444). The
// sentences are rendered once, in `laterite_ags4_core::query`, from exactly
// these spellings; emit_py.py maps Python's onto the same neutral ones.
const QUERY_SPELLINGS = [
  ["finish with frame();", "finish with <terminals>;"],
  ["table(code)/frames()", "<fanout>"],
  ["table(code) / frames()", "<fanout>"],
  ['query("SELECT … FROM …")', "<query>"],
  ['{ by: "_id" }', "<by_id>"],
  [" or undefined (got ", " or <absent> (got "],
  ["a null in ", "a <null> in "],
];

/** A value as Node's not-found sentence shows it. */
const show = (v) => (typeof v === "string" ? JSON.stringify(v) : String(v));

/** `sentence` with Node's spelling of a call made neutral: each value a
 * not-found list names as its position in the case, `<v3>`. A group or `by`
 * literal is JSON already. */
function neutral(sentence, values) {
  let out = sentence.replace(
    /check has\(("(?:[^"\\]|\\.)*")\) first/,
    "check $1 present first",
  );
  for (const [spelling, n] of QUERY_SPELLINGS)
    out = out.split(spelling).join(n);
  const sep = " values matched no row ";
  const at = out.indexOf(sep);
  if (at < 0) return out;
  const head = out.slice(0, at + sep.length);
  const tail = out.slice(at + sep.length);
  const colon = tail.indexOf(": ");
  if (colon < 0) return out;
  const where = tail.slice(0, colon + 2);
  const named = tail.slice(colon + 2);
  const parts = [];
  let start = 0;
  values.forEach((v, i) => {
    const r = show(v);
    const next = named.slice(start + r.length, start + r.length + 2);
    if (named.startsWith(r, start) && (next === "" || next === ", ")) {
      parts.push(`<v${i}>`);
      start += r.length + 2;
    }
  });
  const rest = start < named.length ? named.slice(start) : "";
  return head + where + parts.join(", ") + (rest ? `, ${rest}` : "");
}

/** A cell as plain JSON both legs agree on. */
const plain = (v) => (typeof v === "bigint" ? Number(v) : v);

/** An `AgsQuery` chain, for the `query` op (#1444): see emit_py.py's `query`. */
async function nodeQuery(mod, aCase, repoRoot) {
  const inp = aCase.input;
  const h = mod.read(join(repoRoot, inp.fixture), inp.read ?? {});
  let values = [];
  for (const step of inp.steps ?? []) if ("at" in step) values = step.values;
  const caught = [];
  const original = process.emitWarning;
  process.emitWarning = (w) => caught.push(String(w));
  const out = {};
  const rows = (rs) => ({
    columns: rs.length ? Object.keys(rs[0]) : [],
    rows: rs.map((r) => Object.values(r).map(plain)),
  });
  try {
    let q = h;
    for (const step of inp.steps ?? []) {
      if ("at" in step) {
        const opts = {};
        if ("by" in step) opts.by = step.by;
        if ("strict" in step) opts.strict = step.strict;
        q = q.at(step.at, step.values, opts);
      } else if ("query" in step) q = q.query(step.query);
      else if ("filter" in step) q = q.filter(step.filter);
      else if ("select" in step) q = q.select(...step.select);
    }
    const term = inp.terminal;
    if ("table" in term) out.result = rows(await q.table(term.table));
    else if ("frame" in term) out.result = rows(await q.frame());
    else if ("groups" in term) out.result = q.groups;
    else if ("found" in term) {
      values = term.values;
      const found = [];
      for (const v of values) {
        const before = caught.length;
        const q1 = h.at(term.found, [v]);
        let selected = 0;
        for (const g of q1.groups) selected += (await q1.table(g)).length;
        found.push({ warned: caught.length > before, rows: selected });
        caught.length = before;
      }
      out.found = found;
      h.at(term.found, values);
    }
  } catch (e) {
    const kind =
      e instanceof TypeError
        ? "misuse"
        : e instanceof mod.Ags4Error
          ? e.exitCode === 6
            ? "refused"
            : "value"
          : "unknown";
    out.error = { kind };
    if (kind === "misuse" || kind === "value")
      out.error.sentence = neutral(e.message, values);
  } finally {
    process.emitWarning = original;
    h.close();
  }
  out.warnings = caught.map((w) => neutral(w, values));
  return { ok: out };
}

async function runNode(cases, repoRoot) {
  const mod = await import(
    new URL("../../rust-packages/laterite-node/dist/index.mjs", import.meta.url)
  );
  const observe = (aCase) => {
    const op = aCase.op;
    if (op === "reemit_canonical") {
      const fixture = aCase.input?.fixture;
      if (fixture == null) return null;
      try {
        return { ok: mod.read(join(repoRoot, fixture)).text };
      } catch (e) {
        return { err: (e?.name ?? "Error").replace(/Error$/, "") };
      }
    }
    if (op === "build_typed") {
      const build = aCase.input?.build;
      if (build == null) return null;
      try {
        return {
          ok: mod.buildAgs4(toNodeGroups(build), buildOpts(aCase)).text,
        };
      } catch (e) {
        return { err: (e?.name ?? "Error").replace(/Error$/, "") };
      }
    }
    if (op === "build_dated") {
      const build = aCase.input?.build;
      if (build == null) return null;
      try {
        const o = aCase.input?.build_opts ?? {};
        return {
          ok: mod.buildAgs4(toNodeGroups(build, true), {
            ...(o.mode ? { mode: o.mode } : {}),
            ...(o.units ? { units: o.units } : {}),
          }).text,
        };
      } catch (e) {
        return { err: (e?.name ?? "Error").replace(/Error$/, "") };
      }
    }
    if (op === "build_unchecked_typed") {
      const build = aCase.input?.build;
      if (build == null) return null;
      try {
        // The judge-free door (#883) hands back raw bytes, not a BuildResult —
        // decode without translation so the CRLF survives verbatim (#940).
        return {
          ok: mod.buildAgs4Unchecked(toNodeGroups(build)).toString("utf8"),
        };
      } catch (e) {
        return { err: (e?.name ?? "Error").replace(/Error$/, "") };
      }
    }
    if (op === "read_typed") {
      // `readTyped(path, { withReport: true })`, for the `read_typed` op (#1443).
      try {
        const { root, report, roots } = mod.readTyped(
          join(repoRoot, aCase.input.fixture),
          {
            truncateExcessFields: aCase.input.truncate_excess_fields ?? false,
            withReport: true,
          },
        );
        const rootRows = {};
        for (const [code, rows] of Object.entries(roots)) {
          if (rows.length > 0) rootRows[code] = rows.map(typedNode);
        }
        return {
          ok: {
            tree: typedNode(root),
            report: typedReport(report),
            roots: rootRows,
          },
        };
      } catch (e) {
        return { ok: { refusal: nodeRefusalOf(e, mod) } };
      }
    }
    if (op === "group_codes") {
      // The groups a read hands back, for the `group_codes` op (#1441).
      try {
        return { ok: mod.read(join(repoRoot, aCase.input.fixture)).groups };
      } catch (e) {
        return { err: (e?.name ?? "Error").replace(/Error$/, "") };
      }
    }
    if (op === "excel_encoding") {
      // The free `toExcel(path, out)` on a file that is not UTF-8 (#1440). Its
      // options take no encoding, so none is passed: what it does with such
      // a file is the case.
      const dir = mkdtempSync(join(tmpdir(), "xcheck-"));
      try {
        mod.toExcel(join(repoRoot, aCase.input.fixture), join(dir, "out.xlsx"));
      } catch (e) {
        return { ok: nodeRefusalOf(e, mod) };
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
      return { ok: NOT_REFUSED };
    }
    if (op === "query") return nodeQuery(mod, aCase, repoRoot);
    if (op === "sql_rows") {
      // `sql` resolves to row objects; the columns are the first row's keys,
      // the shape emit_py.py's `sql_rows` reports (#1440).
      return mod
        .read(join(repoRoot, aCase.input.fixture))
        .sql(aCase.input.sql)
        .then((rows) => ({
          ok: {
            columns: rows.length ? Object.keys(rows[0]) : [],
            rows: rows.map((r) =>
              Object.values(r).map((v) =>
                typeof v === "bigint" ? Number(v) : v,
              ),
            ),
          },
        }))
        .catch((e) => ({ err: (e?.name ?? "Error").replace(/Error$/, "") }));
    }
    if (op === "refusal_shape") {
      try {
        mod.read(join(repoRoot, aCase.input.fixture));
      } catch (e) {
        return { ok: refusalShape(e, e instanceof mod.Ags4Error) };
      }
      return { ok: null };
    }
    if (op.startsWith("refuse_"))
      return { ok: nodeRefusal(mod, aCase, repoRoot) };
    if (op in LIBRARY_DOORS)
      return { ok: nodeRefusal(mod, libraryCase(aCase), repoRoot) };
    if (op === "registry_abbreviations") {
      // Only the knobs the case sets are passed, so an absent one exercises
      // this surface's own default rather than one restated here.
      const shape = aCase.input?.shape;
      try {
        return {
          ok: mod.registry.abbreviations(
            aCase.input?.edition ?? undefined,
            shape == null ? undefined : { shape },
          ),
        };
      } catch (e) {
        return { err: (e?.name ?? "Error").replace(/Error$/, "") };
      }
    }
    return null;
  };
  return collect("node", mod.engineFingerprint(), cases, observe);
}

// --- refusal cases (#1372) --------------------------------------------
//
// Each leg reports `{refused, kind, exit_code}` in the facade's vocabulary
// (#1360). The mapping is by error CLASS, the thing a caller can catch, so a
// class that stands for two facade kinds reports the one it is named for and
// the comparator shows the split. `MergeConflictError` carries its own `kind`.

/** The file verbs' value ops, and the refusal door a library leg drives for
 *  one (#1440): `library_door` in xcheck_shared.rs, which the comparator reads.
 *  A library's return value is not a launcher's rendering of it, so these legs
 *  report the call's outcome, compared on refusal kind and exit code.
 *  `tests/test_xcheck_library_doors.py` holds this copy to that one. */
const LIBRARY_DOORS = {
  read_json: "refuse_read",
  read_csv: "refuse_read",
  validate_json: "refuse_validate",
  validate_ndjson: "refuse_validate",
  diff_json: "refuse_diff",
  merge_out: "refuse_merge",
  merge_json: "refuse_merge",
  fix_dest: "refuse_fix",
  fix_json: "refuse_fix",
};

/** A value case in the shape its refusal door reads. The launcher-only inputs
 *  are left behind: `flags`, `as` and `out` change what a launcher prints or
 *  where it writes, never whether the library call refuses. */
function libraryCase(aCase) {
  const inp = aCase.input;
  const input = {};
  for (const k of ["fixture", "group", "files"])
    if (k in inp) input[k] = inp[k];
  if ("base" in inp) input.files = [inp.base, inp.rev];
  const opts = { ...(inp.opts ?? {}) };
  if ("on_type_clash" in inp) opts.on_type_clash = inp.on_type_clash;
  if (Object.keys(opts).length) input.opts = opts;
  return { ...aCase, op: LIBRARY_DOORS[aCase.op], input };
}

/** Node's error classes → the facade's `ErrorKind` tokens. */
const NODE_KIND = {
  FileNotFoundError: "io",
  NotAgs4Error: "not_ags4",
  UnsupportedEditionError: "unsupported_edition",
  BadDictError: "bad_dict",
  StaleCertError: "stale_cert",
  WorldCheckRequiresSourceError: "world_check_requires_source",
  NoProjError: "no_proj",
  // The base class, raised for a refusal with no class of its own — the
  // facade's `Other`, whose token is `error`.
  Ags4Error: "error",
};

/** Native tokens with a facade name of their own, by the owner's ruling (#1360). */
const NATIVE_TO_FACADE = { not_utf8: "not_ags4", bad_args: "invalid_argument" };
const facadeToken = (kind) => NATIVE_TO_FACADE[kind] ?? kind;

const NOT_REFUSED = { refused: false, kind: null, exit_code: null };

/** The attributes a refusal might carry, in every host's spelling: which of
 *  them a thrown refusal has is its shape (`REFUSAL_FIELDS` in emit_py.py). */
const REFUSAL_FIELDS = ["exit_code", "exitCode", "kind"];

/** What a surface throws for a file it refuses, as a caller catching it sees
 *  it, for the `refusal_shape` op (#1440): the class, whether it is the
 *  surface's `Ags4Error`, and which of `REFUSAL_FIELDS` it carries. */
function refusalShape(e, isAgs4Error) {
  return {
    class: e?.name ?? typeof e,
    is_ags4_error: isAgs4Error,
    fields: REFUSAL_FIELDS.filter((f) => e?.[f] !== undefined),
  };
}

/** A thrown Node error as a refusal. A class outside laterite's is reported as
 *  itself, never as a guessed token, so the comparator shows what was thrown. */
function nodeRefusalOf(e, mod) {
  let kind;
  if (e instanceof mod.MergeConflictError && e.kind != null)
    kind = facadeToken(e.kind);
  else if (e instanceof mod.Ags4Error)
    kind = NODE_KIND[e.name] ?? `unmapped:${e.name}`;
  else kind = `unmapped:${e?.name ?? typeof e}`;
  return {
    refused: true,
    kind,
    exit_code: Number.isInteger(e?.exitCode) ? e.exitCode : null,
  };
}

/** A typed cell in the `read_typed` op's shared JSON (#1443): a `Date` as
 *  `YYYY-MM-DDTHH:MM:SS` with a fraction only when it has one. A whole number
 *  is already written as an integer (`xcheck_shared.rs` says why). */
function typedValue(v) {
  if (v instanceof Date) {
    const [head, frac] = v.toISOString().replace("Z", "").split(".");
    const kept = (frac ?? "").replace(/0+$/, "");
    return kept ? `${head}.${kept}` : head;
  }
  return v ?? null;
}

/** One instance of the typed graph, as the `read_typed` op writes it: its
 *  own fields are the cells, its non-empty arrays the child lists, each under
 *  the code its rows' class carries. Read off the classes, never the native
 *  tree. */
function typedNode(inst) {
  const cells = {};
  const children = {};
  for (const [key, value] of Object.entries(inst)) {
    if (Array.isArray(value)) {
      if (value.length)
        children[value[0].constructor.code] = value.map(typedNode);
    } else {
      cells[key] = typedValue(value);
    }
  }
  return { group: inst.constructor.code, cells, children };
}

/** The report in the op's snake_case spelling. */
function typedReport(report) {
  return Object.fromEntries(
    Object.entries(report).map(([code, d]) => [
      code,
      {
        headings_not_in_dictionary: d.headingsNotInDictionary,
        nulled_cells: d.nulledCells,
        merged_rows: d.mergedRows,
        orphans: d.orphans,
      },
    ]),
  );
}

/** The case's options in Node's camelCase spelling. */
function nodeOpts(opts, repoRoot) {
  const o = {};
  if (opts.dict_version != null) o.dictVersion = opts.dict_version;
  if (opts.dictionary != null) o.dictionary = join(repoRoot, opts.dictionary);
  if (opts.dict_replace) o.dictReplace = true;
  if (opts.on_type_clash != null) o.onTypeClash = opts.on_type_clash;
  if (opts.on_missing_tran != null) o.onMissingTran = opts.on_missing_tran;
  if (opts.on_code_case != null) o.onCodeCase = opts.on_code_case;
  if (opts.encoding != null) o.encoding = opts.encoding;
  return o;
}

/** `refuse_read` asks for the named group's rows too: Node opens a file and
 *  refuses a broken group when its rows are read. */
function nodeRefusal(mod, aCase, repoRoot) {
  const inp = aCase.input;
  const opts = nodeOpts(inp.opts ?? {}, repoRoot);
  try {
    if (aCase.op === "refuse_read") {
      const f = mod.read(
        join(repoRoot, inp.fixture),
        opts.encoding != null ? { encoding: opts.encoding } : undefined,
      );
      if (inp.group != null) f.table(inp.group);
    } else if (aCase.op === "refuse_validate") {
      mod.validate(join(repoRoot, inp.fixture), opts);
    } else if (aCase.op === "refuse_merge") {
      mod.merge(
        inp.files.map((p) => join(repoRoot, p)),
        opts,
      );
    } else if (aCase.op === "refuse_fix") {
      mod.fix(join(repoRoot, inp.fixture), opts);
    } else if (aCase.op === "refuse_diff") {
      const [a, b] = inp.files.map((p) => join(repoRoot, p));
      mod.diff(a, b, opts);
    } else if (aCase.op === "refuse_certify") {
      const f = mod.read(
        join(repoRoot, inp.fixture),
        opts.encoding != null ? { encoding: opts.encoding } : undefined,
      );
      f.certifyBytes(opts);
    } else {
      throw new Error(`emit_js: no node door for op ${aCase.op}`);
    }
  } catch (e) {
    if (String(e?.message).startsWith("emit_js:")) throw e;
    return nodeRefusalOf(e, mod);
  }
  return NOT_REFUSED;
}

/** The browser engine takes bytes, never a path, so every input is read here
 *  and handed over; a case that names a path it cannot read is one the case
 *  file excuses in `cannot_run`. `validate` reports its refusal in
 *  `report.error` and every other verb throws a plain `Error`; both carry the
 *  facade's kind and exit code (#1298), read here as given, never mapped. */
function wasmRefusal(glue, aCase, repoRoot) {
  const inp = aCase.input;
  const opts = inp.opts ?? {};
  const bytes = (p) => readFileSync(join(repoRoot, p));
  try {
    if (aCase.op === "refuse_read") {
      const ds = glue.read(bytes(inp.fixture), opts.encoding ?? undefined);
      if (inp.group != null) ds.rows_json(inp.group);
    } else if (aCase.op === "refuse_fix") {
      // The browser's fix door: `compute_fixes` refuses what `fix` refuses
      // elsewhere (#1382).
      const o = {};
      if (opts.dict_version != null) o.dictVersion = opts.dict_version;
      if (opts.encoding != null) o.encoding = opts.encoding;
      glue.compute_fixes(bytes(inp.fixture), o);
    } else if (aCase.op === "refuse_diff") {
      const o = {};
      if (opts.dict_version != null) o.dictVersion = opts.dict_version;
      if (opts.encoding != null) o.encoding = opts.encoding;
      const [a, b] = inp.files.map(bytes);
      glue.diff(a, b, o);
    } else if (aCase.op === "refuse_certify") {
      // The browser mints from bytes and takes its clock from the caller.
      const o = { checkedAt: new Date().toISOString() };
      if (opts.dict_version != null) o.dictVersion = opts.dict_version;
      if (opts.encoding != null) o.encoding = opts.encoding;
      if (opts.dictionary != null) o.dictionary = bytes(opts.dictionary);
      if (opts.dict_replace) o.dictReplace = true;
      glue.certify(bytes(inp.fixture), o);
    } else if (aCase.op === "refuse_validate") {
      const o = {};
      if (opts.encoding != null) o.encoding = opts.encoding;
      if (opts.dict_version != null) o.dictVersion = opts.dict_version;
      if (opts.dictionary != null) o.dictionary = bytes(opts.dictionary);
      if (opts.dict_replace) o.dictReplace = true;
      const report = glue.validate(bytes(inp.fixture), o);
      if (report.error != null) {
        return {
          refused: true,
          kind: report.error.kind ?? null,
          exit_code: Number.isInteger(report.error.exit_code)
            ? report.error.exit_code
            : null,
        };
      }
    } else if (aCase.op === "refuse_merge") {
      const o = {};
      if (opts.on_type_clash != null) o.onTypeClash = opts.on_type_clash;
      if (opts.on_missing_tran != null) o.onMissingTran = opts.on_missing_tran;
      if (opts.on_code_case != null) o.onCodeCase = opts.on_code_case;
      if (opts.dict_version != null) o.dictVersion = opts.dict_version;
      if (opts.encoding != null) o.encoding = opts.encoding;
      const [a, b, ...rest] = inp.files.map(bytes);
      if (rest.length)
        throw new Error("emit_js: the browser merge takes two inputs");
      glue.merge(a, b, o);
    } else {
      throw new Error(`emit_js: no browser door for op ${aCase.op}`);
    }
  } catch (e) {
    if (String(e?.message).startsWith("emit_js:")) throw e;
    return {
      refused: true,
      kind: typeof e?.kind === "string" ? e.kind : null,
      exit_code: Number.isInteger(e?.exitCode) ? e.exitCode : null,
    };
  }
  return NOT_REFUSED;
}

/** The two knobs the build legs share, in each surface's own spelling.
 *
 * Node and wasm take the SAME object shape here, which is the point: the case
 * manifest states one transmission and both doors must reproduce the same
 * bytes from it. `null` when the case sets no options, so the default-path
 * cases keep exercising the defaults. */
function buildOpts(aCase) {
  const o = aCase.input?.build_opts;
  if (o == null) return undefined;
  return {
    synthesiseMetadata: Boolean(o.synthesise_metadata),
    ...(o.tran ? { tran: o.tran } : {}),
  };
}

async function runWasm(cases, repoRoot) {
  const glue = await import(
    new URL("../../web/src/wasm/ags4_wasm.js", import.meta.url)
  );
  const wasmBytes = readFileSync(
    new URL("../../web/src/wasm/ags4_wasm_bg.wasm", import.meta.url),
  );
  await glue.default({ module_or_path: wasmBytes });
  const observe = (aCase) => {
    if (aCase.op === "group_codes") {
      // The groups a read hands back, for the `group_codes` op (#1441).
      try {
        return {
          ok: glue
            .read(readFileSync(join(repoRoot, aCase.input.fixture)))
            .group_codes(),
        };
      } catch (e) {
        return { err: (e?.message ?? "Error").split("\n")[0] };
      }
    }
    if (aCase.op === "refusal_shape") {
      try {
        glue.read(readFileSync(join(repoRoot, aCase.input.fixture)));
      } catch (e) {
        // The browser package exports no error class to be one of.
        return { ok: refusalShape(e, false) };
      }
      return { ok: null };
    }
    if (aCase.op.startsWith("refuse_"))
      return { ok: wasmRefusal(glue, aCase, repoRoot) };
    if (aCase.op in LIBRARY_DOORS)
      return { ok: wasmRefusal(glue, libraryCase(aCase), repoRoot) };
    if (aCase.op === "build_typed") {
      const build = aCase.input?.build;
      if (build == null) return null;
      try {
        // wasm's build_ags4 takes the groups_json string DIRECTLY — the same
        // {code, headings, units?, types?, rows} shape the manifest carries —
        // then ONE named options object.
        return {
          ok: glue.build_ags4(JSON.stringify(build), buildOpts(aCase)).text,
        };
      } catch (e) {
        return { err: (e?.message ?? "Error").split("\n")[0] };
      }
    }
    if (aCase.op === "build_unchecked_typed") {
      const build = aCase.input?.build;
      if (build == null) return null;
      try {
        // The judge-free door (#883): same groups_json, raw Uint8Array back —
        // bytes as the universal output form is what lets it exist in a
        // browser at all. Decode without translation (#940).
        return {
          ok: Buffer.from(
            glue.build_ags4_unchecked(JSON.stringify(build)),
          ).toString("utf8"),
        };
      } catch (e) {
        return { err: (e?.message ?? "Error").split("\n")[0] };
      }
    }
    return null;
  };
  return collect("wasm-engine", glue.engine_fingerprint(), cases, observe);
}

// `engine` is the digest of the rules this leg is ACTUALLY running, asked of the
// artifact rather than assumed from the tree. Both JS legs read a built artifact —
// `node` the napi addon, `wasm-engine` a wasm-pack output — either of which can be
// stale while every case still matches, because a stale engine and a current one
// usually agree. Without this the run would report N-way identity across a surface
// compiled some time ago; the comparator holds it to the authority's.
async function collect(leg, engine, cases, observe) {
  const observations = {};
  for (const aCase of cases) {
    if (!aCase.legs.includes(leg)) continue;
    // Awaited: a door that answers asynchronously (Node's `sql`) hands back
    // a promise, and the rest hand back their observation.
    const obs = await observe(aCase);
    if (obs != null) observations[aCase.id] = obs;
  }
  return { schema: 1, leg, engine, cases: observations };
}

const RUNNERS = { node: runNode, "wasm-engine": runWasm };

function parseArgs(argv) {
  const opts = {
    out: "output/xcheck",
    cases: "rust-packages/laterite-ags4-xcheck/cases",
    repoRoot: ".",
    prSubset: false,
    legs: [],
  };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--out") opts.out = argv[++i];
    else if (argv[i] === "--cases") opts.cases = argv[++i];
    else if (argv[i] === "--repo-root") opts.repoRoot = argv[++i];
    else if (argv[i] === "--pr-subset") opts.prSubset = true;
    else if (argv[i] === "--leg") {
      const leg = argv[++i];
      if (!(leg in RUNNERS)) throw new Error(`unknown leg: ${leg}`);
      opts.legs.push(leg);
    } else throw new Error(`unknown arg: ${argv[i]}`);
  }
  return opts;
}

async function main() {
  const {
    out,
    cases: casesDir,
    repoRoot,
    prSubset,
    legs,
  } = parseArgs(process.argv.slice(2));
  const cases = loadCases(casesDir, prSubset);
  mkdirSync(out, { recursive: true });
  for (const [leg, run] of Object.entries(RUNNERS)) {
    if (legs.length && !legs.includes(leg)) continue;
    try {
      const payload = await run(cases, repoRoot);
      const path = join(out, `${payload.leg}.json`);
      writeFileSync(path, JSON.stringify(payload, null, 2));
      console.error(
        `${payload.leg}: ${Object.keys(payload.cases).length} cases -> ${path}`,
      );
    } catch (e) {
      if (legs.length) throw e;
      console.error(`leg unavailable — skipping (${e.message.split("\n")[0]})`);
    }
  }
}

await main();
