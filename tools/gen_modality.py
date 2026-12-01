"""Render modality.json -> the ags-wiki modality-register page (the find-only
deliverable of the modality audit).

`modality.json` (repo root) is the SINGLE source of truth: every laterite
capability × surface × spelling, each I/O form tri-stated present|absent|divergent,
each absence/divergence verdicted gap|by-design with a reason + priority. This
script renders it to a human-readable per-capability matrix in
`ags-wiki/concepts/modality-register.md`.

Three distinct risks, three answers. The middle one went unguarded until
2026-08-04, because the first one's argument was read as covering it:

1. A regen CLOBBERING hand-written text. Not possible here — the page is
   100%-derived tabular data with no migrated prose, unlike OBSERVATIONS.md,
   which was ingested from Markdown and can lose text to a bad render. This is
   why the page shipped without a faithfulness gate, and the reasoning holds.
2. The page going STALE — a `modality.json` edit landing without a regen. (1)
   does not cover this: "a regen destroys nothing" is not "the committed page
   still matches". Nothing failed, and a stale page misinforms every human who
   reads it, including the facade-floor census. `--check` is that gate.
3. `modality.json` diverging from the surfaces it describes. Guarded by the
   standing `test_modality_parity.py`, which reflects the live
   Python/Node/browser/Rust surfaces and fails when they disagree with the JSON.

The page is a generated artifact — regenerate it, don't hand-edit it.

It also renders two docs-site tables, each between `<!-- BEGIN/END GENERATED:
<marker> -->` lines so the prose around it stays hand-written (#1358): the
surfaces grid on `surfaces/index.md` and the package table on
`reference/wasm-api.md`. Both were hand-written, nothing read them, and #1345
found each claiming browser features the npm package lacks. Their marks are
DERIVED from the capability cells and `wasm_exports`; only what the register
cannot know (which capabilities a row reads, a blank's verdict, a row no
capability covers) is authored, in `docs_tables`. See `_grid_marks`.

The **sibling baseline** (which forms a capability is offered in *somewhere*) is
COMPUTED here, never stored in the JSON — a stored baseline is the
multi-source-of-truth class #181 exists to kill. The **facade floor** (what the
Rust crate owes, being the surface that drives python and node) is computed the
same way and for the same reason — see `_floor`. It is a minimum, not a gate.

Usage:
    python tools/gen_modality.py            # render the wiki page
    python tools/gen_modality.py --summary  # P1/P2/P3 census + the facade floor
    python tools/gen_modality.py --check    # fail if the page or a docs table is stale
"""

from __future__ import annotations

import argparse
import json
import sys
import unicodedata
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
JSON = REPO / "modality.json"
PAGE = REPO / "ags-wiki" / "concepts" / "modality-register.md"

# present / absent / divergent → cell glyph; priority → finding badge.
_GLYPH = {"present": "✓", "absent": "—", "divergent": "≈"}
_BADGE = {"P1": "🔴 P1", "P2": "🟠 P2", "P3": "🟡 P3", "by-design": "⚪ by-design"}

# The pages this register links out to (bidirectional citizens; keeps it off the
# orphan list and discoverable from the architecture spine).
_RELATED = [
    "crate-map",
    "parity-model",
    "pyo3-boundary",
    "tech-stack-wasm",
    "docs-site",
    # The sibling axis: this register asks whether a capability exists in a given
    # I/O *form*; the census asks whether it exists on that surface AT ALL.
    "surface-census",
    # A third, orthogonal axis this register deliberately excludes (see
    # excluded_axes): does a form that IS present agree on the ANSWER across
    # surfaces. cert-trust-v2 records the bug that gap let through and the
    # gate that now covers it.
    "cert-trust-v2",
    "start-here",
]

_FRONTMATTER = """\
---
type: concept
title: modality register
status: drafted
tags: [concept, architecture, api-parity]
ags_editions: []
repo_refs:
  register: "repo:modality.json"
  generator: "repo:tools/gen_modality.py"
  gate: "repo:packages/laterite/tests/test_modality_parity.py"
related: [{related}]
sources: []
---
"""


