#!/usr/bin/env python3
"""The PYTHON legs of the cross-surface OUTPUT-VALUE gate (plan
`output/output-value-gate-plan.md` §2).

In-process `import laterite`. Python exposes MORE THAN ONE door, so this script
writes MORE THAN ONE observation file — one per leg:

  * ``python``         — the library (``laterite.read(path).text``, …).
  * ``python-compat``  — the python-ags4 drop-in shim
                         (``laterite.compat.dataframe_to_AGS4``).

For each leg it drives the single public door the case's ``op`` names — no
adapter logic — and records the three-variant envelope the comparator reads
(``{"ok": …}`` / ``{"err": <sentinel>}`` / ``{"absent": <reason>}``). The
comparator does zero normalisation, so any host-idiom transform (mapping a
native exception to the canonical error sentinel) belongs HERE, visible.

    python tools/xcheck/emit_py.py --out <dir> [--cases <dir>] [--repo-root <dir>]
                                   [--pr-subset]

``--pr-subset`` keeps only the cases tagged ``pr: true`` (#1379), the same
filter every other emitter and the comparator apply.
"""

from __future__ import annotations

import argparse
import json
import tempfile
from pathlib import Path
from typing import Any

import laterite


def load_cases(cases_dir: Path, pr_subset: bool = False) -> list[dict]:
    cases: list[dict] = []
    for path in sorted(cases_dir.glob("*.json")):
        cases.extend(json.loads(path.read_text())["cases"])
    if not pr_subset:
        return cases
    tagged = [c for c in cases if c.get("pr", False)]
    print(
        f"emit_py: --pr-subset: {len(cases) - len(tagged)} untagged case(s) skipped",
        flush=True,
    )
    return tagged


# --- the `python` leg (the library) ----------------------------------


def reemit_canonical(fixture: Path) -> dict:
    """`laterite.read(path).text` — the canonical re-emit door (drift #1a).
    Post-#518 this routes through the shared `write_ags4_matrix` writer in the
    canonical shape, so it must equal the rust-leaf authority byte-for-byte."""
    return {"ok": laterite.read(fixture).text}


def excel_roundtrip(fixture: Path) -> dict:
    """`to_excel` → `from_excel` → the recovered AGS4 bytes. The Excel formatter
    (`NumericFormat::format`) is a SECOND numeric formatter that renders 3SF-of-
    zero `"0"` where the AGS4 canonical `ags4_str` renders `"0.00"` — a
    cross-PATH divergence N-way surface equality is structurally blind to (every
    surface calls each formatter identically). Read bytes, decode without
    universal-newline translation, so the CRLF is preserved faithfully."""
    with tempfile.TemporaryDirectory() as tmp:
        xlsx = Path(tmp) / "x.xlsx"
        back = Path(tmp) / "back.ags"
        laterite.to_excel(fixture, xlsx)
        laterite.from_excel(xlsx, back)
        return {"ok": back.read_bytes().decode("utf-8")}


#: The attributes a refusal might carry, in every host's spelling, for the
#: `refusal_shape` op: which of them a thrown refusal has is its shape.
REFUSAL_FIELDS = ("exit_code", "exitCode", "kind")


def refusal_shape(fixture: Path) -> dict:
    """What `laterite.read` throws for a file it refuses, as a caller catching
    it sees it: the class, whether it is this surface's `Ags4Error`, and which
    of `REFUSAL_FIELDS` it carries (#1440). Each host throws in its own idiom,
    and this is the shape of that idiom, not the refusal's kind."""
    try:
        laterite.read(fixture)
    except Exception as e:
        return {
            "ok": {
                "class": type(e).__name__,
                "is_ags4_error": isinstance(e, laterite.Ags4Error),
                "fields": [f for f in REFUSAL_FIELDS if hasattr(e, f)],
            }
        }
    return {"ok": None}


def sql_rows(fixture: Path, query: str) -> dict:
    """`laterite.read(path).sql(query)`, fetched: the columns and the rows, for
    the `sql_rows` op (#1440). A case with several statements shows which
    statement's result each surface hands back."""
    rel = laterite.read(fixture).sql(query)
    return {
        "ok": {"columns": list(rel.columns), "rows": [list(r) for r in rel.fetchall()]}
    }


