# Wayfinder inventory (#1429)

Scope: what exists on `main` (4dc3af3a) for the conformance, query builder and typed read designs, and what each piece leaves out. Every claim cites `path:line` on that commit. Source is primary: code, workflows, JSON. Counts of cases, classes and files are left out on purpose; where a count matters, the instrument that prints it is named.

Surface names used below:

| Short name | Meaning |
|---|---|
| Rust binary | `lat` from `laterite-cli`, leg `cli-native` |
| Wheel lat | `python -m laterite._cli`, leg `cli-uvx` |
| Node lat | `node bin.mjs`, leg `cli-npx` |
| Python lib | `import laterite`, leg `python` (and `python-compat` for the drop-in shim) |
| Node lib | the napi addon plus the TS layer, leg `node` |
| Browser wasm | `laterite-ags4-wasm`, leg `wasm-engine` (engine only, not the web app) |
| Rust crate | the `laterite` facade (leg `rust-facade`) and the leaf crates (leg `rust-leaf`) |

---

## 1. Cross-surface checks

### 1.1 xcheck (the output-value gate)

What it is. A manifest of cases (`rust-packages/laterite-ags4-xcheck/cases/*.json`) is pushed through per-surface emitters. Each emitter writes one observation file per leg. A comparator then does JSON value equality with zero normalisation (`rust-packages/laterite-ags4-xcheck/src/bin/xcheck.rs:12-19`).

Pieces:

- Case schema: `op`, `input`, `legs`, `invariants`, `equivalent_to`, `expect`, `cannot_run`, `pr` (`rust-packages/laterite-ags4-xcheck/src/xcheck_shared.rs:44-79`).
- Authority leg `rust-leaf` drives the shared emit/format leaves directly, not a binding (`xcheck_shared.rs:18-21`, `rust-packages/laterite-ags4-xcheck/Cargo.toml:36-39`).
- Facade leg `rust-facade` drives the published `laterite` crate, for refusal cases only (`xcheck_shared.rs:23-25`, `Cargo.toml:41-45`).
- Python emitter writes `python` and `python-compat` (`tools/xcheck/emit_py.py:1-14`).
- JS emitter writes `node` and `wasm-engine` (`tools/xcheck/emit_js.mjs:1-12`). The wasm leg joins only the build direction and refusals, because the engine has no byte-faithful re-emit door (`emit_js.mjs:6-10`). The TypeScript above the wasm (validator client, fix preview) is explicitly not gated (`emit_js.mjs:8-9`).
- CLI emitter runs the three `lat` programs as subprocesses in a fresh temp dir (`tools/xcheck/emit_cli.py:1-12`), mainly to see filesystem side effects such as the name `lat fix` writes. Launchers are resolved at `emit_cli.py:39-53`.

Comparison rules.

- Output cases: N-way equality across the legs a case lists, then equality against `rust-leaf`, then spec invariants such as `emit_reparses` (`xcheck.rs:6-11`).
- Refusal cases (`refuse_*`) are not compared to the authority column. Each leg is held to the case's own `expect` through what it can report (`xcheck.rs:21-22`, `xcheck_shared.rs:50-58`). Libraries (facade, Python, Node, wasm-engine) are compared on error kind and exit code. The three `lat` programs are compared on exit code only (`xcheck.rs:64-91`).
- A refusal case must account for all seven refusal legs, in `legs` or `cannot_run` (`xcheck.rs:75-83`, `xcheck_shared.rs:60-67`).
- Anti-rot switches `--require-legs all` and `--require-engines all` turn a missing leg or an unreported engine fingerprint into a failure (`xcheck.rs:25-30`, `xcheck.rs:303-325`, `xcheck.rs:351-460`). The value allowlist re-points a case at a second pinned value, never mutes one, and fails when an entry goes stale (`xcheck-allow.json:2-3`).

Which ops and legs (from the case files, not counts):

- Build direction (`build_typed`, `build_unchecked_typed`): `rust-leaf`, `python`, `node`, `wasm-engine` (`cases/build.json`).
- Re-emit, numeric, Excel round trip, registry abbreviations: `rust-leaf`, `python`, `node` (`cases/emit.json`, `numeric.json`, `registry.json`). Some `excel_roundtrip` cases are Python only (`cases/emit.json:24`, `cases/numeric.json:16`).
- Drop-in typed emit: `rust-leaf`, `python-compat` (`cases/compat.json:20,39`).
- File verbs through the three launchers only: `read`, `validate`, `fix`, `diff`, `merge`, `pack`, `unpack`, `rules` (`cases/read.json`, `validate.json`, `cli.json`, `diff.json`, `merge.json`, `pack.json`, `unpack.json`, `rules.json`).
- Refusals (`refuse_read/validate/merge/fix/diff/certify`): all seven refusal legs, with a few cases lacking `wasm-engine` (`cases/refusal.json`). Every refusal case is tagged `pr: true`; no other case file is.

When it runs.

- Per PR, the `pr: true` subset only. Producers are `build-ext` (python, cli-native, cli-uvx; `.github/workflows/ci.yml:1014-1018`), `node` (node, cli-npx; `ci.yml:1114-1118`) and `ts-lint` (wasm-engine; `ci.yml:1371-1373`). The `compliance` job adds the two Rust legs and runs the comparator with `--require-legs all --require-engines all --pr-subset` (`ci.yml:1632-1641`). The job prints how many cases it skipped (`xcheck_shared.rs:76-92`, `xcheck.rs:36-39`).
- The `compliance` job is path-gated by a `changes` filter: `rust-packages/**`, `packages/**`, `tools/compliance/**`, `tools/xcheck/**`, `xcheck-allow.json`, the workflow itself (`ci.yml:341-361`). On a PR that touches none of those it is skipped.
- Nightly, all cases, on GitHub-hosted runners, in job `output-values` (`.github/workflows/nightly.yml:1312`, steps at `nightly.yml:1356-1372`). Schedule is daily (`nightly.yml:30-31`).