def _columns(cells: list[dict], direction: str, header: list[str]) -> list[str]:
    """The union of forms used across a capability's cells for one direction,
    in declared order — the column set for that direction's grid."""
    used: set[str] = set()
    for cell in cells:
        used |= set(cell.get(direction, {}))
    return [f for f in header if f in used]


def _baseline(cells: list[dict], direction: str) -> set[str]:
    """COMPUTED sibling baseline: the forms this capability is offered in
    *anywhere* (present or divergent on ≥1 surface) — the richest reachable set."""
    base: set[str] = set()
    for cell in cells:
        for form, state in cell.get(direction, {}).items():
            if state in ("present", "divergent"):
                base.add(form)
    return base


# The Rust facade's baseline, owner-set 2026-08-04. The engine DRIVES python and
# node, so the crate that exposes it directly should offer at least what the
# weaker of its two dependents offers — the INTERSECTION of the forms python and
# node both provide, per capability.
#
# It is a FLOOR, not a rule and not a gate. Nothing fails CI on it, and "the
# floor does not owe this" is never a reason to leave something out: if a door is
# cheap, open it. What the floor is for is the opposite failure — a capability
# quietly missing on the Rust surface for years because no artefact ever said it
# was missing. Read it as a minimum to clear, not a ceiling to stop at.
#
# Computed here, never stored, for the same reason as `_baseline`: a floor
# written into the JSON is a second source of truth that goes stale the moment a
# door opens on either sibling. Two consequences fall out of stating it
# mechanically rather than deciding each case by hand:
#
#   * a capability only ONE sibling has (read_typed, read-output-view: python
#     only) sets no floor — the intersection is empty, so the facade owes
#     nothing. It may still choose to offer it.
#   * a form only one sibling offers (file-like on python but not node) is not
#     owed either. The floor is the LEAST of the two, not the union — and
#     `read`'s file-like entry is recorded as a cheap thing to add anyway,
#     precisely so the floor is not mistaken for a cap.
_FLOOR_SURFACES = ("python", "node")
_FACADE = "rust"


def _floor(cells: list[dict], direction: str) -> set[str]:
    """The facade floor: forms offered by EVERY surface in `_FLOOR_SURFACES`."""
    sets: list[set[str]] = []
    for surface in _FLOOR_SURFACES:
        cell = next((c for c in cells if c["surface"] == surface), None)
        if cell is None:
            return set()  # a sibling lacks the capability entirely → no floor
        sets.append(
            {
                f
                for f, s in cell.get(direction, {}).items()
                if s in ("present", "divergent")
            }
        )
    return set.intersection(*sets) if sets else set()


def _facade_debt(cells: list[dict]) -> tuple[set[str], set[str]]:
    """(in, out) forms the floor requires that the facade does not offer."""
    cell = next((c for c in cells if c["surface"] == _FACADE), None)
    have = {
        d: {
            f
            for f, s in (cell.get(d, {}) if cell else {}).items()
            if s in ("present", "divergent")
        }
        for d in ("input", "output")
    }
    return (
        _floor(cells, "input") - have["input"],
        _floor(cells, "output") - have["output"],
    )


def _grid(cells: list[dict], direction: str, cols: list[str]) -> list[str]:
    if not cols:
        return []
    label = "input" if direction == "input" else "output"
    head = f"| surface (spelling) | {' | '.join(cols)} |"
    sep = "|" + "---|" * (len(cols) + 1)
    rows = [f"**{label.title()}**", "", head, sep]
    for cell in cells:
        forms = cell.get(direction, {})
        glyphs = " | ".join(_GLYPH.get(forms.get(f, ""), " ") for f in cols)
        rows.append(f"| {cell['surface']} ({cell.get('spelling', '?')}) | {glyphs} |")
    rows.append("")
    return rows