# The parts of a query sentence each surface spells its own way, Python's
# spelling first and the neutral one the comparator sees second (#1444). The
# sentences are rendered once, in `laterite_ags4_core::query`, from exactly
# these spellings; emit_js.mjs maps Node's onto the same neutral ones.
QUERY_SPELLINGS = [
    (".frame()/.to_polars()/.to_pandas()/.relation()", "<terminals>"),
    ("q[code]/.frames()", "<fanout>"),
    ("q[code] / q.frames()", "<fanout>"),
    (".query('SELECT … FROM …')", "<query>"),
    ('by="_id"', "<by_id>"),
    (" by= takes", " by takes"),
    (" or None (got ", " or <absent> (got "),
    ("a None in ", "a <null> in "),
    (".at(", "at("),
    (".query()", "query()"),
    (".filter()", "filter()"),
]


def _neutral(sentence: str, literals: list, values: list) -> str:
    """`sentence` with Python's spelling of a call made neutral: each literal
    the case names (a group, a `by`) as JSON, and each value a not-found list
    names as its position in the case, `<v3>`."""
    for literal in literals:
        sentence = sentence.replace(repr(literal), json.dumps(literal))
    sentence = sentence.replace(" in the file first", " present first")
    for spelling, neutral in QUERY_SPELLINGS:
        sentence = sentence.replace(spelling, neutral)
    head, sep, tail = sentence.partition(" values matched no row ")
    if not sep:
        return sentence
    where, colon, named = tail.partition(": ")
    rendered = [repr(v) for v in values]
    out: list[str] = []
    start = 0
    for i, r in enumerate(rendered):
        if named.startswith(r, start) and named[start + len(r) :][:2] in ("", ", "):
            out.append(f"<v{i}>")
            start += len(r) + 2
    rest = named[start:] if start < len(named) else ""
    return f"{head}{sep}{where}{colon}{', '.join(out)}{', ' + rest if rest else ''}"


def _query_error(exc: BaseException) -> str:
    """The kind of error a query step raised, in words both surfaces share:
    a call the caller wrote wrong (`misuse`), a group that cannot be a table
    (`refused`), a group not in the file (`unknown`), or a value refused
    (`value`)."""
    if isinstance(exc, TypeError):
        return "misuse"
    if isinstance(exc, laterite.Ags4Error):
        return "refused"
    if isinstance(exc, KeyError):
        return "unknown"
    return "value"


def _plain(v: object) -> object:
    """A cell as plain JSON both legs agree on: a whole float as an int."""
    return int(v) if isinstance(v, float) and v.is_integer() else v


def query(fixture: Path, inp: dict) -> dict:
    """An `AgsQuery` chain, for the `query` op (#1444): the steps the case
    lists, then its terminal. The observation is the rows (or groups) it
    gives, the warnings it raised and the error it stopped on, each sentence
    with the call made neutral (see `_neutral`). A `found` terminal asks
    `.at(group, [v])` of each value alone and records whether it warned and
    how many rows it selected across every group the filter reaches."""
    import warnings

    h = laterite.read(fixture, **inp.get("read", {}))
    literals: list = []
    values: list = []
    for step in inp.get("steps", []):
        if "at" in step:
            literals.append(step["at"])
            values = step["values"]
            if "by" in step:
                literals.append(step["by"])
    out: dict = {}

    def rows(frame: Any) -> dict:
        return {
            "columns": list(frame.columns),
            "rows": [[_plain(v) for v in r] for r in frame.rows()],
        }

    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        try:
            # The file, then whatever each step returns: an `AgsQuery`.
            q: Any = h
            for step in inp.get("steps", []):
                if "at" in step:
                    kw = {k: step[k] for k in ("by", "strict") if k in step}
                    q = q.at(step["at"], step["values"], **kw)
                elif "query" in step:
                    q = q.query(step["query"])
                elif "filter" in step:
                    q = q.filter(step["filter"])
                elif "select" in step:
                    q = q.select(*step["select"])
            term = inp["terminal"]
            if "table" in term:
                out["result"] = rows(q[term["table"]])
            elif "frame" in term:
                out["result"] = rows(q.to_polars())
            elif "groups" in term:
                out["result"] = q.groups
            elif "found" in term:
                group = term["found"]
                literals.append(group)
                values = term["values"]
                found = []
                for v in values:
                    with warnings.catch_warnings(record=True) as one:
                        warnings.simplefilter("always")
                        q1 = h.at(group, [v])
                        selected = sum(q1[g].height for g in q1.groups)
                    found.append({"warned": bool(one), "rows": selected})
                out["found"] = found
                h.at(group, values)
        except Exception as e:
            out["error"] = {"kind": _query_error(e)}
            if out["error"]["kind"] in ("misuse", "value"):
                out["error"]["sentence"] = _neutral(str(e), literals, values)
    out["warnings"] = [
        _neutral(str(w.message), literals, values)
        for w in caught
        if issubclass(w.category, UserWarning)
    ]
    return {"ok": out}