What it does not look at.

- The browser app (TypeScript above the wasm, web workers, duckdb-wasm query layer): not gated (`emit_js.mjs:8-9`).
- The DuckDB extension: not a leg. It has its own read-only parse check (1.6 below).
- `read_typed` and Arrow output shape: declared excluded in `modality.json` (`modality.json`, `xcheck_coverage` rows `read_typed`, `read-output-view`, `read-output-arrow`).
- `lock`: excluded because the ciphertext is nondeterministic (`modality.json`, `xcheck_coverage` row `transport-lock`).
- `edit-group`, `censor`, `cert-input`: marked `wanted`, so no case exists (`modality.json`, `xcheck_coverage` rows).
- Query surfaces (`sql`, `at`, `query`, `connection`): no capability row and no case. The `capabilities` list in `modality.json` has no `sql` or `query` capability.
- Human-readable CLI output: not compared here (that is the content gate, 1.2).
- Python compares only a subset of ops: no `validate`, `read`, `diff`, `merge`, `fix` value cases run on the Python lib, Node lib or wasm legs. Those verbs are held only through the three launchers, which wrap the same Rust engine, so a binding-level error in the library surface for those verbs is not value-compared. Refusal kinds are the exception.

### 1.2 Launcher content gate (`tools/xcheck/check_cli_content.py`)

What it compares. The human-readable text of the three `lat` programs, parsed into a facts dict per launcher and compared (`tools/xcheck/check_cli_content.py:1-12`). Layout is free, content is bound (`ags-wiki/design/dec-launcher-contract.md`, cited at `check_cli_content.py:3`).

Surfaces: Rust binary, wheel lat, Node lat only. It reuses `emit_cli.py`'s launcher resolution (`check_cli_content.py:34-36`, import at `check_cli_content.py:41`).

Scope is printed in its own docstring (`check_cli_content.py:16-39`): human forms of `validate`, `diff`, `fix`; refusal lines for flag values, repeated flags, flag pairs, missing input, unreadable rows, and groups that repeat a heading; `read` beside a repeated-heading group; the workbook `excel --recover-duplicate-headings` writes; `--encoding`, `--groups`, `--truncate-excess-fields`, `fix --only/--exclude/--risky`, stdin `-`, `--out` confirmation lines, `merge --json` under a custom dictionary, `merge --mode`, and the line a transport verb fails with.

Not read, by its own statement (`check_cli_content.py:36-39`): what `pack`, `unpack`, `lock`, `unlock` print on success (the line carries a time), and the other verbs' human facts, which have no extractor yet.

When it runs: nightly only, as a step of `output-values` (`nightly.yml:1374-1377`) with `--require-legs all`. It does not run on PRs (no match in `ci.yml`).

Blind spots: no library surface; machine forms are left to xcheck; per-verb extractors are hand-written, so a verb with no extractor is invisible.

### 1.3 CI `compliance` job (four-surface findings gate)

What it compares. The validator findings for python-ags4's own test files across `rust`, `python-laterite`, `node`, `wasm` as full tuples (rule, line, group, message, field index) in a count-sensitive multiset, plus the engine fingerprint and version (`rust-packages/laterite-ags4-compliance/src/main.rs:1-47`, surfaces list at `main.rs:41-43`). A second leg reconciles the canonical laterite floor with python-ags4's rule-label floor through `laterite_ags4_parity::classify` (`main.rs:23-27`). The workflow comment says that second leg "stays out" of the PR job (`ci.yml:1569-1571`).

Producers: `tools/compliance/emit_python.py`, `emit_js.mjs`, `emit_duckdb.py`, and the Rust `emit-rust` bin (`ci.yml:1613-1617`). Fixtures: the vendored python-ags4 test files (`ci.yml:57`).

When: per PR, path-gated (`ci.yml:341-361`, job at `ci.yml:1583-1600`). The same job also hosts the xcheck PR subset (1.1).

Blind spots: only validation findings, only on python-ags4's own fixtures. No read output, no fix, no emit, no CLI. DuckDB is outside the identity set: it is not in the `LATERITE` list (`main.rs:41-43`).

### 1.4 `modality.json` and `tools/gen_modality.py`

What it is. A register of every capability by surface by I/O form (path, text, bytes, file-like, handle, stdin, cert, value; file, bytes, text, handle, value, table, stdout), each tri-stated present, absent or divergent, with a verdict for each gap (`tools/gen_modality.py:1-8`, `modality.json` `forms`, `surfaces`, `capabilities`). Surfaces and how each is reflected: python `probe+inspect`, node `ts-parse`, rust `public-api-snapshot`, cli `documentation`, browser `orphan-guard`, duckdb `manifest-cross-check` (`modality.json`, `surfaces`).

Checks that read it.