def _findings(cells: list[dict]) -> list[str]:
    out: list[str] = []
    for cell in cells:
        for g in cell.get("gaps", []):
            badge = _BADGE[g["priority"]]
            rel = f" `{g['related']}`" if g.get("related") else ""
            out.append(
                f"- {badge} · **{cell['surface']}** {g['direction']}.{g['form']}{rel} — {g['reason']}"
            )
    return out


def render(doc: dict) -> str:
    header_in = doc["forms"]["input"]
    header_out = doc["forms"]["output"]
    parts: list[str] = [
        _FRONTMATTER.format(related=", ".join(_RELATED)),
        "# modality register",
        "",
    ]
    # Say so, on the page. The byte-faithfulness gate (test_modality_faithful) already
    # catches a hand-edit, but only AFTER someone has made one — and the page carried
    # no sign it was generated, so an editor had no way to know. It has now been
    # hand-edited at least once. The prose lives in modality.json's `preamble`.
    parts += [
        "> **Generated** by `tools/gen_modality.py` from `modality.json` — do not hand-edit.",
        "> Change the SSOT (prose lives in its `preamble`) and re-run the generator.",
        "",
    ]
    parts += ["## Definition", "", doc["preamble"], ""]

    # Backlog census up top — the actionable half of a find-only audit.
    census: dict[str, list[str]] = {"P1": [], "P2": [], "P3": []}
    by_design = 0
    for cap in doc["capabilities"]:
        for cell in cap["cells"]:
            for g in cell.get("gaps", []):
                if g["priority"] == "by-design":
                    by_design += 1
                else:
                    census[g["priority"]].append(
                        f"{cap['capability']}/{cell['surface']} ({g['direction']}.{g['form']})"
                    )
    parts += ["## Findings backlog (find-only — fixes are follow-ups)", ""]
    for pri in ("P1", "P2", "P3"):
        items = census[pri]
        parts.append(
            f"- **{_BADGE[pri]}** ({len(items)}): "
            + ("; ".join(items) if items else "—")
        )
    parts.append(
        f"- **{_BADGE['by-design']}** ({by_design}): intentional absences, rationale in each cell below."
    )
    parts += ["", "## Excluded axes", ""]
    for ax in doc["excluded_axes"]:
        parts.append(f"- **{ax['axis']}** — {ax['reason']}")
    parts.append("")

    parts += ["## The register", ""]
    for cap in doc["capabilities"]:
        cells = cap["cells"]
        parts += [f"### {cap['capability']} — {cap['summary']}", ""]
        base_in = sorted(_baseline(cells, "input"))
        base_out = sorted(_baseline(cells, "output"))
        rich = []
        if base_in:
            rich.append("in: " + ", ".join(base_in))
        if base_out:
            rich.append("out: " + ", ".join(base_out))
        parts += [f"*Offered anywhere — {' · '.join(rich)}*", ""]
        debt_in, debt_out = _facade_debt(cells)
        if debt_in or debt_out:
            owed = []
            if debt_in:
                owed.append("in: " + ", ".join(sorted(debt_in)))
            if debt_out:
                owed.append("out: " + ", ".join(sorted(debt_out)))
            parts += [
                f"*Below the facade floor — the Rust crate does not yet offer "
                f"{' · '.join(owed)}, which python and node both do. A minimum to "
                f"clear, not a gate*",
                "",
            ]
        parts += _grid(cells, "input", _columns(cells, "input", header_in))
        parts += _grid(cells, "output", _columns(cells, "output", header_out))
        findings = _findings(cells)
        if findings:
            parts += ["_Findings:_", *findings, ""]
        notes = [
            f"- _{cell['surface']}_: {cell['note']}"
            for cell in cells
            if cell.get("note")
        ]
        if notes:
            parts += ["_Notes:_", *notes, ""]

    parts += [
        "## Legend",
        "",
        "Grid: ✓ present · — absent · ≈ divergent (present but shape differs from siblings). "
        "Findings: 🔴 P1 · 🟠 P2 · 🟡 P3 · ⚪ by-design. Generated from [[crate-map|the crate map]]'s "
        "surfaces via `repo:tools/gen_modality.py`; the SSOT is `repo:modality.json`. Two standing "
        "gates: `repo:packages/laterite/tests/test_modality_parity.py` holds the SSOT against the "
        "live surfaces, and `gen_modality.py --check` holds this page against the SSOT.",
        "",
    ]
    return "\n".join(parts).rstrip() + "\n"