def excel_encoding(fixture: Path) -> dict:
    """The free `laterite.to_excel(path, out)` on a file that is not UTF-8,
    for the `excel_encoding` op (#1440), as `{refused, kind, exit_code}`. The
    door takes no encoding, so none is passed: what it does with such a file
    is the case."""
    with tempfile.TemporaryDirectory() as tmp:
        try:
            laterite.to_excel(fixture, Path(tmp) / "out.xlsx")
        except Exception as e:
            return {"ok": refusal_of(e)}
    return {"ok": {"refused": False, "kind": None, "exit_code": None}}


def _typed_value(v: object) -> object:
    """A typed cell in the `read_typed` op's shared JSON (#1443): a date as
    `YYYY-MM-DDTHH:MM:SS` with a fraction only when it has one, a whole float
    as an integer (`xcheck_shared.rs` says why)."""
    import datetime as dt

    if isinstance(v, dt.datetime):
        text = v.isoformat(timespec="microseconds")
        head, frac = text.split(".")
        frac = frac.rstrip("0")
        return f"{head}.{frac}" if frac else head
    if isinstance(v, float) and v.is_integer():
        return int(v)
    return v


def _typed_node(inst: object) -> dict:
    """One instance of the typed graph, as the `read_typed` op writes it:
    the cells under the headings' own names, and each non-empty child list
    under its group's code. Read off the classes, never the native tree."""
    from laterite.registry import GROUPS, child_groups

    code = getattr(type(inst), "_ags_code", type(inst).__name__)
    if code in GROUPS:
        names = [h.name for h in GROUPS[code].headings]
        kids = [c.code for c in child_groups(code)]
    else:
        # A custom group's class is made at read time, so its specs are
        # invisible to a checker that only sees `object`.
        custom: Any = type(inst)
        names = [name for name, _ in custom._ags_heading_specs]
        kids = []
    cells = {n: _typed_value(getattr(inst, n.lower())) for n in names}
    children: dict[str, list] = {}
    for kid in kids:
        rows = getattr(inst, f"{kid.lower()}s")
        if rows:
            children[kid] = [_typed_node(r) for r in rows]
    # A custom group hangs off its parent through an attribute of its own.
    for value in getattr(inst, "__dict__", {}).values():
        if isinstance(value, list) and value:
            kid = type(value[0])._ags_code
            children[kid] = [_typed_node(r) for r in value]
    return {"group": code, "cells": cells, "children": children}


def read_typed(fixture: Path, truncate: bool) -> dict:
    """`laterite.ags4.read_typed(path, with_report=True)`, for the
    `read_typed` op (#1443), in the shape `xcheck_shared.rs` describes."""
    from laterite.ags4 import read_typed as door

    try:
        root, report, roots = door(
            fixture, truncate_excess_fields=truncate, with_report=True
        )
    except Exception as e:
        return {"ok": {"refusal": refusal_of(e)}}
    return {
        "ok": {
            "tree": _typed_node(root),
            "report": report,
            "roots": {
                code: [_typed_node(r) for r in rows]
                for code, rows in roots.items()
                if rows
            },
        }
    }