- `gen_modality.py --check` renders the wiki page and two docs tables and fails if they are stale (`gen_modality.py:21-27`, `gen_modality.py:44-49`). It runs in `repo-gates` on PRs (`ci.yml:426`), in nightly (`nightly.yml:1552-1553`) and in `wiki-lint.yml:189-190`.
- `packages/laterite/tests/test_modality_parity.py` reflects the live Python, Node (by parsing TS), wasm exports and Rust facade against the register, both directions (`test_modality_parity.py:1-56`). Its Python half runs executable probes. It also checks `xcheck_coverage` against the case manifest both ways (`test_modality_parity.py:1070-1137`).
- The same-bytes-same-answer gates `test_modality_output_parity.py` and `modality-output-parity.test.ts` (`packages/laterite/tests/test_modality_output_parity.py:1-24`, `rust-packages/laterite-node/test/modality-output-parity.test.ts:1-20`).

When: the pytest and vitest ones run in the `python` and `node` PR jobs (`ci.yml:1891`, `ci.yml:1144`). The drift check runs per PR, nightly and in wiki lint.

Blind spots. It asks whether a door is offered, not whether two doors agree (stated in `modality.json` `excluded_axes`, axis `output-value-agreement`). It excludes async-vs-sync, streaming input and frame-shaping knobs (`modality.json` `excluded_axes`). The CLI and the DuckDB cell contents are hand-authored (`test_modality_parity.py:44-56`). It has no `sql` or `query` capability, so the query builder is outside it.

### 1.5 `surface-census.json` and `tools/gen_census.py`

What it compares. Each launcher reflects its own parser (clap for the Rust binary, argparse for the wheel, the `HANDLERS` table for Node) and dumps verbs, args and possible values as JSON. The Rust binary is the authority (`tools/gen_census.py:22-36`). `surface-census.json` records all three answers plus hand-maintained `divergences`, each needing a verdict and reason (`surface-census.json`, `_comment`). The committed `divergences` list is empty on main.

Surfaces: the three `lat` programs only.

When: per PR, split across two jobs. The `python` job runs `gen_census.py --check` over the Rust binary and the wheel (`ci.yml:1835-1849`). The `node` job runs `rust-packages/laterite-node/test/census.test.ts`, which asserts the Node answer equals the committed entry (`rust-packages/laterite-node/test/census.test.ts:1-10`, design at `gen_census.py:46-56`).

Blind spots: the existence and spelling of verbs and flags, not behaviour. It cannot see a library surface. No single job builds all three launchers, so the committed file is the shared contract (`gen_census.py:39-47`).

### 1.6 Parity gate (python-ags4 oracle)

What it compares. python-ags4's own test suite, shimmed to `laterite.compat`. The contract is the failing set by identity (`parity-known-failures.json`), not a count; a fixture entry that now passes is also red (`tools/check_parity.py:1-30`). `total_tests` is pinned so an empty collection cannot read as clean (`check_parity.py:24-28`).

Surface: Python only, the drop-in `laterite.compat` (`tools/run_python_ags4_tests.sh:1-10`).

When: weekly cron (`parity.yml:27-33`), manual dispatch, and per PR gated by a `compat` path filter that lists the validator, parse, core, `laterite-py` and the Python package (`parity.yml:100-111`). Two sibling jobs run only on the schedule: `upstream-pin` (has PyPI moved past the pin) and `dropin-surface`, which compares upstream's public callables by name (`parity.yml:116-125`, `parity.yml:160-170`, `tools/check_dropin_surface.py:1-30`).