def summary(doc: dict) -> str:
    lines: list[str] = ["Modality register — backlog census"]
    census: dict[str, list[str]] = {"P1": [], "P2": [], "P3": [], "by-design": []}
    for cap in doc["capabilities"]:
        for cell in cap["cells"]:
            for g in cell.get("gaps", []):
                census[g["priority"]].append(
                    f"{cap['capability']}/{cell['surface']}: {g['direction']}.{g['form']} ({g.get('related', '-')})"
                )
    for pri in ("P1", "P2", "P3", "by-design"):
        lines.append(f"\n{pri} ({len(census[pri])}):")
        lines += [f"  - {x}" for x in census[pri]]

    # The facade floor, as a number you can watch fall. `test_version_faithful`
    # holds the Rust crate outside both version tiers "until it reaches feature
    # parity with the Python and Node surfaces" — this is that trigger made
    # checkable instead of aspirational.
    # Split the shortfall by what was DECIDED about it. The floor itself stays
    # purely mechanical (python n node) — a human override never moves it, or it
    # stops measuring anything. What the verdict does is separate "still to do"
    # from "deliberately not doing", so the number can actually reach zero.
    #
    # The `by-design` arm was kept memberless at phase 5 as the door a future
    # exclusion would arrive through — and one did: read-output-arrow's rust
    # cell (owner verdict 2026-09-04, admitted by decision 7's revision on
    # dec-facade-parity). A verdicted row still counts in the headline "below"
    # number on purpose: the floor stays purely mechanical, and parity's
    # predicate is the two OTHER buckets reading zero, not this number.
    buckets: dict[str, list[str]] = {"planned": [], "by-design": [], "undecided": []}
    clear = 0
    for cap in doc["capabilities"]:
        d_in, d_out = _facade_debt(cap["cells"])
        if not (d_in or d_out):
            if _floor(cap["cells"], "input") or _floor(cap["cells"], "output"):
                clear += 1
            continue
        bits = []
        if d_in:
            bits.append("in: " + ", ".join(sorted(d_in)))
        if d_out:
            bits.append("out: " + ", ".join(sorted(d_out)))
        cell = next((c for c in cap["cells"] if c["surface"] == _FACADE), None)
        verdict = (cell or {}).get("facade_verdict", "undecided")
        buckets.setdefault(verdict, []).append(
            f"  - {cap['capability']}: {' · '.join(bits)}"
        )
    short = sum(len(v) for v in buckets.values())
    lines += [
        "",
        f"Facade floor (rust >= python n node, owner-set 2026-08-04; a minimum, "
        f"not a gate) — {clear} clear, {short} below:",
    ]
    for label, key in (
        ("to add", "planned"),
        ("deliberately not adding", "by-design"),
        ("UNDECIDED", "undecided"),
    ):
        rows = buckets.get(key) or []
        lines.append(f"\n  {label} ({len(rows)}):")
        lines += rows
    return "\n".join(lines)