def observe_python(case: dict, repo_root: Path) -> dict | None:
    op = case["op"]
    if op == "read_typed":
        return read_typed(
            repo_root / case["input"]["fixture"],
            case["input"].get("truncate_excess_fields", False),
        )
    if op == "group_codes":
        # The groups a read hands back, for the `group_codes` op (#1441).
        try:
            return {"ok": laterite.read(repo_root / case["input"]["fixture"]).groups}
        except Exception as e:
            return {"err": type(e).__name__}
    if op == "excel_encoding":
        return excel_encoding(repo_root / case["input"]["fixture"])
    if op == "query":
        return query(repo_root / case["input"]["fixture"], case["input"])
    if op == "sql_rows":
        try:
            return sql_rows(repo_root / case["input"]["fixture"], case["input"]["sql"])
        except Exception as e:
            return {"err": type(e).__name__}
    if op == "refusal_shape":
        return refusal_shape(repo_root / case["input"]["fixture"])
    if op == "reemit_canonical":
        fixture = case["input"].get("fixture")
        if fixture is None:
            return None
        try:
            return reemit_canonical(repo_root / fixture)
        except Exception as e:
            return {"err": type(e).__name__}
    if op == "excel_roundtrip":
        fixture = case["input"].get("fixture")
        if fixture is None:
            return None
        try:
            return excel_roundtrip(repo_root / fixture)
        except Exception as e:
            return {"err": type(e).__name__}
    if op == "build_typed":
        build = case["input"].get("build")
        if build is None:
            return None
        try:
            return build_typed(build, case["input"].get("build_opts"))
        except Exception as e:
            return {"err": type(e).__name__}
    if op == "build_unchecked_typed":
        build = case["input"].get("build")
        if build is None:
            return None
        try:
            return build_unchecked_typed(build)
        except Exception as e:
            return {"err": type(e).__name__}
    if op == "build_dated":
        build = case["input"].get("build")
        if build is None:
            return None
        try:
            return build_dated(build, case["input"].get("build_opts"))
        except Exception as e:
            return {"err": type(e).__name__}
    if op.startswith("refuse_"):
        return {"ok": refusal(case, repo_root)}
    if op in LIBRARY_DOORS:
        return {"ok": refusal(library_case(case), repo_root)}
    if op == "registry_abbreviations":
        # Only the knobs the case sets are passed, so an absent one exercises
        # this surface's own default rather than one restated here.
        inp = case["input"]
        kwargs = {"shape": inp["shape"]} if "shape" in inp else {}
        try:
            return {"ok": laterite.registry.abbreviations(inp.get("edition"), **kwargs)}
        except Exception as e:
            return {"err": type(e).__name__}
    return None


#: This surface's error classes → the facade's `ErrorKind` tokens, the
#: vocabulary every refusal leg is compared in (#1360). Mapped by CLASS, the
#: thing a caller can catch, so a class that stands for two facade kinds
#: reports the one it is named for and the comparator shows the split.
#: `MergeConflictError` is the exception: it carries its own `.kind`.
_REFUSAL_KIND: dict[type, str] = {
    # The missing path (#1361). The facade has no token of its own for one.
    laterite.FileNotFoundError: "io",
    laterite.NotAgs4Error: "not_ags4",
    laterite.UnsupportedEditionError: "unsupported_edition",
    laterite.BadDictError: "bad_dict",
    laterite.StaleCertError: "stale_cert",
    laterite.WorldCheckRequiresSourceError: "world_check_requires_source",
    laterite.NoProjError: "no_proj",
    # The base class is what this surface raises for a refusal it gives no
    # class of its own — the facade's `Other`, whose token is `error`.
    laterite.Ags4Error: "error",
}

#: Native tokens with a facade name of their own, by the owner's ruling (#1360).
_NATIVE_TO_FACADE = {"not_utf8": "not_ags4", "bad_args": "invalid_argument"}


