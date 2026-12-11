"""The register of differences (`surface-differences.json`, #1440) and its gates.

Surfaces agree by default, and a row records each accepted difference. Every
gate that reads the register fails both ways: on a difference with no row, and
on a row whose difference is gone. These tests plant each drift and see red.
The comparator's half (`xcheck`) is planted in its own unit tests; this file
holds the census half, the register's own schema and budget, and the docs
page the register renders.
"""

from __future__ import annotations

import copy
import json

import pytest
from _tools import REPO, load_tool

census = load_tool("gen_census")

REGISTER = REPO / "surface-differences.json"


@pytest.fixture
def register() -> dict:
    return json.loads(REGISTER.read_text(encoding="utf-8"))


def _surfaces(npx_verbs: list[str]) -> dict:
    """The authority's recorded census tables, and an npx copy of them that
    has exactly the verbs given among `read` and `merge`."""
    ssot = json.loads(census.SSOT.read_text(encoding="utf-8"))
    base = copy.deepcopy(ssot["surfaces"][census.AUTHORITY])
    npx = copy.deepcopy(base)
    npx["verbs"] = [
        v for v in base["verbs"] if v not in {"read", "merge"} or v in npx_verbs
    ]
    for verb in {"read", "merge"} - set(npx_verbs):
        npx["args"].pop(verb, None)
    return {census.AUTHORITY: base, "cli-npx": npx}


def _census_row(key: str) -> dict:
    return {
        "id": f"npx-no-{key}",
        "held_by": "census",
        "case": f"cli-verbs:{key}",
        "outcomes": {
            "cli-npx": f"`lat {key}` exists in cli-native and is absent from cli-npx"
        },
        "verdict": "known-bug",
        "issue": 1,
        "reason": "planted",
    }


# --- the census reads its declared divergences from the register -------------


def test_a_census_divergence_with_no_row_is_undeclared() -> None:
    undeclared, stale = census.census_drift(_surfaces(["read"]), [])
    assert [(d["table"], d["surface"], d["key"]) for d in undeclared] == [
        ("cli-verbs", "cli-npx", "merge")
    ]
    assert stale == []


def test_a_census_row_whose_difference_is_gone_is_stale() -> None:
    undeclared, stale = census.census_drift(
        _surfaces(["read", "merge"]), [_census_row("merge")]
    )
    assert undeclared == []
    assert stale == [("cli-verbs", "cli-npx", "merge")]


def test_a_census_row_holds_its_difference() -> None:
    assert census.census_drift(_surfaces(["read"]), [_census_row("merge")]) == ([], [])


def test_rows_held_by_another_gate_are_not_census_declarations() -> None:
    row = dict(_census_row("merge"), held_by="xcheck")
    undeclared, _ = census.census_drift(_surfaces(["read"]), [row])
    assert len(undeclared) == 1


def test_the_census_ssot_no_longer_keeps_its_own_divergences() -> None:
    """One place for differences: a second list would be the allow-list's
    old split, with two gates each reading half."""
    ssot = json.loads(census.SSOT.read_text(encoding="utf-8"))
    assert "divergences" not in ssot