def uncovered(doc: dict) -> list[str]:
    """(capability, surface) pairs with NO cell at all — the register's blind spot.

    Every guard over this register reads the cells that exist. `--check` holds the
    page against the JSON, and a missing cell renders faithfully as nothing, so
    both agree while both omit the same row; `test_register_well_formed` iterates
    `cap["cells"]`, so an absent one is never visited. Ten cells were missing when
    #771 found them by reading, not by any run going red.

    This is still the REPORT — it prints on every run, pass or fail. It is no
    longer the only thing watching: #779 recorded the last twelve verdicts and
    landed the assertion, which reads THIS function rather than restating the
    predicate, so the count printed here and the pair that fails CI can never
    disagree. See `test_every_capability_has_a_cell_for_every_surface`.
    """
    surfaces = [s["id"] for s in doc["surfaces"]]
    out: list[str] = []
    for cap in doc["capabilities"]:
        have = {c["surface"] for c in cap["cells"]}
        out.extend(f"{cap['capability']}/{sid}" for sid in surfaces if sid not in have)
    return out


# --------------------------------------------------------------------------- #
# The docs-site tables (#1358)
# --------------------------------------------------------------------------- #


class TableError(ValueError):
    """`docs_tables` cannot be rendered as authored. Raised, never rendered
    around, so `--check` fails on the hole instead of printing a guess."""


def _offers(cell: dict) -> bool:
    """A cell offers its capability when any of its forms is present or divergent."""
    return any(
        s in ("present", "divergent")
        for d in ("input", "output")
        for s in cell.get(d, {}).values()
    )


def _wasm_doors(doc: dict) -> list[dict]:
    """Every wasm door the tables know: the top-level exports, plus the
    feature-gated methods on an ungated handle class, which a list of exports
    cannot show (`arrow_ipc` is how `arrow` reaches `ParsedDataset`)."""
    wx = doc["wasm_exports"]
    return [*wx["exports"], *wx.get("gated_methods", [])]


def _in_package(doc: dict, door: dict) -> bool:
    """Whether the npm package carries a door: every feature it needs is on in
    the package's build."""
    have = set(doc["wasm_exports"]["npm_package"]["features"])
    return set(door["features_required"]) <= have


def _register_mark(caps: dict, row: dict, sid: str, where: str) -> str | None:
    """`supported` when every capability the row reads offers a form on `sid`,
    None when none does. A row offered for only some of them is an error: a tick
    would overstate the missing half and a blank the present one."""
    have = []
    for name in row["capabilities"]:
        if name not in caps:
            raise TableError(f"{where}: the register has no capability {name!r}")
        have.append(any(_offers(c) for c in caps[name]["cells"] if c["surface"] == sid))
    if any(have) and not all(have):
        part = [n for n, h in zip(row["capabilities"], have, strict=True) if h]
        raise TableError(
            f"{where}: offered for {part} only, of {row['capabilities']}; "
            f"split the row or change the capabilities it reads"
        )
    return "supported" if all(have) else None


def _package_mark(doc: dict, row: dict, where: str) -> str | None:
    """Per capability: `supported` when one of its wasm doors ships in the npm
    package, `source-only` when doors exist but each needs a feature the package
    leaves off, None when the crate has none. The row needs one answer."""
    doors = _wasm_doors(doc)
    per: set[str | None] = set()
    for name in row["capabilities"]:
        mine = [d for d in doors if d["capability"] == name]
        if not mine:
            per.add(None)
        elif any(_in_package(doc, d) for d in mine):
            per.add("supported")
        else:
            per.add("source-only")
    if len(per) != 1:
        raise TableError(
            f"{where}: its capabilities {row['capabilities']} disagree in the "
            f"package ({sorted(per, key=str)}); split the row"
        )
    return per.pop()