def refusal_of(exc: BaseException) -> dict:
    """An exception as the shared `{refused, kind, exit_code}`. A class outside
    laterite's is a refusal no facade kind names; it is reported as itself,
    never as a guessed token, so the comparator shows what was raised."""
    if isinstance(exc, laterite.MergeConflictError) and exc.kind is not None:
        kind = _NATIVE_TO_FACADE.get(exc.kind, exc.kind)
    else:
        # Most-derived first: the MRO walk finds the class's own entry before
        # the base `Ags4Error` one.
        mapped = next(
            (_REFUSAL_KIND[c] for c in type(exc).__mro__ if c in _REFUSAL_KIND), None
        )
        kind = mapped or f"unmapped:{type(exc).__name__}"
    code = getattr(exc, "exit_code", None)
    return {
        "refused": True,
        "kind": kind,
        "exit_code": code if isinstance(code, int) else None,
    }


def refusal(case: dict, repo_root: Path) -> dict:
    """Drive the case's verb through the library's public door and report
    whether it refused. `refuse_read` asks for the named group's rows too:
    this surface opens a file and refuses a broken group when its rows are
    read, so that is where a row-level refusal shows."""
    inp = case["input"]
    opts = inp.get("opts", {})
    ops = (
        "refuse_read",
        "refuse_validate",
        "refuse_merge",
        "refuse_fix",
        "refuse_diff",
        "refuse_certify",
    )
    if case["op"] not in ops:
        raise SystemExit(f"emit_py: no python door for op {case['op']!r}")
    # Every door takes the decoding by the same keyword (#1382).
    enc = {"encoding": opts["encoding"]} if "encoding" in opts else {}
    try:
        if case["op"] == "refuse_read":
            f = laterite.read(repo_root / inp["fixture"], **enc)
            if "group" in inp:
                f.table(inp["group"])
        elif case["op"] == "refuse_validate":
            kwargs: dict = dict(enc)
            if "dict_version" in opts:
                kwargs["dict_version"] = opts["dict_version"]
            if "dictionary" in opts:
                kwargs["dictionary"] = repo_root / opts["dictionary"]
            if opts.get("dict_replace"):
                kwargs["dict_replace"] = True
            laterite.validate(repo_root / inp["fixture"], **kwargs)
        elif case["op"] == "refuse_fix":
            kwargs = dict(enc)
            if "dict_version" in opts:
                kwargs["dict_version"] = opts["dict_version"]
            laterite.fix(repo_root / inp["fixture"], **kwargs)
        elif case["op"] == "refuse_certify":
            kwargs = dict(enc)
            kwargs.pop("encoding", None)  # `certify` takes it from the read
            if "dict_version" in opts:
                kwargs["dict_version"] = opts["dict_version"]
            if "dictionary" in opts:
                kwargs["dictionary"] = repo_root / opts["dictionary"]
            if opts.get("dict_replace"):
                kwargs["dict_replace"] = True
            laterite.read(repo_root / inp["fixture"], **enc).certify_bytes(**kwargs)
        elif case["op"] == "refuse_diff":
            kwargs = dict(enc)
            if "dict_version" in opts:
                kwargs["dict_version"] = opts["dict_version"]
            baseline, revision = (repo_root / p for p in inp["files"])
            laterite.diff(baseline, revision, **kwargs)
        else:
            kwargs = {
                k: opts[k]
                for k in ("on_type_clash", "on_missing_tran", "on_code_case")
                if k in opts
            }
            kwargs.update(enc)
            if "dict_version" in opts:
                kwargs["dict_version"] = opts["dict_version"]
            laterite.merge(*(repo_root / p for p in inp["files"]), **kwargs)
    except Exception as e:
        return refusal_of(e)
    return {"refused": False, "kind": None, "exit_code": None}