Blind spots. Name coverage is not placement (the script's own note, `check_dropin_surface.py`, final docstring paragraph). Behaviour is checked only where upstream's tests reach. No Node, no wasm, no CLI.

### 1.7 Other checks that compare surfaces

| Check | What it compares | Surfaces | When |
|---|---|---|---|
| `test_cross_surface_parity.py` | Names of behavioural knobs per verb, Python via `inspect`, Node via TS option interfaces, wasm via `WasmOptions::KEYS` (`packages/laterite/tests/test_cross_surface_parity.py:1-30`) | Python lib, Node lib, browser wasm | per PR (python job) |
| `test_free_chained_parity.py` | Free function vs fluent method args inside Python (`test_free_chained_parity.py:1-20`) | Python lib | per PR |
| `test_error_domain_parity.py` | Error kind to exit code table is single-sourced in the Rust producer; bindings must not hold a local literal (`test_error_domain_parity.py:1-8`) | Python, Rust bindings | per PR |
| `test_editions_single_source.py`, `test_encoding_single_source.py`, `test_engine_identity.py` | One edition set, one encoding resolver, engine fingerprint is well formed (headers at each file's lines 1-25) | Python lib and launchers | per PR |
| `nightly.yml` `docs-vs-released-duckdb` | DuckDB `read_ags()` key set equals the core reader's, via `emit_duckdb.py` plus the `duckdb-parse-check` bin (`nightly.yml:1240-1288`, `rust-packages/laterite-ags4-compliance/src/bin/duckdb_parse_check.rs`) | DuckDB extension vs core | nightly |
| `tools/release/check-wasm-tier1.mjs`, `check-wasm-slim.mjs` | Wasm export names and size ceilings (they carry `EXPECTED_FUNCTIONS`) | Browser wasm | release and CI |
| `tools/check_public_api.py` | Rendered public API of publish-set crates against a snapshot (`tools/check_public_api.py:1-30`) | Rust crate | per PR |
| `tools/check_duckdb_manifest.py` | modality duckdb verbs vs the extension's `functions.json` (`test_modality_parity.py:36-45`) | DuckDB | per PR (`repo-gates`) |
| `tools/gen_doc_outputs.py --check` | Docs example outputs re-run on `--surface python --surface cli` (`ci.yml:1820-1830`) | Wheel, Rust binary | per PR |

### 1.8 Where the repeated-heading detection copies live today

The test is "a HEADING row names a heading twice", AGS4 Rule 7. The canonical predicate is `repeated_heading` in `rust-packages/laterite-ags4-core/src/ags4_codec.rs:463`. The recovery rename is `suffix_repeated_headings` in `rust-packages/laterite-ags4-parse/src/lib.rs:619`.

Copies of the predicate (logic, not message):

| Where | How | Cite |
|---|---|---|
| core codec | the canonical `repeated_heading`, `HashSet` based | `rust-packages/laterite-ags4-core/src/ags4_codec.rs:463-471` |
| core codec | resolves a heading list under the policy `Error` or `Recover` | `ags4_codec.rs:630-650` |
| Rust facade | calls the core fn | `rust-packages/laterite/src/ags4/mod.rs:574` |
| PyO3 | calls the core fn, trimming first | `rust-packages/laterite-py/src/lib.rs:1692-1703`, also `lib.rs:1610` |
| napi | calls the core fn | `rust-packages/laterite-node/src/lib.rs:164`, `lib.rs:243-254` |
| browser wasm | its own `repeated_heading`, an O(n²) `contains` scan, because core is an optional dependency there | `rust-packages/laterite-ags4-wasm/src/read.rs:514-520`, dependency at `rust-packages/laterite-ags4-wasm/Cargo.toml:116` |
| Python `read_typed` | own loop over `seen` | `packages/laterite/python/laterite/ags4.py:81-90` |
| Rust binary | consumes the codec error | `rust-packages/laterite-cli/src/commands/read.rs:139`, `commands/excel.rs:183` |
| Wheel lat | asks the native reader for `refused` | `packages/laterite/python/laterite/_cli.py:1833-1850` |
| validator | Rule 7 finding and the risky fix `RenameDuplicateHeading` (a separate detection path, on the file text) | `rust-packages/laterite-ags4-validator/src/rules/dictionary.rs:225`, `fixes.rs:118`, `fixes.rs:409` |
| dictionary loaders | duplicate heading in a dictionary, a different thing | `rust-packages/laterite-ags4-reference/src/dict_read.rs:117`, `overlay.rs:330` |

Copies of the refusal sentence (the text, held equal only by tests):

- Rust binary `read`: `rust-packages/laterite-cli/src/commands/read.rs:139-150`; `excel`: `commands/excel.rs:183-192`.
- Browser wasm: `rust-packages/laterite-ags4-wasm/src/read.rs:524-545`.
- Python lib: `packages/laterite/python/laterite/__init__.py:380-398`.
- Node lib: `rust-packages/laterite-node/ts/ags4-file.ts:240-270`.
- Core error text: `rust-packages/laterite-ags4-core/src/error.rs:15-27`.
- The wheel and Node launcher repeat the Rust binary's sentence, "held equal by `tools/xcheck/check_cli_content.py`" (`rust-packages/laterite-cli/src/commands/read.rs:136-138`). That gate reads `read`, and `excel` is read too (`check_cli_content.py:19-24`).

Where the library sentence is checked: `refuse_read` xcheck cases compare kind and exit code, not words (`xcheck_shared.rs:50-58`). The library wording is therefore pinned only by each surface's own tests (`packages/laterite/tests/test_repeated_heading_refused.py`, `rust-packages/laterite-node/test/repeated-heading.test.ts`).

### 1.9 Behaviour class by check

Legend: Y covered, p partly or one direction only, n not covered, - not applicable. Columns: X = xcheck, C = launcher content gate, F = compliance findings job, M = modality tests, S = census, P = parity.

| Behaviour class | Rust bin | Wheel lat | Node lat | Python lib | Node lib | Wasm | Rust crate | Checks |
|---|---|---|---|---|---|---|---|---|
| Machine output of file verbs (read, validate, diff, merge, fix, pack, rules) | Y | Y | Y | n | n | n | n | X |
| Human output of file verbs | Y | Y | Y | - | - | - | - | C (listed verbs only) |
| Verb and flag existence | Y | Y | Y | - | - | - | - | S |
| Option names on library verbs | - | - | - | Y | Y | Y | p | M, cross_surface tests |
| Refusal kind and exit code | Y (code) | Y (code) | Y (code) | Y | Y | Y | Y | X |
| Refusal wording | p | p | p | n | n | n | - | C (CLI only, listed refusals) |
| Validation findings on a corpus | Y | n | n | Y | Y | Y | Y | F |
| Build from typed rows | - | - | - | Y | Y | Y | Y | X |
| Re-emit and numeric formatting | - | - | - | Y | Y | n | Y | X |
| Read output values (rows, Arrow, frames) | via CLI | via CLI | via CLI | n | n | n | n | X on launchers only; excluded for libs |
| Typed read (`read_typed`) | - | - | - | n | no door | no door | no door | excluded in `modality.json` |
| Query surface (`sql`, `at`, `query`, `connection`) | - | - | - | n | n | n | - | none |
| Same bytes, different door (path, text, bytes) | - | - | - | Y | Y | n | n | `modality_output_parity` tests |
| python-ags4 behaviour | - | - | - | Y (compat only) | - | - | - | P |
| DuckDB extension read | - | - | - | - | - | - | - | nightly parse check only |

Gaps worth designing against:

1. No cross-surface value check for the query builder at all. `at()` and `sql()` return different shapes by design (Python relation, Node rows or Arrow table), and nothing compares the rows they select for the same predicate.
2. No cross-surface check of typed read, because only Python has it.
3. Library `validate`, `read`, `diff`, `merge`, `fix` are value-checked only through the launchers, not as libraries.
4. Refusal wording on library surfaces is not compared, only kind and exit code. The repeated-heading sentence has independent copies in five languages or files.
5. The PR run covers refusal cases only; every output-value case runs nightly.
6. The content gate is nightly only, so a launcher wording drift reaches `main` before it is seen.

---

## 2. Python query builder and the Node counterpart

### 2.1 Python: where the code is

Everything is in `packages/laterite/python/laterite/__init__.py`. The module header says the package sits on the native extension with a Python-owned in-memory DuckDB (`__init__.py:4`).

### 2.2 `Ags4File` entry points (all return or expose DuckDB objects)

| Member | Signature (abridged) | Returns | Cite |
|---|---|---|---|
| `connection` (property) | none | `duckdb.DuckDBPyConnection`, with all groups registered first | `__init__.py:1189-1195` |
| `sql(query)` | `query: str` | `duckdb.DuckDBPyRelation` (ends the chain) | `__init__.py:1197-1216` |
| `query(sql)` | `sql: str` | `AgsQuery` with `base=sql` | `__init__.py:1247-1253` |
| `at(group, values, *, by=None, strict=False)` | `by: Literal["_id"] | None` | `AgsQuery` with one filter | `__init__.py:1218-1245` |
| `pipe(fn, /, *a, **kw)` | | whatever `fn` returns | `__init__.py:1255-1259` |
| `register(name, frame)` | polars, pandas, pyarrow or arro3 frame | `None`; registers into the engine | `__init__.py:1261-1270` |
| `close()` | | `None`; relations from `sql()` become invalid | `__init__.py:1272-1277` |

### 2.3 `AgsQuery`

- Immutable builder with `__slots__` `_base, _filters, _parent, _predicates, _projection` (`__init__.py:1948-1993`). Every chaining method returns a new `AgsQuery` through `_with` (`__init__.py:1995-2003`).
- Chaining methods: `at(group, values, *, by, strict)` (`__init__.py:2005`), `filter(predicate: str)` (`__init__.py:2224-2230`), `select(*columns: str)` (`__init__.py:2232-2234`), `query(sql: str)` (`__init__.py:2236-2238`), `pipe` (`__init__.py:2240`).
- Two modes share one type. Fan-out mode (from `.at()`): `q[code]`, `q.table`, `q.frames()`, `q.groups`. Single-result mode (from `.query()`): terminals `relation()`, `frame()`, `to_polars()`, `to_pandas()` (`__init__.py:1948-1975`). Mixing raises `TypeError` rather than dropping a filter (`__init__.py:2256-2262`, docstring `__init__.py:1969-1972`).
- Terminal return types:
  - `relation() -> duckdb.DuckDBPyRelation` (`__init__.py:2380-2415`)
  - `frame() -> Any`, the handle's backend, polars or pandas (`__init__.py:2417-2420`)
  - `to_polars() -> pl.DataFrame` (`__init__.py:2422-2425`)
  - `to_pandas() -> Any`, via DuckDB's NumPy `.df()` (`__init__.py:2427-2430`)
  - `__getitem__(code)` returns the handle backend frame (`__init__.py:2340-2368`); `frames() -> dict` (`__init__.py:2372-2378`).
- `.at()` filters are parameterised (`?` params to `IN`). `.filter()` takes a raw SQL fragment, and the docstring says not to interpolate untrusted values (`__init__.py:2224-2230`). The class docstring lists a typed-predicate form as future work (`__init__.py:1976-1980`).
- `at()` does one extra read before a terminal, to warn or raise on values not found (`__init__.py:2040-2058`).

### 2.4 How it uses DuckDB

It does not use the DuckDB relation API for chaining. It composes SQL strings. `relation()` builds one `SELECT {projection} FROM ({base}) AS _q WHERE {at-clause AND predicates}` and hands it to `connection.sql(query, params=...)` (`__init__.py:2402-2415`). The only relation objects are what `connection.sql()` returns at the end. `AgsQuery` never calls `.filter()`, `.project()` or `.join()` on a relation.

Supporting mechanics:

- The connection is `duckdb.connect(":memory:")`, created lazily (`__init__.py:1034-1040`).
- Groups load by `CREATE TABLE "{code}" AS SELECT * FROM "__arrow_{code}"` from a born-typed Arrow table registered through the Arrow capsule, then unregistered (`__init__.py:1046-1062`). The comment says the capsule path is chosen to stay pyarrow-free (`__init__.py:1058`, `__init__.py:1266-1269`).
- `_register_referenced` asks DuckDB for `get_table_names(query)` and loads only the named groups, falling back to all groups when DuckDB refuses (`JOIN ... USING`, several statements, `?` params) (`__init__.py:1068-1093`). This is why `relation()` builds a separate statement for name extraction that carries no `?` params (`__init__.py:2398-2404`).
- A group that repeats a heading is left out of the engine and refused with the shared error when a statement names it (`__init__.py:1095-1115`).
- Materialisation avoids pyarrow: polars via the Arrow capsule, pandas via `.df()` (`__init__.py:1117-1124`). Frame accessors (`table`, `arrow`) do not touch the engine at all (`__init__.py:1150-1170`).
- `ArrowStream` wraps capsule-bearing frames for `register` (`packages/laterite/python/laterite/_frames.py:105`).

### 2.5 Pure Python versus native

| Part | Where |
|---|---|
| `AgsQuery`, SQL composition, `at()` key logic, filter validation, warnings | pure Python (`__init__.py:1948-2450`) |
| DuckDB connection, relation, `get_table_names` | the `duckdb` Python package (required base dep: `packages/laterite/pyproject.toml:56-57`) |
| The typed Arrow table that fills each group | native, `_arrow_table` over `_laterite_native` (`__init__.py:947`) |
| Frame construction | `_frames.py` (`frame_from_arrow`, `materialize`), polars is a base dep |
| Group metadata for `at()` (`headings`, `_parent_of`) | native handle behind Python methods (`__init__.py:910`, `__init__.py:1021`) |

DuckDB is a base dependency so that the pandas path stays pyarrow-free (`CLAUDE.md` dep-shape note; `packages/laterite/pyproject.toml:35-47`).

### 2.6 Node: `Ags4File`, `AgsSubset`, `sql()`, `connection`

All in `rust-packages/laterite-node/ts/`.

- Binding: `@duckdb/node-api`, an optional peer. Peer range `>=1.5.5-0 || >=1.5.6-0 || >=2.0.0-0 || >=2.0.1-0` and marked optional (`rust-packages/laterite-node/package.json:91-98`). Dev dependency `^2.0.0-r.1` (`package.json:100`); the installed copy reports `2.0.0-r.1` (`node_modules/@duckdb/node-api/package.json`, checked in the main checkout). The package itself is `laterite` (`package.json:2-3`).
- Every call to the binding sits in `ts/duckdb.ts` behind a dynamic import, so the base read path never loads DuckDB (`ts/duckdb.ts:1-7`). A missing peer gives an install message (`duckdb.ts:130-140`).
- Everything is async. `sql()` returns `Promise<Row[]>` or `Promise<Table>` with `{ arrow: true }` (`ags4-file.ts:860-863`). `connection` is a getter returning `Promise<unknown>` (`ags4-file.ts:997-1004`). The register says this is only because the binding is async, and treats it as a calling convention, not a modality (`modality.json` `excluded_axes`, axis `async-vs-sync`).
- `AgsSubset` (`ts/subset.ts:362-471`): `at(group, values, opts)` returns a new subset, `groups` getter, `table(code, opts)`, `frames(opts)`. Filters are tuples `[group, by, values]` (`subset.ts:24`). It is a multi-group fan-out only. There is no `query`, `filter`, `select`, `relation`, `frame`, `toPolars` or `pipe` equivalent. Free-form selection is `sql()` with a hand-written `WHERE` (`ags4-file.ts:916-921`).
- `Ags4File.at(group, values, opts)` returns `AgsSubset` (`ags4-file.ts:928-935`). `AgsSubset.table` calls `Ags4File._filteredRows`, which owns the engine and SQL (`ags4-file.ts:1005-1056`, `subset.ts:434-438`).
- `sql()` loads every group that can be a table before running, with no table-name narrowing (`ags4-file.ts:863-885`). Python narrows with `get_table_names`; Node does not. `at()` loads only the one group it reads (`ags4-file.ts:1030-1032`).
- Engine class `DuckEngine` (`duckdb.ts:146-290`): `register` does `CREATE TABLE` then fills with the Appender (`duckdb.ts:190-212`), `query` uses `runAndReadAll(sql, params)` then `getRowObjectsJS()` (`duckdb.ts:216-219`), `queryArrow` wraps the statement in `to_arrow_ipc` from the `arrow` community extension, installing it on first use (`duckdb.ts:224-247`), `persist` attaches a file database (`duckdb.ts:262-285`).
- The module comment gives the reason for the Appender: the "Neo" client has no Arrow bridge, so the born-typed Arrow table cannot be registered, only copied cell by cell (`duckdb.ts:8-14`). `to_arrow_ipc` needs a network install of a community extension, and `at(..., {arrow:true})` and `sql(..., {arrow:true})` therefore fail offline (`subset.ts` docstring on `table`).
- `toDuckdb(path, {groups})` writes a database file (`ags4-file.ts:448-452`); `sql`, `at` and `connection` appear in `modality.json` under `excluded_axes` reasoning only.

### 2.7 What the Node binding could support

From the type definitions of the installed `2.0.0-r.1` (`node_modules/@duckdb/node-api/lib/DuckDBConnection.d.ts`, read in the main checkout):

- Prepared statements: `prepare(sql): Promise<DuckDBPreparedStatement>` (line 43). Laterite does not use them; it passes positional values to `runAndReadAll` (`duckdb.ts:216-217`).
- Named parameters and typed parameters: `runAndReadAll(sql, values?: DuckDBValue[] | Record<string, DuckDBValue>, types?)` (line 29). Laterite uses positional only.
- Streaming: `stream`, `streamAndRead*`, `startStream*` (lines 31-42). Laterite does not stream; `sql()` materialises all rows.
- Statement splitting: `extractStatements(sql)` (line 45).
- Table-name extraction: `getTableNames(query, qualified)` (line 47). This is the same primitive Python uses for narrowing (`__init__.py:1086`), so Node could narrow too.
- Appender, table functions, scalar functions: `createAppender`, `registerTableFunction`, `registerScalarFunction` (lines 48-50).
- Relations: none. A search of the installed `lib/*.d.ts` found no relation type; only `readValue.d.ts` mentions the word in a comment. Python's `relation()` has no direct Node peer. A Node builder would compose SQL strings, as the Python one already does.

Rust-side DuckDB use in the bindings: none. Neither `laterite-py`, `laterite-node` nor `laterite-ags4-wasm` lists a DuckDB crate in its `Cargo.toml` (searched `rust-packages/*/Cargo.toml`; hits are comments in `laterite-ags4-compliance`, `laterite-ags4-perf` and `laterite-ags4-wasm`). The only Rust DuckDB-adjacent code in this tree is the `duckdb-parse-check` bin in `laterite-ags4-compliance` (`Cargo.toml:54-58`), which reads results from the extension and does not link it. The DuckDB extension itself lives in a separate repo (`modality.json`, duckdb cell, cites `../laterite-duckdb/functions.json`).

Browser: a third DuckDB door exists in the web app, `@duckdb/duckdb-wasm` (`web/package.json:52`, `web/src/lib/duck.ts:1-20`). The wasm crate hands it Arrow IPC (`rust-packages/laterite-ags4-wasm/Cargo.toml:88-92`). This is application code, not part of the `laterite` npm or wasm package surface, and no xcheck leg covers it.

### 2.8 Python and Node differences that matter to a shared design

| Aspect | Python | Node |
|---|---|---|
| Start a free-form query | `ags.query(sql)` to `AgsQuery` | none; `await ags.sql(sql)` |
| Chain filters on a free-form query | `.filter(pred)`, `.select(*cols)` | none |
| Key filter | `ags.at(...)` returns `AgsQuery` | `ags.at(...)` returns `AgsSubset` |
| Terminals | relation, frame, polars, pandas, dict of frames | rows or Arrow `Table`, dict of rows |
| Sync or async | sync | async |
| Table-name narrowing in `sql()` | yes, falls back to all | no, loads all non-refused groups |
| Raw engine | `connection`, a `DuckDBPyConnection` | `connection`, a `Promise<unknown>` |
| Register your own frame | `register(name, frame)` | not found (no `register` on `Ags4File` in `ts/ags4-file.ts`) |
| Arrow result | none through the builder; `arrow(code)` is engine-free | needs the `arrow` community extension |

---

## 3. Typed classes

### 3.1 What a typed read produces (Python `read_typed`)

`packages/laterite/python/laterite/ags4.py:93-255`.

- Signature: `read_typed(source=None, *, path, text, data, encoding, truncate_excess_fields) -> Any` (`ags4.py:93-101`). Returns the root PROJ instance (`ags4.py:164-166`, `ags4.py:253-255`). Raises `RuntimeError` when no PROJ row exists (`ags4.py:250-253`).
- Shape: an object graph. Each parent holds child lists under `<child code lower>s`, for example `root.locas` (`ags4.py:130-134`). Edges come from shared KEY headings (`ags4.py:323-331`, algorithm at `ags4.py:1-30`).
- No parent links. `_attach_child` appends to the parent's list and nothing is set on the child (`ags4.py:385-394`). The generated classes have no parent field (`rust-packages/laterite-py/build.rs:118-146`).
- Row dedup: identical raw rows collapse to one instance, first wins (`ags4.py:206-216`). A row whose parent cannot be resolved is built but left out of the tree as an orphan (`ags4.py:228-234`).
- Field types: each heading is cast by `parse_value(cell, h.type)` (`ags4.py:220-223`), which is native, via `_native` (`packages/laterite/python/laterite/ags_types.py:1-60`). Values are Python int, float, bool, datetime or str, or `None`.
- Custom groups become dynamic classes through `laterite.dynamic.get_or_register`, parented to `LOCA`, every heading `OTHER` with the file's declared type, empty padded to `X` (`ags4.py:258-296`, `packages/laterite/python/laterite/dynamic.py:1-35`). Standard groups are the compiled classes (`ags4.py:286-296`).
- Refusals: a repeated heading refuses the whole file here, where `read` refuses only the group (`ags4.py:81-90`, `__init__.py:380-398` with `others=False`). An excess-field row is refused unless truncation is asked for (`ags4.py:64-78`).
- The whole transfer is read into memory. There is no lazy or streaming typed read.
- Node, wasm, the Rust crate, the CLI and DuckDB have no typed read. The register records Node as a gap, "last in the backlog", and the others as absent or by-design (`modality.json`, capability `read_typed`).

### 3.2 Generated versus hand-written

| Piece | Generated? | Source of truth | Cite |
|---|---|---|---|
| PyO3 `#[pyclass]` per group: Option fields, child `Py<PyList>` fields, kwargs `#[new]`, `walk(code)`, `__repr__` | generated at build into `$OUT_DIR/typed_groups.rs` and `include!`d | `union_groups()` from the reference leaf (`ags_dictionary.json`) | `rust-packages/laterite-py/build.rs:1-12`, `build.rs:55-84`, `rust-packages/laterite-py/src/lib.rs:59`, `lib.rs:2504` |
| `rust_type` AGS-type to Rust-type mapping | hand-written, a duplicate | the build script's own copy of `canonical_type` logic; its comment says the two "MUST stay in lockstep" | `build.rs:243-276` (comment at `build.rs:236-241`) |
| Python `.pyi` stubs | generated by `tools/generate_pyi.py`, byte-equality drift test | same dictionary JSON | `tools/generate_pyi.py:1-18`, `packages/laterite/tests/test_pyi_stubs_match_generator.py` |
| `laterite.groups` re-export loop | hand-written, iterates the registry | `laterite.registry.GROUPS` | `packages/laterite/python/laterite/groups.py:1-30` |
| `laterite.registry.GROUPS` | projection of the dictionary, read-only | `ags_dictionary.json` | `packages/laterite/python/laterite/registry.py:136-155` |
| `read_typed` itself and its linkage algorithm | hand-written Python, "a faithful port" of a converter that no longer ships in this wheel | n/a | `ags4.py:1-30` |
| Dynamic classes | hand-written runtime factory | file headings | `dynamic.py` |
| Node typed classes | generated into `ts/typed-graph.generated.ts` by `tools/generate-typed-graph.mjs`; drift test `test/p3-typed-graph.test.ts` | same dictionary JSON | `rust-packages/laterite-node/tools/generate-typed-graph.mjs:1-9`, `:105-155`, `test/p3-typed-graph.test.ts:90-100` |
| Node registry data | generated into `ts/registry.generated.ts` | same | `generate-typed-graph.mjs:55-75` |
| Node `AgsGroup` base | hand-written marker base so `instanceof` works for `buildAgs4` | n/a | `rust-packages/laterite-node/ts/ags-group.ts` |
| Node `tsType` | hand-written, "a port" of `generate_pyi.py`'s type mapping | n/a | `generate-typed-graph.mjs:30-58` |

### 3.3 Node typed graph

- A class per group: `static readonly code`, one nullable field per heading (`string | number | Date | boolean | null`), one array per child group named `<code lower>s`, and a constructor that does `Object.assign(this, init)` (`ts/typed-graph.generated.ts:6-35`, emitter `generate-typed-graph.mjs:118-132`).
- Purpose is building, not reading: `new PROJ({ ..., locas: [new LOCA(...)] })` then `buildAgs4(root)` (`typed-graph.generated.ts:6-9`). There is no populate-from-file door (`modality.json`, `read_typed`, node cell).
- No parent links, no field validation, no dedup, and no case or type checking at construction. Compare Python, where the pyclass constructor rejects unknown kwargs and carries typed `Option<T>` fields (`build.rs:152-160`, `dynamic.py` header).
- Stale comments: `ts/typed-graph.ts:1-2` and `dynamic.py:19` state a smaller group count than the generated output holds. The generated file holds one class per dictionary group, the same as `modality.json` says for Node (`modality.json`, `read_typed` node cell). Treat any count in these comments as untrustworthy.
- Cross-surface check on typed build: xcheck `build_typed` cases run on `rust-leaf`, `python`, `node`, `wasm-engine` (`cases/build.json`). The browser builds from a JSON groups payload, not from classes (`modality.json`, `build` browser cell).

### 3.4 Shared versus per surface

Shared (one definition):

- The dictionary JSON `rust-packages/laterite-ags4-reference/data/ags_dictionary.json` and `union_groups()` (`build.rs:1-12`).
- The type system and `parse_value` in Rust (`ags_types.py:1-6`).
- Parse, codec and repeated-heading predicate in core (1.8).
- The heading-to-field name rule: lowercase in Python (`build.rs:239-241`, `py_name`), original case in Node (`generate-typed-graph.mjs:122-123`). These differ: Python attributes are lowercase, for example `proj_id`, and Node fields keep `PROJ_ID`. This is a per-surface naming split (`build.rs:236-238`, `typed-graph.generated.ts:12-14`).
- Child-list naming `<child code lower>s` in both (`build.rs:104-107`, `generate-typed-graph.mjs:128-129`).

Per surface (three independent generators or hand-writes of the same shape):

- Python: Rust build script plus `generate_pyi.py` plus a hand-written reader.
- Node: a separate Node script, no reader.
- Rust crate: no typed classes (`modality.json`, `read_typed`, rust cell).
- Type mapping is written three times: `build.rs:243-276`, `generate_pyi.py` (`STRING_TYPES`, `_py_type`), `generate-typed-graph.mjs:30-58`. The Node script's comment says it is a port of the Python one (`generate-typed-graph.mjs:30`). Each has its own drift test (`test_pyi_stubs_match_generator.py`, `p3-typed-graph.test.ts`), but nothing compares the three mappings against each other. The `build.rs` copy is held only by a promised "parity probe" (`build.rs:236-241`).

### 3.5 Size of the generated output

Qualitative only. The generated Node typed graph is the largest hand-visible file in `ts/`, bigger than the whole CLI module; the registry data file beside it is larger again (`ls rust-packages/laterite-node/ts`). The Python `.pyi` is the largest file in the Python package directory (`ls packages/laterite/python/laterite`). The PyO3 output is a full struct, constructor and recursive `walk` per group, emitted at build time and not committed (`build.rs:92-188`). A typed-read design that adds a per-group reader on top would multiply the same per-group cost on each surface.

---

## Notes for the designs (not decisions)

- Conformance design: the Python query surface and Node's `sql()`/`at()` have no cross-surface value cases and no `modality.json` capability row. A new check would need a new capability row and new case ops, and the existing `test_xcheck_covered_ops_and_the_case_manifest_agree_both_ways` test (`test_modality_parity.py:1105`) would then require the pairing.
- Query builder design: Python composes SQL text, so a Node builder over `@duckdb/node-api` has the same footing. Node would need `register` of a caller frame and table-name narrowing added to match, and the binding can supply `getTableNames`, `prepare` and named parameters. Streaming is available if a lazy terminal is wanted. No relation object exists on the Node side.
- Typed read design: the readable reference is `ags4.py` (pure Python over native `parse_primitives`). The linkage algorithm lives only there. A Node or Rust version could share it only by moving it into a Rust crate; today it is not in `laterite-ags4-core` (the module header calls the DuckDB converter it was ported from a path "not part of the base wheel", `ags4.py:6-9`).