def _grid_marks(doc: dict) -> list[list[str]]:
    """The surfaces grid as mark ids: one list per row, one id per column.

    A row that reads capabilities DERIVES every offer: a `register` column from
    the capability cells (`_register_mark`), the `npm_package` column from
    `wasm_exports` (`_package_mark`). A row that reads none (query, the compat
    drop-in) is authored outright in `offered`, whose names test_modality_parity
    resolves. Either way a column nothing offers takes its authored `blank`
    verdict, and a verdict on an offered column is stale and fails.
    """
    grid = doc["docs_tables"]["surfaces_grid"]
    verdicts = {m["id"] for m in grid["marks"]} - {"supported", "source-only"}
    columns = {c["surface"] for c in grid["columns"]}
    caps = {c["capability"]: c for c in doc["capabilities"]}
    out: list[list[str]] = []
    for row in grid["rows"]:
        blank, offered = row.get("blank", {}), row.get("offered", {})
        stray = (set(blank) | set(offered)) - columns
        if stray:
            raise TableError(
                f"surfaces grid row {row['label']!r}: no column {sorted(stray)}"
            )
        if row["capabilities"] and offered:
            raise TableError(
                f"surfaces grid row {row['label']!r} reads capabilities, so its "
                f"offers are derived; drop `offered`"
            )
        marks: list[str] = []
        for col in grid["columns"]:
            sid = col["surface"]
            where = f"surfaces grid row {row['label']!r}, column {col['label']!r}"
            if not row["capabilities"]:
                mark = "supported" if sid in offered else None
            elif col["reads"] == "register":
                mark = _register_mark(caps, row, sid, where)
            elif col["reads"] == "npm_package":
                mark = _package_mark(doc, row, where)
            else:
                raise TableError(f"{where}: unknown column source {col['reads']!r}")
            if mark is not None:
                if sid in blank:
                    raise TableError(
                        f"{where}: offered ({mark}), but `blank` still gives it a "
                        f"verdict; drop the stale verdict"
                    )
                marks.append(mark)
                continue
            b = blank.get(sid)
            if b is None or b.get("verdict") not in verdicts:
                raise TableError(
                    f"{where}: nothing offers it, so it needs a `blank` verdict "
                    f"(one of {sorted(verdicts)}) and a reason"
                )
            if not b.get("reason", "").strip():
                raise TableError(f"{where}: the blank verdict needs a reason")
            if b["verdict"] == "by-design" and col["reads"] == "register":
                # The register's own verdict outranks the grid's: a cell that
                # records a real gap cannot render as a deliberate blank.
                gaps = [
                    f"{name}.{g['form']}"
                    for name in row["capabilities"]
                    for c in caps[name]["cells"]
                    if c["surface"] == sid
                    for g in c.get("gaps", [])
                    if g["verdict"] == "gap"
                ]
                if gaps:
                    raise TableError(
                        f"{where}: by-design here, but the register records a gap "
                        f"on {gaps}"
                    )
            marks.append(b["verdict"])
        out.append(marks)
    return out


def _width(text: str) -> int:
    """Display width, counting a wide glyph (✅) as two columns, so the source
    table lines up in an editor as the hand-written one did."""
    return sum(2 if unicodedata.east_asian_width(ch) in "WF" else 1 for ch in text)


def _aligned(rows: list[list[str]]) -> list[str]:
    """A Markdown table, first column left-aligned and the rest centred."""
    widths = [max(_width(r[i]) for r in rows) for i in range(len(rows[0]))]

    def line(cells: list[str]) -> str:
        out = []
        for i, (cell, w) in enumerate(zip(cells, widths, strict=True)):
            pad = w - _width(cell)
            left = 0 if i == 0 else pad // 2
            out.append(" " * left + cell + " " * (pad - left))
        return "| " + " | ".join(out) + " |"

    sep = "| " + " | ".join(
        "-" * w if i == 0 else ":" + "-" * (w - 2) + ":" for i, w in enumerate(widths)
    )
    return [line(rows[0]), sep + " |", *(line(r) for r in rows[1:])]


def render_grid(doc: dict) -> list[str]:
    """The lines between the surfaces grid's markers: the table, then its legend."""
    grid = doc["docs_tables"]["surfaces_grid"]
    glyph = {m["id"]: m["glyph"] for m in grid["marks"]}
    head = [grid["corner"], *(c["label"] for c in grid["columns"])]
    body = [
        [row["label"], *(glyph[m] for m in marks)]
        for row, marks in zip(grid["rows"], _grid_marks(doc), strict=True)
    ]
    sep = "&nbsp;&nbsp;·&nbsp;&nbsp;"
    legend = (
        "**" + sep.join(f"{m['glyph']} {m['legend']}" for m in grid["marks"]) + "**"
    )
    return ["", *_aligned([head, *body]), "", legend, ""]