#: The file verbs' value ops, and the refusal door the library leg drives for
#: one (#1440): `library_door` in xcheck_shared.rs, which the comparator reads.
#: A library's return value is not a launcher's rendering of it, so this leg
#: reports the call's outcome, compared on refusal kind and exit code.
#: `tests/test_xcheck_library_doors.py` holds this copy to that one.
LIBRARY_DOORS = {
    "read_json": "refuse_read",
    "read_csv": "refuse_read",
    "validate_json": "refuse_validate",
    "validate_ndjson": "refuse_validate",
    "diff_json": "refuse_diff",
    "merge_out": "refuse_merge",
    "merge_json": "refuse_merge",
    "fix_dest": "refuse_fix",
    "fix_json": "refuse_fix",
}


def library_case(case: dict) -> dict:
    """A value case in the shape its refusal door reads. The launcher-only
    inputs are left behind: `flags`, `as` and `out` change what a launcher
    prints or where it writes, never whether the library call refuses."""
    inp = case["input"]
    out = {k: inp[k] for k in ("fixture", "group", "files") if k in inp}
    if "base" in inp:
        out["files"] = [inp["base"], inp["rev"]]
    opts = dict(inp.get("opts", {}))
    if "on_type_clash" in inp:
        opts["on_type_clash"] = inp["on_type_clash"]
    if opts:
        out["opts"] = opts
    return {**case, "op": LIBRARY_DOORS[case["op"]], "input": out}


def build_typed(groups: list[dict], opts: dict | None = None) -> dict:
    """`laterite.build_ags4` — the data→AGS4 door. Construct a polars frame per
    group from the typed inline rows (columns = headings, cells = the JSON
    values), and let build_ags4's shared orchestrator + dictionary fill the
    rest. Routes through the same emitter as the rust-leaf authority, so it must
    reproduce it byte-for-byte.

    `build_opts` carries the two knobs the build legs share — synthesis, and the
    transmission stamp. A case that sets them checks that the surfaces agree on
    the SYNTHESIS path, where a divergence changes which GROUPS a file has, not
    merely its bytes."""
    import polars as pl

    tables = {
        g["code"]: pl.DataFrame(g["rows"], schema=g["headings"], orient="row")
        for g in groups
    }
    opts = opts or {}
    tran = opts.get("tran")
    return {
        "ok": laterite.build_ags4(
            tables,
            synthesise_metadata=bool(opts.get("synthesise_metadata", False)),
            tran=laterite.TranStamp(**tran) if tran else None,
        ).text
    }


def build_unchecked_typed(groups: list[dict]) -> dict:
    """`laterite.build_ags4_unchecked` — the judge-free build door (#882).
    Same frames path as `build_typed`, no judge-era knobs (the door refuses
    them); the bytes must equal every other surface's, INCLUDING from data
    the judged AutoFix door would have rewritten — that verbatim-keeping is
    the door's whole contract, and what a cross-surface case pins (#940)."""
    import polars as pl

    tables = {
        g["code"]: pl.DataFrame(g["rows"], schema=g["headings"], orient="row")
        for g in groups
    }
    return {"ok": laterite.build_ags4_unchecked(tables).decode("utf-8")}


def build_dated(groups: list[dict], opts: dict | None = None) -> dict:
    """`laterite.build_ags4` fed typed dates (#1448): each group's `dates`
    headings cast from their ISO text to `pl.Date`, or to `pl.Datetime` when a
    value carries a time, the way `read` hands a DT column back. The case's
    `units` and `mode` go in as `build_ags4`'s own."""
    import polars as pl

    tables = {}
    for g in groups:
        frame = pl.DataFrame(g["rows"], schema=g["headings"], orient="row")
        for h in g.get("dates", []):
            has_time = any("T" in v for v in frame[h].drop_nulls())
            frame = frame.with_columns(
                pl.col(h).str.to_datetime("%Y-%m-%dT%H:%M:%S")
                if has_time
                else pl.col(h).str.to_date("%Y-%m-%d")
            )
        tables[g["code"]] = frame
    opts = opts or {}
    return {
        "ok": laterite.build_ags4(
            tables,
            units=opts.get("units"),
            mode=opts.get("mode", "autofix"),
        ).text
    }


# --- the `python-compat` leg (the python-ags4 shim) ------------------


def emit_typed_verbatim(groups: list[dict]) -> dict:
    """`compat.dataframe_to_AGS4` — the verbatim emit door (drift #1b). Each
    inline group's `rows[0]` is the HEADING line (the frame's column names);
    the rest are the tagged UNIT/TYPE/DATA rows. Post-#518 a cell carrying an
    embedded CR/LF is REFUSED by the shared writer (the Rule-6 guard) instead
    of being torn into an illegal file — so this must refuse when the rust-leaf
    authority refuses, and write identical bytes when it doesn't."""
    import pandas as pd
    from laterite import compat as AGS4

    tables: dict[str, object] = {}
    headings: dict[str, list[str]] = {}
    for g in groups:
        cols = g["rows"][0]
        data = g["rows"][1:]
        tables[g["code"]] = pd.DataFrame(data, columns=cols)
        headings[g["code"]] = cols

    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "out.ags"
        try:
            AGS4.dataframe_to_AGS4(tables, headings, out)
        except Exception as e:
            # Edge map: the shared writer's Rule-6 refusal surfaces here as a
            # ValueError whose message names the embedded CR/LF. Map it to the
            # canonical sentinel the rust-leaf authority emits.
            if "embedded CR/LF" in str(e):
                return {"err": "EmbeddedNewline"}
            return {"err": type(e).__name__}
        # Read BYTES, not text: `read_text()` does universal-newline translation
        # and would silently fold the AGS4 CRLF to LF — the exact kind of quiet
        # byte edit this gate exists to catch. Decode without translation.
        return {"ok": out.read_bytes().decode("utf-8")}


def compat_excel_roundtrip(fixture: Path) -> dict:
    """`laterite.to_excel` → the drop-in's `excel_to_AGS4` → the AGS4 bytes:
    the same workbook as the `python` leg's, imported through python-ags4's
    door, which keeps the sheet's column order (#1440)."""
    from laterite import compat

    with tempfile.TemporaryDirectory() as tmp:
        xlsx = Path(tmp) / "x.xlsx"
        back = Path(tmp) / "back.ags"
        laterite.to_excel(fixture, xlsx)
        compat.excel_to_AGS4(str(xlsx), str(back))
        return {"ok": back.read_bytes().decode("utf-8")}


def observe_compat(case: dict, repo_root: Path) -> dict | None:
    if case["op"] == "emit_typed_verbatim":
        groups = case["input"].get("groups")
        if groups is None:
            return None
        return emit_typed_verbatim(groups)
    if case["op"] == "excel_roundtrip":
        fixture = case["input"].get("fixture")
        if fixture is None:
            return None
        try:
            return compat_excel_roundtrip(repo_root / fixture)
        except Exception as e:
            return {"err": type(e).__name__}
    return None


PY_LEGS = {
    "python": observe_python,
    "python-compat": observe_compat,
}


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", default="output/xcheck")
    ap.add_argument("--cases", default="rust-packages/laterite-ags4-xcheck/cases")
    ap.add_argument("--repo-root", default=".")
    ap.add_argument("--pr-subset", action="store_true")
    args = ap.parse_args()

    repo_root = Path(args.repo_root)
    cases = load_cases(Path(args.cases), args.pr_subset)
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)

    for leg, observe in PY_LEGS.items():
        observations: dict[str, dict] = {}
        for case in cases:
            if leg not in case["legs"]:
                continue
            obs = observe(case, repo_root)
            if obs is not None:
                observations[case["id"]] = obs
        path = out_dir / f"{leg}.json"
        # Both Python legs are the SAME installed wheel — `laterite` and
        # `laterite.compat` ship together — so they report one engine, read from
        # the module rather than passed in. That is the point: an editable install
        # nobody rebuilt would report a stale digest here and be caught, instead of
        # agreeing on every case and being counted as identity.
        path.write_text(
            json.dumps(
                {
                    "schema": 1,
                    "leg": leg,
                    "engine": laterite.engine_fingerprint(),
                    "cases": observations,
                },
                indent=2,
            )
        )
        print(f"{leg}: {len(observations)} cases -> {path}", flush=True)


if __name__ == "__main__":
    main()