def render_package(doc: dict) -> list[str]:
    """The lines between the wasm package table's markers.

    Every export and gated method sits in exactly one row, so a door added to
    `wasm_exports` fails here until the table places it; each row's mark comes
    from the npm package's features, never from the row.
    """
    pkg = doc["docs_tables"]["wasm_package"]
    doors = {d["name"]: d for d in _wasm_doors(doc)}
    placed = [n for row in pkg["rows"] for n in row["names"]]
    unknown = sorted(set(placed) - set(doors))
    twice = sorted({n for n in placed if placed.count(n) > 1})
    unplaced = sorted(set(doors) - set(placed))
    if unknown or twice or unplaced:
        raise TableError(
            f"wasm package table: names no wasm door {unknown}, places twice "
            f"{twice}, leaves out {unplaced}"
        )
    npm = doc["wasm_exports"]["npm_package"]["name"]
    lines = ["", f"| | in `{npm}` |", "|---|---|"]
    for row in pkg["rows"]:
        gloss = row.get("gloss", {})
        if set(gloss) - set(row["names"]):
            raise TableError(
                f"wasm package row {row['names']}: a gloss names no door in it"
            )
        shipped = {_in_package(doc, doors[n]) for n in row["names"]}
        if len(shipped) != 1:
            raise TableError(
                f"wasm package row {row['names']}: some ship in {npm} and some "
                f"do not; split the row"
            )
        label = " · ".join(
            f"`{n.rsplit('.', 1)[-1]}`" + (f" ({gloss[n]})" if n in gloss else "")
            for n in row["names"]
        )
        mark = pkg["marks"]["in" if shipped.pop() else "source-only"]
        lines.append(f"| {label} | {mark} |")
    return [*lines, ""]


def splice(md: str, marker: str, body: list[str]) -> str:
    """Replace what lies between a marker's BEGIN/END lines with `body`.

    Exactly one of each, in order, or it raises: a page that lost a marker must
    fail the gate rather than quietly keep whatever table it has.
    """
    begin, end = f"<!-- BEGIN GENERATED: {marker}", f"<!-- END GENERATED: {marker}"
    lines = md.split("\n")
    b = [i for i, ln in enumerate(lines) if ln.startswith(begin)]
    e = [i for i, ln in enumerate(lines) if ln.startswith(end)]
    if len(b) != 1 or len(e) != 1 or b[0] > e[0]:
        raise TableError(
            f"expected one `{begin} …` line followed by one `{end} …` line; "
            f"found {len(b)} and {len(e)}"
        )
    return "\n".join(lines[: b[0] + 1] + body + lines[e[0] :])


def docs_views(doc: dict) -> list[tuple[Path, str, str]]:
    """(page, marker, the page as it should read) for each docs table."""
    out = []
    for key, render_body in (
        ("surfaces_grid", render_grid),
        ("wasm_package", render_package),
    ):
        spec = doc["docs_tables"][key]
        page = REPO / spec["page"]
        try:
            want = splice(
                page.read_text(encoding="utf-8"), spec["marker"], render_body(doc)
            )
        except TableError as exc:
            raise TableError(f"{spec['page']}: {exc}") from None
        out.append((page, spec["marker"], want))
    return out


def _first_difference(have: str, want: str) -> str:
    """Name the first line that differs, so a red run says which cell moved."""
    a, b = have.split("\n"), want.split("\n")
    # Not strict: a page that gained or lost lines is the case being reported.
    for i, (x, y) in enumerate(zip(a, b, strict=False), start=1):
        if x != y:
            return f"line {i}: the page has\n    {x}\n  modality.json renders\n    {y}"
    return f"the page has {len(a)} lines, the render {len(b)}"


def _report_docs(doc: dict) -> None:
    """Say what the docs tables read and what they leave out, on every run."""
    grid = doc["docs_tables"]["surfaces_grid"]
    read = {c for row in grid["rows"] for c in row["capabilities"]}
    every = [c["capability"] for c in doc["capabilities"]]
    unread = [c for c in every if c not in read]
    cols = {c["surface"] for c in grid["columns"]}
    no_col = [s["id"] for s in doc["surfaces"] if s["id"] not in cols]
    authored = sum(1 for row in grid["rows"] if not row["capabilities"])
    print(
        f"gen_modality: surfaces grid: {len(grid['rows'])} rows x {len(cols)} columns, "
        f"{len(read)} of {len(every)} capabilities read ({authored} rows authored, "
        f"reading none); no row reads {', '.join(unread) or 'nothing'}; "
        f"no column for {', '.join(no_col) or 'nothing'}"
    )
    wx = doc["wasm_exports"]
    feats = wx["npm_package"]["features"]
    print(
        f"gen_modality: wasm package table: {len(wx['exports'])} exports + "
        f"{len(wx.get('gated_methods', []))} gated method(s) in "
        f"{len(doc['docs_tables']['wasm_package']['rows'])} rows, against "
        f"{wx['npm_package']['name']} built with features: {', '.join(feats) or 'none'}"
    )


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument(
        "--summary", action="store_true", help="P1/P2/P3 census + the facade floor"
    )
    ap.add_argument(
        "--check", action="store_true", help=f"fail if {PAGE.name} is stale"
    )
    args = ap.parse_args()

    doc = json.loads(JSON.read_text(encoding="utf-8"))
    if args.summary:
        print(summary(doc))
        return

    out = render(doc)
    try:
        views = docs_views(doc)
    except TableError as exc:
        _report_docs(doc)
        sys.exit(f"gen_modality: {exc}")
    if args.check:
        stale = []
        if PAGE.read_text(encoding="utf-8") != out:
            stale.append(f"gen_modality: {PAGE.relative_to(REPO)} is stale")
        else:
            print(f"gen_modality: {PAGE.relative_to(REPO)} matches {JSON.name}")
        for page, marker, want in views:
            have = page.read_text(encoding="utf-8")
            rel = page.relative_to(REPO)
            if have != want:
                stale.append(
                    f"gen_modality: {rel}: the `{marker}` table is stale, "
                    f"{_first_difference(have, want)}"
                )
            else:
                print(f"gen_modality: {rel}: the `{marker}` table matches {JSON.name}")
        _report_uncovered(doc)
        _report_docs(doc)
        if stale:
            sys.exit(
                "\n".join(stale)
                + f"\n{JSON.name} is the source of truth. Regenerate with "
                f"`uv run --no-sync python tools/gen_modality.py`."
            )
        return

    PAGE.write_text(out, encoding="utf-8")
    for page, marker, want in views:
        page.write_text(want, encoding="utf-8")
        print(f"rendered the `{marker}` table -> {page.relative_to(REPO)}")
    _report_docs(doc)
    n_gaps = sum(
        len(c.get("gaps", [])) for cap in doc["capabilities"] for c in cap["cells"]
    )
    print(
        f"rendered {len(doc['capabilities'])} capabilities / {n_gaps} findings -> {PAGE.relative_to(REPO)}"
    )
    _report_uncovered(doc)


def _report_uncovered(doc: dict) -> None:
    """Say what this generator does not look at, on every run, pass or fail."""
    missing = uncovered(doc)
    total = len(doc["capabilities"]) * len(doc["surfaces"])
    if not missing:
        print(f"gen_modality: all {total} (capability, surface) pairs carry a cell")
        return
    print(
        f"gen_modality: {len(missing)} of {total} (capability, surface) pairs have NO "
        f"cell, so nothing here or in test_register_well_formed reads them: "
        + ", ".join(missing)
    )


if __name__ == "__main__":
    main()
